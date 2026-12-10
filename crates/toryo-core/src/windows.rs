//! Native Windows execution. Only the Job supervisor can release a running slot.

mod codex_tests;
mod launch;
mod storage;

pub(crate) use codex_tests::WindowsTests;
pub(crate) use launch::{native_path, Job};
pub(crate) use storage::{check_local_installation, check_process_user};

use crate::runner::WINDOWS_APPCONTAINER_RUNNER;
use crate::{
    BackendError, ControlReport, ControlStatus, IsolationCapabilities, JobRecoveryContext, Mode,
    RunContext, RunOutcome, Runner,
};
use sha2::{Digest, Sha256};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DIR_NOT_EMPTY, ERROR_ENVVAR_NOT_FOUND, ERROR_LOCK_VIOLATION,
    ERROR_NOT_FOUND, ERROR_SHARING_VIOLATION,
};
use windows_sys::Win32::Security::Isolation::DeleteAppContainerProfile;
use windows_sys::Win32::System::SystemInformation::{
    GetSystemDirectoryW, GetSystemWindowsDirectoryW,
};
use windows_sys::Win32::System::WindowsProgramming::GetComputerNameW;

/// Windows AppContainer with a scoped capability token and a non-breakaway Job.
///
/// Executables can come from the staged tree, the Windows system directory, or
/// an explicit path the token is already allowed to execute. The runner requires
/// the launching user's loaded profile and only grants access to its own staging
/// directories. A failure to confirm termination leaves the job quarantined.
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowsAppContainerRunner;

impl Runner for WindowsAppContainerRunner {
    fn name(&self) -> &'static str {
        WINDOWS_APPCONTAINER_RUNNER
    }

    fn isolation(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            process_tree_isolation: true,
            ..IsolationCapabilities::default()
        }
    }

    fn controls(&self, mode: Mode) -> Vec<ControlReport> {
        controls(mode, false)
    }

    fn controls_with_network(&self, mode: Mode) -> Option<Vec<ControlReport>> {
        Some(controls(mode, true))
    }

    fn unavailable(&self) -> Option<String> {
        local_app_data().err().map(|_| {
            "AppContainer startup requires the launching user's loaded LOCALAPPDATA.".into()
        })
    }

    fn run(&self, context: RunContext<'_>) -> RunOutcome {
        run(&context, None, None).unwrap_or_else(sandbox_unavailable)
    }

    fn run_shared(&self, context: RunContext<'_>, output: &Path) -> RunOutcome {
        run(&context, Some(output), None).unwrap_or_else(sandbox_unavailable)
    }

    fn run_cached(&self, context: RunContext<'_>, output: &Path, target: &Path) -> RunOutcome {
        run(&context, Some(output), Some(target)).unwrap_or_else(sandbox_unavailable)
    }

    fn run_worker(&self, context: RunContext<'_>, target: &Path) -> RunOutcome {
        run(&context, None, Some(target)).unwrap_or_else(sandbox_unavailable)
    }

    fn recover_job(&self, context: &JobRecoveryContext<'_>) -> Result<(), BackendError> {
        // Kill-on-close requests termination when the supervisor dies. A later core
        // cannot use that request alone as proof that every process has stopped.
        if !context.scratch.join("windows-stopped").is_file() {
            return Err(BackendError::RecoveryRequired);
        }
        cleanup(context.scratch).map_err(|_| BackendError::RecoveryRequired)
    }
}

fn controls(mode: Mode, allow_network: bool) -> Vec<ControlReport> {
    use ControlStatus::{Applied, Missing, Unverified};
    let mut controls = vec![
            report("AppContainer", Applied, "A fresh per-job AppContainer token is checked before resuming the child."),
            report("AppContainer network capabilities", Applied, if allow_network {
                "The AppContainer receives the outbound internetClient capability. The command can send any data it can read to external destinations. Host firewall and AppContainer network rules still apply."
            } else {
                "The AppContainer receives zero capabilities for networking."
            }),
            report("Network and IPC coverage", Unverified, "The Windows probes denied local TCP loopback with socket error 10060. External traffic, other IPC, and host exemptions remain unverified."),
            report("Host filesystem coverage", Unverified, "The Windows probes denied access to the private credential file and ungranted host files they tested. The token can read files allowed by Windows and host ACLs, including any credential data stored there."),
            report("Credential Manager coverage", Unverified, "The Windows probes denied CredReadW for a synthetic generic credential with Win32 error 5. Other Credential Manager operations and credential stores remain unverified."),
            report("Same-user DPAPI", Missing, "The Windows probes decrypted same-user DPAPI ciphertext the AppContainer could read. Readable ciphertext in pinned inputs or in other files allowed by host ACLs can expose plaintext. Generated files, stdout, and stderr are retained without content redaction."),
            report("Explicit environment", Applied, "Windows receives an allowlist with the launcher LOCALAPPDATA for redirection into the AppContainer profile. The child gets a private home, TEMP and TMP inside that profile, and a system-only PATH."),
            report("Handle inheritance allowlist", Applied, "The child inherits only its null input and private stdout and stderr handles."),
            report("Brokered process creation", Unverified, "The Job contains direct descendants. Launches performed by out-of-job system brokers have not been established."),
        ];
    if mode == Mode::ReadOnly {
        controls.push(report(
            "Read-only working copy ACL",
            Applied,
            "The work copy gives this AppContainer SID read and execute permissions.",
        ));
    } else {
        controls.push(report(
            "Writable AppContainer storage",
            Applied,
            "The working copy is in the per-job AppContainer profile.",
        ));
    }
    controls
}

fn report(control: &str, status: ControlStatus, reason: &str) -> ControlReport {
    ControlReport {
        control: control.into(),
        status,
        reason: reason.into(),
    }
}

fn run(context: &RunContext<'_>, shared: Option<&Path>, target: Option<&Path>) -> io::Result<RunOutcome> {
    if context.stop.reason().is_some() {
        return Ok(RunOutcome::Stopped { started: false });
    }
    let local = local_app_data()?;
    let system_root = system_path(GetSystemWindowsDirectoryW)?;
    let system = system_path(GetSystemDirectoryW)?;
    storage::create_private_directory(context.scratch, None)?;
    let name = profile_name(context.scratch);
    let profile = storage::Profile::create(&name)?;
    let (result, output) = run_in_profile(context, &profile, &local, &system_root, &system, shared, target)
        .unwrap_or_else(|error| (sandbox_unavailable(error), None));
    let started = match result {
        RunOutcome::Unknown { .. } => return Ok(result),
        RunOutcome::Exit(_) | RunOutcome::TimedOut => true,
        RunOutcome::Stopped { started } => started,
        _ => false,
    };

    // This witness is private to the supervisor. Publish it only after Job accounting
    // proved the process count reached zero, or after a failure before CreateProcessW.
    if File::create_new(context.scratch.join("windows-stopped"))
        .and_then(|file| file.sync_all())
        .is_err()
    {
        return Ok(RunOutcome::Unknown { started });
    }
    if let Some((folder, work)) = output {
        if storage::import_output(&folder, &work, context, shared.is_some()).is_err() {
            return Ok(RunOutcome::Unknown { started });
        }
    }
    if cleanup(context.scratch).is_err() {
        return Ok(RunOutcome::Unknown { started });
    }
    Ok(result)
}

fn run_in_profile(
    context: &RunContext<'_>,
    profile: &storage::Profile,
    local: &OsStr,
    system_root: &Path,
    system: &Path,
    shared: Option<&Path>,
    target: Option<&Path>,
) -> io::Result<(RunOutcome, Option<(PathBuf, PathBuf)>)> {
    let profile_folder = profile.folder()?;
    let temp = profile_folder.join("Temp");
    fs::create_dir_all(&temp)?;
    let work = match context.command.mode {
        Mode::ReadOnly => {
            let dir = context.scratch.join("readonly-work");
            storage::create_private_directory(&dir, Some(profile.sid()))?;
            dir
        }
        Mode::Writable => match shared {
            Some(root) => {
                let dir = root.join("app-work");
                storage::create_private_writable_directory(&dir, profile.sid())?;
                dir
            }
            None => {
                let dir = temp.join("work");
                fs::create_dir(&dir)?;
                dir
            }
        }
    };
    storage::copy_input(context.working_tree, &work)?;
    let cwd = work.join(&context.command.cwd);
    let Some(executable) = executable(&context.command.argv[0], &work, &cwd, system) else {
        return Ok((RunOutcome::StartFailed, None));
    };
    // The elevated and standard-user probes saw CreateProcessW return 203 when
    // both TEMP and TMP were supplied without LOCALAPPDATA. Pass the launcher's
    // LOCALAPPDATA for Windows to redirect, and set both temp paths in the profile.
    let mut environment = environment(local, system_root, system, &temp);
    let target = target.filter(|_| context.command.mode == Mode::Writable);
    let capability = target.map(storage::CacheCapability::open).transpose()?;
    if (shared.is_some() || target.is_some()) && context.command.mode == Mode::Writable {
        let latex = cwd.join(crate::build_copies::LATEX);
        if shared.is_some() {
            fs::create_dir(&latex)?;
        }
        let local_target = work.join("target");
        environment.extend(crate::build_copies::build_env(&native_path(target.unwrap_or(&local_target)), &native_path(&latex)));
    }
    let mut environment = launch::environment_block(&environment);
    let outcome = launch::run(context, profile.sid(), capability.as_ref().map(storage::CacheCapability::sid), &executable, &cwd, &mut environment)?;
    let started = matches!(
        outcome,
        RunOutcome::Exit(_) | RunOutcome::TimedOut | RunOutcome::Stopped { started: true }
    );
    let output =
        (started && context.command.mode == Mode::Writable).then_some((profile_folder, work));
    Ok((outcome, output))
}

fn cleanup(scratch: &Path) -> io::Result<()> {
    let stage = scratch.join("readonly-work");
    let removed = retry_cleanup(|| storage::remove_tree(&stage));
    let name = profile_name(scratch);
    retry_cleanup(|| {
        // SAFETY: name is terminated and identifies this job's successfully created profile.
        let result = unsafe { DeleteAppContainerProfile(name.as_ptr()) };
        if result < 0 && result as u32 != (0x8007_0000 | ERROR_NOT_FOUND) {
            Err(hresult_error(result))
        } else {
            Ok(())
        }
    })?;
    removed
}

pub(crate) fn retry_cleanup(mut remove: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    // A process image or profile file can still be locked briefly after the Job is empty.
    let start = Instant::now();
    loop {
        let result = remove();
        let transient = result
            .as_ref()
            .err()
            .and_then(io::Error::raw_os_error)
            .is_some_and(|code| {
                matches!(
                    code as u32,
                    ERROR_ACCESS_DENIED
                        | ERROR_DIR_NOT_EMPTY
                        | ERROR_LOCK_VIOLATION
                        | ERROR_SHARING_VIOLATION
                )
            });
        if !transient || start.elapsed() >= Duration::from_secs(2) {
            return result;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn profile_name(scratch: &Path) -> Vec<u16> {
    let mut hash = Sha256::new();
    for unit in scratch.as_os_str().encode_wide() {
        hash.update(unit.to_le_bytes());
    }
    let digest = format!("{:x}", hash.finalize());
    wide(OsStr::new(&format!("Toryo.{}", &digest[..40])))
}

fn local_app_data() -> io::Result<OsString> {
    env::var_os("LOCALAPPDATA")
        .filter(|value| Path::new(value).is_absolute() && Path::new(value).is_dir())
        .ok_or_else(|| io::Error::from_raw_os_error(ERROR_ENVVAR_NOT_FOUND as i32))
}

fn system_path(get: unsafe extern "system" fn(*mut u16, u32) -> u32) -> io::Result<PathBuf> {
    let mut buffer = vec![0; 32768];
    // SAFETY: buffer has the number of writable UTF-16 units passed to the API.
    let len = unsafe { get(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    if len >= buffer.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Windows system path is too long",
        ));
    }
    Ok(OsString::from_wide(&buffer[..len]).into())
}

fn executable(arg: &str, work: &Path, cwd: &Path, system: &Path) -> Option<PathBuf> {
    let mut path = PathBuf::from(arg);
    if path.extension().is_none() {
        path.set_extension("exe");
    }
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return None;
    }
    if path.is_absolute() {
        return path.is_file().then_some(path);
    }
    if matches!(
        path.components().next(),
        Some(Component::Prefix(_) | Component::RootDir)
    ) {
        return None;
    }
    if path.components().count() == 1 {
        let candidate = system.join(&path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let candidate = cwd.join(path).canonicalize().ok()?;
    let work = work.canonicalize().ok()?;
    (candidate.starts_with(work) && candidate.is_file()).then_some(candidate)
}

fn environment(local: &OsStr, system_root: &Path, system: &Path, temp: &Path) -> Vec<(&'static str, OsString)> {
    [
        ("HOME", temp.as_os_str()),
        ("LOCALAPPDATA", local),
        ("PATH", system.as_os_str()),
        ("SystemRoot", system_root.as_os_str()),
        ("TEMP", temp.as_os_str()),
        ("TMP", temp.as_os_str()),
        ("USERPROFILE", temp.as_os_str()),
    ].into_iter().map(|(name, value)| (name, value.to_owned())).collect()
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

fn sandbox_unavailable(error: io::Error) -> RunOutcome {
    RunOutcome::SandboxUnavailable {
        os_error: error.raw_os_error(),
    }
}

fn hresult_error(code: i32) -> io::Error {
    // Preserve HRESULT_FROM_WIN32 failures as their original Win32 diagnostic.
    let code = if (code as u32 & 0xffff_0000) == 0x8007_0000 {
        code & 0xffff
    } else {
        code
    };
    io::Error::from_raw_os_error(code)
}

pub(crate) fn host_identity() -> io::Result<String> {
    let mut host = [0; 256];
    let mut len = host.len() as u32;
    // SAFETY: the buffer contains len writable UTF-16 units.
    if unsafe { GetComputerNameW(host.as_mut_ptr(), &mut len) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(format!(
        "{}:{}",
        String::from_utf16_lossy(&host[..len as usize]),
        storage::current_user_sid()?.to_string_lossy()
    ))
}
