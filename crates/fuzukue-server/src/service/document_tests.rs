use super::*;
use anyhow::ensure;
use serde_json::json;
use std::{path::Path, sync::Barrier};

pub(super) fn fixture(home: &Path) -> Result<Server> {
    Ok(Server {
        #[cfg(unix)]
        mail: None,
        #[cfg(unix)]
        grants: std::sync::Mutex::new(crate::folder_grants::Store::load(home)),
        home: home.to_owned(),
        settings: toml::from_str("port = 0\ntoryo = []\n[models]\nfront = 'fixture'")?,
        store: Store::open(&home.join("conversations.sqlite3"))?,
        desk: Desk::default(),
        memory_mcp: toryo_core::AgentMcpConnection {
            url: String::new(),
            bearer: String::new(),
        },
        changed: watch::channel(()).0,
        client_updates: Default::default(),
        wake_jobs: Notify::new(),
        draft_sessions: Default::default(),
        document_paths: RwLock::new(()),
        running_work_locks: Default::default(),
    })
}

fn rpc(server: &Server, request: Value) -> Result<Value> {
    let frame = serde_json::to_vec(&request)?;
    Ok(serde_json::to_value(
        server.dispatch(serde_json::from_slice(&frame)?)?,
    )?)
}

fn register(server: &Server, file: &str, origin: Option<&str>) -> Result<Value> {
    rpc(
        server,
        json!({
            "op": "register_document",
            "locator": {"toryo_id": "fixture-pc", "root_id": "fixture-root", "relative_path": file},
            "display_name": file, "origin_thread_id": origin,
        }),
    )
}

fn get(server: &Server, id: &Value) -> Result<Value> {
    rpc(server, json!({"op": "get_document", "document_id": id}))
}

#[test]
fn migrated_tab_keeps_its_identity_and_parent_after_server_restart() -> Result<()> {
    use fuzukue_server_protocol::{EditorTabTarget, FileEntry};

    let home = tempfile::tempdir()?;
    let server = fixture(home.path())?;
    let parent = rpc(&server, json!({"op": "create_thread", "title": "Notes"}))?;
    let previous = DocumentLocator {
        toryo_id: "local-client-00000000000000000000000000000001".into(),
        root_id: "old-root".into(),
        relative_path: "note.md".into(),
    };
    let locator = DocumentLocator {
        toryo_id: "fixture-pc".into(),
        root_id: "fixture-root".into(),
        relative_path: "notes/note.md".into(),
    };
    let registered = rpc(&server, json!({
        "op": "register_document", "locator": previous, "display_name": "note.md",
        "origin_thread_id": parent["thread"]["id"],
    }))?;
    let document: fuzukue_server_protocol::Document = serde_json::from_value(registered["document"].clone())?;
    let target = EditorTabTarget::Document { document_id: document.id.clone() };
    let Response::EditorTabChanged { tab: Some(tab) } = change_tab(
        &server.store, "legacy-open", TabChange::Open(target.clone()),
    )? else { anyhow::bail!("Could not open the legacy tab"); };
    change_tab(&server.store, "legacy-close", TabChange::Close(tab.clone()))?;
    assert_eq!(server.store.legacy_tab_documents(&previous.toryo_id)?, vec![document.clone()]);

    let entries = [FileEntry {
        name: "note.md".into(),
        relative_path: locator.relative_path.clone(),
        is_directory: false,
        document_id: None,
        size: None,
        modified: None,
    }];
    for _ in 0..2 {
        assert!(matches!(
            super::document_edits::migrate_listed_document(
                &server.store, &document.id, &previous, &locator, &entries,
            ),
            Response::Document { document: migrated }
                if migrated.id == document.id && migrated.locator == locator && migrated.parent == document.parent
        ));
    }
    assert!(server.store.legacy_tab_documents(&previous.toryo_id)?.is_empty());
    drop(server);

    let server = fixture(home.path())?;
    let Response::FileEntries { entries, .. } = super::document_edits::registered_entries(
        &server.store, locator.toryo_id.clone(), &locator.root_id, "notes".into(), entries.into(),
    ) else { anyhow::bail!("Could not list the migrated file"); };
    assert_eq!(entries[0].document_id.as_ref(), Some(&document.id));
    let Response::EditorTabChanged { tab: Some(restored) } = change_tab(
        &server.store, "legacy-restore", TabChange::Restore,
    )? else { anyhow::bail!("Could not restore the migrated tab"); };
    assert_eq!(restored.target, target);
    assert_eq!(restored.generation, tab.generation + 1);
    assert_eq!(server.store.open_editor_tabs()?, vec![restored]);

    // A distinct legacy row with a conflicting destination keeps its own identity and metadata.
    let mut duplicate = previous.clone();
    duplicate.root_id = "another-old-root".into();
    let DocumentOutcome::Accepted(other) = server.store.register_document(&duplicate, "note.md", None)?
        else { anyhow::bail!("Could not register the second legacy document"); };
    assert!(matches!(
        super::document_edits::migrate_listed_document(
            &server.store, &other.id, &duplicate, &locator, &entries,
        ),
        Response::Error { code, .. } if code == "document_identity_conflict"
    ));
    assert_eq!(server.store.document(&other.id)?, Some(other));
    Ok(())
}

fn unassigned() -> Value {
    json!({"type": "unassigned"})
}

fn thread(id: &str) -> Value {
    json!({"type": "thread", "thread_id": id})
}

fn parent(expected: Value) -> Value {
    json!({"type": "parent", "expected_parent": expected})
}

fn instruction(document: &Value, request_id: &str, route: Value) -> Value {
    json!({
        "op": "post_document_instruction", "document_id": document,
        "client_request_id": request_id, "route": route, "text": "Revise the heading",
    })
}

fn reconnect(document: &Value, request_id: &str, expected: Value, target: &str) -> Value {
    json!({
        "op": "reconnect_document", "document_id": document, "client_request_id": request_id,
        "expected_parent": expected, "thread_id": target,
    })
}

fn new_conversation(document: &Value, request_id: &str, expected: Value) -> Value {
    json!({
        "op": "new_document_conversation", "document_id": document,
        "client_request_id": request_id, "expected_parent": expected,
    })
}

fn concurrent(a: &Server, b: &Server, first: Value, second: Value) -> Result<[Value; 2]> {
    let start = Barrier::new(2);
    std::thread::scope(|scope| {
        let other = scope.spawn(|| {
            start.wait();
            rpc(b, second)
        });
        start.wait();
        let result = rpc(a, first);
        Ok([result?, other.join().expect("fixture request panicked")?])
    })
}

#[test]
fn concurrent_first_document_instructions_create_one_parent_and_one_turn() -> Result<()> {
    for duplicate in [false, true] {
        let home = tempfile::tempdir()?;
        let a = fixture(home.path())?;
        let b = fixture(home.path())?;
        let origin = register(&a, "outline.md", None)?;
        assert_eq!(register(&b, "outline.md", None)?, origin);
        let id = &origin["document"]["id"];
        assert!(id.is_string());
        assert!(get(&b, id)?["document"]["parent"].is_null());
        assert!(a.store.list()?.is_empty());

        let first = instruction(id, "first", parent(unassigned()));
        let second = instruction(
            id,
            if duplicate { "first" } else { "second" },
            parent(unassigned()),
        );
        let pair = concurrent(&a, &b, first.clone(), second.clone())?;
        let (request, accepted) = if pair[0]["type"] == "accepted" {
            (first, &pair[0])
        } else {
            (second, &pair[1])
        };
        if duplicate {
            assert_eq!(pair, [accepted.clone(), accepted.clone()]);
        } else {
            assert_eq!(
                pair.iter()
                    .filter(|reply| reply["code"] == "parent_changed")
                    .count(),
                1
            );
        }
        assert_eq!(accepted["type"], "accepted");
        assert_eq!(accepted["cursor"], 1);
        let thread_id = accepted["thread_id"].as_str().unwrap();
        assert_eq!(a.store.list()?.len(), 1);
        assert_eq!(a.store.get(thread_id)?.unwrap().events.len(), 1);
        drop((a, b));

        let server = fixture(home.path())?;
        assert_eq!(
            get(&server, id)?["document"]["parent"]["thread_id"],
            thread_id
        );
        assert_eq!(rpc(&server, request.clone())?, *accepted);
        let mut changed = request;
        changed["text"] = json!("A different message");
        assert_eq!(rpc(&server, changed)?["code"], "conflict");
        assert_eq!(server.store.list()?.len(), 1);
    }
    Ok(())
}

#[test]
fn document_instruction_routing_and_archive_restore() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = fixture(home.path())?;
    let source = server.store.create("Generating conversation")?.id;
    let other = server.store.create("Another conversation")?.id;
    let unparented = register(&server, "unparented.md", None)?;
    let unparented = &unparented["document"]["id"];
    let explicit = instruction(unparented, "cross-before-parent", thread(&other));
    let accepted = rpc(&server, explicit)?;
    assert_eq!(accepted["thread_id"], other);
    assert!(get(&server, unparented)?["document"]["parent"].is_null());
    let cross_turn = server.store.active_turn(&other)?.unwrap();
    assert_eq!(
        server.store.turn_document(&cross_turn)?.unwrap().id,
        unparented.as_str().unwrap()
    );
    server.store.checkpoint(
        &cross_turn,
        None,
        None,
        &[EventBody::TurnFinished {
            outcome: "done".into(),
        }],
    )?;

    let legacy = json!({
        "op": "post_message", "thread_id": other, "client_request_id": "cross-before-parent",
        "text": "A legacy chat message",
    });
    assert_eq!(rpc(&server, legacy.clone())?["cursor"], 3);
    assert_eq!(rpc(&server, legacy)?["cursor"], 3);
    let legacy_turn = server.store.active_turn(&other)?.unwrap();
    assert!(server.store.turn_document(&legacy_turn)?.is_none());
    server.store.checkpoint(
        &legacy_turn,
        None,
        None,
        &[EventBody::TurnFinished {
            outcome: "done".into(),
        }],
    )?;

    let origin = register(&server, "draft.md", Some(&source))?;
    let id = &origin["document"]["id"];
    assert_eq!(origin["document"]["parent"]["thread_id"], source);
    assert_eq!(register(&server, "draft.md", Some(&other))?, origin);
    assert_eq!(
        rpc(
            &server,
            json!({
                "op":"set_thread_archived", "thread_id":source, "archived":true,
            })
        )?["type"],
        "accepted"
    );
    assert_eq!(get(&server, id)?["document"]["parent"]["archived"], true);

    let unavailable = instruction(id, "missing", thread("unknown-thread"));
    assert_eq!(rpc(&server, unavailable)?["code"], "not_found");
    let stale = instruction(id, "stale", parent(thread(&other)));
    assert_eq!(rpc(&server, stale)?["code"], "parent_changed");
    assert!(!server.store.get(&source)?.unwrap().active);
    assert!(!server.store.get(&other)?.unwrap().active);

    let cross = instruction(id, "cross", thread(&other));
    assert_eq!(rpc(&server, cross)?["thread_id"], other);
    assert_eq!(get(&server, id)?["document"]["parent"]["thread_id"], source);
    assert_eq!(get(&server, id)?["document"]["parent"]["archived"], true);

    let post = instruction(id, "parent", parent(thread(&source)));
    let admitted = rpc(&server, post.clone())?;
    assert_eq!(admitted["thread_id"], source);
    assert_eq!(get(&server, id)?["document"]["parent"]["archived"], false);
    let active = server.store.active_turn(&source)?.unwrap();
    assert_eq!(
        server.store.turn_document(&active)?.unwrap().id,
        id.as_str().unwrap()
    );
    let event = &server.store.get(&source)?.unwrap().events[0];
    assert!(
        matches!(&event.body, EventBody::UserMessage { client_request_id, .. } if client_request_id == "parent")
    );

    let next = instruction(id, "after-busy", parent(thread(&source)));
    assert_eq!(rpc(&server, next.clone())?["code"], "busy");
    server.store.checkpoint(
        &active,
        None,
        None,
        &[EventBody::TurnFinished {
            outcome: "done".into(),
        }],
    )?;
    assert_eq!(rpc(&server, next)?["cursor"], 3);
    assert_eq!(rpc(&server, post)?, admitted);
    assert_eq!(server.store.list()?.len(), 2);
    Ok(())
}

#[test]
fn document_parent_actions_compare_the_confirmed_parent_and_replay_the_original_result(
) -> Result<()> {
    let home = tempfile::tempdir()?;
    let a = fixture(home.path())?;
    let b = fixture(home.path())?;
    let old = a.store.create("Old parent")?.id;
    let target = a.store.create("Reconnect target")?.id;
    let document = register(&a, "paper.md", Some(&old))?;
    let id = &document["document"]["id"];
    let sibling = register(&a, "sibling.md", Some(&old))?;
    let submitted = instruction(id, "submitted", parent(thread(&old)));
    let accepted = rpc(&a, submitted.clone())?;

    let change = reconnect(id, "reconnect", thread(&old), &target);
    let create = new_conversation(id, "new", thread(&old));
    let pair = concurrent(&a, &b, change.clone(), create.clone())?;
    let (winning_request, winning_reply) = if pair[0]["type"] == "document_parent_changed" {
        assert_eq!(pair[1]["code"], "parent_changed");
        assert_eq!(a.store.list()?.len(), 2);
        (change, &pair[0])
    } else {
        assert_eq!(pair[0]["code"], "parent_changed");
        assert_eq!(a.store.list()?.len(), 3);
        (create, &pair[1])
    };
    let winner = winning_reply["thread_id"].as_str().unwrap();
    assert_eq!(winning_reply["type"], "document_parent_changed");
    assert_eq!(rpc(&a, submitted.clone())?, accepted);
    assert_eq!(get(&a, id)?["document"]["parent"]["thread_id"], winner);
    assert_eq!(
        get(&a, &sibling["document"]["id"])?["document"]["parent"]["thread_id"],
        old
    );
    assert_eq!(
        rpc(
            &a,
            reconnect(id, "missing", thread(winner), "unknown-thread")
        )?["code"],
        "not_found"
    );
    assert_eq!(get(&a, id)?["document"]["parent"]["thread_id"], winner);

    let new_request = new_conversation(id, "new-confirmed", thread(winner));
    let fresh = rpc(&a, new_request.clone())?;
    let fresh_id = fresh["thread_id"].as_str().unwrap();
    assert_ne!(fresh_id, winner);
    assert!(a.store.get(fresh_id)?.unwrap().events.is_empty());
    let reconnect_request = reconnect(id, "reconnect-confirmed", thread(fresh_id), &old);
    let reconnected = rpc(&a, reconnect_request.clone())?;
    assert_eq!(reconnected["thread_id"], old);
    let count = a.store.list()?.len();
    drop((a, b));

    let server = fixture(home.path())?;
    assert_eq!(rpc(&server, reconnect_request)?, reconnected);
    assert_eq!(rpc(&server, winning_request)?, *winning_reply);
    assert_eq!(rpc(&server, new_request)?, fresh);
    assert_eq!(rpc(&server, submitted)?, accepted);
    assert_eq!(get(&server, id)?["document"]["parent"]["thread_id"], old);
    assert_eq!(server.store.list()?.len(), count);
    Ok(())
}

#[test]
fn failed_document_admission_rolls_back_the_first_parent_and_turn() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = fixture(home.path())?;
    let id = register(&server, "retry.md", None)?["document"]["id"].clone();
    let db = rusqlite::Connection::open(home.path().join("conversations.sqlite3"))?;
    db.execute_batch(
        "CREATE TRIGGER fail_receipt BEFORE INSERT ON document_requests
         BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;",
    )?;
    let post = instruction(&id, "retry", parent(unassigned()));
    let failure = rpc(&server, post.clone()).unwrap_err();
    assert!(failure.to_string().contains("fixture failure"));
    assert!(server.store.list()?.is_empty());
    assert!(get(&server, &id)?["document"]["parent"].is_null());
    db.execute_batch("DROP TRIGGER fail_receipt;")?;
    assert_eq!(rpc(&server, post)?["type"], "accepted");
    assert_eq!(server.store.list()?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn edit_context_and_proposal_survive_retry_and_reopen() -> Result<()> {
    use fuzukue_server_protocol::DocumentSnapshot;

    let home = tempfile::tempdir()?;
    let server = fixture(home.path())?;
    let parent_thread = server.store.create("Parent conversation")?.id;
    let document = register(&server, "edit.md", Some(&parent_thread))?["document"]["id"].clone();
    let base = DocumentSnapshot::new("猫 in the heading\n".repeat(9000));
    let edit = json!({"base": base, "selection": {"start": 0, "end": 3}});
    let proposal = json!(fuzukue_server_protocol::DocumentEditProposal {
        base_revision: base.revision.clone(),
        text: "猫 in the title\n".repeat(9000),
    });
    let mut request = instruction(&document, "edit-one", parent(thread(&parent_thread)));
    request["op"] = "post_document_edit".into();
    request["edit"] = edit.clone();

    let mut bad_selection = request.clone();
    bad_selection["edit"]["selection"]["end"] = 1.into();
    assert_eq!(rpc(&server, bad_selection)?["code"], "invalid_document_edit");
    let mut bad_hash = request.clone();
    bad_hash["edit"]["base"]["revision"] = "stale".into();
    assert_eq!(rpc(&server, bad_hash)?["code"], "invalid_document_edit");

    let accepted = rpc(&server, request.clone())?;
    assert_eq!(accepted["type"], "accepted");
    assert_eq!(accepted["thread_id"], parent_thread);
    assert_eq!(server.store.list()?.len(), 1);
    let turn = server.store.active_turns()?.pop().unwrap();
    let (target, context, request_id) = server.store.turn_document_edit(&turn)?.unwrap();
    assert_eq!(request_id, "edit-one");
    assert_eq!(target.id, document.as_str().unwrap());
    assert_eq!(serde_json::to_value(context)?, edit);

    let lookup = json!({
        "op": "get_document_edit_proposal",
        "document_id": document, "client_request_id": "edit-one",
    });
    assert_eq!(rpc(&server, lookup.clone())?["code"], "not_found");
    server.checkpoint(
        &turn,
        Some(&json!({"document_edit_proposal": proposal})),
        None,
        &[
            EventBody::ReplyDelta {
                text: "Proposed title".into(),
                document_edit: Some(fuzukue_server_protocol::DocumentEditReference {
                    document_id: target.id,
                    client_request_id: request_id,
                }),
            },
            EventBody::TurnFinished { outcome: "completed".into() },
        ],
    )?;
    drop(server);

    let server = fixture(home.path())?;
    assert_eq!(rpc(&server, request.clone())?, accepted);
    assert!(server.store.active_turns()?.is_empty());
    request["edit"]["selection"]["end"] = 4.into();
    assert_eq!(rpc(&server, request)?["code"], "conflict");
    let stored = rpc(&server, lookup)?;
    assert_eq!(stored["edit"], edit);
    assert_eq!(stored["proposal"], proposal);
    let history = rpc(&server, json!({"op": "get_thread", "thread_id": parent_thread}))?;
    assert!(history["thread"]["events"].as_array().unwrap().iter().any(|event| {
        event["type"] == "reply_delta" && event["text"] == "Proposed title"
            && event["document_edit"] == json!({"document_id": document, "client_request_id": "edit-one"})
    }));
    let read = server.document_request(Request::ReadDocument {
        document_id: document.as_str().unwrap().into(),
    }).await;
    assert_eq!(serde_json::to_value(read)?["code"], "toryo_unavailable");
    let write = json!({
        "op": "write_document", "document_id": document,
        "operation_id": "save-one", "expected_revision": base.revision, "text": "changed",
    });
    let response = server.document_request(serde_json::from_value(write.clone())?).await;
    assert_eq!(serde_json::to_value(response)?["code"], "toryo_unavailable");
    let mut invalid = write;
    invalid["text"] = "\0".into();
    let response = server.document_request(serde_json::from_value(invalid)?).await;
    assert_eq!(serde_json::to_value(response)?["code"], "invalid_document_edit");
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn write_recovery_details_cross_server_protocol() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};

    let home = tempfile::tempdir()?;
    let bridge = home.path().join("bridge");
    let key_file = home.path().join("key");
    fs::write(&key_file, "fixture-key")?;
    // A controlled bridge verifies the routed request and returns each recovery outcome.
    fs::write(&bridge, r##"#!/bin/sh
printf '%s\n' '{"type":"authenticated"}'
IFS= read -r request
for field in '"expected_revision":"base"' '"op":"write_document"' '"relative_path":"fixture.md"' '"workspace":"fixture-root"' '"op":"owner_command"'; do
    case "$request" in
        *"$field"*) ;;
        *) exit 1 ;;
    esac
done
case "$request" in
  *'"text":"manual"'*) printf '%s\n' '{"type":"document_write","value":{"status":"saved","revision":"written","concurrent_save":{"recovery_path":".fuzukue-recovery-test/manual","message":"manual recovery"}}}' ;;
  *'"text":"accepted"'*) printf '%s\n' '{"type":"document_write","value":{"status":"recovery_needed","notice":{"recovery_path":".fuzukue-recovery-test/accepted","message":"accepted recovery"}}}' ;;
  *'"text":"stale"'*) printf '%s\n' '{"type":"document_write","value":{"status":"revision_changed","current_revision":"current"}}' ;;
  *) exit 1 ;;
esac
"##)?;
    fs::set_permissions(&bridge, fs::Permissions::from_mode(0o700))?;
    let mut server = fixture(home.path())?;
    server.settings = toml::from_str(&format!(
        "port = 0\n[models]\nfront = 'fixture'\n[toryo]\nhost = 'fixture-pc'\ndistro = 'fixture'\nuser = 'fixture'\nbridge = {:?}\nsocket = 'fixture'\nowner_key_file = {:?}\nproject_workspace = 'fixture-root'\nproject_model = 'fixture'\n",
        bridge, key_file,
    ))?;
    let document = register(&server, "fixture.md", None)?["document"]["id"].as_str().unwrap().to_owned();
    for (text, outcome) in [
        ("manual", json!({"status":"saved","revision":"written","concurrent_save":{"recovery_path":".fuzukue-recovery-test/manual","message":"manual recovery"}})),
        ("accepted", json!({"status":"recovery_needed","notice":{"recovery_path":".fuzukue-recovery-test/accepted","message":"accepted recovery"}})),
        ("stale", json!({"status":"revision_changed","current_revision":"current"})),
    ] {
        let request = json!({"op":"write_document","document_id":document,"operation_id":text,"expected_revision":"base","text":text});
        let response = server.document_request(serde_json::from_value(request)?).await;
        let encoded = serde_json::to_vec(&response)?;
        let client_response: Response = serde_json::from_slice(&encoded)?;
        let value = serde_json::to_value(client_response)?;
        assert_eq!(value["document_id"], document);
        assert_eq!(value["operation_id"], text);
        assert_eq!(value["outcome"], outcome);
    }
    // The bridge above has no capability greeting. A new server must stop
    // before forwarding the encoded draft, even after client negotiation.
    let response = server.document_request(Request::WriteDocument {
        document_id: document,
        operation_id: "large".into(),
        expected_revision: "base".into(),
        text: "文".repeat(fuzukue_server_protocol::LEGACY_DOCUMENT_BYTES / 3 + 1),
    }).await;
    assert!(matches!(response, Response::Error { code, .. } if code == "unsupported_capability"));
    Ok(())
}

#[cfg(any(target_os = "linux", windows))]
#[tokio::test]
#[cfg_attr(windows, ignore = "requires native pipe support")]
async fn document_preview_and_write_cross_the_real_toryo_bridge() -> Result<()> {
    use fuzukue_server_protocol::{DocumentEditProposal, DocumentSnapshot, DocumentWriteOutcome};
    use std::{fs, process::Command};
    use toryo_core::{local::LocalServer, ActorId, CopyBackend, ProcessRunner, ToryoCore};

    let home = tempfile::tempdir()?;
    let management = home.path().join("toryo");
    let root = home.path().join("fixture-root");
    fs::create_dir(&root)?;
    ensure!(Command::new("git").args(["init", "--quiet", "--template="])
        .current_dir(&root).status()?.success(), "Could not initialize the fixture");
    let path = root.join("fixture.md");
    fs::write(&path, "opening\nshared\nclosing\n")?;
    let core = ToryoCore::with_components(
        management.clone(), Arc::new(CopyBackend), Arc::new(ProcessRunner),
        toryo_core::Retention::default(),
    )?;
    let actor = ActorId("fixture".into());
    let workspace = core.register_workspace(
        &actor, &toryo_core::RequestId("register".into()), &root, toryo_core::RunSettings::default(),
    )?.accepted;

    let mut toryo = LocalServer::bind(core, actor)?;
    let key_file = home.path().join("owner-key");
    fs::write(&key_file, toryo.enable_agent_access()?)?;
    #[cfg(windows)]
    let transport = {
        toryo.publish_endpoint(&management)?;
        format!("management_directory = {:?}\n", management)
    };
    #[cfg(target_os = "linux")]
    let transport = {
        if let Some(bridge) = std::env::var_os("FUZUKUE_EDIT_TEST_BRIDGE") {
            format!("distro = 'fixture'\nuser = 'fixture'\nbridge = {:?}\nsocket = {:?}\n",
                PathBuf::from(bridge), toryo.socket_path())
        } else {
            format!("connection = {{ kind = 'this_pc', endpoint = {:?} }}\n", toryo.socket_path())
        }
    };
    let mut server = fixture(home.path())?;
    server.settings = toml::from_str(&format!(
        "port = 0\n[models]\nfront = 'fixture'\n[toryo]\nhost = 'fixture-pc'\n{transport}owner_key_file = {:?}\nproject_workspace = {:?}\nproject_model = 'fixture'\n",
        key_file, workspace.id.0,
    ))?;
    let serving = tokio::spawn(toryo.serve());
    let registered = rpc(&server, json!({
        "op": "register_document", "display_name": "fixture.md",
        "locator": {"toryo_id": "fixture-pc", "root_id": workspace.id, "relative_path": "fixture.md"},
    }))?;
    let id = registered["document"]["id"].as_str().context("Missing document ID")?.to_owned();
    let read = server.document_request(Request::ReadDocument { document_id: id.clone() }).await;
    let Response::DocumentRead { document_id: read_id, snapshot: base } = read else {
        anyhow::bail!("The server could not read the Toryo fixture");
    };
    assert_eq!(read_id, id);
    let id = read_id;

    // Manual saves and accepted edits share the same conditional write operation.
    let manual_text = "opening\nhuman save\nclosing\n";
    let manual = server.document_request(Request::WriteDocument {
        document_id: id.clone(), operation_id: "manual-save".into(),
        expected_revision: base.revision.clone(), text: manual_text.into(),
    }).await;
    assert!(matches!(manual, Response::DocumentWrite {
        outcome: DocumentWriteOutcome::Saved { revision, concurrent_save: None }, ..
    } if revision == DocumentSnapshot::new(manual_text.into()).revision));
    assert_eq!(fs::read_to_string(&path)?, manual_text);
    let stale_manual = server.document_request(Request::WriteDocument {
        document_id: id.clone(), operation_id: "manual-stale".into(),
        expected_revision: base.revision.clone(), text: "stale manual".into(),
    }).await;
    assert!(matches!(stale_manual, Response::DocumentWrite {
        outcome: DocumentWriteOutcome::RevisionChanged { current_revision, latest: Some(latest) }, ..
    } if latest == manual_text && current_revision == DocumentSnapshot::new(manual_text.into()).revision));
    assert_eq!(fs::read_to_string(&path)?, manual_text);
    let proposed = server.document_request(Request::PreviewDocumentEdit {
        document_id: id.clone(),
        proposal: DocumentEditProposal {
            base_revision: base.revision.clone(),
            text: "agent opening\nagent shared\nclosing\n".into(),
        },
        base: base.clone(),
    }).await;
    let Response::DocumentEditPreview { preview, .. } = proposed else {
        anyhow::bail!("The server could not merge against the Toryo fixture");
    };
    assert_eq!(preview.text, "agent opening\nhuman save\nclosing\n");
    assert_eq!(preview.conflicts.len(), 1);

    let write = |operation_id: &str, revision: String| Request::WriteDocument {
        document_id: id.clone(),
        operation_id: operation_id.into(),
        expected_revision: revision,
        text: preview.text.clone(),
    };
    let stale = server.document_request(write("save-stale", base.revision)).await;
    assert!(matches!(stale, Response::DocumentWrite {
        outcome: DocumentWriteOutcome::RevisionChanged { current_revision, latest: Some(_) }, ..
    } if current_revision == preview.current_revision));
    assert_eq!(fs::read_to_string(&path)?, "opening\nhuman save\nclosing\n");

    let request = write("save-fixture", preview.current_revision.clone());
    let saved = server.document_request(request.clone()).await;
    let revision = DocumentSnapshot::new(preview.text.clone()).revision;
    assert!(matches!(saved, Response::DocumentWrite {
        document_id,
        operation_id,
        outcome: DocumentWriteOutcome::Saved { revision: written, concurrent_save: None },
    } if document_id == id && operation_id == "save-fixture" && written == revision));
    assert_eq!(fs::read_to_string(&path)?, preview.text);
    assert!(matches!(server.document_request(request).await, Response::DocumentWrite {
        outcome: DocumentWriteOutcome::RevisionChanged { current_revision, latest: Some(_) }, ..
    } if current_revision == revision));

    large_document_frames(&server, &id, &path, revision).await?;
    fs::remove_file(&path)?;
    let missing = server.document_request(Request::ReadDocument { document_id: id }).await;
    assert_eq!(serde_json::to_value(missing)?["code"], "not_found");
    serving.abort();
    Ok(())
}

#[cfg(any(target_os = "linux", windows))]
#[tokio::test]
#[ignore = "requires a built local Toryo bridge on Linux"]
async fn file_listing_reads_and_watch_cross_toryo_bridge() -> Result<()> {
    use std::{fs, process::Command};
    use toryo_core::{local::LocalServer, ActorId, CopyBackend, ProcessRunner, ToryoCore};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let home = tempfile::tempdir()?;
    let root = home.path().join("root");
    let management = home.path().join("toryo");
    fs::create_dir(&root)?;
    ensure!(Command::new("git").args(["init", "--quiet", "--template="]).current_dir(&root).status()?.success());
    fs::write(root.join("note.txt"), "first")?;
    fs::write(root.join("image.png"), b"image bytes")?;
    fs::write(root.join("sample.pdf"), vec![7u8; 400_000])?;
    fs::create_dir(root.join("folder"))?;
    let second_root = home.path().join("second-root");
    fs::create_dir(&second_root)?;
    ensure!(Command::new("git").args(["init", "--quiet", "--template="]).current_dir(&second_root).status()?.success());
    fs::write(second_root.join("other.txt"), "second workspace")?;
    let core = ToryoCore::with_components(management.clone(), Arc::new(CopyBackend), Arc::new(ProcessRunner), toryo_core::Retention::default())?;
    let actor = ActorId("fixture".into());
    let workspace = core.register_workspace(&actor, &toryo_core::RequestId("register".into()), &root, toryo_core::RunSettings::default())?.accepted;
    let second_workspace = core.register_workspace(&actor, &toryo_core::RequestId("register-second".into()), &second_root, toryo_core::RunSettings::default())?.accepted;
    let mut toryo = LocalServer::bind(core, actor)?;
    let key_file = home.path().join("owner-key");
    fs::write(&key_file, toryo.enable_agent_access()?)?;
    #[cfg(windows)]
    let transport = {
        toryo.publish_endpoint(&management)?;
        format!("management_directory = {:?}\n", management)
    };
    #[cfg(target_os = "linux")]
    let transport = {
        let bridge = PathBuf::from(std::env::var_os("FUZUKUE_EDIT_TEST_BRIDGE").context("Missing fixture bridge")?);
        format!("distro = 'fixture'\nuser = 'fixture'\nbridge = {:?}\nsocket = {:?}\n", bridge, toryo.socket_path())
    };
    let mut server = fixture(home.path())?;
    let ui_settings = format!(
        "port = 0\n[models]\nfront = 'fixture'\n[[toryo]]\nhost = 'fixture-pc'\n{transport}owner_key_file = {:?}\nproject_workspace = {:?}\nproject_model = 'fixture'\n[[toryo]]\nhost = 'second-pc'\n{transport}owner_key_file = {:?}\nproject_workspace = {:?}\nproject_model = 'fixture'\n",
        key_file, workspace.id.0, key_file, second_workspace.id.0
    );
    server.settings = toml::from_str(&ui_settings)?;
    let serving = tokio::spawn(toryo.serve());
    let ui_home = tempfile::tempdir()?;
    let mut ui = fixture(ui_home.path())?;
    ui.settings = toml::from_str(&ui_settings)?;
    super::tab_tests::ui_round_trip(ui, "fixture-pc", None, &[
        ("note.txt",json!({"line":1})), ("image.png",json!({})), ("sample.pdf",json!({"page":1})),
    ]).await?;
    let Response::DocumentRoots { roots } = server.document_request(Request::ListDocumentRoots).await
        else { anyhow::bail!("Toryo discovery failed"); };
    assert_eq!(roots.iter().map(|root| (&*root.toryo_id, &*root.root_id)).collect::<Vec<_>>(),
        [("fixture-pc", workspace.id.0.as_str()), ("second-pc", second_workspace.id.0.as_str())]);
    let previous = DocumentLocator {
        toryo_id: "local-client-00000000000000000000000000000001".into(),
        root_id: "legacy-root".into(),
        relative_path: "note.txt".into(),
    };
    let DocumentOutcome::Accepted(legacy) = server.store.register_document(&previous, "note.txt", None)?
        else { anyhow::bail!("Could not seed the legacy document"); };
    let locator = DocumentLocator {
        toryo_id: "fixture-pc".into(),
        root_id: workspace.id.0.clone(),
        relative_path: "note.txt".into(),
    };
    let response = server.document_request(Request::MigrateDocument {
        document_id: legacy.id.clone(), previous_locator: previous, locator,
    }).await;
    assert!(matches!(response, Response::Document { document } if document.id == legacy.id));
    let list = || Request::ListFiles { toryo_id: "fixture-pc".into(), relative_path: String::new() };
    let Response::FileEntries { entries, .. } = server.document_request(list()).await else { anyhow::bail!("listing failed") };
    let note = entries.iter().find(|e| e.name == "note.txt").unwrap().document_id.clone().unwrap();
    assert_eq!(note, legacy.id);
    assert!(!entries.iter().any(|e| e.name == ".git"));
    let manuscript = "本文🌸".repeat(100_000);
    fs::write(root.join("note.txt"), &manuscript)?;
    let range = |offset, revision| Request::ReadDocumentRange {
        document_id: note.clone(), offset, length: fuzukue_server_protocol::DOCUMENT_CHUNK_BYTES, revision,
    };
    let Response::DocumentRangeRead { chunk, .. } = server.document_request(range(0, None)).await
        else { anyhow::bail!("first text range failed") };
    assert!(chunk.has_more && manuscript.starts_with(&chunk.text));
    assert_eq!(chunk.total_bytes, manuscript.len());
    let next = || range(chunk.text.len(), Some(chunk.revision.clone()));
    assert!(matches!(server.document_request(next()).await, Response::DocumentRangeRead { .. }));
    fs::write(root.join("note.txt"), "first")?;
    assert!(matches!(server.document_request(next()).await, Response::Error { code, .. } if code == "revision_changed"));
    let image = entries.iter().find(|e| e.name == "image.png").unwrap().document_id.clone().unwrap();
    let pdf = entries.iter().find(|e| e.name == "sample.pdf").unwrap().document_id.clone().unwrap();
    assert!(entries.iter().any(|e| e.name == "folder" && e.is_directory && e.document_id.is_none()));
    assert!(!entries.iter().any(|e| e.name == "other.txt"));
    let Response::FileEntries { entries: second, .. } = server.document_request(Request::ListFiles { toryo_id: "second-pc".into(), relative_path: String::new() }).await else { anyhow::bail!("second Toryo listing failed") };
    assert!(second.iter().any(|e| e.name == "other.txt"));
    assert!(!second.iter().any(|e| e.name == "note.txt"));
    let second_id = second.iter().find(|e| e.name == "other.txt").unwrap().document_id.clone().unwrap();
    let Response::DocumentRead { snapshot: second_text, .. } = server.document_request(Request::ReadDocument { document_id: second_id }).await else { anyhow::bail!("second Toryo read failed") };
    assert_eq!(second_text.text, "second workspace");
    let Response::FileEntries { entries: again, .. } = server.document_request(list()).await else { anyhow::bail!("second listing failed") };
    assert_eq!(again.iter().find(|e| e.name == "note.txt").unwrap().document_id.as_deref(), Some(note.as_str()));
    let Response::FileChunk { chunk, .. } = server.document_request(Request::ReadFileChunk { document_id: image, offset: 0 }).await else { anyhow::bail!("binary read failed") };
    assert_eq!(chunk.media_type, "image/png");
    assert_eq!(chunk.data, "aW1hZ2UgYnl0ZXM=");
    let Response::FileChunk { chunk: first, .. } = server.document_request(Request::ReadFileChunk { document_id: pdf.clone(), offset: 0 }).await else { anyhow::bail!("PDF read failed") };
    let Response::FileChunk { chunk: last, .. } = server.document_request(Request::ReadFileChunk { document_id: pdf.clone(), offset: 384 * 1024 }).await else { anyhow::bail!("PDF continuation failed") };
    assert_eq!(first.media_type, "application/pdf");
    assert_eq!(first.size, 400_000);
    assert_eq!(first.revision, last.revision);
    assert_eq!(last.offset, 384 * 1024);
    // Exercise the second negotiation independently of the client gate. The
    // bridge must stop at Hello when the owning host lacks the capability.
    let build = fuzukue_server_protocol::PdfRevision::from_build(b"pdf", b"sync");
    for frame in [
        json!({"op":"locate_pdf","document":pdf,"pdf_revision":build,"page":0,"x":0.2,"y":0.5}),
        json!({"op":"locate_source_in_pdf","document":pdf,"pdf_revision":build,"file":"note.txt","line":1}),
        json!({"op":"search_citations","document":note,"query":"key","limit":2}),
        json!({"op":"check_citations","document":note}),
        json!({"op":"list_citation_locations","document":note,"key":"a","offset":0}),
        json!({"op":"list_citation_literature","document":note,"key":"a","bib_file":"book.bib","offset":0}),
    ] {
        let request: Request = serde_json::from_value(frame)?;
        let capability = request.writing_capability().unwrap();
        if !negotiation::WritingCapabilities::IMPLEMENTED.supports(capability) {
            let response = server.document_request(request).await;
            assert!(matches!(response, Response::Error { code, .. } if code == "unsupported_capability"));
        }
    }
    let mut watch = document_edits::RevisionWatch::default();
    assert_eq!(server.file_revision(&pdf, &mut watch).await.unwrap(), first.revision);
    let size = 4 * 1024 * 1024;
    fs::write(root.join("sample.pdf"), (0..size).map(|i| (i % 251) as u8).collect::<Vec<_>>())?;
    let mut legacy = Vec::new();
    let start = std::time::Instant::now();
    for offset in (0..size).step_by(fuzukue_server_protocol::FILE_CHUNK_BYTES) {
        let response = server.document_request(Request::ReadFileChunk {
            document_id: pdf.clone(), offset: offset as u64,
        }).await;
        ensure!(matches!(response, Response::FileChunk { .. }));
        send(&mut legacy, response).await?;
    }
    let legacy_time = start.elapsed();
    let mut stream = Vec::new();
    let start = std::time::Instant::now();
    server.send_file_stream(pdf.clone(), &mut stream).await?;
    eprintln!("pdf_bridge bytes={size} legacy_ms={:.3} stream_ms={:.3}",
        legacy_time.as_secs_f64() * 1000., start.elapsed().as_secs_f64() * 1000.);
    ensure!(stream == legacy, "File stream differs from individually requested chunks");
    assert_ne!(server.file_revision(&pdf, &mut watch).await.unwrap(), first.revision);
    drop(watch);
    fs::write(root.join("sample.pdf"), [])?;
    stream.clear();
    server.send_file_stream(pdf, &mut stream).await?;
    ensure!(matches!(serde_json::from_slice(&stream)?, Response::FileChunk { chunk, .. }
        if chunk.size == 0 && chunk.data.is_empty() && chunk.offset == 0));
    let denied = server.document_request(Request::ListFiles { toryo_id: "other".into(), relative_path: String::new() }).await;
    assert!(matches!(denied, Response::Error { .. }));
    let traversal = server.document_request(Request::ListFiles { toryo_id: "fixture-pc".into(), relative_path: "../".into() }).await;
    assert!(matches!(traversal, Response::Error { .. }));
    let Response::DocumentRead { snapshot, .. } = server.document_request(Request::ReadDocument { document_id: note.clone() }).await else { anyhow::bail!("text read failed") };
    assert_eq!(snapshot.text, "first");

    let (client, server_io) = tokio::io::duplex(8192);
    let (client_read, mut client_write) = tokio::io::split(client);
    let (server_read, server_write) = tokio::io::split(server_io);
    let server = Arc::new(server);
    let task = tokio::spawn(async move { server.client(server_read, server_write).await });
    let mut client_read = BufReader::new(client_read);
    let request = serde_json::to_vec(&Request::WatchFile { document_id: note.clone(), revision: snapshot.revision })?;
    client_write.write_all(&request).await?;
    client_write.write_all(b"\n").await?;
    fs::write(root.join("note.txt"), "external change")?;
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(10), client_read.read_line(&mut response)).await??;
    let event: Response = serde_json::from_str(&response)?;
    assert!(matches!(event, Response::FileChanged { document_id, revision: Some(revision) }
        if document_id == note && revision == fuzukue_server_protocol::DocumentSnapshot::new("external change".into()).revision));
    drop(client_write);
    drop(client_read);
    tokio::time::timeout(Duration::from_secs(5), task).await???;
    serving.abort();
    Ok(())
}

#[cfg(any(target_os = "linux", windows))]
async fn large_document_frames(server: &Server, id: &str, path: &Path, revision: String) -> Result<()> {
    use fuzukue_server_protocol::{
        DocumentEditProposal, DocumentSnapshot, DocumentWriteOutcome, MAX_DOCUMENT_BYTES,
    };
    async fn exchange(server: &Server, request: Request, modern: bool) -> Result<Response> {
        let mut input = Vec::new();
        if modern {
            serde_json::to_writer(&mut input, &Request::Hello { offer: Hello::local(&[]).with_writing() })?;
            input.push(b'\n');
        }
        serde_json::to_writer(&mut input, &request)?;
        input.push(b'\n');
        let mut output = Vec::new();
        server.client(&input[..], &mut output).await?;
        let mut frames = output.split_inclusive(|&b| b == b'\n');
        if modern {
            let Response::HelloAck { ack } = serde_json::from_slice(frames.next().unwrap())?
                else { anyhow::bail!("missing negotiation") };
            ensure!(ack.writing().large_documents);
        }
        let line = frames.next().context("missing reply")?;
        ensure!(line.len() as u64 <= MAX_REQUEST && frames.next().is_none());
        Ok(serde_json::from_slice(line)?)
    }
    let suffix = "\r\n日本語🚀\\\"";
    let large = DocumentSnapshot::new("\x01".repeat(MAX_DOCUMENT_BYTES - suffix.len()) + suffix);
    let write = |text: String, expected: &str| Request::WriteDocument {
        document_id: id.into(), operation_id: "save-large".into(),
        expected_revision: expected.into(), text,
    };
    let read = || Request::ReadDocument { document_id: id.into() };
    let save = write(large.text.clone(), &revision);
    ensure!(matches!(exchange(server, save.clone(), false).await?,
        Response::Error { code, .. } if code == "unsupported_capability"));
    ensure!(matches!(exchange(server, save.clone(), true).await?,
        Response::DocumentWrite { outcome: DocumentWriteOutcome::Saved { revision, .. }, .. }
        if revision == large.revision));
    ensure!(std::fs::read(path)? == large.text.as_bytes());
    ensure!(matches!(exchange(server, read(), false).await?,
        Response::Error { code, .. } if code == "file_too_large"));
    ensure!(matches!(exchange(server, read(), true).await?,
        Response::DocumentRead { snapshot, .. } if snapshot == large));
    ensure!(matches!(exchange(server, save, true).await?,
        Response::DocumentWrite { outcome: DocumentWriteOutcome::RevisionChanged {
            current_revision, latest: Some(text) }, .. } if text == large.text && current_revision == large.revision));
    let proposal = DocumentEditProposal {
        text: "\x02".repeat(MAX_DOCUMENT_BYTES), base_revision: large.revision.clone(),
    };
    let request = Request::PreviewDocumentEdit {
        document_id: id.into(), base: large.clone(), proposal: proposal.clone(),
    };
    ensure!(matches!(exchange(server, request, true).await?,
        Response::DocumentEditPreview { preview, .. }
        if preview.text == proposal.text && preview.current_revision == large.revision));
    for invalid in [large.text.clone() + "!", "bad\0text".into()] {
        ensure!(matches!(exchange(server, write(invalid, &large.revision), true).await?, Response::Error { .. }));
        ensure!(std::fs::read(path)? == large.text.as_bytes());
    }
    Ok(())
}
