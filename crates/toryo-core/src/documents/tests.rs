#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod recovery;

#[cfg(unix)]
use super::*;

#[cfg(unix)]
use std::process::Command;

#[cfg(unix)]
const BASE: &str = "opening\n\nshared\n\nclosing\n";

#[cfg(unix)]
#[test]
fn literature_environment_reads_refuse_symlink_replacements() -> anyhow::Result<()> {
    use crate::{CopyBackend, ProcessRunner};
    use fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT;
    use std::{os::unix::fs::symlink, sync::Arc};

    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let shelf = root.join("研究 資料");
    let card = shelf.join("図書.md");
    fs::create_dir(&shelf)?;
    fs::write(&card, BASE)?;
    let outside = root.join("outside.md");
    fs::write(&outside, "synthetic outside file")?;
    symlink(&outside, shelf.join("alias.md"))?;

    let core = ToryoCore::with_components(
        root.join("toryo"), Arc::new(CopyBackend), Arc::new(ProcessRunner), Default::default(),
    )?;
    let actor = ActorId("fixture".into());
    let environment = WorkspaceId(ENVIRONMENT_DOCUMENT_ROOT.into());
    let entries = core.list_files(&actor, &environment, shelf.to_str().unwrap())?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "図書.md");
    let read = || core.read_document_range(&actor, &environment, card.to_str().unwrap(), 0, 4096, None);
    assert_eq!(read()?.text, BASE);
    fs::remove_file(&card)?;
    symlink(&outside, &card)?;
    assert!(matches!(read(), Err(Error::OutsideWorkspace)));
    assert!(open_document_file(&card).is_err());
    fs::remove_file(&card)?;
    fs::write(&card, BASE)?;
    let moved = root.join("moved");
    fs::rename(&shelf, &moved)?;
    symlink(&moved, &shelf)?;
    assert!(matches!(read(), Err(Error::OutsideWorkspace)));
    assert!(open_document_file(&card).is_err());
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

#[cfg(unix)]
#[test]
fn source_inspection_reads_ranges_and_diff_without_running_git_helpers() -> anyhow::Result<()> {
    use crate::{CopyBackend, ProcessRunner, RequestId, Retention, RunSettings};
    use source::SourceQuery;
    use std::sync::Arc;

    let fixture = tempfile::tempdir()?;
    let root = fixture.path().join("workspace");
    fs::create_dir(&root)?;
    let git = |args: &[&str]| -> anyhow::Result<()> {
        let output = git::command(&root).args(args).output()?;
        anyhow::ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        Ok(())
    };
    git(&["init", "--quiet", "--template="])?;
    fs::write(root.join(".gitattributes"), "fixture.rs filter=fixture\n")?;
    fs::write(root.join("fixture.rs"), BASE)?;
    git(&["add", "."])?;
    git(&["config", "filter.fixture.clean", "touch helper-ran; cat"])?;
    git(&["config", "filter.fixture.required", "true"])?;
    fs::write(root.join("fixture.rs"), format!("first\nchanged\n{}", "remaining\n".repeat(10_000)))?;

    let core = ToryoCore::with_components(
        fixture.path().join("toryo"),
        Arc::new(CopyBackend),
        Arc::new(ProcessRunner),
        Retention::default(),
    )?;
    let actor = ActorId("fixture".into());
    let workspace = core.register_workspace(
        &actor, &RequestId("register-fixture".into()), &root, RunSettings::default(),
    )?.accepted;

    let read = SourceQuery::Read { path: "fixture.rs".into(), start_line: 2, end_line: 2 };
    assert_eq!(
        core.inspect_source(&ActorId("other".into()), &workspace.id, read.clone()),
        Err(Error::Forbidden)
    );
    let read = serde_json::to_value(core.inspect_source(&actor, &workspace.id, read)?)?;
    assert_eq!(read["text"], "changed\n");
    assert_eq!(read["next_line"], 3);
    let diff = core.inspect_source(&actor, &workspace.id, SourceQuery::Diff { path: "fixture.rs".into() })?;
    assert!(serde_json::to_value(diff)?["text"].as_str().unwrap().contains("+changed"));
    assert!(!root.join("helper-ran").exists());
    Ok(())
}

#[cfg(unix)]
mod read_limits;
