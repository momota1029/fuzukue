use super::*;
use crate::{CopyBackend, ProcessRunner, Retention, RunSettings};
use std::{process::Command, sync::Arc};

const SOURCE: &str = "source.md";
const DESTINATION: &str = "notes/destination.md";
const TEXT: &str = "original\n";

struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
    actor: ActorId,
    workspace: WorkspaceId,
    revision: String,
}

impl Fixture {
    fn new() -> anyhow::Result<Self> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("workspace");
        fs::create_dir_all(root.join("notes"))?;
        anyhow::ensure!(Command::new("git")
            .args(["init", "--quiet", "--template="])
            .current_dir(&root)
            .status()?
            .success());
        fs::write(root.join(SOURCE), TEXT)?;
        let root = root.canonicalize()?;
        let core = Self::open(directory.path())?;
        let actor = ActorId::from("owner");
        let workspace = core
            .register_workspace(&actor, &"register".into(), &root, RunSettings::default())?
            .accepted
            .id;
        let revision = core.read_document(&actor, &workspace, SOURCE)?.revision;
        Ok(Self {
            directory,
            root,
            actor,
            workspace,
            revision,
        })
    }

    fn open(directory: &Path) -> Result<ToryoCore, Error> {
        ToryoCore::with_components(
            directory.join("state"),
            Arc::new(CopyBackend),
            Arc::new(ProcessRunner),
            Retention::default(),
        )
    }

    fn reopen(&self) -> Result<ToryoCore, Error> {
        Self::open(self.directory.path())
    }

    fn rename(&self, core: &ToryoCore, request: &str) -> Result<(), Error> {
        core.rename_document(
            &self.actor,
            &request.into(),
            &self.workspace,
            SOURCE,
            DESTINATION,
            &self.revision,
        )
    }

    fn record_pending(&self) -> Result<(), Error> {
        let core = self.reopen()?;
        let mut runtime = core.inner.lock()?;
        let (_, _, identity) = prepare(&self.root, SOURCE, DESTINATION, &self.revision)?;
        let mut state = runtime.state.clone();
        let request = "rename".into();
        state.accept(
            &self.actor,
            &request,
            Operation::RenameDocument {
                workspace: self.workspace.clone(),
                source: SOURCE.into(),
                destination: DESTINATION.into(),
                expected_revision: self.revision.clone(),
            },
            Accepted::DocumentRename,
            RequestState::Pending,
            expires(core.inner.retention.requests),
        );
        state
            .request_entry_mut(&self.actor, &request)
            .document_rename_file = Some(identity);
        core.inner.commit(&mut runtime, state)
    }
}

#[test]
fn collision_preserves_both_files_and_replays_after_restart() -> anyhow::Result<()> {
    let fixture = Fixture::new()?;
    let destination = fixture.root.join(DESTINATION);
    fs::write(&destination, "existing\n")?;
    {
        let core = fixture.reopen()?;
        assert_eq!(
            fixture.rename(&core, "collision"),
            Err(Error::DocumentDestinationExists)
        );
    }
    assert_eq!(fs::read_to_string(fixture.root.join(SOURCE))?, TEXT);
    assert_eq!(fs::read_to_string(&destination)?, "existing\n");
    fs::remove_file(&destination)?;
    let core = fixture.reopen()?;
    assert_eq!(
        fixture.rename(&core, "collision"),
        Err(Error::DocumentDestinationExists)
    );
    assert!(!destination.exists());
    assert_eq!(fs::read_to_string(fixture.root.join(SOURCE))?, TEXT);
    Ok(())
}

#[test]
fn exclusive_move_refuses_a_destination_created_after_preparation() -> anyhow::Result<()> {
    let fixture = Fixture::new()?;
    let (source, destination, _) = prepare(&fixture.root, SOURCE, DESTINATION, &fixture.revision)?;
    fs::write(&destination, "late arrival\n")?;
    assert_eq!(
        move_no_replace(&source, &destination).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read_to_string(source)?, TEXT);
    assert_eq!(fs::read_to_string(destination)?, "late arrival\n");
    Ok(())
}

#[test]
fn rename_failures_preserve_the_source() -> anyhow::Result<()> {
    let fixture = Fixture::new()?;
    let core = fixture.reopen()?;
    for (request, actor, source, destination, revision, error) in [
        (
            "other",
            ActorId::from("other"),
            SOURCE,
            DESTINATION,
            fixture.revision.as_str(),
            Error::Forbidden,
        ),
        (
            "missing source",
            fixture.actor.clone(),
            "missing.md",
            DESTINATION,
            fixture.revision.as_str(),
            Error::NotFound,
        ),
        (
            "missing parent",
            fixture.actor.clone(),
            SOURCE,
            "missing/destination.md",
            fixture.revision.as_str(),
            Error::NotFound,
        ),
        (
            "stale",
            fixture.actor.clone(),
            SOURCE,
            DESTINATION,
            "stale",
            Error::DocumentRevisionChanged,
        ),
        (
            "escape",
            fixture.actor.clone(),
            SOURCE,
            "../escape.md",
            fixture.revision.as_str(),
            Error::OutsideWorkspace,
        ),
        (
            "metadata",
            fixture.actor.clone(),
            SOURCE,
            ".git/escape.md",
            fixture.revision.as_str(),
            Error::OutsideWorkspace,
        ),
        (
            "same path",
            fixture.actor.clone(),
            SOURCE,
            SOURCE,
            fixture.revision.as_str(),
            Error::InvalidInput,
        ),
    ] {
        assert_eq!(
            core.rename_document(
                &actor,
                &request.into(),
                &fixture.workspace,
                source,
                destination,
                revision
            ),
            Err(error),
            "{request}",
        );
        assert_eq!(fs::read_to_string(fixture.root.join(SOURCE))?, TEXT);
        assert!(!fixture.root.join(DESTINATION).exists());
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn dangling_destination_and_symlink_parent_cannot_be_used() -> anyhow::Result<()> {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new()?;
    let core = fixture.reopen()?;
    let destination = fixture.root.join(DESTINATION);
    symlink(fixture.directory.path().join("missing"), &destination)?;
    assert_eq!(
        fixture.rename(&core, "dangling"),
        Err(Error::DocumentDestinationExists)
    );
    assert!(fs::symlink_metadata(&destination)?.is_symlink());
    fs::remove_file(destination)?;
    fs::remove_dir(fixture.root.join("notes"))?;
    symlink(fixture.directory.path(), fixture.root.join("notes"))?;
    assert_eq!(
        fixture.rename(&core, "parent"),
        Err(Error::OutsideWorkspace)
    );
    assert_eq!(fs::read_to_string(fixture.root.join(SOURCE))?, TEXT);
    assert!(!fixture.directory.path().join("destination.md").exists());
    Ok(())
}

#[test]
fn completed_rename_replays_after_restart_and_path_reuse() -> anyhow::Result<()> {
    let fixture = Fixture::new()?;
    {
        let core = fixture.reopen()?;
        fixture.rename(&core, "rename")?;
    }
    assert!(!fixture.root.join(SOURCE).exists());
    assert_eq!(fs::read_to_string(fixture.root.join(DESTINATION))?, TEXT);
    fs::remove_file(fixture.root.join(DESTINATION))?;
    fs::write(fixture.root.join(SOURCE), TEXT)?;
    let core = fixture.reopen()?;
    fixture.rename(&core, "rename")?;
    assert_eq!(fs::read_to_string(fixture.root.join(SOURCE))?, TEXT);
    assert!(!fixture.root.join(DESTINATION).exists());
    assert_eq!(
        core.rename_document(
            &fixture.actor,
            &"rename".into(),
            &fixture.workspace,
            SOURCE,
            "other.md",
            &fixture.revision
        ),
        Err(Error::RequestConflict),
    );
    Ok(())
}

#[test]
fn pending_rename_reconciles_on_either_side_of_the_move() -> anyhow::Result<()> {
    for move_committed in [false, true] {
        let fixture = Fixture::new()?;
        fixture.record_pending()?;
        if move_committed {
            move_no_replace(&fixture.root.join(SOURCE), &fixture.root.join(DESTINATION))?;
        }
        let core = fixture.reopen()?;
        fixture.rename(&core, "rename")?;
        assert_eq!(
            core.get_request(&fixture.actor, &"rename".into())?.state,
            RequestState::Completed,
        );
        assert!(!fixture.root.join(SOURCE).exists());
        assert_eq!(fs::read_to_string(fixture.root.join(DESTINATION))?, TEXT);
    }
    Ok(())
}

#[test]
fn pending_rename_does_not_claim_an_unrelated_file_with_the_same_content() -> anyhow::Result<()> {
    let fixture = Fixture::new()?;
    fixture.record_pending()?;
    fs::rename(
        fixture.root.join(SOURCE),
        fixture.root.join("moved-elsewhere.md"),
    )?;
    fs::write(fixture.root.join(DESTINATION), TEXT)?;
    let core = fixture.reopen()?;
    assert_eq!(
        fixture.rename(&core, "rename"),
        Err(Error::DocumentRenameUnconfirmed)
    );
    assert_eq!(fs::read_to_string(fixture.root.join(DESTINATION))?, TEXT);
    assert_eq!(
        fs::read_to_string(fixture.root.join("moved-elsewhere.md"))?,
        TEXT
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn local_rename_requires_owner_key_and_recovers_a_discarded_reply() -> anyhow::Result<()> {
    use crate::local::{LocalServer, Request, Response};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::UnixStream,
    };

    let fixture = Fixture::new()?;
    let mut server = LocalServer::bind(fixture.reopen()?, fixture.actor.clone())?;
    let key = server.enable_agent_access()?.to_owned();
    let socket = server.socket_path().to_owned();
    let server = tokio::spawn(server.serve());
    let command = Request::RenameDocument {
        request: "rename".into(),
        workspace: fixture.workspace.clone(),
        source: SOURCE.into(),
        destination: DESTINATION.into(),
        expected_revision: fixture.revision.clone(),
    };

    for request in [
        command.clone(),
        Request::OwnerCommand {
            owner_key: key.clone(),
            command: Box::new(command.clone()),
        },
        Request::OwnerCommand {
            owner_key: key,
            command: Box::new(command),
        },
    ] {
        let mut stream = BufReader::new(UnixStream::connect(&socket).await?);
        let mut reply = String::new();
        stream.read_line(&mut reply).await?;
        assert_eq!(
            serde_json::from_str::<Response>(&reply)?,
            Response::Authenticated
        );
        let bare = matches!(&request, Request::RenameDocument { .. });
        let mut request = serde_json::to_vec(&request)?;
        request.push(b'\n');
        stream.write_all(&request).await?;
        reply.clear();
        stream.read_line(&mut reply).await?;
        if bare {
            assert_eq!(
                serde_json::from_str::<Response>(&reply)?,
                Response::Error(Error::Forbidden)
            );
            assert!(fixture.root.join(SOURCE).exists());
            continue;
        }
        // Discard the first successful reply. Recreate the source so a second
        // execution would collide instead of returning the completed result.
        if !fixture.root.join(SOURCE).exists() {
            assert_eq!(fs::read_to_string(fixture.root.join(DESTINATION))?, TEXT);
            fs::write(fixture.root.join(SOURCE), "unrelated\n")?;
            continue;
        }
        assert_eq!(
            serde_json::from_str::<Response>(&reply)?,
            Response::DocumentRenamed
        );
        assert_eq!(
            fs::read_to_string(fixture.root.join(SOURCE))?,
            "unrelated\n"
        );
    }
    server.abort();
    Ok(())
}

#[test]
fn save_and_rename_use_the_new_revision() -> anyhow::Result<()> {
    use fuzukue_server_protocol::DocumentWriteOutcome;
    let fixture = Fixture::new()?;
    let core = fixture.reopen()?;
    let saved = core.write_document(
        &fixture.actor, &fixture.workspace, SOURCE, &fixture.revision, "changed".into(),
    )?;
    let DocumentWriteOutcome::Saved { revision, concurrent_save: None } = saved else {
        panic!("unexpected save result: {saved:?}");
    };
    assert_eq!(fixture.rename(&core, "old"), Err(Error::DocumentRevisionChanged));
    core.rename_document(
        &fixture.actor, &"new".into(), &fixture.workspace, SOURCE, DESTINATION, &revision,
    )?;
    assert!(!fixture.root.join(SOURCE).exists());
    assert_eq!(fs::read_to_string(fixture.root.join(DESTINATION))?, "changed");
    Ok(())
}
