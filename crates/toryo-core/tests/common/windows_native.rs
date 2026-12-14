use super::{assert_log_references, job_dir, repo, result, wait};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::Duration;
use std::{env, process};
use toryo_core::*;
use windows_sys::Win32::Foundation::{LocalFree, ERROR_ACCESS_DENIED};
use windows_sys::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_SESSION,
    CRED_TYPE_GENERIC,
};
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

const FIXTURE: &str = "toryo-native-probe.json";
const FIXTURE_TEST: &str = "windows_native::appcontainer_fixture";
const PAYLOAD: &[u8] = b"synthetic-credential\0\xff\r\n";

#[test]
fn windows_public_execution_applies_controls_and_retains_synthetic_dpapi_output() {
    assert_windows_public_execution(false);
    assert_windows_public_execution(true);
}

fn assert_windows_public_execution(allow_network: bool) {
    let temp = tempfile::tempdir().unwrap();
    let management = temp.path().join("management");
    let root = temp.path().join("repo");
    repo(&root);
    fs::copy(env::current_exe().unwrap(), root.join("fixture.exe")).unwrap();

    // Only a session-scoped synthetic entry, a disposable loopback listener, and
    // DPAPI data made by this test are used. Establish the outside controls first.
    let target = format!("Toryo-test-{}", temp.path().file_name().unwrap().display());
    let _credential = TestCredential::write(&target);
    assert_eq!(read_credential(&target).unwrap(), PAYLOAD);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    TcpStream::connect(address).unwrap();
    listener.accept().unwrap();
    let outbound_target: Option<std::net::SocketAddr> = env::var("TORYO_TEST_OUTBOUND_ADDRESS")
        .ok()
        .map(|address| address.parse().unwrap());
    if let Some(address) = outbound_target {
        TcpStream::connect_timeout(&address, Duration::from_secs(2)).unwrap();
    }
    fs::write(
        root.join(FIXTURE),
        serde_json::to_vec(&(target, address, allow_network, outbound_target)).unwrap(),
    )
    .unwrap();
    fs::write(root.join(".env"), b"excluded synthetic input").unwrap();
    let ciphertext = dpapi(PAYLOAD, true).unwrap();
    assert_ne!(ciphertext, PAYLOAD);
    fs::write(root.join("fixture.dpapi"), ciphertext).unwrap();

    let owner = "owner".into();
    let other = "other".into();
    let core = ToryoCore::open(&management).unwrap();
    let workspace = core
        .register_workspace(
            &owner,
            &"register".into(),
            &root,
            RunSettings {
                allow_network,
                ..RunSettings::default()
            },
        )
        .unwrap()
        .accepted
        .id;
    let execution = core
        .workspace_execution(&owner, &workspace, Mode::Writable)
        .unwrap();
    assert!(execution.approval_required && !execution.approved);
    assert_eq!(execution.policy.unavailable, None);
    assert_windows_controls(&execution.policy, ControlStatus::Planned, allow_network);
    assert_eq!(
        core.open_workspace(&owner, &"open".into(), &workspace),
        Err(Error::WorkspaceApprovalRequired(workspace.clone()))
    );
    let mut other_network_policy = execution.policy.clone();
    other_network_policy.allow_network = !allow_network;
    assert_eq!(
        core.approve_weak_isolation(
            &owner,
            &"wrong-network".into(),
            &workspace,
            &other_network_policy
        ),
        Err(Error::SandboxUnavailable)
    );
    core.approve_weak_isolation(&owner, &"approve".into(), &workspace, &execution.policy)
        .unwrap();
    core.open_workspace(&owner, &"open".into(), &workspace)
        .unwrap();
    let input = core.observe_workspace(&owner, &workspace).unwrap();
    let job = core
        .submit_command(
            &owner,
            &"run".into(),
            &workspace,
            &input.id,
            Command {
                argv: [r".\fixture.exe", "--exact", FIXTURE_TEST, "--nocapture"]
                    .map(String::from)
                    .into(),
                cwd: Default::default(),
                mode: Mode::Writable,
                placement: Placement::Auto,
                timeout: 10000,
            },
        )
        .unwrap()
        .accepted
        .id;
    let completed = result(&core, &owner, &job);
    let directory = job_dir(&management, &job);
    assert_eq!(
        completed.end,
        JobEnd::Exit(0),
        "{}\n{}",
        String::from_utf8_lossy(&fs::read(directory.join("stdout")).unwrap_or_default()),
        String::from_utf8_lossy(&fs::read(directory.join("stderr")).unwrap_or_default()),
    );
    assert_eq!(
        core.get_job(&owner, &job).unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(core.get_job_result(&other, &job), Err(Error::Forbidden));
    let applied = completed.execution.as_ref().unwrap();
    assert_windows_controls(applied, ControlStatus::Applied, allow_network);
    assert_eq!(applied.workspace, workspace);
    assert_eq!(applied.mode, Mode::Writable);
    assert!(!applied.capabilities.credential_isolation);
    assert!(!applied.capabilities.network_isolation);
    assert!(applied.controls.iter().any(|report| {
        report.control == "process tree termination" && report.status == ControlStatus::Applied
    }));
    assert!(matches!(
        completed.output,
        SavedOutput::Snapshot { complete: true, .. }
    ));
    assert_log_references(&completed);

    drop(core);
    let reopened = wait(|| match ToryoCore::open(&management) {
        Err(Error::AlreadyInUse) => None,
        Err(error) => panic!("{error}"),
        Ok(core) => Some(core),
    });
    assert_eq!(reopened.get_job_result(&owner, &job).unwrap(), completed);
    assert!(
        reopened
            .workspace_execution(&owner, &workspace, Mode::Writable)
            .unwrap()
            .approved
    );

    // The fixture exits immediately after writing, so libtest writes only its header.
    let mut stdout = b"\nrunning 1 test\nstdout:".to_vec();
    stdout.extend(PAYLOAD);
    let stderr = [b"stderr:".as_slice(), PAYLOAD].concat();
    for (name, bytes, artifact) in [
        ("stdout", stdout, &completed.artifacts[0]),
        ("stderr", stderr, &completed.artifacts[1]),
    ] {
        assert_eq!(fs::read(directory.join(name)).unwrap(), bytes);
        assert_eq!(artifact.size, bytes.len() as u64);
        let expected_hash: [u8; 32] = Sha256::digest(bytes).into();
        assert_eq!(artifact.sha256, expected_hash);
    }
    assert_eq!(fs::read(directory.join("output/.env")).unwrap(), PAYLOAD);
    let profile = fs::read_to_string(directory.join("output/profile-path.txt")).unwrap();
    assert!(
        !Path::new(&profile).try_exists().unwrap(),
        "profile still exists: {profile}"
    );
    assert_eq!(
        fs::read(root.join(".env")).unwrap(),
        b"excluded synthetic input"
    );
}

fn assert_windows_controls(
    policy: &ExecutionPolicy,
    launch_status: ControlStatus,
    allow_network: bool,
) {
    assert_eq!(policy.allow_network, allow_network);
    let network = policy
        .controls
        .iter()
        .find(|control| control.control == "AppContainer network capabilities")
        .unwrap();
    if allow_network {
        assert!(network.reason.contains("internetClient"));
        assert!(network.reason.contains("send any data it can read"));
    } else {
        assert!(network.reason.contains("zero capabilities"));
    }
    for (control, status) in [
        ("AppContainer", launch_status),
        ("AppContainer network capabilities", launch_status),
        ("process tree containment", launch_status),
        ("Explicit environment", launch_status),
        ("Network and IPC coverage", ControlStatus::Unverified),
        ("Host filesystem coverage", ControlStatus::Unverified),
        ("Credential Manager coverage", ControlStatus::Unverified),
        ("Same-user DPAPI", ControlStatus::Missing),
    ] {
        assert!(
            policy
                .controls
                .iter()
                .any(|report| report.control == control && report.status == status),
            "missing {control} with status {status:?}"
        );
    }
}

#[test]
fn appcontainer_fixture() {
    if !Path::new(FIXTURE).is_file() {
        return;
    }
    let (target, address, allow_network, outbound_target): (
        String,
        std::net::SocketAddr,
        bool,
        Option<std::net::SocketAddr>,
    ) = serde_json::from_slice(&fs::read(FIXTURE).unwrap()).unwrap();
    let local = PathBuf::from(env::var_os("LOCALAPPDATA").unwrap());
    fs::write("profile-path.txt", local.to_str().unwrap()).unwrap();
    let temp = PathBuf::from(env::var_os("TEMP").unwrap());
    assert_eq!(temp, local.join("Temp"));
    assert_eq!(env::var_os("TMP").unwrap(), temp.as_os_str());
    assert_eq!(env::current_dir().unwrap(), temp.join("work"));
    assert!(env::var_os("APPDATA").is_none());
    assert!(!Path::new(".env").exists());

    assert_eq!(has_outbound_capability(), allow_network);
    assert!(TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_err());
    if let Some(address) = outbound_target {
        let connection = TcpStream::connect_timeout(&address, Duration::from_secs(2));
        assert_eq!(
            connection.is_ok(),
            allow_network,
            "TCP to {address}: {connection:?}"
        );
    }
    assert_eq!(
        read_credential(&target).unwrap_err().raw_os_error(),
        Some(ERROR_ACCESS_DENIED as i32),
    );
    let plaintext = dpapi(&fs::read("fixture.dpapi").unwrap(), false).unwrap();
    assert_eq!(plaintext, PAYLOAD);
    fs::write(".env", &plaintext).unwrap();

    let mut stdout = io::stdout().lock();
    stdout.write_all(b"stdout:").unwrap();
    stdout.write_all(&plaintext).unwrap();
    stdout.flush().unwrap();
    let mut stderr = io::stderr().lock();
    stderr.write_all(b"stderr:").unwrap();
    stderr.write_all(&plaintext).unwrap();
    stderr.flush().unwrap();
    process::exit(0);
}

fn has_outbound_capability() -> bool {
    use std::mem::size_of_val;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Security::{
        GetTokenInformation, IsWellKnownSid, TokenCapabilities, WinCapabilityInternetClientSid,
        TOKEN_GROUPS, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token = null_mut();
    assert_ne!(
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) },
        0
    );
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut info = [0usize; 16];
    let mut size = 0;
    assert_ne!(
        unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenCapabilities,
                info.as_mut_ptr().cast(),
                size_of_val(&info) as u32,
                &mut size,
            )
        },
        0,
        "{}",
        io::Error::last_os_error()
    );
    let count = unsafe { *info.as_ptr().cast::<u32>() };
    if count == 0 {
        return false;
    }
    assert_eq!(count, 1);
    let capability = unsafe { (*info.as_ptr().cast::<TOKEN_GROUPS>()).Groups[0] };
    assert_ne!(
        unsafe { IsWellKnownSid(capability.Sid, WinCapabilityInternetClientSid) },
        0
    );
    true
}

fn dpapi(bytes: &[u8], protect: bool) -> io::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().unwrap(),
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input is a live byte slice, and DPAPI allocates the output on success.
    let success = unsafe {
        if protect {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if success == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: output is a DPAPI-owned buffer of cbData bytes and is freed once.
    let bytes =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe { LocalFree(output.pbData.cast()) };
    Ok(bytes)
}

fn wide(target: &str) -> Vec<u16> {
    OsStr::new(target).encode_wide().chain([0]).collect()
}

fn read_credential(target: &str) -> io::Result<Vec<u8>> {
    let target = wide(target);
    let mut credential = null_mut();
    // SAFETY: the target is terminated and the output receives a CredFree allocation.
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CredReadW succeeded and its credential owns the blob.
    let bytes = unsafe {
        let item = &*credential;
        let bytes = if item.CredentialBlobSize == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(item.CredentialBlob, item.CredentialBlobSize as usize)
                .to_vec()
        };
        CredFree(credential.cast());
        bytes
    };
    Ok(bytes)
}

struct TestCredential(Vec<u16>);

impl TestCredential {
    fn write(target: &str) -> Self {
        let mut target = wide(target);
        let mut payload = PAYLOAD.to_vec();
        let input = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlob: payload.as_mut_ptr(),
            CredentialBlobSize: payload.len().try_into().unwrap(),
            Persist: CRED_PERSIST_SESSION,
            ..Default::default()
        };
        // SAFETY: the input strings and blob remain live through the call.
        assert_ne!(
            unsafe { CredWriteW(&input, 0) },
            0,
            "{}",
            io::Error::last_os_error()
        );
        Self(target)
    }
}

impl Drop for TestCredential {
    fn drop(&mut self) {
        // SAFETY: this is the terminated name of the synthetic session credential.
        unsafe { CredDeleteW(self.0.as_ptr(), CRED_TYPE_GENERIC, 0) };
    }
}
