use super::*;

const OLD: &str = "1111111111111111111111111111111111111111";
const NEW: &str = "2222222222222222222222222222222222222222";
const CHANNEL: &str = "dogfood";
const UPDATER: &str = "fuzukue-updater.exe";

fn x64_pe(tag: u8) -> Vec<u8> {
    // Minimal synthetic PE header for the release tool's platform check.
    let mut bytes = vec![0; 71];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60..64].copy_from_slice(&64_u32.to_le_bytes());
    bytes[64..70].copy_from_slice(b"PE\0\0\x64\x86");
    bytes[70] = tag;
    bytes
}

struct Packages {
    _sandbox: tempfile::TempDir,
    upstream: std::path::PathBuf,
    bin: std::path::PathBuf,
    windows: std::path::PathBuf,
    feed: std::path::PathBuf,
    public: std::path::PathBuf,
    key: Ed25519KeyPair,
    protocol: Protocol,
}

impl Packages {
    fn new() -> Result<Self> {
        let sandbox = tempfile::tempdir()?;
        let root = sandbox.path();
        let upstream = root.join("source");
        let bin = root.join("bin");
        let windows = root.join("windows");
        let feed = root.join("feed");
        let public = root.join("public");
        for (file, bytes) in [
            (windows_updater::SOURCE, ""),
            ("crates/toryo-core/src/bin/fuzukue-launcher.rs", ""),
            ("scripts/install-managed-windows.ps1", ""),
            ("scripts/dogfood-windows.ps1", "exit 0"),
            ("crates/fuzukue/assets/app-icon/windows/fuzukue.ico", "icon"),
            (
                "crates/fuzukue-server-protocol/src/negotiation.rs",
                "pub const CURRENT: u32 = 3;\npub const LEGACY: u32 = 1;",
            ),
        ] {
            let path = upstream.join(file);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, bytes)?;
        }
        fs::create_dir(&bin)?;
        for role in ORDER {
            for file in WINDOWS_X64.files(role) {
                fs::write(bin.join(file), x64_pe(0))?;
            }
        }
        fs::write(bin.join(windows_updater::LAUNCHER), x64_pe(1))?;
        let signing_material = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let key = Ed25519KeyPair::from_pkcs8(signing_material.as_ref()).unwrap();
        fs::write(&public, key.public_key().as_ref())?;
        Ok(Self {
            _sandbox: sandbox,
            upstream,
            bin,
            windows,
            feed,
            public,
            key,
            protocol: Protocol {
                current: 3,
                min: 1,
                max: 3,
            },
        })
    }

    fn package_windows(&self) -> Result<()> {
        package_for_platform(&self.upstream, NEW, &self.bin, &self.windows, WINDOWS_X64)
    }

    fn publish(&self, revision: &str, sequence: u64) -> Result<()> {
        let linux = self._sandbox.path().join("linux");
        fixture(&linux, revision, self.protocol, LINUX_X64);
        if revision == OLD {
            fixture(&self.windows, revision, self.protocol, WINDOWS_X64);
        } else {
            fs::remove_dir_all(&self.windows)?;
            if !self.bin.join(UPDATER).exists() {
                fs::write(self.bin.join(UPDATER), x64_pe(2))?;
            }
            self.package_windows()?;
        }
        let mut release: Release = read_json(&linux.join("manifest.json"))?;
        let windows: Release = read_json(&self.windows.join("manifest.json"))?;
        let carrier = if revision == NEW {
            Some(
                windows
                    .windows_enrollment
                    .iter()
                    .find(|entry| entry.file == windows_updater::LAUNCHER)
                    .unwrap()
                    .path(Path::new("")),
            )
        } else {
            None
        };
        release.artifacts.extend(windows.artifacts);
        release.windows_launcher = windows.windows_launcher;
        release.windows_enrollment = windows.windows_enrollment;
        let manifest = serde_json::to_vec(&release)?;
        stage_release(
            &self.feed,
            &linux,
            &self.windows,
            &release,
            &manifest,
            carrier.as_deref(),
        )?;

        let payload = serde_json::to_vec(&Channel {
            schema: SCHEMA,
            sequence,
            name: CHANNEL.into(),
            revision: revision.into(),
            manifest_sha256: hash(&manifest),
        })?;
        write_json(
            &channel_path(&self.feed, CHANNEL)?,
            &SignedChannel {
                signature: STANDARD.encode(self.key.sign(&payload).as_ref()),
                payload: STANDARD.encode(payload),
            },
        )
    }
}

#[test]
fn windows_package_rejects_missing_updater_and_wrong_binary_architecture() -> Result<()> {
    let packages = Packages::new()?;
    assert!(
        format!("{:#}", packages.package_windows().unwrap_err()).contains("open Windows updater")
    );
    let mut windows_arm = x64_pe(2);
    windows_arm[68..70].copy_from_slice(&0xaa64_u16.to_le_bytes());
    fs::write(packages.bin.join(UPDATER), windows_arm)?;
    assert!(format!("{:#}", packages.package_windows().unwrap_err())
        .contains("invalid Windows updater"));
    assert!(!packages.windows.exists());
    Ok(())
}

#[test]
fn signed_windows_carrier_is_installed_opaquely_and_rejects_damage() -> Result<()> {
    let packages = Packages::new()?;
    packages.publish(OLD, 6)?;
    packages.publish(NEW, 7)?;
    let key = packages.key.public_key().as_ref();
    let channel = read_channel(&packages.feed, CHANNEL, key)?;
    let (release, relative) = read_release(&packages.feed, &channel)?;
    let carrier = release
        .windows_enrollment
        .iter()
        .find(|entry| entry.file == windows_updater::LAUNCHER)
        .unwrap();
    assert_eq!(release.windows_enrollment.len(), 2);
    assert_eq!(carrier.platform, WINDOWS_X64);
    assert_eq!(carrier.role, Role::Server);
    assert!(release.files().all(|entry| entry.file != UPDATER));
    let path = carrier.path(&packages.feed.join(&relative));
    let bundled = fs::read(&path)?;
    let launcher = x64_pe(1);
    let updater = x64_pe(2);
    assert_eq!(&bundled[..launcher.len()], launcher);
    assert_eq!(
        &bundled[launcher.len()..launcher.len() + updater.len()],
        updater
    );

    let root = packages._sandbox.path().join("windows-install");
    let mut tampered = bundled.clone();
    tampered[launcher.len() + updater.len() - 1] ^= 1;
    fs::write(&path, tampered)?;
    assert!(install_release(&root, &release, &packages.feed, &relative, WINDOWS_X64).is_err());
    fs::remove_file(&path)?;
    assert!(install_release(&root, &release, &packages.feed, &relative, WINDOWS_X64).is_err());
    assert!(!root.join("versions").join(NEW).exists());
    fs::write(&path, &bundled)?;

    // The publisher also rejects an intact legacy launcher when the archived
    // revision requires a carrier, even if its metadata has matching hashes.
    let mut unbundled: Release = read_json(&packages.windows.join("manifest.json"))?;
    let carrier = unbundled
        .windows_enrollment
        .iter_mut()
        .find(|entry| entry.file == windows_updater::LAUNCHER)
        .unwrap();
    fs::write(carrier.path(&packages.windows), &launcher)?;
    carrier.sha256 = hash(&launcher);
    carrier.size = launcher.len() as u64;
    let carrier = carrier.path(Path::new(""));
    let rejected_feed = packages._sandbox.path().join("rejected-feed");
    assert!(stage_release(
        &rejected_feed,
        &packages._sandbox.path().join("linux"),
        &packages.windows,
        &unbundled,
        b"unused manifest",
        Some(&carrier),
    )
    .unwrap_err()
    .to_string()
    .contains("missing Windows updater footer"));
    assert!(!rejected_feed.join("releases").join(NEW).exists());

    install_release(&root, &release, &packages.feed, &relative, WINDOWS_X64)?;
    let server = root.join("versions").join(NEW).join("server");
    let installed = server.join(windows_updater::LAUNCHER);
    assert_eq!(fs::read(&installed)?, bundled);
    windows_updater::verify(&installed)?;
    assert!(!server.join(UPDATER).exists());
    Ok(())
}

fn previous_toryo() -> Result<std::path::PathBuf> {
    std::env::var_os("FUZUKUE_STAGE1_PREVIOUS_TORYO")
        .map(std::path::PathBuf::from)
        .context("set FUZUKUE_STAGE1_PREVIOUS_TORYO to the baseline executable")
}

fn run_previous(
    previous: &Path,
    operation: &str,
    paths: &[&Path],
    channel: Option<&str>,
) -> Result<std::process::Output> {
    let mut command = Command::new(previous);
    let interop = std::env::var_os("FUZUKUE_STAGE1_WINDOWS_INTEROP").is_some();
    command.args(["update", operation]);
    for path in paths {
        if interop {
            let converted = Command::new("wslpath").arg("-w").arg(path).output()?;
            ensure!(converted.status.success(), "convert isolated fixture path");
            command.arg(std::str::from_utf8(&converted.stdout)?.trim_end());
        } else {
            command.arg(path);
        }
    }
    command.args(channel);
    Ok(command
        .env_remove("FUZUKUE_UPDATE_EXPECT_SEQUENCE")
        .output()?)
}

#[test]
#[ignore = "requires a pre-stage-1 Toryo executable via FUZUKUE_STAGE1_PREVIOUS_TORYO"]
fn previous_toryo_applies_and_reverts_signed_updater_carrier() -> Result<()> {
    let previous = previous_toryo()?;
    let packages = Packages::new()?;
    let root = packages._sandbox.path().join("compat-install");
    let run = |operation: &str, paths: &[&Path], channel: Option<&str>| -> Result<()> {
        let output = run_previous(&previous, operation, paths, channel)?;
        ensure!(
            output.status.success(),
            "previous Toryo update {operation}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    };
    packages.publish(OLD, 6)?;
    run(
        "init",
        &[&root, &packages.feed, &packages.public],
        Some(CHANNEL),
    )?;
    packages.publish(NEW, 7)?;
    run("check", &[&root, &packages.feed], Some(CHANNEL))?;
    run("apply", &[&root, &packages.feed], Some(CHANNEL))?;
    let applied: serde_json::Value = read_json(&root.join("state.json"))?;
    assert_eq!(applied["sequence"], 7);
    assert_eq!(applied["current"]["server"]["revision"], NEW);

    let server = root.join("versions").join(NEW).join("server");
    if cfg!(windows) || std::env::var_os("FUZUKUE_STAGE1_WINDOWS_INTEROP").is_some() {
        windows_updater::verify(&server.join(windows_updater::LAUNCHER))?;
    }
    assert!(!server.join(UPDATER).exists());

    run("revert", &[&root], None)?;
    let reverted: serde_json::Value = read_json(&root.join("state.json"))?;
    assert_eq!(reverted["sequence"], 7);
    assert_eq!(reverted["held"], NEW);
    assert_eq!(reverted["current"]["server"]["revision"], OLD);
    assert!(reverted["transaction"].is_null());
    assert!(root.join("versions").join(NEW).is_dir());
    run("apply", &[&root, &packages.feed], Some(CHANNEL))?;
    assert_eq!(
        read_json::<serde_json::Value>(&root.join("state.json"))?,
        reverted
    );
    Ok(())
}

#[test]
#[ignore = "requires the Windows baseline and newly built launcher and updater executables"]
fn previous_windows_parser_and_bundled_executables() -> Result<()> {
    let previous = previous_toryo()?;
    let bins = std::env::var_os("FUZUKUE_STAGE1_WINDOWS_BINS")
        .map(std::path::PathBuf::from)
        .context("set FUZUKUE_STAGE1_WINDOWS_BINS to the Windows build directory")?;
    let packages = Packages::new()?;
    for file in [windows_updater::LAUNCHER, UPDATER] {
        fs::copy(bins.join(file), packages.bin.join(file))?;
    }
    let root = packages._sandbox.path().join("parser-install");
    packages.publish(OLD, 6)?;
    install::init(&root, &packages.feed, &packages.public, CHANNEL)?;
    packages.publish(NEW, 7)?;

    let output = run_previous(&previous, "check", &[&root, &packages.feed], Some(CHANNEL))?;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(std::str::from_utf8(&output.stdout)?.trim(), "available");

    let channel = read_channel(&packages.feed, CHANNEL, packages.key.public_key().as_ref())?;
    let (release, relative) = read_release(&packages.feed, &channel)?;
    let carrier = release
        .windows_enrollment
        .iter()
        .find(|entry| entry.file == windows_updater::LAUNCHER)
        .unwrap()
        .path(&packages.feed.join(&relative));
    let payload = windows_updater::payload(&carrier)?;
    assert_eq!(payload, fs::read(bins.join(UPDATER))?);
    let updater = packages._sandbox.path().join(UPDATER);
    fs::write(&updater, payload)?;
    fs::set_permissions(&updater, fs::metadata(bins.join(UPDATER))?.permissions())?;
    let output = Command::new(&updater)
        .arg("--handoff-version")
        .output()
        .context("launch the extracted Windows updater")?;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        std::str::from_utf8(&output.stdout)?.trim(),
        fuzukue_server_protocol::updater::HANDOFF_VERSION.to_string()
    );
    assert_eq!(
        Command::new(&updater)
            .arg("--handoff")
            .output()?
            .status
            .code(),
        Some(2)
    );

    // An empty installation lets the baseline command take its startup path
    // without reaching PowerShell or starting any managed workers.
    let launcher_root = packages._sandbox.path().join("launcher smoke");
    let managed = launcher_root.join("update-bootstrap").join("managed");
    fs::create_dir_all(&managed)?;
    let launcher_install = launcher_root.join("update-install");
    fs::create_dir(&launcher_install)?;
    fs::copy(&previous, managed.join("toryo.exe"))?;
    let launcher = managed.join(windows_updater::LAUNCHER);
    fs::copy(&carrier, &launcher)?;
    fs::set_permissions(
        &launcher,
        fs::metadata(bins.join(windows_updater::LAUNCHER))?.permissions(),
    )?;
    assert!(Command::new(launcher)
        .status()
        .context("launch the bundled Windows launcher")?
        .success());
    let log = launcher_root.join("fuzukue-launcher.log");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if launcher_install.join("windows-launcher.lock").exists()
            && fs::read_to_string(&log).is_ok_and(|text| {
                text.contains("state.json") || text.contains("lock acquisition failed")
            })
        {
            break;
        }
        ensure!(
            std::time::Instant::now() < deadline,
            "bundled launcher did not reach the baseline update command"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(())
}
