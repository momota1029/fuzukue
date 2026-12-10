use super::*;
use crate::update_channel::{
    install,
    release::{install_release, read_release},
    LINUX_X64, WINDOWS_X64,
};
use fuzukue_server_protocol::update::Phase;

mod windows_updater_compat;

pub(super) fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

pub(super) fn commit(root: &Path, current: u32) -> String {
    let file = root.join("crates/fuzukue-server-protocol/src/negotiation.rs");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(
        file,
        format!("pub const CURRENT: u32 = {current};\npub const LEGACY: u32 = 1;\n"),
    )
    .unwrap();
    git(root, &["add", "."]);
    git(
        root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "-qm",
            "Fixture",
        ],
    );
    git(root, &["rev-parse", "HEAD"])
}

pub(super) fn fixture(root: &Path, revision: &str, protocol: Protocol, platform: Platform) {
    let mut artifacts = Vec::new();
    for role in ORDER {
        for file in platform.files(role) {
            let bytes = format!("{revision}-{}-{file}", platform.name());
            let artifact = Artifact {
                platform,
                role,
                file,
                size: bytes.len() as u64,
                sha256: hash(bytes.as_bytes()),
            };
            let path = artifact.path(root);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
            artifacts.push(artifact);
        }
    }
    write_json(
        &root.join("manifest.json"),
        &Release {
            schema: SCHEMA,
            revision: revision.into(),
            protocol,
            artifacts,
            windows_launcher: None,
            windows_enrollment: Vec::new(),
        },
    )
    .unwrap();
}

#[test]
fn update_channel_publishes_verifies_switches_and_holds_after_revert() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path();
    let repo = root.join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-qb", "main"]);
    let old = commit(&repo, 1);
    let new = commit(&repo, 2);
    let feed = root.join("feed");
    let linux = root.join("linux");
    let windows = root.join("windows");
    let private = root.join("private");
    let public = root.join("public");
    let install_root = root.join("install");
    let apps_root = root.join("apps");
    let worker_root = root.join("worker");
    let client_root = root.join("client");
    keygen(&private, &public).unwrap();

    for (sequence, revision) in [(1, &old), (2, &new)] {
        let protocol = promoted_protocol(&repo, revision).unwrap();
        fixture(&linux, revision, protocol, LINUX_X64);
        fixture(&windows, revision, protocol, WINDOWS_X64);
        if sequence == 2 {
            let path = windows.join("manifest.json");
            let mut package: Release = read_json(&path).unwrap();
            let temp = tempfile::tempdir().unwrap();
            let script = temp.path().join(WINDOWS_LAUNCHER);
            fs::write(&script, "exit 0").unwrap();
            package.windows_launcher = Some(
                package_file(
                    fs::File::open(&script).unwrap(),
                    &script,
                    &windows,
                    WINDOWS_X64,
                    Role::Server,
                    WINDOWS_LAUNCHER.into(),
                )
                .unwrap(),
            );
            for name in ["fuzukue-launcher.exe", "fuzukue.ico"] {
                let file = temp.path().join(name);
                fs::write(&file, name).unwrap();
                package.windows_enrollment.push(
                    package_file(
                        fs::File::open(&file).unwrap(),
                        &file,
                        &windows,
                        WINDOWS_X64,
                        Role::Server,
                        name.into(),
                    )
                    .unwrap(),
                );
            }
            write_json(&path, &package).unwrap();
        }
        publish(
            &repo, &feed, &linux, &windows, "dogfood", sequence, &private,
        )
        .unwrap();
        fs::remove_dir_all(&linux).unwrap();
        fs::remove_dir_all(&windows).unwrap();
        if sequence == 1 {
            for root in [&install_root, &apps_root, &worker_root, &client_root] {
                install::init(root, &feed, &public, "dogfood").unwrap();
                assert_eq!(
                    fs::read_to_string(
                        root.join(fuzukue_server_protocol::update::FEED_SOURCE_FILE)
                    )
                    .unwrap(),
                    feed.to_str().unwrap(),
                );
            }
        }
    }

    let key = read_bytes(&public).unwrap();
    let head = channel_path(&feed, "dogfood").unwrap();
    let signed = read_bytes(&head).unwrap();
    let mut envelope: SignedChannel = serde_json::from_slice(&signed).unwrap();
    envelope.signature = STANDARD.encode([0; 64]);
    write_json(&head, &envelope).unwrap();
    assert!(install::apply(&install_root, &feed, "dogfood", None).is_err());
    assert!(install::check(&install_root, &feed, "dogfood").is_err());
    atomic_write(&head, &signed).unwrap();

    let remote = Protocol {
        current: 4,
        min: 3,
        max: 4,
    };
    let retained = install::protocol(&worker_root, Role::Toryo).unwrap();
    let worker_lease = fs::File::options()
        .read(true)
        .write(true)
        .open(worker_root.join("installation.lock"))
        .unwrap();
    worker_lease.lock_shared().unwrap();
    assert!(install::check(&worker_root, &feed, "dogfood").unwrap());
    assert_eq!(install::status(&worker_root).unwrap().sequence, 1);
    assert!(install::apply_apps(&apps_root, &feed, "dogfood", &[retained, remote]).is_err());
    assert!(install::apply_apps(&worker_root, &feed, "dogfood", &[retained]).is_err());
    install::apply_apps(&apps_root, &feed, "dogfood", &[retained, retained]).unwrap();
    let status = install::status(&apps_root).unwrap();
    assert_eq!(status.sequence, 2);
    for component in &status.components {
        assert_eq!(
            &component.current,
            if component.name == "toryo" {
                &old
            } else {
                &new
            }
        );
        assert_eq!(component.previous.as_ref(), Some(&old));
    }
    install::revert_apps(&apps_root, &[retained, retained]).unwrap();
    install::apply_apps(&apps_root, &feed, "dogfood", &[retained]).unwrap();
    assert_eq!(install::status(&apps_root).unwrap().phase, Phase::Reverted);
    assert!(install::status(&apps_root)
        .unwrap()
        .components
        .iter()
        .all(|c| c.current == old));
    let server = install::protocol(&install_root, Role::Server).unwrap();
    install::apply_client(&client_root, &feed, "dogfood", server).unwrap();
    for component in &install::status(&client_root).unwrap().components {
        assert_eq!(
            &component.current,
            if component.name == "client" {
                &new
            } else {
                &old
            }
        );
    }
    install::revert_client(&client_root, server).unwrap();
    assert!(install::status(&client_root)
        .unwrap()
        .components
        .iter()
        .all(|c| c.current == old));

    let incompatible = Some((Role::Toryo, remote));
    assert!(install::apply(&install_root, &feed, "dogfood", incompatible).is_err());
    assert_eq!(install::status(&install_root).unwrap().sequence, 1);

    let channel = read_channel(&feed, "dogfood", &key).unwrap();
    let (release, relative) = read_release(&feed, &channel).unwrap();
    let launcher = release.windows_launcher.as_ref().unwrap();
    let launcher_path = launcher.path(&feed.join(&relative));
    let windows_install = root.join("windows-install");
    let installed_launcher = windows_install
        .join("versions")
        .join(&new)
        .join("server")
        .join(WINDOWS_LAUNCHER);
    fs::write(&launcher_path, "exit 1").unwrap();
    assert!(install_release(&windows_install, &release, &feed, &relative, WINDOWS_X64).is_err());
    assert!(!installed_launcher.exists());
    fs::write(&launcher_path, "exit 0").unwrap();
    let icon = release
        .windows_enrollment
        .iter()
        .find(|a| a.file == "fuzukue.ico")
        .unwrap();
    let icon_path = icon.path(&feed.join(&relative));
    fs::write(&icon_path, "tampered").unwrap();
    assert!(install_release(&windows_install, &release, &feed, &relative, WINDOWS_X64).is_err());
    fs::write(&icon_path, "fuzukue.ico").unwrap();
    install_release(&windows_install, &release, &feed, &relative, WINDOWS_X64).unwrap();
    assert_eq!(fs::read_to_string(&installed_launcher).unwrap(), "exit 0");
    assert_eq!(release.windows_enrollment.len(), 2);
    for artifact in &release.windows_enrollment {
        let installed = installed_launcher.parent().unwrap().join(&artifact.file);
        assert_eq!(fs::read_to_string(&installed).unwrap(), artifact.file);
        fs::remove_file(&installed).unwrap();
    }
    // An old updater may have already installed the binary set for this revision.
    fs::remove_file(&installed_launcher).unwrap();
    install_release(&windows_install, &release, &feed, &relative, WINDOWS_X64).unwrap();
    assert_eq!(fs::read_to_string(&installed_launcher).unwrap(), "exit 0");
    for artifact in &release.windows_enrollment {
        assert_eq!(
            fs::read_to_string(installed_launcher.parent().unwrap().join(&artifact.file)).unwrap(),
            artifact.file
        );
    }

    let platform = Platform::native().unwrap();
    let entry = release
        .artifacts
        .iter()
        .find(|a| a.platform == platform && a.role == Role::Client)
        .unwrap();
    let path = entry.path(&feed.join(relative));
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, vec![0; bytes.len()]).unwrap();
    assert!(format!(
        "{:#}",
        install::apply(&install_root, &feed, "dogfood", None).unwrap_err()
    )
    .contains("SHA-256"));
    let status = install::status(&install_root).unwrap();
    assert_eq!(status.phase, Phase::Failed);
    assert_eq!(status.sequence, 1);
    assert!(status.components.iter().all(|c| c.current == old));
    assert_eq!(fs::read_dir(install_root.join("inbox")).unwrap().count(), 1);

    fs::write(&path, bytes).unwrap();
    install::apply(&install_root, &feed, "dogfood", None).unwrap();
    let status = install::status(&install_root).unwrap();
    assert_eq!(status.phase, Phase::Ready);
    assert_eq!(status.sequence, 2);
    assert!(status
        .components
        .iter()
        .all(|c| c.current == new && c.previous.as_ref() == Some(&old)));
    assert_eq!(fs::read_dir(install_root.join("inbox")).unwrap().count(), 1);
    assert!(!install::check(&install_root, &feed, "dogfood").unwrap());
    install::revert(&install_root, None).unwrap();
    assert!(!install::check(&install_root, &feed, "dogfood").unwrap());
    install::apply(&install_root, &feed, "dogfood", None).unwrap();
    let status = install::status(&install_root).unwrap();
    assert_eq!(status.phase, Phase::Reverted);
    assert_eq!(status.sequence, 2);
    assert!(status.components.iter().all(|c| c.current == old));
    assert!(install_root.join("versions").join(new).is_dir());
}

#[test]
fn update_channel_self_build_retries_a_signed_revision_at_the_same_sequence() {
    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path();
    let repo = root.join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-qb", "main"]);
    commit(&repo, 1);
    git(&repo, &["checkout", "-qb", "self-build"]);
    let feed = root.join("feed");
    let linux = root.join("linux");
    let windows = root.join("windows");
    let private = root.join("private");
    let public = root.join("public");
    keygen(&private, &public).unwrap();

    let first = commit(&repo, 2);
    let protocol = git_protocol(&repo, &first).unwrap();
    fixture(&linux, &first, protocol, LINUX_X64);
    fixture(&windows, &first, protocol, WINDOWS_X64);
    let other_feed = root.join("other-feed");
    // Existing enrollments start with a single signed feed.
    publish_packages(
        &repo,
        &[&feed],
        &linux,
        &windows,
        "dogfood",
        None,
        &private,
        Some(&first),
    )
    .unwrap();
    let publish = |revision| {
        publish_self(
            &repo,
            [&feed, &other_feed],
            &linux,
            &windows,
            "dogfood",
            revision,
            &private,
        )
    };
    assert_eq!(publish(&first).unwrap(), 1);
    assert_eq!(publish(&first).unwrap(), 1);
    let install = root.join("install");
    install::init(&install, &feed, &public, "dogfood").unwrap();
    let other_head = channel_path(&other_feed, "dogfood").unwrap();
    let first_head = fs::read(&other_head).unwrap();

    let second = commit(&repo, 3);
    let protocol = git_protocol(&repo, &second).unwrap();
    fixture(&linux, &second, protocol, LINUX_X64);
    fixture(&windows, &second, protocol, WINDOWS_X64);
    assert!(publish(&first).is_err());
    let incomplete = other_feed.join("releases").join(&second);
    fs::create_dir(&incomplete).unwrap();
    assert!(publish(&second).is_err());
    assert_eq!(
        fs::read(channel_path(&feed, "dogfood").unwrap()).unwrap(),
        first_head
    );
    assert_eq!(fs::read(&other_head).unwrap(), first_head);
    fs::remove_dir(incomplete).unwrap();
    #[cfg(unix)]
    let readers = [&feed, &other_feed]
        .map(|root| fs::File::open(channel_path(root, "dogfood").unwrap()).unwrap());
    assert_eq!(publish(&second).unwrap(), 2);
    #[cfg(unix)]
    for mut reader in readers {
        use std::io::Read as _;
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, first_head);
    }

    // Simulate interruption between the two atomic channel replacements.
    atomic_write(&other_head, &first_head).unwrap();
    assert_eq!(publish(&second).unwrap(), 2);
    let key = fs::read(&public).unwrap();
    for root in [&feed, &other_feed] {
        let channel = read_channel(root, "dogfood", &key).unwrap();
        assert_eq!(channel.revision, second);
        assert_eq!(channel.sequence, 2);
        let release = crate::update_channel::ClientRelease::read(root, "dogfood", &public).unwrap();
        for platform in [LINUX_X64, WINDOWS_X64] {
            assert!(release.open_client(platform).is_ok());
        }
    }
    install::apply(&install, &feed, "dogfood", None).unwrap();

    let third = commit(&repo, 4);
    let protocol = git_protocol(&repo, &third).unwrap();
    fixture(&linux, &third, protocol, LINUX_X64);
    fixture(&windows, &third, protocol, WINDOWS_X64);
    assert_eq!(publish(&third).unwrap(), 3);
    install::apply(&install, &other_feed, "dogfood", None).unwrap();
    let versions = install.join("versions");
    let mut retained: Vec<_> = fs::read_dir(&versions)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    retained.sort();
    let mut expected = [second.clone(), third];
    expected.sort();
    assert_eq!(retained, expected);
    install::revert(&install, None).unwrap();
    assert!(install::status(&install)
        .unwrap()
        .components
        .iter()
        .all(|role| role.current == second));
}

#[cfg(target_os = "linux")]
#[test]
fn update_channel_migrates_existing_dev_v11_enrollment() -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    // The enrollment script rejects percent signs in paths passed to Windows.
    let temp = std::env::temp_dir();
    let sandbox = if temp.to_string_lossy().contains('%') {
        let executable = std::env::current_exe()?;
        tempfile::tempdir_in(
            executable
                .parent()
                .context("Missing Cargo test directory")?,
        )?
    } else {
        tempfile::tempdir_in(temp)?
    };
    let root = sandbox.path().canonicalize()?;
    let repo = root.join("repo");
    fs::create_dir(&repo)?;
    git(&repo, &["init", "-qb", "main"]);
    let revision = commit(&repo, 2);
    let windows_repo = root.join("windows-repo");
    git(&root, &["clone", "-q", "repo", "windows-repo"]);
    git(&repo, &["remote", "add", "origin", root.join("windows-repo").to_str().unwrap()]);
    git(&repo, &["checkout", "-qb", "dev/v11"]);

    let windows_root = root.join("windows");
    let state = root.join("wsl");
    let enrollment = repo.join("target/self-update");
    let shared_feed = windows_root.join("update-feed");
    let local_feed = state.join("update-feed");
    let install = state.join("update-install");
    let keys = state.join("keys");
    fs::create_dir_all(&keys)?;
    let private = keys.join("signing.pk8");
    let public = keys.join("trusted-public-key");
    keygen(&private, &public)?;
    let original_key = fs::read(&public)?;
    let linux = root.join("linux-package");
    let windows = root.join("windows-package");
    let protocol = git_protocol(&repo, &revision)?;
    fixture(&linux, &revision, protocol, LINUX_X64);
    fixture(&windows, &revision, protocol, WINDOWS_X64);
    publish_packages(
        &repo,
        &[&shared_feed],
        &linux,
        &windows,
        "dogfood",
        None,
        &private,
        Some(&revision),
    )?;
    install::init(&install, &shared_feed, &public, "dogfood")?;
    let original_state = fs::read(install.join("state.json"))?;
    assert_eq!(
        crate::update_channel::installed_feed(&install, "dogfood"),
        shared_feed
    );

    fs::create_dir_all(&enrollment)?;
    let config = enrollment.join("dogfood.toml");
    fs::write(
        &config,
        toml::to_string(&serde_json::json!({
            "repository": repo, "feed": shared_feed, "signing_key": private,
            "build_management": state.join("release-work"),
            "windows_root": windows_root, "wsl_state": state, "channel": "dogfood",
        }))?,
    )?;
    fs::write(enrollment.join("enrolled-ref"), "refs/heads/dev/v11\n")?;
    fs::write(enrollment.join("bootstrap-revision"), &revision)?;
    // The fixture already has a bootstrap. No cross-platform build is needed to
    // exercise the config rewrite and the installed channel selection.
    for binary in [
        enrollment.join("bin/fuzukue-release"),
        state.join("update-bootstrap/toryo"),
        state.join("bin/toryo-server"),
        windows_root.join("update-bootstrap/fuzukue-release.exe"),
        windows_root.join("update-bootstrap/toryo.exe"),
        windows_root.join("update-bootstrap/toryo-server.exe"),
    ] {
        fs::create_dir_all(binary.parent().unwrap())?;
        fs::write(&binary, "#!/bin/sh\nexit 1\n")?;
        fs::set_permissions(binary, fs::Permissions::from_mode(0o700))?;
    }
    fs::write(windows_root.join("update-bootstrap/revision"), &revision)?;
    let scripts = repo.join("scripts");
    fs::create_dir(&scripts)?;
    let setup = scripts.join("setup-self-update-wsl.sh");
    fs::write(
        &setup,
        include_bytes!("../../../scripts/setup-self-update-wsl.sh"),
    )?;
    let launcher = include_bytes!("../../../scripts/dogfood-wsl.sh");
    let launcher_path = scripts.join("dogfood-wsl.sh");
    fs::write(&launcher_path, launcher)?;
    fs::write(
        scripts.join("self-update-state.sh"),
        include_bytes!("../../../scripts/self-update-state.sh"),
    )?;
    fs::create_dir_all(local_feed.join("channels/dogfood"))?;
    fs::write(local_feed.join("channels/dogfood/manifest.json"), b"{}")?;
    fs::write(
        install.join("update-feed-source"),
        shared_feed.to_string_lossy().as_bytes(),
    )?;
    let resolve_feed = |extra: &[&str], env_feed: Option<&str>| -> Result<String> {
        let output = Command::new("bash")
            .arg(&launcher_path)
            .args(["--state"])
            .arg(&state)
            .args(["--channel", "dogfood"])
            .env("FUZUKUE_UPDATE_FEED", env_feed.unwrap_or(""))
            .args(extra)
            .arg("resolve-feed")
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    };
    assert_eq!(resolve_feed(&[], None)?, shared_feed.to_string_lossy());
    let override_feed = root.join("explicit-feed");
    let env_feed = root.join("environment-feed");
    let env_feed = env_feed.to_str().unwrap();
    assert_eq!(resolve_feed(&[], Some(env_feed))?, env_feed);
    assert_eq!(
        resolve_feed(
            &["--update-feed", override_feed.to_str().unwrap()],
            Some(env_feed)
        )?,
        override_feed.to_string_lossy(),
    );
    fs::remove_file(install.join("update-feed-source"))?;
    assert_eq!(resolve_feed(&[], None)?, local_feed.to_string_lossy());
    fs::remove_file(local_feed.join("channels/dogfood/manifest.json"))?;

    // Only WSL path translation is stubbed. Both repository paths are native
    // paths inside the test fixture.
    let bin = root.join("bin");
    fs::create_dir(&bin)?;
    let wslpath = bin.join("wslpath");
    fs::write(&wslpath, "#!/bin/sh\nprintf '%s\\n' \"$2\"\n")?;
    fs::set_permissions(wslpath, fs::Permissions::from_mode(0o700))?;
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))?;
    let prepared = Command::new("bash")
        .env("PATH", path)
        .arg(setup)
        .arg("prepare")
        .args([&repo, &state, &windows_root, &windows_repo])
        .arg("9876")
        .output()?;
    assert!(
        prepared.status.success(),
        "{}",
        String::from_utf8_lossy(&prepared.stderr)
    );

    let resolve_args = [
        "resolve".into(),
        config.into_os_string(),
        revision.clone().into(),
    ];
    super::super::run(&resolve_args)?;
    assert_eq!(git(&repo, &["symbolic-ref", "HEAD"]), "refs/heads/dev/v11");
    assert_eq!(fs::read(install.join("state.json"))?, original_state);
    assert_eq!(
        fs::read(windows_root.join("trusted-public-key"))?,
        original_key
    );
    assert_eq!(fs::read(public)?, original_key);
    assert_eq!(
        fs::read(state.join("update-bootstrap/dogfood-wsl.sh"))?,
        launcher
    );

    assert_eq!(
        publish_self(
            &repo,
            [&shared_feed, &local_feed],
            &linux,
            &windows,
            "dogfood",
            &revision,
            &private
        )?,
        1,
    );
    let source = crate::update_channel::installed_feed(&install, "dogfood");
    assert_eq!(source, local_feed);
    assert!(!install::check(&install, &source, "dogfood")?);
    assert_eq!(fs::read(install.join("state.json"))?, original_state);

    git(&repo, &["checkout", "-q", "main"]);
    let next = commit(&repo, 3);
    git(&repo, &["checkout", "-q", "dev/v11"]);
    let protocol = git_protocol(&repo, &next)?;
    fixture(&linux, &next, protocol, LINUX_X64);
    fixture(&windows, &next, protocol, WINDOWS_X64);
    assert_eq!(
        publish_self(
            &repo,
            [&shared_feed, &local_feed],
            &linux,
            &windows,
            "dogfood",
            &next,
            &private
        )?,
        2,
    );
    assert!(install::check(&install, &source, "dogfood")?);
    install::apply(&install, &source, "dogfood", None)?;
    let status = install::status(&install)?;
    assert_eq!(status.sequence, 2);
    assert!(status
        .components
        .iter()
        .all(|role| { role.current == next && role.previous.as_ref() == Some(&revision) }));
    Ok(())
}
