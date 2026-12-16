use super::{document_tests::fixture, Request, Response};
use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{
    DocumentLocator, DocumentSnapshot, DocumentWriteOutcome, ENVIRONMENT_DOCUMENT_ROOT,
};
use serde_json::json;
use std::{fs, sync::Arc};
use toryo_core::{local::LocalServer, ActorId, CopyBackend, Retention, ToryoCore};

#[cfg(unix)]
struct FixtureRunner;

#[cfg(unix)]
impl toryo_core::Runner for FixtureRunner {
    fn name(&self) -> &'static str { "environment-test" }

    fn isolation(&self) -> toryo_core::IsolationCapabilities {
        toryo_core::IsolationCapabilities {
            filesystem_isolation: true,
            read_only_enforcement: true,
            credential_isolation: true,
            network_isolation: true,
            process_tree_isolation: true,
            ..Default::default()
        }
    }

    fn controls_with_network(&self, _: toryo_core::Mode) -> Option<Vec<toryo_core::ControlReport>> {
        Some(vec![])
    }

    fn run(&self, run: toryo_core::RunContext<'_>) -> toryo_core::RunOutcome {
        assert_eq!(run.command.argv, ["check-candidate"]);
        assert_eq!(fs::read_to_string(run.working_tree.join("candidate.txt")).unwrap(), "worker change");
        toryo_core::RunOutcome::Exit(0)
    }
}

#[cfg(unix)]
#[tokio::test]
async fn desk_push_resolves_a_repository_on_the_selected_environment() -> Result<()> {
    use crate::jobs::tools::{definitions, push};
    use fuzukue_server_protocol::{PermissionMode, negotiation::{Hello, INTEGRATION_QUEUE}};
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir()?;
    let bridge = home.path().join("fixture-bridge");
    let hello = Hello::local(&[INTEGRATION_QUEUE]);
    let ack = hello.negotiate(&hello).unwrap();
    fs::write(&bridge, format!(r#"#!/usr/bin/env python3
import json
def reply(kind, value):
    print(json.dumps(dict(type=kind, value=value)), flush=True)
print('{}', flush=True)
assert json.loads(input())['op'] == 'hello'
print('{}', flush=True)
request = json.loads(input())
if request['op'] == 'agent':
    assert request['call']['op'] == 'open_directory'
    path = request['call']['path']
    assert path in ('/checkout', '/other')
    reply('workspace_info', dict(id='workspace-' + path[1:]))
else:
    assert request['op'] == 'owner_command' and request['command']['op'] == 'push'
    push = request['command']['push']
    if push['workspace'] in ('workspace-checkout', 'workspace-other', 'workspace-legacy'):
        reply('push_outcome', dict(request_id=push['request_id'], status='pushed',
              remote_ref='refs/heads/main', commit=push['commit']))
    else:
        reply('error', 'NotFound')
"#, json!({"type":"authenticated", "hello":hello}), json!({"type":"hello_ack","value":ack})))?;
    fs::set_permissions(&bridge, fs::Permissions::from_mode(0o700))?;
    let route = |host: &str, project: &str| format!(
        "[[toryo]]\nhost = {host:?}\ndistro = 'fixture'\nuser = 'fixture'\nbridge = {bridge:?}\nsocket = '/fixture'\nowner_key_file = 'owner-key'\nproject_model = 'fixture'\nwritable = true\n{project}\n"
    );
    fs::write(home.path().join("owner-key"), "fixture-key")?;
    fs::write(home.path().join("config.toml"), format!(
        "default_workspace = 'developer'\n[models]\nfront = 'fixture'\n{}{}{}",
        route("developer", ""), route("legacy", "project_workspace = 'workspace-legacy'"),
        route("stale", "project_workspace = 'workspace-gone'"),
    ))?;
    let mut server = fixture(home.path())?;
    server.settings = crate::settings::Settings::load_with_routes(home.path(), None)?;
    let thread = server.store.create("Push")?.id;
    server.store.set_permission_mode(&thread, PermissionMode::AllowAll)?;
    server.store.admit(&thread, "request", "Push")?;
    let turn = server.store.active_turn(&thread)?.unwrap();
    let mut args = json!({"remote":"origin", "branch":"main", "commit":"a".repeat(40)});
    for explicit in [false, true] {
        if explicit { args["workspace"] = json!("developer"); }
        let error = push(&server, &turn, args.clone()).await.unwrap_err().to_string();
        assert!(error.contains("developer") && error.contains("working_directory"), "{error}");
    }
    let tool = definitions().into_iter().find(|tool| tool["name"] == "push").unwrap();
    assert_eq!(tool["inputSchema"]["properties"]["working_directory"]["type"], "string");
    args["working_directory"] = json!("relative");
    assert!(push(&server, &turn, args.clone()).await.unwrap_err().to_string().contains("absolute"));
    args["working_directory"] = json!("/checkout");
    let receipt = push(&server, &turn, args.clone()).await?;
    assert_eq!(receipt["status"], "pushed");
    args.as_object_mut().unwrap().remove("workspace");
    assert_eq!(push(&server, &turn, args.clone()).await?, receipt);
    args["working_directory"] = json!("/other");
    assert_ne!(push(&server, &turn, args.clone()).await?["request_id"], receipt["request_id"]);
    args.as_object_mut().unwrap().remove("working_directory");
    args["workspace"] = json!("legacy");
    assert_eq!(push(&server, &turn, args.clone()).await?["status"], "pushed");
    args["workspace"] = json!("stale");
    let error = push(&server, &turn, args).await.unwrap_err().to_string();
    assert!(error.contains("workspace-gone") && error.contains("stale"), "{error}");
    Ok(())
}

#[tokio::test]
async fn environment_paths_work_without_a_registered_project() -> Result<()> {
    let fixture_dir = tempfile::tempdir()?;
    let canonical_root = fixture_dir.path().canonicalize()?;
    let root = canonical_root.as_path();
    let management = root.join("toryo");
    let project = root.join("arbitrary folder");
    fs::create_dir(&project)?;
    fs::write(project.join("source.txt"), "original")?;
    let paper = project.join("paper.tex");
    let original_tex = "\\begin{document}\n\\[a^2 + b^2 = c^2\\]\n\\end{document}\n";
    let edited_tex = original_tex.replace("a^2 + b^2 = c^2", "x^2 + y^2 = z^2");
    fs::write(&paper, original_tex)?;

    #[cfg(unix)]
    let core = {
        use std::os::unix::fs::PermissionsExt;
        let executable = root.join("codex-fixture");
        fs::write(&executable, include_str!("../../../toryo-core/tests/lifecycle/codex_fixture.py"))?;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
        ToryoCore::with_codex_adapter(
            &management, Arc::new(CopyBackend), Arc::new(FixtureRunner), Retention::default(),
            toryo_core::CodexAdapter::new(executable),
        )?
    };
    #[cfg(windows)]
    let core = ToryoCore::with_components(
        &management, Arc::new(CopyBackend), Arc::new(toryo_core::ProcessRunner), Retention::default(),
    )?;
    let mut toryo = LocalServer::bind(core, ActorId("fixture".into()))?;
    fs::write(root.join("owner-key"), toryo.enable_agent_access()?)?;
    #[cfg(windows)]
    let endpoint = {
        toryo.publish_endpoint(&management)?;
        &management
    };
    #[cfg(unix)]
    let endpoint = toryo.socket_path().to_owned();
    let endpoints = root.join("endpoints.toml");
    fs::write(&endpoints, format!(
        "[[toryo]]\nhost = 'fixture-os'\nowner_key_file = 'owner-key'\nproject_model = 'ordinary'\nwritable = true\n[toryo.connection]\nkind = 'this_pc'\nendpoint = {:?}\n",
        endpoint.to_str().context("UTF-8 socket path")?,
    ))?;

    let open_server = |name| -> Result<_> {
        let home = root.join(name);
        fs::create_dir(&home)?;
        fs::write(home.join("config.toml"), "[models]\nfront = 'fixture'\n")?;
        let mut server = fixture(&home)?;
        server.settings = crate::settings::Settings::load_with_routes(&home, Some(&endpoints))?;
        Ok(server)
    };
    let server = open_server("server-one")?;
    let serving = tokio::spawn(toryo.serve());
    let Response::DocumentRoots { roots } = server.document_request(Request::ListEnvironments).await
        else { anyhow::bail!("Environment discovery failed"); };
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].toryo_id, "fixture-os");
    assert_eq!(roots[0].root_id, ENVIRONMENT_DOCUMENT_ROOT);
    assert!(server.settings.workspace(None)?.project_workspace.is_empty());

    let absolute = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    let list = Request::ListEnvironmentFiles { toryo_id: "fixture-os".into(), path: absolute(&project) };
    let Response::FileEntries { entries, .. } = server.document_request(list.clone()).await
        else { anyhow::bail!("Could not open the unregistered folder"); };
    let id = entries.iter().find(|entry| entry.name == "source.txt")
        .and_then(|entry| entry.document_id.clone()).context("Missing source document")?;
    let folder = fuzukue_server_protocol::ReferenceFolder { toryo_id: "fixture-os".into(), path: absolute(&project) };
    let create = |dir: &str, name: &str| Request::CreateFile {
        toryo_id: folder.toryo_id.clone(), reference: Some(folder.id()), dir: dir.into(), name: name.into(),
    };
    assert!(matches!(server.document_request(create("", "unregistered")).await,
        Response::Error { code, .. } if code == "forbidden"));
    server.store.add_reference_folder(&folder)?;
    fs::create_dir(project.join("notes"))?;
    for (dir, name) in [("..", "file"), ("/tmp", "file"), ("", "../file"), ("", r"a\b"), ("", "C:x")] {
        assert!(matches!(server.document_request(create(dir, name)).await, Response::Error { code, .. } if code == "invalid_name"));
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root, project.join("external"))?;
        assert!(matches!(server.document_request(create("external", "escaped")).await, Response::Error { .. }));
        assert!(!root.join("escaped").exists());
    }
    let created = server.document_request(create("notes", "日本語.rs")).await;
    let Response::FileCreated { document: Some(created) } = created else {
        anyhow::bail!("Could not create a file through Toryo: {created:?}");
    };
    assert!(matches!(server.document_request(Request::ReadDocument { document_id: created.id }).await,
        Response::DocumentRead { snapshot, .. } if snapshot.text.is_empty()));
    assert!(matches!(server.document_request(create("", "source.txt")).await,
        Response::Error { code, .. } if code == "already_exists"));
    assert_eq!(fs::read_to_string(project.join("source.txt"))?, "original");
    let original = DocumentSnapshot::new("original".into());
    assert!(matches!(server.document_request(Request::ReadDocument { document_id: id.clone() }).await,
        Response::DocumentRead { snapshot, .. } if snapshot == original));
    let desk = crate::desk::source::call(&server, "workspace_read", json!({"path":absolute(&project.join("source.txt"))})).await?;
    assert_eq!(desk["text"], "original");
    let search = crate::desk::source::call(&server, "workspace_search", json!({
        "working_directory":absolute(&project), "query":"original",
    })).await?;
    assert!(search["text"].as_str().is_some_and(|text| text.contains("source.txt:1:original")));

    let entry = entries.iter().find(|entry| entry.name == "paper.tex").context("Missing TeX file")?;
    let document_id = entry.document_id.clone().context("Missing TeX document ID")?;
    assert!(fuzukue_server_protocol::is_environment_path(&entry.relative_path));
    let single_file = server.document_request(Request::ListEnvironmentFiles {
        toryo_id: "fixture-os".into(), path: entry.relative_path.clone(),
    }).await;
    assert!(matches!(single_file, Response::FileEntries { entries, .. }
        if entries.as_slice() == std::slice::from_ref(entry)));
    let Response::DocumentRead { snapshot, .. } = server.document_request(Request::ReadDocument {
        document_id: document_id.clone(),
    }).await else { anyhow::bail!("Could not read the environment TeX document"); };
    assert_eq!(snapshot.text, original_tex);
    let write = Request::WriteDocument {
        document_id: document_id.clone(), operation_id: "save-tex".into(),
        expected_revision: snapshot.revision, text: edited_tex.clone(),
    };
    let receipt = server.document_request(write.clone()).await;
    let edited_revision = DocumentSnapshot::new(edited_tex.clone()).revision;
    assert!(matches!(&receipt, Response::DocumentWrite {
        document_id: id, operation_id, outcome: DocumentWriteOutcome::Saved { revision, concurrent_save: None },
    } if id == &document_id && operation_id == "save-tex" && revision == &edited_revision), "{receipt:?}");
    assert_eq!(fs::read_to_string(&paper)?, edited_tex);
    assert!(matches!(server.document_request(write).await, Response::DocumentWrite {
        outcome: DocumentWriteOutcome::RevisionChanged { current_revision, latest: Some(_) }, ..
    } if current_revision == edited_revision));

    // The Mac editor uses absolute environment paths. Preserve the document
    // ID across a rename, including a replay after losing the first reply.
    #[cfg(unix)]
    {
        let moved = std::path::Path::new(&entry.relative_path).with_file_name("改訂版.tex");
        let rename = Request::RenameDocument {
            document_id: document_id.clone(), operation_id: "rename-tex".into(),
            destination: absolute(&moved), expected_revision: edited_revision.clone(),
        };
        for _ in 0..2 {
            let receipt = server.document_request(rename.clone()).await;
            assert!(matches!(&receipt, Response::DocumentRenamed {
                document_id: id, locator, ..
            } if id == &document_id && locator.relative_path == absolute(&moved)), "{receipt:?}");
        }
        assert!(!paper.exists());
        assert_eq!(fs::read_to_string(&moved)?, edited_tex);
        assert!(matches!(server.document_request(Request::ReadDocument {
            document_id: document_id.clone(),
        }).await, Response::DocumentRead { snapshot, .. } if snapshot.revision == edited_revision));
    }

    // Opt-in probe of the checkout specified by the operator. It only reads Cargo.toml.
    if let Some(path) = std::env::var_os("FUZUKUE_TEST_ENVIRONMENT_DIRECTORY") {
        let path = std::path::PathBuf::from(path).join("Cargo.toml");
        let file = server.document_request(Request::ListEnvironmentFiles {
            toryo_id: "fixture-os".into(), path: absolute(&path),
        }).await;
        assert!(matches!(file, Response::FileEntries { entries, .. }
            if entries.len() == 1 && entries[0].document_id.is_some()));
        let read = crate::desk::source::call(&server, "workspace_read", json!({"path":absolute(&path)})).await?;
        assert!(read["text"].as_str().is_some_and(|text| text.contains("[workspace]")));
    }

    #[cfg(windows)]
    {
        use std::process::Command;
        let repository = root.join("long paths");
        let run_git = |args: &[&str]| -> Result<()> {
            let output = Command::new("git").args(args).current_dir(&repository).output()?;
            ensure!(output.status.success(), "Git fixture: {}", String::from_utf8_lossy(&output.stderr));
            Ok(())
        };
        fs::create_dir(&repository)?;
        run_git(&["init", "--quiet", "--template="])?;
        run_git(&["config", "--local", "core.longpaths", "false"])?;
        let long = repository.join("a".repeat(120)).join("b".repeat(120)).join("source.txt");
        fs::create_dir_all(long.parent().unwrap())?;
        fs::write(&long, "long-path-probe\n")?;
        let search = crate::desk::source::call(&server, "workspace_search", json!({
            "working_directory":absolute(&repository), "query":"long-path-probe",
        })).await?;
        assert!(search["text"].as_str().is_some_and(|text| text.contains("source.txt:1:long-path-probe")));
    }

    let new_file = project.join("created.txt");
    let locator = DocumentLocator {
        toryo_id: "fixture-os".into(), root_id: ENVIRONMENT_DOCUMENT_ROOT.into(),
        relative_path: absolute(&new_file),
    };
    let Response::Document { document } = server.dispatch(Request::RegisterDocument {
        locator, display_name: "created.txt".into(), origin_thread_id: None,
    })? else { anyhow::bail!("Could not register the new document"); };
    let save = Request::WriteDocument {
        document_id: document.id.clone(), operation_id: "create".into(),
        expected_revision: DocumentSnapshot::new(String::new()).revision, text: "new document".into(),
    };
    assert!(matches!(server.document_request(save.clone()).await,
        Response::DocumentWrite { outcome: DocumentWriteOutcome::Saved { .. }, .. }));
    assert_eq!(fs::read_to_string(&new_file)?, "new document");
    assert!(matches!(server.document_request(save).await,
        Response::DocumentWrite { outcome: DocumentWriteOutcome::RevisionChanged { .. }, .. }));

    #[cfg(unix)]
    {
        let thread = server.store.create("Temporary conversation")?;
        server.store.admit(&thread.id, "request", "Use the folder")?;
        let queued = crate::jobs::tools::call(&server, &thread.id, "delegate", json!({
            "workspace":"fixture-os", "working_directory":absolute(&project), "instruction":"check environment fixture",
        }), None)?;
        let job = server.store.active_workers()?.pop().context("Missing queued job")?;
        assert_eq!(queued["job_id"], job.id);
        let (_shutting_down, pause) = tokio::sync::watch::channel(false);
        tokio::time::timeout(std::time::Duration::from_secs(30), crate::jobs::run_worker(&server, &job, pause)).await??;
        assert_eq!(serde_json::to_value(server.store.worker_status(&thread.id, Some(&job.id))?)?[0]["status"], "completed",
            "{}", serde_json::to_string(&server.store.events_after(&thread.id, 0)?)?);
        assert_eq!(fs::read_to_string(project.join("source.txt"))?, "original");
        assert!(!project.join("candidate.txt").exists());
    }

    // Delete a chat from the application database and move to a fresh application home.
    let disposable = server.store.create("Chat to delete")?;
    let connection = rusqlite::Connection::open(server.home.join("conversations.sqlite3"))?;
    connection.execute("DELETE FROM threads WHERE id = ?1", [&disposable.id])?;
    ensure!(server.store.get(&disposable.id)?.is_none());

    // Import a route added by an older client. It remains a usable alias in the new home.
    fs::write(server.home.join("development-environments.json"), serde_json::to_vec(&json!([{
        "name":"legacy-alias", "model":"ordinary", "project":"workspace-legacy",
        "owner_key_file":"../owner-key", "connection":{"kind":"this_pc", "endpoint":endpoint},
    }]))?)?;
    crate::settings::Settings::load_with_routes(&server.home, Some(&endpoints))?;
    let moved = open_server("server-two")?;
    assert_eq!(moved.settings.workspace(Some("legacy-alias"))?.project_workspace, "workspace-legacy");
    for instance in [&server, &moved] {
        assert!(matches!(instance.document_request(Request::ListEnvironments).await,
            Response::DocumentRoots { roots: current } if current == roots));
        assert!(matches!(instance.document_request(list.clone()).await, Response::FileEntries { .. }));
    }

    serving.abort();
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn literature_environment_listing_and_reads_stay_on_the_owning_host() -> Result<()> {
    use std::{os::unix::fs::symlink, path::Path};

    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let shelf = root.join("研究 資料");
    let card_dir = shelf.join("Lantern/pool/claims");
    let generation = "a".repeat(32);
    let detail_dir = shelf.join(format!("Lantern.literature-{generation}/0"));
    fs::create_dir_all(&detail_dir)?;
    fs::create_dir_all(&card_dir)?;
    let index = shelf.join("Lantern.fuzukue-literature.json");
    let detail = detail_dir.join("0.json");
    let card = card_dir.join("図書.md");
    let index_text = json!({
        "format":"fuzukue-literature", "version":1, "generation":generation, "title":"Lantern",
        "entries":[{"id":"reader","kind":"claim","title":"Reader","class":"gap"}],
    }).to_string();
    let detail_text = json!({
        "id":"reader","kind":"claim","card":"pool/claims/図書.md","body":"雨の日",
        "groups":{"supports":[],"against":[],"null":[],"context":[]},
    }).to_string();
    fs::write(&index, &index_text)?;
    fs::write(&detail, &detail_text)?;
    fs::write(&card, "雨の日")?;
    let outside = root.join("outside.md");
    fs::write(&outside, "synthetic outside file")?;
    symlink(&outside, shelf.join("Alias.fuzukue-literature.json"))?;

    let mut toryo = LocalServer::bind(
        ToryoCore::with_components(root.join("toryo"), Arc::new(CopyBackend),
            Arc::new(toryo_core::ProcessRunner), Retention::default())?,
        ActorId("fixture".into()),
    ).context("Bind the synthetic Toryo command socket")?;
    fs::write(root.join("owner-key"), toryo.enable_agent_access()?)?;
    let endpoints = root.join("endpoints.toml");
    fs::write(&endpoints, format!(
        "[[toryo]]\nhost = 'fixture-mac'\nowner_key_file = 'owner-key'\nproject_model = 'ordinary'\n[toryo.connection]\nkind = 'this_pc'\nendpoint = {:?}\n",
        toryo.socket_path().to_str().context("UTF-8 socket")?,
    ))?;
    let home = root.join("app");
    fs::create_dir(&home)?;
    fs::write(home.join("config.toml"), "[models]\nfront = 'fixture'\n")?;
    let mut server = super::document_tests::fixture(&home)?;
    server.settings = crate::settings::Settings::load_with_routes(&home, Some(&endpoints))?;
    let serving = tokio::spawn(toryo.serve());

    let list = |path: &Path| Request::ListEnvironmentFiles {
        toryo_id: "fixture-mac".into(), path: path.to_str().unwrap().into(),
    };
    let Response::FileEntries { entries, .. } = server.document_request(list(&shelf)).await
        else { anyhow::bail!("Could not list the environment folder"); };
    assert!(!entries.iter().any(|entry| entry.name.starts_with("Alias")));
    let index_entry = entries.iter().find(|entry| entry.relative_path == index.to_str().unwrap())
        .context("Manifest missing from Files")?;
    let get = |id: String| server.dispatch(Request::GetDocument { document_id: id });
    let Response::Document { document: index_doc } = get(index_entry.document_id.clone().unwrap())?
        else { anyhow::bail!("Could not open the manifest document"); };
    let mut documents = vec![(index_doc, index_text)];
    for (path, content) in [(&detail, detail_text), (&card, "雨の日".into())] {
        let Response::FileEntries { entries, .. } = server.document_request(list(path)).await
            else { anyhow::bail!("Could not resolve literature reference"); };
        let [entry] = entries.as_slice() else { anyhow::bail!("Expected one exact file"); };
        let Response::Document { document } = get(entry.document_id.clone().unwrap())?
            else { anyhow::bail!("Missing registered reference"); };
        assert_eq!(document.locator.relative_path, path.to_str().unwrap());
        documents.push((document, content));
    }
    for (document, text) in &documents {
        assert_eq!(document.locator.toryo_id, "fixture-mac");
        assert_eq!(document.locator.root_id, ENVIRONMENT_DOCUMENT_ROOT);
        assert!(matches!(server.document_request(Request::ReadDocumentRange {
            document_id: document.id.clone(), expected_locator: Some(document.locator.clone()),
            offset: 0, length: 4096, revision: None,
        }).await, Response::DocumentRangeRead { chunk, .. } if &chunk.text == text));
    }
    let (card_doc, _) = documents.last().unwrap();
    let range = |locator| Request::ReadDocumentRange {
        document_id: card_doc.id.clone(), expected_locator: Some(locator),
        offset: 0, length: 4096, revision: None,
    };
    let mut wrong_host = card_doc.locator.clone();
    wrong_host.toryo_id = "other-mac".into();
    assert!(matches!(server.document_request(range(wrong_host)).await,
        Response::Error { code, .. } if code == "document_moved"));
    fs::rename(&card_dir, root.join("moved-claims"))?;
    symlink(root.join("moved-claims"), &card_dir)?;
    assert!(matches!(server.document_request(list(&card)).await, Response::Error { .. }));
    assert!(matches!(server.document_request(range(card_doc.locator.clone())).await,
        Response::Error { code, .. } if code == "forbidden"));
    serving.abort();
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn directory_review_waits_for_the_owner_and_resumes_the_same_job() -> Result<()> {
    use fuzukue_server_protocol::PermissionMode::*;
    check_directory_review(Confirm, Review::Decide(false)).await?;
    check_directory_review(Confirm, Review::Decide(true)).await?;
    check_directory_review(Auto, Review::Decide(false)).await?;
    check_directory_review(AcceptEdits, Review::Decide(true)).await
}

#[cfg(unix)]
#[tokio::test]
async fn directory_review_only_auto_approves_in_live_allow_all_mode() -> Result<()> {
    use fuzukue_server_protocol::PermissionMode::*;
    check_directory_review(AllowAll, Review::Automatic).await?;
    check_directory_review(Confirm, Review::SwitchTo(AllowAll)).await?;
    check_directory_review(AcceptEdits, Review::SwitchTo(Plan)).await
}

#[cfg(unix)]
enum Review {
    Decide(bool),
    SwitchTo(fuzukue_server_protocol::PermissionMode),
    Automatic,
}

#[cfg(unix)]
async fn check_directory_review(mode: fuzukue_server_protocol::PermissionMode, review: Review) -> Result<()> {
    directory_review_fixture(Arc::new(FixtureRunner), true, mode, review).await
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn offline_allow_all_runs_a_fresh_directory_job_without_owner_consent() -> Result<()> {
    struct OfflineMac;
    impl toryo_core::Runner for OfflineMac {
        fn name(&self) -> &'static str { "macos-seatbelt" }

        fn isolation(&self) -> toryo_core::IsolationCapabilities {
            toryo_core::IsolationCapabilities {
                read_only_enforcement: true, network_isolation: true,
                process_group_termination: true, ..Default::default()
            }
        }

        fn run(&self, _: toryo_core::RunContext<'_>) -> toryo_core::RunOutcome {
            panic!("Only the fixture agent should run");
        }
    }
    directory_review_fixture(Arc::new(OfflineMac), false, fuzukue_server_protocol::PermissionMode::AllowAll, Review::Automatic).await
}

#[cfg(unix)]
async fn directory_review_fixture(runner: Arc<dyn toryo_core::Runner>, network: bool, mode: fuzukue_server_protocol::PermissionMode, review: Review) -> Result<()> {
    use crate::store::Action;
    use fuzukue_server_protocol::{EventBody, PermissionMode, PromptKind};
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let project = home.join("new folder");
    fs::create_dir(&project)?;
    fs::write(project.join("source.txt"), "original")?;
    let executable = home.join("codex-fixture");
    fs::write(&executable, include_str!("../../../toryo-core/tests/lifecycle/codex_fixture.py"))?;
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
    let core = ToryoCore::with_codex_adapter(
        home.join("toryo"), Arc::new(CopyBackend), runner, Retention::default(),
        toryo_core::CodexAdapter::new(executable),
    )?;
    let actor = ActorId("fixture".into());
    let mut toryo = LocalServer::bind(core.clone(), actor.clone())?;
    fs::write(home.join("owner-key"), toryo.enable_agent_access()?)?;
    fs::write(home.join("config.toml"), format!(
        "[models]\nfront = 'fixture'\n[[toryo]]\nhost = 'developer'\nowner_key_file = 'owner-key'\nproject_workspace = 'workspace-default'\nproject_model = 'ordinary'\nwritable = true\nallow_network = {network}\n[toryo.connection]\nkind = 'this_pc'\nendpoint = {:?}\n",
        toryo.socket_path().to_str().unwrap(),
    ))?;
    let mut server = fixture(home)?;
    server.settings = crate::settings::Settings::load_with_routes(home, None)?;
    let serving = tokio::spawn(toryo.serve());
    if !network {
        let thread = server.store.create_with_permission("Local", PermissionMode::AllowAll)?.id;
        server.store.admit(&thread, "fresh", "Use the folder")?;
        crate::jobs::tools::call(&server, &thread, "delegate", json!({
            "workspace":"developer", "working_directory":project, "instruction":"check environment fixture",
        }), None)?;
        let job = server.store.active_workers()?.pop().unwrap();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        tokio::time::timeout(Duration::from_secs(30), crate::jobs::run_worker(&server, &job, rx)).await??;
        let events = server.store.get(&thread)?.unwrap().events;
        assert!(!events.iter().any(|e| matches!(&e.body,
            EventBody::WorkerPrompt { prompt_id, .. } if prompt_id.starts_with("directory-"))));
        assert_eq!(events.iter().filter(|e| matches!(&e.body, EventBody::AutoApproved { text, .. }
            if text.contains(&job.id) && text.contains("new folder") && text.contains("macos-seatbelt"))).count(), 1);
        for expected in ["running", "completed"] {
            assert!(events.iter().any(|e| matches!(&e.body, EventBody::WorkerStatus { status, .. }
                if status == expected)), "{events:?}");
        }
        assert!(!project.join("candidate.txt").exists());
        let ws = core.list_workspaces(&actor, toryo_core::PageArgs {
            after: None, limit: 10.try_into()?,
        })?.items.pop().unwrap();
        for mode in [toryo_core::Mode::Writable, toryo_core::Mode::ReadOnly] {
            assert!(!core.workspace_execution(&actor, &ws.id, mode)?.approved);
        }
        serving.abort();
        return Ok(());
    }
    let thread = server.store.create_with_permission("Folder review", mode)?.id;
    server.store.admit(&thread, "request", "Use the folder")?;
    let queued = crate::jobs::tools::call(&server, &thread, "delegate", json!({
        "workspace":"developer", "working_directory":project, "instruction":"check environment fixture",
    }), None)?;
    let turn = server.store.active_turn(&thread)?.unwrap();
    server.store.checkpoint(&turn, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
    let job = server.store.active_workers()?.pop().unwrap();
    assert_eq!(queued["job_id"], job.id);
    let automatic = matches!(review, Review::Automatic | Review::SwitchTo(PermissionMode::AllowAll));
    let approved = automatic || matches!(review, Review::Decide(true));
    if !matches!(review, Review::Automatic) {
        let (pause, rx) = tokio::sync::watch::channel(false);
        let run = crate::jobs::run_worker(&server, &job, rx);
        let wait_for_card = async {
            loop {
                if let Some(card) = server.store.pending_directory_card(&job.id)? {
                    pause.send(true)?;
                    return Ok::<_, anyhow::Error>(card);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let ((), card) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::try_join!(run, wait_for_card)
        }).await??;
        let workspace = core.list_workspaces(&actor, toryo_core::PageArgs {
            after: None, limit: 10.try_into()?,
        })?.items.pop().unwrap();
        assert_eq!(workspace.state, toryo_core::WorkspaceState::Closed);
        assert!(server.store.active_workers()?[0].remote.is_none());
        assert!(server.store.get(&thread)?.unwrap().events.iter().any(|e| matches!(
            &e.body, EventBody::WorkerPrompt { kind: PromptKind::Approval, text, .. }
            if text.contains("new folder") && text.contains("Writable")
                && text.contains("IP") && text.contains(&workspace.id.0)
        )));
        let action = match review {
            Review::Decide(approve) => server.store.approve(&thread, &card, approve)?,
            Review::SwitchTo(mode) => server.store.set_permission_mode(&thread, mode)?,
            Review::Automatic => unreachable!(),
        };
        assert!(matches!(action, Action::Accepted(_)));
        assert_eq!(server.store.approve(&thread, &card, true)?, Action::Conflict);
    }
    let (_tx, rx) = tokio::sync::watch::channel(false);
    tokio::time::timeout(Duration::from_secs(30), crate::jobs::run_worker(&server, &job, rx)).await??;
    let status = serde_json::to_value(server.store.worker_status(&thread, Some(&job.id))?)?;
    assert_eq!(status[0]["status"], if approved { "completed" } else { "cancelled" }, "{status}");
    assert!(server.store.pending_directory_card(&job.id)?.is_none());
    let workspace = core.list_workspaces(&actor, toryo_core::PageArgs {
        after: None, limit: 10.try_into()?,
    })?.items.pop().unwrap();
    let events = server.store.get(&thread)?.unwrap().events;
    if mode == PermissionMode::AllowAll {
        assert!(!events.iter().any(|e| matches!(&e.body, EventBody::WorkerPrompt { .. })));
    }
    let approvals: Vec<_> = events.iter().filter_map(|e| match &e.body {
        EventBody::AutoApproved { prompt_id: Some(id), text } if id.starts_with("directory-") => Some((id, text)),
        _ => None,
    }).collect();
    assert_eq!(approvals.len(), usize::from(automatic));
    if let Some((id, text)) = approvals.first() {
        assert!(id.starts_with("directory-Writable-"));
        assert!(text.contains("new folder") && text.contains(&workspace.id.0) && text.contains("IP"));
    }
    assert_eq!(core.workspace_execution(&actor, &workspace.id, toryo_core::Mode::Writable)?.approved, approved);
    assert!(!core.workspace_execution(&actor, &workspace.id, toryo_core::Mode::ReadOnly)?.approved);
    if approved {
        // The owner grant survives a thread mode change and reopening the folder.
        let next = if automatic { PermissionMode::Confirm } else { PermissionMode::Auto };
        assert!(matches!(server.store.set_permission_mode(&thread, next)?, Action::Accepted(_)));
        core.close_workspace(&actor, &"close".into(), &workspace.id)?;
        let reopen = || core.open_directory(&actor, &project, true, None);
        assert_eq!(reopen()?.id, workspace.id);
        core.close_workspace(&actor, &"close-again".into(), &workspace.id)?;
        core.revoke_execution_approvals(&actor, &workspace.id)?;
        assert_eq!(reopen(), Err(toryo_core::Error::WorkspaceApprovalRequired(workspace.id)));
    }
    serving.abort();
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn integration_preflight_and_retry_reuse_the_saved_folder_result() -> Result<()> {
    use crate::jobs::{run_worker, tools::call};
    use fuzukue_server_protocol::{EventBody, PermissionMode};
    use std::{os::unix::fs::PermissionsExt, time::Duration};

    let home = tempfile::tempdir()?;
    let root = home.path();
    let executable = root.join("codex-fixture");
    fs::write(&executable, include_str!("../../../toryo-core/tests/lifecycle/codex_fixture.py"))?;
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
    let core = ToryoCore::with_codex_adapter(
        root.join("toryo"), Arc::new(CopyBackend), Arc::new(FixtureRunner), Retention::default(),
        toryo_core::CodexAdapter::new(executable),
    )?;
    let mut toryo = LocalServer::bind(core, ActorId("fixture".into()))?;
    fs::write(root.join("owner-key"), toryo.enable_agent_access()?)?;
    fs::write(root.join("config.toml"), format!(
        "[models]\nfront = 'fixture'\n[[toryo]]\nhost = 'developer'\nowner_key_file = 'owner-key'\nproject_model = 'ordinary'\nauto_resolve_conflicts = false\nwritable = true\n[toryo.connection]\nkind = 'this_pc'\nendpoint = {:?}\n",
        toryo.socket_path().to_str().unwrap(),
    ))?;
    let mut server = fixture(root)?;
    server.settings = crate::settings::Settings::load_with_routes(root, None)?;
    let serving = tokio::spawn(toryo.serve());
    let test = json!({"argv":["check-candidate"],"timeout_ms":10000});
    for scenario in ["supplied", "configured", "no-default", "legacy", "rebase"] {
        let project = root.join(scenario);
        fs::create_dir(&project)?;
        let git = |args: &[&str]| -> Result<String> {
            let out = std::process::Command::new("git").current_dir(&project).args(args).output()?;
            ensure!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            Ok(String::from_utf8(out.stdout)?.trim().to_owned())
        };
        git(&["init", "-q", "-b", "main"])?;
        git(&["config", "user.name", "Fixture"])?;
        git(&["config", "user.email", "fixture@example.test"])?;
        fs::write(project.join("source.txt"), "original")?;
        git(&["add", "source.txt"])?;
        git(&["commit", "-qm", "base"])?;
        let initial = git(&["rev-parse", "main"])?;
        let thread = server.store.create(scenario)?.id;
        server.store.set_permission_mode(&thread, PermissionMode::AllowAll)?;
        server.store.admit(&thread, "request", "Use the folder")?;
        let mut args = json!({"workspace":"developer", "working_directory":project,
            "instruction":"check environment fixture"});
        if matches!(scenario, "supplied" | "configured") {
            // No default project. An interrupted, unrelated detached checkout
            // still has a directory and a locked registration, but no .git.
            let stale = format!("../{scenario}-detached");
            git(&["worktree", "add", "-q", "--detach", "--lock", &stale])?;
            fs::remove_file(project.join(&stale).join(".git"))?;
            args["test"] = test.clone();
        }
        if scenario == "configured" {
            // Clean main may stay checked out. A real local edit must still
            // trigger early guidance and block the tested candidate.
            fs::write(project.join("source.txt"), "staged edit")?;
            git(&["add", "source.txt"])?;
            fs::write(project.join("source.txt"), "original")?;
        }
        let id = call(&server, &thread, "delegate", args, None)?["job_id"].clone();
        let dependent = if scenario == "no-default" {
            let child = call(&server, &thread, "delegate", json!({
                "workspace":"developer", "working_directory":project,
                "instruction":"check promoted fixture", "after":[id],
            }), None)?;
            assert_eq!(child["job"]["status"], "waiting_dependency");
            Some(child["job_id"].clone())
        } else {
            None
        };
        let status = || call(&server, &thread, "job_status", json!({"job_id":id}), None);
        let run = || async {
            let job = server.store.active_workers()?.pop().context("Expected worker")?;
            assert_eq!(id, job.id);
            tokio::time::timeout(Duration::from_secs(30),
                run_worker(&server, &job, tokio::sync::watch::channel(false).1)).await??;
            Ok::<_, anyhow::Error>(())
        };
        run().await?;
        let completed = status()?;
        assert_eq!(completed["implementation"], "implemented", "{completed}");
        let result = &completed["integration"]["result"];
        assert_eq!(result["changed_paths"], json!(["candidate.txt"]));
        assert_eq!(completed["integration"]["base"], initial);
        if scenario == "supplied" {
            assert_eq!(completed["integration"]["status"], "integrated", "{completed}");
            assert!(!server.store.get(&thread)?.unwrap().events.iter().any(|event| matches!(
                &event.body, EventBody::Progress { text, .. } if text.contains("Automatic integration may be blocked")
            )));
            assert_eq!(completed["worker_tests"], "passed");
            assert_eq!(completed["integration"]["tests"], "passed");
            assert_eq!(git(&["branch", "--show-current"])?, "main");
            assert_eq!(git(&["rev-parse", "HEAD"])?, result["commit"]);
            assert_eq!(git(&["show", ":candidate.txt"])?, "worker change");
            assert_eq!(fs::read_to_string(project.join("candidate.txt"))?, "worker change");
            assert_eq!(git(&["status", "--porcelain"])?, "");
            continue;
        }
        assert_eq!(git(&["rev-parse", "main"])?, initial);
        let mut retry = json!({"job_id": id});
        if scenario == "configured" {
            let history = server.store.get(&thread)?.unwrap();
            let warning = history.events.iter().position(|e| matches!(&e.body,
                EventBody::Progress { text, .. } if text.contains("refs/heads/main") && text.contains("manually")));
            let started = history.events.iter().position(|e| matches!(&e.body,
                EventBody::WorkerStatus { status, .. } if status == "running"));
            assert!(warning.unwrap() < started.unwrap());
            assert_eq!(completed["integration"]["status"], "stopped");
            assert!(completed["integration"]["reason"].as_str().unwrap().contains("uncommitted tracked changes"));
            assert!(completed["integration"]["guidance"].as_str().unwrap().contains("manually"));
            assert_eq!(completed["integration"]["tests"], "passed");
            assert_eq!(completed["worker_tests"], "passed");
        } else {
            assert_eq!(completed["status"], "completed");
            assert_eq!(completed["integration"]["status"], "not_started");
            assert!(completed["integration"]["reason"].as_str().unwrap().contains("No default project"));
            if scenario == "no-default" {
                assert_eq!(call(&server, &thread, "retry_integration", retry.clone(), None)?["queued"], true);
                run().await?;
                let blocked = status()?;
                assert_eq!(blocked["integration"]["status"], "not_started");
                assert!(blocked["integration"]["reason"].as_str().unwrap().contains("test.argv"));
                assert_eq!(blocked["integration"]["result"], *result);
            }
            if scenario == "legacy" {
                // Simulate the previous release discarding a completed job checkpoint.
                rusqlite::Connection::open(root.join("conversations.sqlite3"))?.execute(
                    "UPDATE worker_jobs SET remote = NULL WHERE id = ?1", [id.as_str().unwrap()])?;
                assert_eq!(status()?["integration"]["status"], "not_started");
            }
            retry["test"] = test.clone();
        }
        if scenario == "rebase" {
            fs::write(project.join("candidate.txt"), "main change")?;
            git(&["add", "candidate.txt"])?;
            git(&["commit", "-qm", "advance main"])?;
        }
        if scenario == "configured" {
            assert_eq!(git(&["show", ":source.txt"])?, "staged edit");
            assert_eq!(fs::read_to_string(project.join("source.txt"))?, "original");
            git(&["restore", "--staged", "--", "source.txt"])?;
            fs::write(project.join("candidate.txt"), "local file")?;
            assert_eq!(call(&server, &thread, "retry_integration", retry.clone(), None)?["queued"], true);
            run().await?;
            let collision = status()?;
            assert_eq!(collision["integration"]["status"], "stopped", "{collision}");
            assert_eq!(collision["integration"]["conflicting_paths"], json!(["candidate.txt"]));
            assert_eq!(git(&["rev-parse", "main"])?, initial);
            assert_eq!(fs::read_to_string(project.join("candidate.txt"))?, "local file");
            fs::remove_file(project.join("candidate.txt"))?;
        } else {
            git(&["switch", "-qc", "local"])?;
        }
        assert_eq!(call(&server, &thread, "retry_integration", retry.clone(), None)?["queued"], true);
        assert_eq!(status()?["integration"]["status"], "pending");
        assert!(call(&server, &thread, "retry_integration", retry.clone(), None).is_err());
        run().await?;
        if scenario == "rebase" {
            let conflict = status()?;
            assert_eq!(conflict["integration"]["status"], "needs_rebase", "{conflict}");
            assert_eq!(conflict["integration"]["conflicting_paths"], json!(["candidate.txt"]));
            assert_eq!(git(&["status", "--porcelain"])?, "");
            assert_eq!(git(&["show", "main:candidate.txt"])?, "main change");
            assert!(server.store.active_workers()?.is_empty());
            let request = json!({"job_id":id, "rebase":true});
            let resolution = call(&server, &thread, "retry_integration", request.clone(), None)?;
            assert_eq!(call(&server, &thread, "retry_integration", request, None)?, resolution);
            let job = server.store.active_workers()?.pop().context("Expected resolution job")?;
            assert_eq!(resolution["resolution_job_id"], job.id);
            tokio::time::timeout(Duration::from_secs(30),
                run_worker(&server, &job, tokio::sync::watch::channel(false).1)).await??;
            let resolved = call(&server, &thread, "job_status", json!({"job_id":job.id}), None)?;
            assert_eq!(resolved["integration"]["status"], "integrated", "{resolved}");
            assert_eq!(status()?["integration"]["status"], "integrated");
            assert_eq!(git(&["show", "main:preserved.txt"])?, "main change");
            assert_eq!(git(&["show", "main:candidate.txt"])?, "worker change");
            continue;
        }
        let promoted = status()?;
        assert_eq!(promoted["integration"]["status"], "integrated", "{promoted}");
        if scenario == "configured" {
            assert_eq!(git(&["branch", "--show-current"])?, "main");
            assert_eq!(fs::read_to_string(project.join("candidate.txt"))?, "worker change");
            assert_eq!(git(&["status", "--porcelain"])?, "");
        }
        assert_eq!(promoted["integration"]["tests"], "passed");
        assert_eq!(git(&["show", "main:candidate.txt"])?, "worker change");
        git(&["merge-base", "--is-ancestor", result["commit"].as_str().unwrap(), "main"])?;
        assert_eq!(call(&server, &thread, "retry_integration", retry, None)?["status"], "already_integrated");
        if let Some(child) = dependent {
            assert!(!project.join("candidate.txt").exists());
            let job = server.store.active_workers()?.pop().context("Expected dependent")?;
            assert_eq!(job.id, child);
            tokio::time::timeout(Duration::from_secs(30),
                run_worker(&server, &job, tokio::sync::watch::channel(false).1)).await??;
            let result = call(&server, &thread, "job_status", json!({"job_id":child}), None)?;
            assert_eq!(result["status"], "completed", "{result}");
        }
        assert!(server.store.active_workers()?.is_empty());
    }
    serving.abort();
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn worker_status_recovers_concurrent_execpolicy_approvals_behind_an_open_question() -> Result<()> {
    use crate::jobs::{run_worker, tools::call};
    use fuzukue_server_protocol::{EventBody, PermissionMode};
    use std::{os::unix::fs::PermissionsExt, time::Duration};

    let home = tempfile::tempdir()?;
    let root = home.path();
    let bridge = root.join("bridge");
    fs::write(&bridge, r#"#!/usr/bin/env python3
import json, pathlib, sys, time
root = pathlib.Path(sys.argv[2])
def reply(kind, value=None):
    print(json.dumps(dict(type=kind, value=value)), flush=True)
reply('authenticated')
call = json.loads(input())['call']
if call['op'] == 'events':
    # The first form made it through the event stream. Both approvals
    # are only visible in the durable status on this connection.
    reply('agent_progress', dict(cursor=1, event=dict(type='question', question=dict(
        id=1, method='item/tool/requestUserInput', details=dict(questions=[dict(id='a', question='Which?')])))))
    while not all((root / str(i)).exists() for i in (2,3)):
        time.sleep(.05)
    reply('end')
elif call['op'] == 'status':
    questions = [dict(id=1, method='item/tool/requestUserInput', details=dict(questions=[dict(id='a', question='Which?')]))]
    for i in (2,3):
        questions.append(dict(id=i, method='item/commandExecution/requestApproval', details=dict(
            command='cargo test '+str(i), reason='execpolicy', availableDecisions=[
                'accept', {'acceptWithExecpolicyAmendment': {'execpolicy_amendment':['cargo']}}, 'decline'])))
    reply('agent_status', dict(job=dict(id='agent',state='Running'), cursor=3, questions=questions))
elif call['op'] == 'input':
    value = call['input']
    assert value['type'] == 'approval' and value['approve']
    (root / str(value['question'])).write_text(call['request'])
    reply('agent_input', {})
elif call['op'] == 'result':
    reply('agent_result', dict(job=dict(end=dict(Exit=0),changed=False)))
else:
    raise AssertionError(call['op'])
"#)?;
    fs::set_permissions(&bridge, fs::Permissions::from_mode(0o700))?;
    fs::write(root.join("owner-key"), "fixture-key")?;
    let mut server = fixture(root)?;
    server.settings = toml::from_str(&format!(
        "port = 0\n[models]\nfront = 'fixture'\n[toryo]\nhost = 'fixture'\nbridge = {bridge:?}\nsocket = {root:?}\nowner_key_file = {:?}\nproject_model = 'fixture'\nwritable = true\n",
        root.join("owner-key"),
    ))?;
    for mode in [PermissionMode::Confirm, PermissionMode::AllowAll] {
        let thread = server.store.create("Approvals")?.id;
        server.store.set_permission_mode(&thread, mode)?;
        server.store.admit(&thread, "request", "Check")?;
        let turn = server.store.active_turn(&thread)?.unwrap();
        server.store.delegate(&thread, "fixture", &json!({"instruction":"Check"}), 1)?;
        let job = server.store.active_workers()?.pop().unwrap();
        server.store.checkpoint_worker(&job, Some(&json!({
            "host":"fixture", "request":job.id, "input":{"permissions":{"mode":"Writable"}},
            "job":"agent", "after":null,"output":""
        }).to_string()), &[])?;
        server.store.checkpoint(&turn, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
        let job = server.store.active_workers()?.pop().unwrap();
        let status = || call(&server, &thread, "job_status", json!({"job_id":job.id}), None);
        let switch = async {
            if mode == PermissionMode::Confirm {
                loop {
                    let state = status()?;
                    let prompts = state["prompts"].as_array().unwrap();
                    if prompts.len() == 3 {
                        assert_eq!(prompts.iter().filter(|p| p["kind"] == "approval" &&
                            p["text"].as_str().unwrap().contains("execpolicy")).count(), 2);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                server.store.set_permission_mode(&thread, PermissionMode::AllowAll)?;
            }
            Ok::<_, anyhow::Error>(())
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            tokio::try_join!(run_worker(&server, &job, tokio::sync::watch::channel(false).1), switch)
        }).await??;
        for id in ["2", "3"] {
            assert!(fs::read_to_string(root.join(id))?.starts_with(&job.id));
            fs::remove_file(root.join(id))?;
        }
        assert_eq!(status()?["prompts"], json!([]));
        let history = server.store.get(&thread)?.unwrap();
        assert_eq!(history.events.iter().filter(|e| matches!(
            &e.body, EventBody::AutoApproved { text, .. } if text.contains("execpolicy"))).count(), 2);
    }
    Ok(())
}
