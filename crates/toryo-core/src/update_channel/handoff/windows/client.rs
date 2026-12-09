//! Validate the local installation and start or reuse its hidden server.

use super::{
    runtime::{self, ServerReady, SERVER_READY},
    shortcut, SHORTCUT,
};
use crate::update_channel::{
    atomic_write,
    handoff::{
        probe,
        store::{check_directory, check_file},
        JournalStore,
    },
    read_bytes, read_json, HandoffInstallation,
};
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::signed_update::Role;
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, ErrorKind},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{FILETIME, WAIT_OBJECT_0},
    NetworkManagement::IpHelper::{GetExtendedTcpTable, TCP_TABLE_OWNER_PID_LISTENER},
    Networking::WinSock::AF_INET,
    System::Threading::{
        GetCurrentProcess, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
        WaitForSingleObject, CREATE_NO_WINDOW, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE,
    },
};

const CLIENT_LEASE: &str = "native-clients.lock";
const CLIENT_PROCESSES: &str = "native-client-pids";

/// An active client of the local installation. The server waits for every
/// client lease to close before letting the updater acquire the install lock.
pub struct NativeClient {
    root: PathBuf,
    address: SocketAddr,
    _lease: File,
}

impl NativeClient {
    pub fn start(root: &Path) -> Result<Self> {
        ensure!(
            probe::native_orchestration_enabled(root)?,
            "native orchestration has not been enabled"
        );
        let start = lock_for(root, "native-start.lock", Duration::from_secs(120))?;
        recover_pending(root)?;
        let cohort = HandoffInstallation::client_launch_cohort(root)?;
        let client = runtime::executable(root, &cohort, Role::Client, "fuzukue-client.exe");
        ensure!(
            fs::canonicalize(std::env::current_exe()?)? == fs::canonicalize(&client)?,
            "this shortcut does not select the current signed client"
        );
        let server = runtime::executable(root, &cohort, Role::Server, "fuzukue-server.exe");
        let revision = &cohort[&Role::Server].revision;
        let install_id = probe::install_id(root)?;
        let lease = lock_file(root, CLIENT_LEASE)?;
        lease
            .try_lock_shared()
            .context("installation clients are closing for an update")?;
        register_client(root, &client)?;
        let mut address = read_ready(root, &install_id, revision, &server)?;
        if address.is_none() {
            let log = root.join("native-server.log");
            check_file_if_present(&log)?;
            let log = OpenOptions::new().create(true).append(true).open(&log)?;
            let mut child = Command::new(&server)
                .arg("native-serve")
                .arg(root)
                .env_remove("FUZUKUE_UPDATE_INSTALL")
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(log.try_clone()?)
                .stderr(log)
                .spawn()
                .context("start the signed local server")?;
            let deadline = Instant::now() + Duration::from_secs(120);
            let result = loop {
                if let Some(status) = child.try_wait()? {
                    break Err(anyhow::anyhow!(
                        "local server exited with {status}; see native-server.log"
                    ));
                }
                if Instant::now() >= deadline {
                    break Err(anyhow::anyhow!(
                        "local server readiness timed out; see native-server.log"
                    ));
                }
                match read_ready(root, &install_id, revision, &server) {
                    Ok(Some(endpoint)) => break Ok(endpoint),
                    Ok(None) => thread::sleep(Duration::from_millis(50)),
                    Err(error) => break Err(error),
                }
            };
            if result.is_err() {
                let _ = child.kill();
                let _ = child.wait();
            }
            address = Some(result?);
        }
        drop(start);
        Ok(Self {
            root: root.to_owned(),
            address: address.context("missing local listener")?,
            _lease: lease,
        })
    }

    /// Recover a stopped installation at the owner's explicit request.
    pub fn recover_previous(root: &Path) -> Result<()> {
        ensure!(
            probe::native_orchestration_enabled(root)?,
            "native orchestration has not been enabled"
        );
        let _start = lock_for(root, "native-start.lock", Duration::from_secs(120))?;
        let runtime = super::NativeRuntime::open(root)?;
        let mut updater = runtime.previous(super::Operation::Recover)?;
        drop(runtime);
        wait_for_recovery(&mut updater)?;
        runtime::restart_client(root)
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// An updating server can request a clean exit from its own clients.
    pub fn shutdown_requested(&self) -> Result<bool> {
        let signal = self.root.join("native-close-clients");
        if !signal.is_file() {
            return Ok(false);
        }
        check_file(&signal)?;
        let id = read_bytes(&signal)?;
        Ok(JournalStore::open(&self.root)?
            .read()?
            .is_some_and(|journal| {
                !journal.phase.is_terminal() && journal.plan.handoff.transaction_id.as_bytes() == id
            }))
    }
}

pub(super) fn wait_for_clients(root: &Path, client: &Path, timeout: Duration) -> Result<File> {
    let deadline = Instant::now() + timeout;
    let lease = lock_for(root, CLIENT_LEASE, timeout)?;
    for (path, process) in client_processes(root, client)? {
        if let Some(process) = process {
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .as_millis();
            // SAFETY: The process is an authenticated client and we keep its
            // exact process handle alive throughout the wait.
            let result = unsafe { WaitForSingleObject(process.as_raw_handle(), remaining as u32) };
            ensure!(
                result == WAIT_OBJECT_0,
                "an installed client is still running"
            );
        }
        fs::remove_file(path)?;
    }
    Ok(lease)
}

fn register_client(root: &Path, client: &Path) -> Result<()> {
    let directory = root.join(CLIENT_PROCESSES);
    match fs::create_dir(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    check_directory(&directory)?;
    for (path, process) in client_processes(root, client)? {
        if process.is_none() {
            fs::remove_file(path)?;
        }
    }
    // SAFETY: The current process pseudo-handle stays valid for the call.
    let created = process_start(unsafe { GetCurrentProcess() })?;
    atomic_write(
        &directory.join(std::process::id().to_string()),
        created.to_string().as_bytes(),
    )
}

fn client_processes(root: &Path, client: &Path) -> Result<Vec<(PathBuf, Option<OwnedHandle>)>> {
    let directory = root.join(CLIENT_PROCESSES);
    if !directory.exists() {
        return Ok(Vec::new());
    }
    check_directory(&directory)?;
    fs::read_dir(directory)?
        .map(|entry| {
            let entry = entry?;
            let pid: u32 = entry
                .file_name()
                .to_str()
                .context("invalid client process file")?
                .parse()?;
            let path = entry.path();
            check_file(&path)?;
            let created: u64 = String::from_utf8(read_bytes(&path)?)?.parse()?;
            let mut process = server_process(pid, client)?;
            if let Some(handle) = &process {
                if process_start(handle.as_raw_handle())? != created {
                    process = None;
                }
            }
            Ok((path, process))
        })
        .collect()
}

fn process_start(process: windows_sys::Win32::Foundation::HANDLE) -> Result<u64> {
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: The output buffers are initialized and valid for the call.
    if unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error()).context("verify process creation time");
    }
    Ok((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

pub(in crate::update_channel::handoff) fn initialize_shortcut(root: &Path) -> Result<()> {
    let cohort = HandoffInstallation::client_launch_cohort(root)?;
    let client = runtime::executable(root, &cohort, Role::Client, "fuzukue-client.exe");
    let path = root.join(SHORTCUT);
    check_file_if_present(&path)?;
    if path.exists() {
        shortcut::verify(&path, root, &client)?;
    } else {
        atomic_write(&path, &shortcut::create(root, &client)?)?;
    }
    Ok(())
}

fn recover_pending(root: &Path) -> Result<()> {
    let store = JournalStore::open(root)?;
    let Some(journal) = store.read()?.filter(|journal| !journal.phase.is_terminal()) else {
        return Ok(());
    };
    let installation = HandoffInstallation::lock(root)?;
    let client = runtime::executable(
        root,
        &journal.plan.windows.before,
        Role::Client,
        "fuzukue-client.exe",
    );
    let clients = wait_for_clients(root, &client, Duration::from_secs(2))
        .context("close other installed clients before recovering")?;
    ensure!(
        store.read()?.as_ref() == Some(&journal),
        "interrupted handoff changed before recovery"
    );
    let plan = &journal.plan;
    let payload = installation.updater_payload(&plan.windows.before[&Role::Server])?;
    ensure!(
        fuzukue_server_protocol::signed_update::hash(&payload) == plan.before_updater_sha256,
        "retained updater disagrees with the interrupted transaction"
    );
    let path = runtime::materialize_updater(root, &plan.windows.before, &payload)?;
    let mut updater = runtime::start_updater(root, &path, "--recover", &plan.handoff)?;
    drop(installation);
    drop(clients);
    wait_for_recovery(&mut updater)?;
    let finished = store.read()?.context("updater did not record recovery")?;
    ensure!(
        finished.plan == journal.plan && finished.phase.is_terminal(),
        "recovery is incomplete"
    );
    Ok(())
}

fn wait_for_recovery(updater: &mut std::process::Child) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        if let Some(status) = updater.try_wait()? {
            ensure!(
                status.success(),
                "native recovery failed; see native-updater.log"
            );
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "native recovery has not finished; see native-updater.log"
        );
        thread::sleep(Duration::from_millis(100));
    }
}

fn lock_for(root: &Path, name: &str, timeout: Duration) -> Result<File> {
    let file = lock_file(root, name)?;
    let deadline = Instant::now() + timeout;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => {
                ensure!(Instant::now() < deadline, "timed out waiting for {name}");
                thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn lock_file(root: &Path, name: &str) -> Result<File> {
    let path = root.join(name);
    check_file_if_present(&path)?;
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?)
}

fn check_file_if_present(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => check_file(path),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn read_ready(root: &Path, id: &str, revision: &str, server: &Path) -> Result<Option<SocketAddr>> {
    let path = root.join(SERVER_READY);
    if !path.exists() {
        return Ok(None);
    }
    check_file(&path)?;
    let ready: ServerReady = read_json(&path)?;
    if ready.install_id != id || ready.revision != revision {
        return Ok(None);
    }
    let SocketAddr::V4(address) = ready.address else {
        anyhow::bail!("local server published an invalid listener");
    };
    ensure!(
        address.ip().is_loopback() && address.port() != 0,
        "local server published an invalid listener"
    );
    let Some(process) = server_process(ready.pid, server)? else {
        return Ok(None);
    };
    ensure!(
        listener_pid(*address.ip(), address.port())? == Some(ready.pid),
        "local listener belongs to another process"
    );
    drop(process);
    Ok(Some(ready.address))
}

fn server_process(pid: u32, server: &Path) -> Result<Option<OwnedHandle>> {
    // SAFETY: Success returns a unique handle owned by this call.
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return Ok(None);
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    // SAFETY: The handle is live and the zero timeout polls the process state.
    if unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } == WAIT_OBJECT_0 {
        return Ok(None);
    }
    let mut path = [0_u16; 32768];
    let mut length = path.len() as u32;
    // SAFETY: Both output arguments remain valid for the call.
    if unsafe {
        QueryFullProcessImageNameW(handle.as_raw_handle(), 0, path.as_mut_ptr(), &mut length)
    } == 0
    {
        return Err(io::Error::last_os_error()).context("verify local server image");
    }
    let image = PathBuf::from(OsString::from_wide(&path[..length as usize]));
    if fs::canonicalize(image)? != fs::canonicalize(server)? {
        return Ok(None);
    }
    crate::windows::check_process_user(pid)?;
    Ok(Some(handle))
}

fn listener_pid(address: Ipv4Addr, port: u16) -> Result<Option<u32>> {
    let mut size = 0;
    // SAFETY: With no table pointer, Windows only writes the required size.
    unsafe {
        GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut size,
            0,
            u32::from(AF_INET),
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        );
    }
    ensure!(
        size >= 4 && size <= 32 * 1024 * 1024,
        "invalid TCP owner table size"
    );
    let mut buffer = vec![0_u32; size.div_ceil(4) as usize];
    // SAFETY: The writable, aligned allocation is at least size bytes.
    let result = unsafe {
        GetExtendedTcpTable(
            buffer.as_mut_ptr().cast(),
            &mut size,
            0,
            u32::from(AF_INET),
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        )
    };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result as i32))
            .context("inspect loopback listener owner");
    }
    let rows = buffer[0] as usize;
    let mut fields = buffer[1..size as usize / 4].chunks_exact(6);
    ensure!(rows <= fields.len(), "incomplete TCP owner table");
    Ok(fields.by_ref().take(rows).find_map(|row| {
        let row_ip = IpAddr::V4(Ipv4Addr::from(row[1].to_ne_bytes()));
        (row_ip == IpAddr::V4(address) && u16::from_be(row[2] as u16) == port).then_some(row[5])
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_listener_reports_its_bound_process() -> Result<()> {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        assert_eq!(
            listener_pid(Ipv4Addr::LOCALHOST, port)?,
            Some(std::process::id())
        );
        drop(listener);
        assert_eq!(listener_pid(Ipv4Addr::LOCALHOST, port)?, None);
        Ok(())
    }
}
