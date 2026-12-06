use super::*;
use crate::update_channel::{install, LINUX_X64, WINDOWS_X64};
use fuzukue_server_protocol::update::Phase;

fn git(root: &Path, args: &[&str]) -> String {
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

fn commit(root: &Path, current: u32) -> String {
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

fn fixture(root: &Path, revision: &str, protocol: Protocol, platform: Platform) {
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
    keygen(&private, &public).unwrap();

    for (sequence, revision) in [(1, &old), (2, &new)] {
        let protocol = promoted_protocol(&repo, revision).unwrap();
        fixture(&linux, revision, protocol, LINUX_X64);
        fixture(&windows, revision, protocol, WINDOWS_X64);
        publish(
            &repo, &feed, &linux, &windows, "dogfood", sequence, &private,
        )
        .unwrap();
        fs::remove_dir_all(&linux).unwrap();
        fs::remove_dir_all(&windows).unwrap();
        if sequence == 1 {
            install::init(&install_root, &feed, &public, "dogfood").unwrap();
        }
    }

    let key = read_bytes(&public).unwrap();
    let head = channel_path(&feed, "dogfood").unwrap();
    let signed = read_bytes(&head).unwrap();
    let mut envelope: SignedChannel = serde_json::from_slice(&signed).unwrap();
    envelope.signature = STANDARD.encode([0; 64]);
    write_json(&head, &envelope).unwrap();
    assert!(install::apply(&install_root, &feed, "dogfood", None).is_err());
    atomic_write(&head, &signed).unwrap();

    let remote = Protocol {
        current: 4,
        min: 3,
        max: 4,
    };
    let incompatible = Some((Role::Toryo, remote));
    assert!(install::apply(&install_root, &feed, "dogfood", incompatible).is_err());
    assert_eq!(install::status(&install_root).unwrap().sequence, 1);

    let channel = read_channel(&feed, "dogfood", &key).unwrap();
    let (release, relative) = read_release(&feed, &channel).unwrap();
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
    install::revert(&install_root, None).unwrap();
    install::apply(&install_root, &feed, "dogfood", None).unwrap();
    let status = install::status(&install_root).unwrap();
    assert_eq!(status.phase, Phase::Reverted);
    assert_eq!(status.sequence, 2);
    assert!(status.components.iter().all(|c| c.current == old));
    assert!(install_root.join("versions").join(new).is_dir());
}
