use super::super::{document_tests::fixture, Server};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::oneshot,
    task::JoinHandle,
    time::timeout,
};
use toryo_core::{local::LocalServer, ActorId, CopyBackend, ProcessRunner, ToryoCore};

const HOST: &str = "rename-fixture";
const OWNER: &str = "rename-owner";
const SOURCE: &str = "source.md";
const DESTINATION: &str = "notes/renamed.md";
const TEXT: &str = "original searchable text\n";

struct RenameFixture {
    home: tempfile::TempDir,
    root: PathBuf,
    workspace: String,
}

impl RenameFixture {
    fn new() -> Result<Self> {
        let home = tempfile::tempdir()?;
        let root = home.path().join("root");
        fs::create_dir_all(root.join("notes"))?;
        ensure!(Command::new("git")
            .args(["init", "--quiet", "--template="])
            .current_dir(&root)
            .status()?
            .success());
        fs::write(root.join(SOURCE), TEXT)?;
        let core = Self::core(home.path())?;
        let workspace = core
            .register_workspace(
                &ActorId::from(OWNER),
                &"register".into(),
                &root,
                Default::default(),
            )?
            .accepted
            .id
            .0;
        Ok(Self {
            home,
            root,
            workspace,
        })
    }

    fn core(home: &Path) -> Result<ToryoCore> {
        Ok(ToryoCore::with_components(
            home.join("toryo"),
            Arc::new(CopyBackend),
            Arc::new(ProcessRunner),
            Default::default(),
        )?)
    }

    fn serve_toryo(&self) -> Result<(PathBuf, JoinHandle<std::io::Result<()>>)> {
        let mut toryo = LocalServer::bind(Self::core(self.home.path())?, ActorId::from(OWNER))?;
        fs::write(
            self.home.path().join("owner-key"),
            toryo.enable_agent_access()?,
        )?;
        let socket = toryo.socket_path().to_owned();
        Ok((socket, tokio::spawn(toryo.serve())))
    }

    fn server(&self, socket: &Path) -> Result<Server> {
        let bridge = PathBuf::from(
            std::env::var_os("FUZUKUE_EDIT_TEST_BRIDGE")
                .context("Set FUZUKUE_EDIT_TEST_BRIDGE to the built toryo-server binary")?,
        );
        let mut server = fixture(self.home.path())?;
        server.settings = toml::from_str(&format!(
            "port = 0\n[models]\nfront = 'fixture'\n[toryo]\nhost = {HOST:?}\ndistro = 'fixture'\nuser = 'fixture'\nbridge = {:?}\nsocket = {:?}\nowner_key_file = {:?}\nproject_workspace = {:?}\nproject_model = 'fixture'\n",
            bridge, socket, self.home.path().join("owner-key"), self.workspace,
        ))?;
        Ok(server)
    }

    fn locator(&self, path: &str) -> Value {
        json!({"toryo_id": HOST, "root_id": self.workspace, "relative_path": path})
    }

    async fn register(&self, server: &Server, path: &str, parent: Option<&str>) -> Result<Value> {
        call(
            server,
            json!({
                "op": "register_document", "locator": self.locator(path),
                "display_name": path, "origin_thread_id": parent,
            }),
        )
        .await
    }
}

async fn call(server: &Server, request: Value) -> Result<Value> {
    let (client, server_stream) = tokio::io::duplex(4096);
    let (input, output) = tokio::io::split(server_stream);
    let client = async {
        let mut client = BufReader::new(client);
        client.write_all(&serde_json::to_vec(&request)?).await?;
        client.write_all(b"\n").await?;
        client.shutdown().await?;
        let mut frame = String::new();
        client.read_line(&mut frame).await?;
        Ok::<Value, anyhow::Error>(serde_json::from_str(&frame)?)
    };
    let (reply, ()) = timeout(Duration::from_secs(10), async {
        tokio::try_join!(client, server.client(input, output))
    })
    .await??;
    Ok(reply)
}

async fn read(server: &Server, id: &Value) -> Result<Value> {
    call(server, json!({"op": "read_document", "document_id": id})).await
}

async fn get(server: &Server, id: &Value) -> Result<Value> {
    call(server, json!({"op": "get_document", "document_id": id})).await
}

async fn list(server: &Server, folder: &str) -> Result<Value> {
    call(
        server,
        json!({"op": "list_files", "toryo_id": HOST, "relative_path": folder}),
    )
    .await
}

fn rename(id: &Value, operation: &str, destination: &str, revision: &Value) -> Value {
    json!({
        "op": "rename_document", "document_id": id, "operation_id": operation,
        "destination": destination, "expected_revision": revision,
    })
}

#[tokio::test]
#[ignore = "requires the built toryo-server bridge on Linux"]
async fn rename_rejections_and_success_preserve_the_document_identity() -> Result<()> {
    let fixture = RenameFixture::new()?;
    let (socket, toryo) = fixture.serve_toryo()?;
    let server = fixture.server(&socket)?;
    let parent = call(
        &server,
        json!({"op": "create_thread", "title": "Original conversation"}),
    )
    .await?;
    let parent = parent["thread"]["id"]
        .as_str()
        .context("parent ID missing")?;
    let registered = fixture.register(&server, SOURCE, Some(parent)).await?;
    let id = &registered["document"]["id"];
    let base = read(&server, id).await?;
    assert_eq!(base["snapshot"]["text"], TEXT);
    let revision = &base["snapshot"]["revision"];
    let target = json!({"type": "document", "document_id": id});
    let tab = call(
        &server,
        json!({
            "op": "open_editor_tab", "target": target, "client_request_id": "open",
        }),
    )
    .await?["tab"]
        .clone();
    assert_eq!(tab["target"], target);
    let reference = call(
        &server,
        json!({
            "op": "post_document_instruction", "document_id": id, "client_request_id": "reference",
            "route": {"type": "thread", "thread_id": parent}, "text": "Review this document",
        }),
    )
    .await?;
    assert_eq!(reference["type"], "accepted");
    let turn = server
        .store
        .active_turn(parent)?
        .context("referencing turn missing")?;

    fs::write(fixture.root.join("notes/occupied.md"), "occupied")?;
    let collision = rename(id, "collision", "notes/occupied.md", revision);
    assert_eq!(
        call(&server, collision.clone()).await?["code"],
        "document_destination_exists"
    );
    assert_eq!(
        fs::read_to_string(fixture.root.join("notes/occupied.md"))?,
        "occupied"
    );
    fs::remove_file(fixture.root.join("notes/occupied.md"))?;
    assert_eq!(
        call(&server, collision).await?["code"],
        "document_destination_exists"
    );
    let stale = rename(id, "stale", DESTINATION, &json!("stale revision"));
    assert_eq!(
        call(&server, stale).await?["code"],
        "document_revision_changed"
    );
    assert_eq!(fs::read_to_string(fixture.root.join(SOURCE))?, TEXT);
    assert!(!fixture.root.join(DESTINATION).exists());
    assert_eq!(get(&server, id).await?, registered);

    let request = rename(id, "move", DESTINATION, revision);
    let renamed = call(&server, request.clone()).await?;
    assert_eq!(
        renamed,
        json!({
            "type": "document_renamed", "document_id": id, "operation_id": "move",
            "locator": fixture.locator(DESTINATION), "display_name": "renamed.md",
        })
    );
    assert_eq!(call(&server, request).await?, renamed);
    assert_eq!(
        call(&server, rename(id, "move", "other.md", revision)).await?["code"],
        "conflict",
    );
    assert!(!fixture.root.join(SOURCE).exists());
    assert_eq!(fs::read_to_string(fixture.root.join(DESTINATION))?, TEXT);
    assert_eq!(read(&server, id).await?, base);
    let document = get(&server, id).await?;
    assert_eq!(
        document["document"]["locator"],
        fixture.locator(DESTINATION)
    );
    assert_eq!(document["document"]["display_name"], "renamed.md");
    assert_eq!(
        document["document"]["parent"],
        registered["document"]["parent"]
    );
    let referenced = server
        .store
        .turn_document(&turn)?
        .context("document reference missing")?;
    assert_eq!(referenced.id, *id);
    assert_eq!(
        serde_json::to_value(referenced.locator)?,
        fixture.locator(DESTINATION)
    );
    assert_eq!(read(&server, &json!(referenced.id)).await?, base);
    assert_eq!(
        call(&server, json!({"op": "list_editor_tabs"})).await?["tabs"],
        json!([tab])
    );

    // Resolve a filename lookup from the live folder listing, then read and save by ID.
    let listing = list(&server, "notes").await?;
    let found = listing["entries"]
        .as_array()
        .context("missing listing")?
        .iter()
        .find(|entry| entry["name"] == "renamed.md")
        .context("renamed file missing")?;
    assert_eq!(found["document_id"], *id);
    assert_eq!(
        read(&server, &found["document_id"]).await?["snapshot"]["text"],
        TEXT
    );
    let saved = call(
        &server,
        json!({
            "op": "write_document", "document_id": id, "operation_id": "save",
            "expected_revision": revision, "text": "saved after rename",
        }),
    )
    .await?;
    assert_eq!(saved["document_id"], *id);
    assert_eq!(saved["outcome"]["status"], "saved");
    assert_eq!(
        fs::read_to_string(fixture.root.join(DESTINATION))?,
        "saved after rename"
    );
    assert!(!fixture.root.join(SOURCE).exists());
    assert_eq!(
        call(
            &server,
            json!({
                "op": "close_editor_tab", "tab": tab, "client_request_id": "close"
            })
        )
        .await?["type"],
        "editor_tab_changed"
    );
    drop(server);

    let server = fixture.server(&socket)?;
    let restored = call(
        &server,
        json!({
            "op": "restore_editor_tab", "client_request_id": "restore"
        }),
    )
    .await?;
    assert_eq!(restored["tab"]["target"], target);
    assert_eq!(
        restored["tab"]["generation"].as_i64(),
        tab["generation"].as_i64().map(|n| n + 1)
    );
    assert_eq!(
        read(&server, &restored["tab"]["target"]["document_id"]).await?["snapshot"]["text"],
        "saved after rename"
    );
    toryo.abort();
    Ok(())
}

#[tokio::test]
#[ignore = "requires the built toryo-server bridge on Linux"]
async fn rename_lost_reply_replays_after_restart_without_registering_the_destination() -> Result<()>
{
    lost_reply(false).await
}

#[tokio::test]
#[ignore = "requires the built toryo-server bridge on Linux"]
async fn rename_unconfirmed_keeps_the_original_mapping_and_reservation() -> Result<()> {
    lost_reply(true).await
}

async fn lost_reply(obscure_identity: bool) -> Result<()> {
    let fixture = RenameFixture::new()?;
    let (socket, toryo) = fixture.serve_toryo()?;
    let server = fixture.server(&socket)?;
    let original = fixture.register(&server, SOURCE, None).await?;
    let id = &original["document"]["id"];
    let base = read(&server, id).await?;
    let request = rename(id, "lost", DESTINATION, &base["snapshot"]["revision"]);
    let metadata = fs::metadata(fixture.root.join(SOURCE))?;

    // Forward a real authenticated command, then hold and drop only its reply.
    let proxy_dir = tempfile::Builder::new().prefix("fz-").tempdir_in("/tmp")?;
    let proxy_path = proxy_dir.path().join("proxy");
    let proxy = UnixListener::bind(&proxy_path)?;
    let (received, reply_held) = oneshot::channel();
    let (release, discard) = oneshot::channel();
    let proxy_task = tokio::spawn(async move {
        let (mut bridge, _) = proxy.accept().await?;
        let mut toryo = BufReader::new(UnixStream::connect(socket).await?);
        let mut frame = String::new();
        toryo.read_line(&mut frame).await?;
        let greeting: Value = serde_json::from_str(&frame)?;
        ensure!(greeting["type"] == "authenticated", "expected Toryo greeting");
        eprintln!("proxy: bridge connected; Toryo authenticated");
        bridge.write_all(frame.as_bytes()).await?;
        let mut bridge = BufReader::new(bridge);
        frame.clear();
        bridge.read_line(&mut frame).await?;
        toryo.write_all(frame.as_bytes()).await?;
        let hello: Value = serde_json::from_str(&frame)?;
        ensure!(hello["op"] == "hello", "expected bridge negotiation hello");
        frame.clear();
        toryo.read_line(&mut frame).await?;
        let ack: Value = serde_json::from_str(&frame)?;
        ensure!(ack["type"] == "hello_ack", "expected Toryo hello acknowledgment");
        bridge.get_mut().write_all(frame.as_bytes()).await?;
        eprintln!("proxy: hello and acknowledgment forwarded");
        frame.clear();
        bridge.read_line(&mut frame).await?;
        toryo.write_all(frame.as_bytes()).await?;
        let command: Value = serde_json::from_str(&frame)?;
        let request_id = command["command"]["request"]
            .as_str()
            .with_context(|| format!("Toryo request ID missing in proxy frame: {command}"))?;
        frame.clear();
        toryo.read_line(&mut frame).await?;
        let reply: Value = serde_json::from_str(&frame)?;
        ensure!(
            reply["type"] == "document_renamed",
            "Toryo did not perform the move"
        );
        eprintln!("proxy: rename reply received and held");
        drop(toryo);
        received
            .send(request_id.to_owned())
            .map_err(|_| anyhow::anyhow!("rename caller ended early"))?;
        discard.await?;
        eprintln!("proxy: release received; bridge reply discarded");
        Ok::<(), anyhow::Error>(())
    });
    let via_proxy = fixture.server(&proxy_path)?;
    let sent = request.clone();
    let renaming = tokio::spawn(async move { call(&via_proxy, sent).await });
    let toryo_request = match timeout(Duration::from_secs(10), reply_held).await? {
        Ok(request) => request,
        Err(error) => {
            return Err(anyhow::anyhow!(
                "reply channel {error}; proxy: {:?}",
                proxy_task.await
            ));
        }
    };
    assert_eq!(fs::read_to_string(fixture.root.join(DESTINATION))?, TEXT);
    assert!(!fixture.root.join(SOURCE).exists());
    assert_eq!(get(&server, id).await?, original);

    // A second connection can see the moved file before the rename caller receives a reply.
    let visible = list(&server, "notes").await?;
    assert_eq!(visible["entries"][0]["relative_path"], DESTINATION);
    assert!(visible["entries"][0]["document_id"].is_null());
    assert_eq!(
        fixture.register(&server, DESTINATION, None).await?["code"],
        "document_rename_pending"
    );
    release.send(()).expect("proxy stopped early");
    proxy_task.await??;
    assert_eq!(renaming.await??["code"], "document_rename_pending");
    drop(server);
    toryo.abort();
    let _ = toryo.await;

    if obscure_identity {
        // Model a crash before Toryo committed its receipt, followed by an
        // external move and an unrelated file with identical content.
        let journal = fixture.home.path().join("toryo/state.json");
        let mut state: Value = serde_json::from_slice(&fs::read(&journal)?)?;
        let entry = &mut state["requests"][OWNER][&toryo_request];
        assert_eq!(entry["record"]["state"], "Completed");
        entry["record"]["state"] = json!("Pending");
        entry["document_rename_file"] = json!([metadata.dev(), metadata.ino()]);
        fs::write(journal, serde_json::to_vec(&state)?)?;
        fs::rename(
            fixture.root.join(DESTINATION),
            fixture.root.join("elsewhere.md"),
        )?;
        fs::write(fixture.root.join(DESTINATION), TEXT)?;
    }

    let (socket, toryo) = fixture.serve_toryo()?;
    let server = fixture.server(&socket)?;
    assert_eq!(get(&server, id).await?, original);
    assert_eq!(read(&server, id).await?["code"], "document_rename_pending");
    let outcome = call(&server, request.clone()).await?;
    if obscure_identity {
        assert_eq!(outcome["code"], "document_rename_unconfirmed");
        assert_eq!(call(&server, request).await?, outcome);
        assert_eq!(get(&server, id).await?, original);
        assert_eq!(
            read(&server, id).await?["code"],
            "document_rename_unconfirmed"
        );
        assert!(list(&server, "notes").await?["entries"][0]["document_id"].is_null());
        assert_eq!(fs::read_to_string(fixture.root.join("elsewhere.md"))?, TEXT);
    } else {
        assert_eq!(outcome["type"], "document_renamed");
        assert_eq!(outcome["document_id"], *id);
        assert_eq!(outcome["locator"], fixture.locator(DESTINATION));
        assert_eq!(
            list(&server, "notes").await?["entries"][0]["document_id"],
            *id
        );
        assert_eq!(read(&server, id).await?, base);
    }
    toryo.abort();
    Ok(())
}
