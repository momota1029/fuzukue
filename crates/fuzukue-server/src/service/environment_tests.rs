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

    fn run(&self, _: toryo_core::RunContext<'_>) -> toryo_core::RunOutcome {
        panic!("The Codex fixture uses its native agent adapter");
    }
}

#[tokio::test]
async fn environment_paths_work_without_a_registered_project() -> Result<()> {
    let fixture_dir = tempfile::tempdir()?;
    let root = fixture_dir.path();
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
        outcome: DocumentWriteOutcome::RevisionChanged { current_revision }, ..
    } if current_revision == edited_revision));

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
