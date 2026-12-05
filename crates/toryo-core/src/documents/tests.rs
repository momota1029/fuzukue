#[cfg(any(target_os = "linux", windows))]
mod recovery;

#[cfg(unix)]
use super::*;

#[cfg(unix)]
use std::process::Command;

#[cfg(unix)]
const BASE: &str = "opening\n\nshared\n\nclosing\n";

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
