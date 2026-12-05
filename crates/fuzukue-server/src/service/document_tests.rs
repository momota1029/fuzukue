use super::*;
use serde_json::json;
use std::{path::Path, sync::Barrier};

pub(super) fn fixture(home: &Path) -> Result<Server> {
    Ok(Server {
        home: home.to_owned(),
        settings: toml::from_str("port = 0\ntoryo = []\n[models]\nfront = 'fixture'")?,
        store: Store::open(&home.join("conversations.sqlite3"))?,
        desk: Desk::default(),
        memory_mcp: toryo_core::AgentMcpConnection {
            url: String::new(),
            bearer: String::new(),
        },
        changed: watch::channel(()).0,
        wake_jobs: Notify::new(),
        draft_sessions: Default::default(),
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
