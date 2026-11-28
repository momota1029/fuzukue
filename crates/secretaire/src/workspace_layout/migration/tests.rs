use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use fuzukue_proto::{ClientMsg, ServerEvent};

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new("git").current_dir(root).args(args).output()?;
    ensure!(output.status.success(), "git {:?}: {:?}", args, output);
    Ok(output.stdout)
}

fn write(root: &Path, path: &str, content: &str) -> Result<()> {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, content)?;
    Ok(())
}

#[test]
fn workspace_layout_lease_releases_with_a_duplicate_descriptor() -> Result<()> {
    let root = tempfile::tempdir()?;
    let lease = super::lease(root.path())?;
    let inherited = lease.0.try_clone()?;
    assert!(super::lease(root.path()).is_err());
    drop(lease);
    let replacement = super::lease(root.path())?;
    drop(inherited);
    drop(replacement);
    Ok(())
}

#[test]
fn workspace_layout_preview_interrupt_checksum_resume_and_rollback() -> Result<()> {
    let project = tempfile::tempdir()?;
    let backups = tempfile::tempdir()?;
    let root = project.path();
    let apply = backups.path().join("apply.tar");
    git(root, &["init", "-q", "--template="])?;
    for (path, text) in [
        (".gitignore", "custom*\n!.fuzukue/\n"),
        ("threads/2026-11-01-thread-1.md", "latest"),
        ("threads/thread-1/segments/1.md", "segment"),
        ("threads/.fuzukue-thread-save/staged-thread/record", "save"),
        ("threads/thread-1/plan.md", "plan"),
        ("threads/thread-1/todo.json", "todo"),
        ("inbox/2026-11-01/example.txt", "attachment"),
        ("inbox/manual/notes.md", "inbox item"),
        ("target/recipe-logs/job.log", "log"),
        ("references/paper/ref.toml", "shared"),
        ("paper/.fuzukue/comments.json", "draft"),
    ] {
        write(root, path, text)?;
    }
    git(root, &["add", "-f", "threads/2026-11-01-thread-1.md"])?;
    let tracked_before = git(root, &["ls-files", "-z"])?;
    let legacy = tree_hash(&root.join("threads"))?;
    preview(root, Direction::Apply)?;
    assert_eq!(Layout::read(root)?, Layout::Legacy);
    assert_eq!(legacy, tree_hash(&root.join("threads"))?);
    assert!(!apply.exists());

    let live = server_lease(root)?;
    assert!(migrate(root, &apply, Direction::Apply, |_| Ok(())).is_err());
    drop(live);
    let error = migrate(root, &apply, Direction::Apply, |_| bail!("simulated interruption")).unwrap_err();
    assert!(error.to_string().contains("simulated interruption"));
    assert!(apply.is_file());
    assert!(server_lease(root).is_err());
    let original_archive = fs::read(&apply)?;
    fs::write(&apply, b"corrupt")?;
    assert!(migrate(root, &apply, Direction::Apply, |_| Ok(())).unwrap_err().to_string().contains("checksum"));
    fs::write(&apply, original_archive)?;

    migrate(root, &apply, Direction::Apply, |_| Ok(()))?;
    assert_eq!(Layout::read(root)?, Layout::Private);
    assert_eq!(legacy, tree_hash(&root.join(".fuzukue/threads"))?);
    assert_eq!(fs::read_to_string(root.join(".fuzukue/inbox/manual/notes.md"))?, "inbox item");
    assert_eq!(fs::read_to_string(root.join(".fuzukue/recipe-logs/job.log"))?, "log");
    assert_eq!(fs::read_to_string(root.join("references/paper/ref.toml"))?, "shared");
    assert_eq!(git(root, &["ls-files", "-z"])?, tracked_before);
    git(root, &["check-ignore", "--no-index", ".fuzukue/inbox/2026-11-01/example.txt",
        "paper/.fuzukue/comments.json"])?;
    let ignore = fs::read(root.join(".gitignore"))?;
    assert!(ignore.starts_with(b"custom*\n!.fuzukue/\n"));
    migrate(root, &apply, Direction::Apply, |_| Ok(()))?;
    assert_eq!(fs::read(root.join(".gitignore"))?, ignore);

    let backup = backups.path().join("workspace.tar");
    backup_records(root, &backup)?;
    let members = Command::new("tar").arg("-tf").arg(&backup).output()?;
    assert!(members.status.success());
    assert!(String::from_utf8(members.stdout)?.contains("./paper/.fuzukue/comments.json"));
    write(root, ".fuzukue/inbox/2026-11-02/new.txt", "new since migration")?;
    let rollback = backups.path().join("rollback.tar");
    migrate(root, &rollback, Direction::Rollback, |_| Ok(()))?;
    assert_eq!(Layout::read(root)?, Layout::Legacy);
    assert_eq!(tree_hash(&root.join("threads"))?, legacy);
    assert_eq!(fs::read_to_string(root.join("inbox/2026-11-02/new.txt"))?, "new since migration");
    assert!(!requires_private_reader(root)?);
    assert_eq!(git(root, &["ls-files", "-z"])?, tracked_before);
    Ok(())
}

#[test]
fn workspace_layout_mixed_threads_are_read_and_conflicts_are_preserved() -> Result<()> {
    let project = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let backups = tempfile::tempdir()?;
    let root = project.path();
    let mut store = crate::threads::Store::load(root, state.path(), &Default::default());
    let old = store.create(None)?;
    let old_path = store.path(&old)?;
    assert!(old_path.starts_with(root.join("threads")));
    drop(store);
    initialize(root)?;
    let mut store = crate::threads::Store::load(root, state.path(), &Default::default());
    let new = store.create(None)?;
    assert_eq!(store.path(&old)?, old_path);
    let new_path = store.path(&new)?;
    assert!(new_path.starts_with(root.join(".fuzukue/threads")));
    drop(store);

    let collision = root.join(".fuzukue/threads").join(old_path.file_name().unwrap());
    fs::copy(&old_path, &collision)?;
    let archive = backups.path().join("conflict.tar");
    assert!(migrate(root, &archive, Direction::Apply, |_| Ok(())).is_err());
    assert!(!archive.exists() && old_path.exists() && collision.exists());
    Ok(())
}

#[test]
fn workspace_layout_legacy_client_attachment_id_round_trips_and_rolls_back() -> Result<()> {
    let project = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let backups = tempfile::tempdir()?;
    let root = project.path();
    let state = state.path();
    let receipts = crate::inbox::Receipts::default();
    let data = STANDARD.encode(b"uploaded");
    let upload = |key| -> Result<String> {
        let mut connection = crate::inbox::Uploads::default();
        let event = connection.receive(
            root, state, 1, "android.txt".into(), 8, 0, &data, Some((&receipts, key)),
        );
        let ServerEvent::AttachmentUploaded { path: Some(id), error: None, .. } = event else {
            bail!("Unexpected attachment upload result: {event:?}");
        };
        Ok(id)
    };

    let legacy_key = "0123456789abcdef0123456789abcdef";
    let private_key = "0123456789abcdef0123456789abcde0";
    let legacy_id = upload(legacy_key)?;
    let legacy_workspace = "inbox/2026-11-03/workspace.txt";
    write(root, &legacy_id, "shadowed historical workspace attachment")?;
    write(root, legacy_workspace, "historical workspace attachment")?;
    assert_eq!(crate::inbox::attachment(root, state, &legacy_id)?, state.join(&legacy_id));
    assert_eq!(crate::inbox::attachment(root, state, legacy_workspace)?, root.join(legacy_workspace));

    let backup = backups.path().join("apply.tar");
    migrate(root, &backup, Direction::Apply, |_| Ok(()))?;
    assert_eq!(upload(legacy_key)?, legacy_id);
    assert_eq!(crate::inbox::attachment(root, state, legacy_workspace)?,
        root.join(".fuzukue").join(legacy_workspace));
    let id = upload(private_key)?;
    assert_ne!(id, legacy_id);
    assert!(fuzukue_proto::is_inbox_upload_path(Path::new(&id)));
    assert_eq!(id.split('/').count(), 3);
    let prompt = serde_json::json!({
        "type": "prompt_with_attachments", "session": "thread-1", "text": "", "paths": [&id],
    });
    let ClientMsg::PromptWithAttachments { paths, .. } = serde_json::from_value(prompt)? else {
        bail!("Unexpected client message");
    };
    assert_eq!(paths, [id.clone()]);
    let file = crate::attachment_read_path(root, state, &id)?;
    assert_eq!(file, root.join(".fuzukue").join(&id));
    assert_eq!(fs::read(&file)?, b"uploaded");
    assert_eq!(upload(private_key)?, id);

    migrate(root, &backups.path().join("rollback.tar"), Direction::Rollback, |_| Ok(()))?;
    // Both generations of receipt still resolve their published file's inode.
    assert_eq!(upload(legacy_key)?, legacy_id);
    assert_eq!(upload(private_key)?, id);
    assert_eq!(fs::read(root.join(&id))?, b"uploaded");
    assert_eq!(crate::inbox::attachment(root, state, &legacy_id)?, state.join(&legacy_id));
    assert_eq!(crate::inbox::attachment(root, state, legacy_workspace)?, root.join(legacy_workspace));
    Ok(())
}
