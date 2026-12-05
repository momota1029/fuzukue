use super::*;
use fuzukue_server_protocol::{preview_document_edit, DocumentEditProposal};
use std::{
    io::Write,
    process::{Command, Stdio},
};

const BASE: &str = "opening\n\nshared\n\nclosing\n";
const HUMAN: &str = "opening\n\nhuman save\n\nclosing\n";
const PROPOSED: &str = "agent opening\n\nagent shared\n\nclosing\n";
const EXTERNAL_SAVE_PATH: &str = "FUZUKUE_EDIT_FIXTURE_EXTERNAL_SAVE";

#[test]
#[ignore = "spawned by fixture tests with a private file path"]
fn external_writer() -> anyhow::Result<()> {
    let path = PathBuf::from(std::env::var_os(EXTERNAL_SAVE_PATH).unwrap());
    // Release only when the parent reaches the chosen point in the write.
    let mut signal = [0];
    io::stdin().read_exact(&mut signal)?;
    assert_eq!(signal, [1]);
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    temp.write_all(HUMAN.as_bytes())?;
    temp.persist(path)?;
    Ok(())
}

fn save_externally(path: &Path) -> anyhow::Result<()> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", "documents::tests::external_writer", "--ignored"])
        .env(EXTERNAL_SAVE_PATH, path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    child.stdin.take().unwrap().write_all(&[1])?;
    anyhow::ensure!(child.wait()?.success(), "The fixture writer failed");
    assert_eq!(fs::read_to_string(path)?, HUMAN);
    Ok(())
}

// Model the existing base_hash write mechanism on a disposable file.
// Production document RPCs do not expose this replacement.
fn check_then_replace(
    path: &Path,
    expected_revision: &str,
    text: &str,
    before_check: impl FnOnce() -> anyhow::Result<()>,
    before_replace: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<Result<(), DocumentSnapshot>> {
    static COOPERATING_WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = COOPERATING_WRITES.lock().unwrap();
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    temp.as_file()
        .set_permissions(fs::metadata(path)?.permissions())?;
    temp.write_all(text.as_bytes())?;
    before_check()?;
    let latest = read_snapshot(path)?;
    if expected_revision != latest.revision {
        return Ok(Err(latest));
    }
    before_replace()?;
    temp.persist(path)?;
    Ok(Ok(()))
}

#[test]
fn external_save_before_check_can_be_rebased_without_overwriting_human_text() -> anyhow::Result<()>
{
    let fixture = tempfile::tempdir()?;
    let path = fixture.path().join("fixture.md");
    fs::write(&path, BASE)?;
    let base = read_snapshot(&path)?;

    let latest = check_then_replace(
        &path,
        &base.revision,
        PROPOSED,
        || save_externally(&path),
        || Ok(()),
    )?
    .expect_err("The changed file must invalidate the expected revision");
    assert_eq!(latest.text, HUMAN);

    let proposal = DocumentEditProposal {
        base_revision: base.revision.clone(),
        text: PROPOSED.into(),
    };
    let preview = preview_document_edit(&base, &proposal, &latest).unwrap();
    assert_eq!(preview.text, "agent opening\n\nhuman save\n\nclosing\n");
    assert_eq!(preview.conflicts.len(), 1);
    assert_eq!(preview.conflicts[0].proposed_text, "agent ");
    assert_eq!(fs::read_to_string(&path)?, HUMAN);

    let non_overlapping = DocumentEditProposal {
        text: "agent opening\n\nshared\n\nclosing\n".into(),
        ..proposal
    };
    let retry = preview_document_edit(&base, &non_overlapping, &latest).unwrap();
    assert_eq!(retry.text, preview.text);
    assert!(retry.conflicts.is_empty());
    assert!(check_then_replace(
        &path,
        &retry.current_revision,
        &retry.text,
        || Ok(()),
        || Ok(()),
    )?
    .is_ok());
    // A transport retry with the old expected revision detects the completed
    // replacement as a changed revision and never repeats the write.
    let saved = check_then_replace(
        &path,
        &retry.current_revision,
        &retry.text,
        || Ok(()),
        || Ok(()),
    )?
    .expect_err("The prior base revision is stale after a replacement");
    assert_eq!(saved.text, retry.text);
    assert_eq!(fs::read_to_string(&path)?, retry.text);
    Ok(())
}

#[test]
fn external_save_after_final_check_is_overwritten_by_replace() -> anyhow::Result<()> {
    let fixture = tempfile::tempdir()?;
    let path = fixture.path().join("fixture.md");
    fs::write(&path, BASE)?;
    let base = read_snapshot(&path)?;

    assert!(check_then_replace(
        &path,
        &base.revision,
        PROPOSED,
        || Ok(()),
        || save_externally(&path),
    )?
    .is_ok());
    assert_eq!(fs::read_to_string(&path)?, PROPOSED);
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn read_document_uses_the_authenticated_toryo_workspace() -> anyhow::Result<()> {
    use crate::{local, CopyBackend, ProcessRunner, RequestId, Retention, RunSettings};
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    let fixture = tempfile::tempdir()?;
    let root = fixture.path().join("workspace");
    fs::create_dir(&root)?;
    assert!(Command::new("git")
        .args(["init", "--quiet", "--template="])
        .current_dir(&root)
        .status()?
        .success());
    fs::write(root.join("fixture.md"), BASE)?;
    fs::write(fixture.path().join("outside.md"), "outside")?;
    std::os::unix::fs::symlink(fixture.path().join("outside.md"), root.join("linked.md"))?;
    let core = ToryoCore::with_components(
        fixture.path().join("toryo"),
        Arc::new(CopyBackend),
        Arc::new(ProcessRunner),
        Retention::default(),
    )?;
    let actor = ActorId("fixture".into());
    let workspace = core
        .register_workspace(
            &actor,
            &RequestId("register-fixture".into()),
            &root,
            RunSettings::default(),
        )?
        .accepted;
    assert_eq!(
        core.read_document(&ActorId("other".into()), &workspace.id, "fixture.md"),
        Err(Error::Forbidden),
    );
    let mut server = local::LocalServer::bind(core, actor)?;
    let key = server.enable_agent_access()?.to_owned();
    let socket = server.socket_path().to_owned();
    let listening = tokio::spawn(server.serve());

    for (path, expected) in [
        (
            "fixture.md",
            local::Response::DocumentSnapshot(DocumentSnapshot::new(BASE.into())),
        ),
        ("missing.md", local::Response::Error(Error::NotFound)),
        ("linked.md", local::Response::Error(Error::OutsideWorkspace)),
        (
            "../outside.md",
            local::Response::Error(Error::OutsideWorkspace),
        ),
    ] {
        let mut request = serde_json::to_vec(&local::Request::Agent {
            owner_key: key.clone(),
            call: local::AgentCall::ReadDocument {
                workspace: workspace.id.clone(),
                relative_path: path.into(),
            },
        })?;
        request.push(b'\n');
        let mut stream = BufReader::new(UnixStream::connect(&socket).await?);
        let mut response = String::new();
        stream.read_line(&mut response).await?;
        assert_eq!(
            serde_json::from_str::<local::Response>(&response)?,
            local::Response::Authenticated
        );
        response.clear();
        stream.write_all(&request).await?;
        stream.read_line(&mut response).await?;
        assert_eq!(
            serde_json::from_str::<local::Response>(&response)?,
            expected
        );
    }
    listening.abort();
    Ok(())
}
