use super::*;
use crate::update_channel::developer::bundle_windows_updater;
use fuzukue_server_protocol::updater::{verified_payload, HandoffResult, CARRIER, EXECUTABLE};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    ffi::OsStr,
    io::{BufRead, BufReader, Read},
    process::Output,
};

#[test]
#[ignore = "requires actual Windows release binaries, desktop access and a WSL distribution"]
fn signed_carrier_executes_v1_with_wsl_participant() -> Result<()> {
    let inputs = Inputs::from_env()?;
    for operation in [Operation::Apply, Operation::Revert, Operation::Recover] {
        verify_operation(&inputs, operation)?;
    }
    Ok(())
}

struct Inputs {
    bins: PathBuf,
    client: PathBuf,
    next_client: PathBuf,
    linux_bin: String,
    linux_worker: String,
    distro: String,
    linux_scratch: String,
}

impl Inputs {
    fn from_env() -> Result<Self> {
        let value = |name: &str| env::var(name).with_context(|| format!("set {name}"));
        Ok(Self {
            bins: value("FUZUKUE_STAGE2_WINDOWS_BINS")?.into(),
            client: value("FUZUKUE_STAGE2_WINDOWS_CLIENT")?.into(),
            next_client: value("FUZUKUE_STAGE2_WINDOWS_NEXT_CLIENT")?.into(),
            linux_bin: value("FUZUKUE_STAGE2_WSL_TORYO")?,
            linux_worker: value("FUZUKUE_STAGE2_WSL_WORKER")?,
            distro: value("FUZUKUE_STAGE2_WSL_DISTRO")?,
            linux_scratch: value("FUZUKUE_STAGE2_WSL_SCRATCH")?,
        })
    }
}

struct WslFixture<'a> {
    inputs: &'a Inputs,
    scratch: String,
}

impl<'a> WslFixture<'a> {
    fn new(inputs: &'a Inputs) -> Result<Self> {
        let pattern = format!("{}/v1.XXXXXXXX", inputs.linux_scratch);
        let scratch = wsl(&inputs.distro, ["/usr/bin/mktemp", "-d", &pattern])?;
        Ok(Self { inputs, scratch })
    }

    fn run(&self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Result<String> {
        wsl(&self.inputs.distro, args)
    }

    fn linux_path(&self, path: &Path) -> Result<String> {
        self.run([
            OsStr::new("/usr/bin/wslpath"),
            OsStr::new("-u"),
            path.as_os_str(),
        ])
    }

    fn close(mut self) -> Result<()> {
        self.remove()?;
        self.scratch.clear();
        Ok(())
    }

    fn remove(&self) -> Result<()> {
        self.run(["/usr/bin/rm", "-rf", "--", &self.scratch])?;
        self.run(["/usr/bin/test", "!", "-e", &self.scratch])?;
        Ok(())
    }

    fn windows_path(&self, linux_path: &str) -> PathBuf {
        PathBuf::from(format!(
            r"\\wsl.localhost\{}{}",
            self.inputs.distro,
            linux_path.replace('/', "\\")
        ))
    }
}

impl Drop for WslFixture<'_> {
    fn drop(&mut self) {
        if !self.scratch.is_empty() {
            let _ = self.remove();
        }
    }
}

fn wsl(distro: &str, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Result<String> {
    let output = Command::new("wsl.exe")
        .args(["--distribution", distro, "--exec"])
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    checked(output)
}

fn checked(output: Output) -> Result<String> {
    ensure!(
        output.status.success(),
        "process failed with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn write_packaged_release(
    fixture: &RollbackFixture,
    wsl: &WslFixture<'_>,
    revision: &str,
    client: &Path,
    unbootable: bool,
) -> Result<()> {
    let inputs = wsl.inputs;
    fixture.write_release(revision)?;
    let directory = fixture.feed.join("releases").join(revision);
    let manifest_path = directory.join("manifest.json");
    let mut release: Release = read_json(&manifest_path)?;
    use fuzukue_server_protocol::negotiation::{CURRENT, LEGACY};
    release.protocol = Protocol {
        current: CURRENT,
        min: LEGACY,
        max: CURRENT,
    };
    for artifact in &mut release.artifacts {
        let bytes = match (artifact.platform, artifact.file.as_str()) {
            (WINDOWS_X64, "toryo-server.exe" | "toryo.exe") => {
                fs::read(inputs.bins.join(&artifact.file))?
            }
            (WINDOWS_X64, "fuzukue-server.exe") if unbootable => {
                b"The intentionally unbootable server in this signed fixture".to_vec()
            }
            (WINDOWS_X64, "fuzukue-server.exe") => fs::read(inputs.bins.join(&artifact.file))?,
            (WINDOWS_X64, "fuzukue-client.exe") => fs::read(client)?,
            (LINUX_X64, "toryo") => fs::read(wsl.windows_path(&inputs.linux_bin))?,
            (LINUX_X64, "toryo-server") => fs::read(wsl.windows_path(&inputs.linux_worker))?,
            _ => continue,
        };
        artifact.size = bytes.len() as u64;
        artifact.sha256 = hash(&bytes);
        fs::write(artifact.path(&directory), &bytes)?;
    }
    let relative = Path::new("artifacts/server/windows-x64");
    let carrier = bundle_windows_updater(&inputs.bins, &directory.join(relative))?;
    let bytes = fs::read(carrier)?;
    release.windows_enrollment.push(Artifact {
        role: Role::Server,
        platform: WINDOWS_X64,
        file: CARRIER.into(),
        size: bytes.len() as u64,
        sha256: hash(&bytes),
    });
    write_json(&manifest_path, &release)
}

fn verify_operation(inputs: &Inputs, operation: Operation) -> Result<()> {
    verify_operation_for_enrollment(inputs, operation, None)
}

fn verify_operation_for_enrollment(
    inputs: &Inputs,
    operation: Operation,
    enrolling: Option<&Path>,
) -> Result<()> {
    let sandbox = tempfile::Builder::new()
        .prefix("fuzukue-v1-test-")
        .tempdir()?;
    let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let fixture = RollbackFixture {
        root: sandbox.path().join("installation"),
        feed: sandbox.path().join("feed"),
        _sandbox: sandbox,
        key: Ed25519KeyPair::from_pkcs8(key.as_ref()).unwrap(),
    };
    let wsl = WslFixture::new(inputs)?;
    let linux_root = format!("{}/install", wsl.scratch);
    let wsl_root = wsl.windows_path(&linux_root);
    wsl.run(["/usr/bin/mkdir", "-m", "700", &linux_root])?;
    let public = fixture._sandbox.path().join("public");
    fs::write(&public, fixture.key.public_key().as_ref())?;

    for revision in [PRIOR, HELD] {
        let client = if revision == PRIOR {
            &inputs.client
        } else {
            &inputs.next_client
        };
        write_packaged_release(
            &fixture,
            &wsl,
            revision,
            client,
            operation == Operation::Recover && revision == HELD,
        )?;
    }

    let linux_feed = wsl.linux_path(&fixture.feed)?;
    let linux_key = wsl.linux_path(&public)?;
    fixture.offer(PRIOR, 6, true)?;
    init(&fixture.root, &fixture.feed, &public, CHANNEL)?;
    wsl.run([
        &inputs.linux_bin,
        "update",
        "init",
        &linux_root,
        &linux_feed,
        &linux_key,
        CHANNEL,
    ])?;
    let prior = load(&fixture.root)?;
    assert!(load(&wsl_root)? == prior);
    fixture.offer(HELD, 7, true)?;
    apply(&fixture.root, &fixture.feed, CHANNEL, None)?;
    wsl.run([
        &inputs.linux_bin,
        "update",
        "apply",
        &linux_root,
        &linux_feed,
        CHANNEL,
    ])?;
    let newer = load(&fixture.root)?;
    assert!(load(&wsl_root)? == newer);
    let applying = operation == Operation::Apply;
    let (current, target) = if applying {
        write_json(&state_path(&fixture.root), &prior)?;
        let snapshot = fixture._sandbox.path().join("before.json");
        write_json(&snapshot, &prior)?;
        wsl.run([
            "/usr/bin/cp",
            &wsl.linux_path(&snapshot)?,
            &format!("{linux_root}/state.json"),
        ])?;
        let channel = fixture
            .feed
            .join(release::channel_path(Path::new(""), CHANNEL)?);
        fs::copy(channel, fixture.root.join("handoff-channel.json"))?;
        (&prior, &newer)
    } else {
        (&newer, &prior)
    };

    let head = release::read_channel(&fixture.feed, CHANNEL, fixture.key.public_key().as_ref())?;
    let (release, source) = release::read_release(&fixture.feed, &head)?;
    let carrier = release
        .windows_enrollment
        .iter()
        .find(|file| file.file == CARRIER)
        .unwrap();
    let payload = verified_payload(
        &mut File::open(carrier.path(&fixture.feed.join(source)))?,
        carrier,
    )?;
    let updater = fixture._sandbox.path().join(EXECUTABLE);
    fs::write(&updater, &payload)?;
    let updater_hash = hash(&payload);
    let slots = Slots {
        before: planned_cohort(&current.current),
        target: planned_cohort(&target.current),
        previous: current.previous.as_ref().map(planned_cohort),
        accepted: AcceptedRelease {
            sequence: current.sequence,
            revision: current.channel_revision.clone(),
            digest: current.channel_digest.clone(),
            held: current.held.clone(),
        },
    };
    let new_id = || -> Result<String> {
        let mut bytes = [0; 16];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| anyhow::anyhow!("random handoff identifier"))?;
        Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    };
    let plan = Plan {
        handoff: Handoff {
            version: 1,
            transaction_id: new_id()?,
            restart_nonce: new_id()?,
        },
        install_id: new_id()?,
        operation,
        channel: CHANNEL.into(),
        sequence: newer.sequence,
        manifest_sha256: newer.channel_digest.clone(),
        windows: slots.clone(),
        wsl: slots,
        wsl_identity: WslIdentity {
            distribution: inputs.distro.clone(),
            uid: wsl.run(["/usr/bin/id", "-u"])?.parse()?,
            root: linux_root,
        },
        shortcut: Shortcut {
            before_sha256: hash(BEFORE_SHORTCUT),
            target_sha256: hash(TARGET_SHORTCUT),
        },
        before_updater_sha256: updater_hash.clone(),
        target_updater_sha256: updater_hash,
    };
    write_json(&fixture.root.join("handoff-wsl.json"), &plan.wsl_identity)?;
    fs::write(fixture.root.join("handoff-install-id"), &plan.install_id)?;
    fs::write(wsl_root.join("handoff-install-id"), &plan.install_id)?;
    for (name, bytes) in [
        ("handoff-shortcut.lnk", BEFORE_SHORTCUT),
        ("handoff-shortcut.before.lnk", BEFORE_SHORTCUT),
        ("handoff-shortcut.target.lnk", TARGET_SHORTCUT),
    ] {
        fs::write(fixture.root.join(name), bytes)?;
    }
    let prepared = Journal {
        plan,
        phase: Phase::Prepared,
        ready: None,
    };
    let store = JournalStore::open(&fixture.root)?;
    store.write(&prepared)?;
    if let Some(root) = enrolling {
        crate::update_channel::handoff::enable_native_orchestration(root, None, &fixture.root)?;
        assert_eq!(
            store.read()?.context("missing recover probe result")?.phase,
            Phase::Committed
        );
        wsl.close()?;
        fixture._sandbox.close()?;
        return Ok(());
    }
    assert_eq!(
        checked(Command::new(&updater).arg("--handoff-version").output()?)?,
        "1"
    );
    let flag = match operation {
        Operation::Apply => "--apply",
        Operation::Revert => "--revert",
        Operation::Recover => "--recover",
    };
    let request = &prepared.plan.handoff;
    if operation == Operation::Recover {
        let mut stale = request.clone();
        stale.restart_nonce = new_id()?;
        let output = start_updater(&updater, flag, &fixture.root, &stale)?.wait_with_output()?;
        assert!(!output.status.success() && output.stdout.is_empty());
        assert_eq!(store.read()?.as_ref(), Some(&prepared));
    }

    // The receipt must arrive while the departing caller still owns a lease.
    let lease = shared(&fixture.root)?;
    let mut child = start_updater(&updater, flag, &fixture.root, request)?;
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    let stdout = child.stdout.take().context("missing receipt pipe")?;
    let sent = request.clone();
    std::thread::spawn(move || {
        let receipt = (|| -> Result<String> {
            let mut line = Vec::new();
            let limit = fuzukue_server_protocol::updater::MAX_HANDOFF_BYTES;
            BufReader::new(stdout.take((limit + 1) as u64)).read_until(b'\n', &mut line)?;
            Acknowledgement::check(&sent, line.as_slice())?;
            Ok(String::from_utf8(line)?)
        })();
        let _ = send.send(receipt);
    });
    let receipt = match receive.recv_timeout(std::time::Duration::from_secs(10)) {
        Ok(Ok(receipt)) => receipt,
        result => {
            let _ = child.kill();
            let output = child.wait_with_output()?;
            anyhow::bail!(
                "missing {flag} receipt: {result:?}; {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    };
    assert_eq!(store.read()?.as_ref(), Some(&prepared));
    drop(lease);
    let output = child.wait_with_output()?;
    let diagnostic = String::from_utf8_lossy(&output.stderr).into_owned();
    checked(output)?;

    let record = store.read()?.context("missing committed Windows handoff")?;
    assert_eq!(record.plan, prepared.plan);
    assert_eq!(record.phase, Phase::Committed, "{diagnostic}");
    let wsl_record: serde_json::Value = read_json(&wsl_root.join("handoff-v1.json"))?;
    assert_eq!(
        serde_json::from_value::<Journal>(wsl_record["journal"].clone())?,
        record
    );
    let ready = record.ready.context("missing authenticated boot trial")?;
    assert_eq!(ready.handoff, *request);
    assert_eq!(ready.install_id, prepared.plan.install_id);
    assert_eq!(ready.windows, prepared.plan.windows.target);
    assert_eq!(ready.wsl, prepared.plan.wsl.target);
    let state = load(&fixture.root)?;
    assert!(state == load(&wsl_root)?);
    assert!(state.current == target.current);
    assert_eq!(state.sequence, 7);
    assert_eq!(state.held.as_deref(), (!applying).then_some(HELD));
    assert!(state.transaction.is_none());
    assert_eq!(
        fs::read(fixture.root.join("handoff-shortcut.lnk"))?,
        TARGET_SHORTCUT
    );
    let durable: serde_json::Value = read_json(&fixture.root.join("handoff-v1.json"))?;
    let result: HandoffResult = serde_json::from_value(durable["result"].clone())?;
    assert_eq!(wsl_record["result"], durable["result"]);
    assert!(result.matches(request));
    assert_eq!(result.outcome, Outcome::Committed);
    wsl.close().context("remove WSL test installation")?;
    fixture
        ._sandbox
        .close()
        .context("remove Windows test installation")?;
    println!(
        "{flag}: receipt {}; committed on Windows and WSL; {} booted for nonce {}; high-water {}",
        receipt.trim_end(),
        state.current[&Role::Server].revision,
        request.restart_nonce,
        state.sequence
    );
    Ok(())
}

fn start_updater(
    updater: &Path,
    flag: &str,
    root: &Path,
    request: &Handoff,
) -> Result<std::process::Child> {
    let mut child = Command::new(updater)
        .arg(flag)
        .arg("--install-root")
        .arg(root)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .context("missing request pipe")?
        .write_all(&serde_json::to_vec(request)?)?;
    Ok(child)
}

#[test]
#[ignore = "requires Release B Windows binaries, desktop access and a WSL distribution"]
fn native_client_starts_server_and_server_rolls_back_unbootable_release() -> Result<()> {
    use crate::update_channel::handoff::{initialize_native, migrate_native};
    use crate::windows::Job;
    use fuzukue_server_protocol::update::operator::REQUEST_FILE;
    use std::{
        thread,
        time::{Duration, Instant},
    };

    const BROKEN: &str = "3333333333333333333333333333333333333333";
    let inputs = Inputs::from_env()?;
    let sandbox = tempfile::Builder::new()
        .prefix("fuzukue-native-test-")
        .tempdir()?;
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let fixture = RollbackFixture {
        root: sandbox.path().join("installation"),
        feed: sandbox.path().join("feed"),
        _sandbox: sandbox,
        key: Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap(),
    };
    let wsl = WslFixture::new(&inputs)?;
    let linux_root = format!("{}/install", wsl.scratch);
    let public = fixture._sandbox.path().join("public");
    fs::write(&public, fixture.key.public_key().as_ref())?;
    write_packaged_release(&fixture, &wsl, PRIOR, &inputs.client, false)?;
    write_packaged_release(&fixture, &wsl, HELD, &inputs.next_client, false)?;
    write_packaged_release(&fixture, &wsl, BROKEN, &inputs.next_client, true)?;

    fixture.offer(PRIOR, 6, true)?;
    initialize_native(
        &fixture.root,
        &fixture.feed,
        &public,
        CHANNEL,
        &hash(fixture.key.public_key().as_ref()),
        &inputs.distro,
        &linux_root,
    )?;
    fixture.offer(HELD, 7, true)?;
    apply(&fixture.root, &fixture.feed, CHANNEL, None)?;
    let linux_feed = wsl.linux_path(&fixture.feed)?;
    wsl.run([
        &inputs.linux_bin,
        "update",
        "apply",
        &linux_root,
        &linux_feed,
        CHANNEL,
    ])?;
    migrate_native(&fixture.root, &inputs.distro, &linux_root)?;
    verify_operation_for_enrollment(&inputs, Operation::Recover, Some(&fixture.root))?;

    let root = &fixture.root;
    let job = Job::create()?;
    let client = root
        .join("versions")
        .join(HELD)
        .join("client/fuzukue-client.exe");
    let log = File::create_new(root.join("native-client.log"))?;
    let mut child = Command::new(&client)
        .args([std::ffi::OsStr::new("--local-install"), root.as_os_str()])
        .creation_flags(CREATE_NO_WINDOW)
        .env_remove("FUZUKUE_UPDATE_INSTALL")
        .env("FUZUKUE_CLIENT_STATE_DIR", root.join("client-profile"))
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()?;
    if let Err(error) = job.attach(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error.into());
    }

    let ready_path = root.join("native-server-ready.json");
    let wait_for_ready = |departed: Option<u64>| -> Result<serde_json::Value> {
        let deadline = Instant::now() + Duration::from_secs(150);
        loop {
            if let Ok(ready) = read_json::<serde_json::Value>(&ready_path) {
                let pid = ready["pid"].as_u64();
                if pid.is_some() && pid != departed {
                    return Ok(ready);
                }
            }
            ensure!(
                Instant::now() < deadline,
                "native server did not become ready; {}",
                fs::read_to_string(root.join("native-server.log")).unwrap_or_default()
            );
            thread::sleep(Duration::from_millis(100));
        }
    };
    let first = wait_for_ready(None)?;
    assert_eq!(first["revision"], HELD);
    assert!(
        child.try_wait()?.is_none(),
        "client exited during native startup"
    );
    let endpoint = first["address"]
        .as_str()
        .context("missing native listener")?;
    assert!(std::net::TcpStream::connect(endpoint).is_ok());

    fixture.offer(BROKEN, 8, true)?;
    atomic_write(&root.join(REQUEST_FILE), b"8")?;
    let store = JournalStore::open(root)?;
    let deadline = Instant::now() + Duration::from_secs(300);
    let rolled_back = loop {
        if let Some(journal) = store.read()?.filter(|record| record.phase.is_terminal()) {
            break journal;
        }
        ensure!(
            Instant::now() < deadline,
            "server-driven handoff did not finish; {}\n{}",
            fs::read_to_string(root.join("native-server.log")).unwrap_or_default(),
            fs::read_to_string(root.join("native-updater.log")).unwrap_or_default()
        );
        thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(rolled_back.phase, Phase::RolledBack);
    assert_eq!(rolled_back.plan.sequence, 8);
    assert_eq!(
        rolled_back.ready.context("no restored readiness")?.windows[&Role::Server].revision,
        HELD
    );
    let windows = load(root)?;
    let linux = load(&wsl.windows_path(&linux_root))?;
    assert!(windows == linux);
    assert_eq!(windows.held.as_deref(), Some(BROKEN));
    assert_eq!(windows.sequence, 8);
    assert!(root.join("versions").join(PRIOR).is_dir());
    let restarted = wait_for_ready(first["pid"].as_u64())?;
    assert_eq!(restarted["revision"], HELD);
    ensure!(
        child.try_wait()?.is_some(),
        "departing client still owns its process"
    );
    atomic_write(&root.join("native-drain"), b"")?;
    let deadline = Instant::now() + Duration::from_secs(70);
    while ready_path.exists()
        || wsl
            .run([&inputs.linux_bin, "update", "idle", &linux_root])
            .is_err()
    {
        ensure!(
            Instant::now() < deadline,
            "native workers did not release the test installations"
        );
        thread::sleep(Duration::from_millis(100));
    }
    job.stop()?;
    drop(child);
    drop(job);
    wsl.close()?;
    let removed = fixture._sandbox.path().to_owned();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match fs::remove_dir_all(&removed) {
            Ok(()) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error)
                if Instant::now() < deadline
                    && (error.kind() == std::io::ErrorKind::PermissionDenied
                        || error.kind() == std::io::ErrorKind::DirectoryNotEmpty
                        || matches!(error.raw_os_error(), Some(32 | 33))) =>
            {
                thread::sleep(Duration::from_millis(150));
            }
            Err(error) => return Err(error).context("remove disposable Windows runtime root"),
        }
    }
    assert!(!removed.exists());
    println!("native client started a console-free server; Windows and WSL rolled back and restarted with high-water 8; both fixture roots removed");
    Ok(())
}
