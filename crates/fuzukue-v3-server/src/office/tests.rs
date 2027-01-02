use super::*;
use fuzukue_v3::PermissionMode;
use std::{sync::Arc, time::Duration};
use tokio::{
    runtime::{Builder, Runtime},
    sync::Semaphore,
};

fn host(dir: &Path) -> Result<(Runtime, Server)> {
    let runtime = Builder::new_current_thread().enable_all().build()?;
    let root = dir.join("papers");
    fs::create_dir_all(&root)?;
    let home = dir.join("state");
    let store = Store::open(&root, &home)?;
    let server = Server {
        memory: Default::default(),
        running: Default::default(),
        office: Arc::new(Office::open(&home)),
        tickets: Default::default(),
        address: "127.0.0.1:0".parse()?,
        local_rpc: true,
        desktop: Some("private".into()),
        store: Arc::new(Mutex::new(store)),
        previews: Default::default(),
        home,
        space: String::new(),
        demo: true,
        development: false,
        manage_workspaces: false,
        chat: fuzukue_v3_chat::Config::demo(),
        runtime: runtime.handle().clone(),
        jobs: Arc::new(Semaphore::new(MAX_JOBS)),
    };
    Ok((runtime, server))
}

fn task(id: &str) -> Reservation {
    Reservation {
        id: id.into(),
        message: format!("依頼 {id}"),
        ..Reservation::default()
    }
}

fn request(server: &Server, action: Action) -> Result<Board> {
    let Reply::Office { board } = server.office("private", action)? else {
        panic!()
    };
    Ok(board)
}

fn change(server: &Server, id: &str, change: Change) -> Result<Board> {
    change_at(server, id, 0, change)
}

fn change_at(server: &Server, id: &str, generation: u64, change: Change) -> Result<Board> {
    request(
        server,
        Action::Change {
            id: id.into(),
            generation,
            change,
        },
    )
}

#[test]
fn only_the_owning_desktop_can_use_the_queue() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_runtime, mut server) = host(dir.path())?;
    assert!(server.office("", Action::List).is_err());
    assert!(server
        .office(
            "other",
            Action::Enqueue {
                jobs: vec![task("a")]
            }
        )
        .is_err());
    server.desktop = None;
    server.development = true;
    server.manage_workspaces = true;
    assert!(server.office("", Action::List).is_err());
    assert!(server.office("private", Action::List).is_err());
    assert!(!server.home.join("office.json").exists());
    Ok(())
}

#[test]
fn standalone_restart_does_not_archive_a_desktop_reservation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_runtime, server) = host(dir.path())?;
    let mut job = task("a");
    job.file = DIALOGUE.into();
    request(&server, Action::Enqueue { jobs: vec![job] })?;
    server
        .store
        .lock()
        .unwrap()
        .close_thread(DIALOGUE, Some(5))?;
    drop(server);

    let (_runtime, mut server) = host(dir.path())?;
    server.desktop = None;
    server.archive_due(u64::MAX)?;
    assert!(!server.store.lock().unwrap().thread(DIALOGUE)?.archived);
    assert!(server.idle());
    Ok(())
}

#[test]
fn auto_archive_waits_for_the_last_scheduled_run() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_runtime, server) = host(dir.path())?;
    let mut job = task("a");
    job.file = DIALOGUE.into();
    request(&server, Action::Enqueue { jobs: vec![job] })?;
    let board = request(
        &server,
        Action::Schedule {
            id: "a".into(),
            trigger: fuzukue_v3::office::Trigger::Interval { minutes: 30 },
            limit: 1,
        },
    )?;
    let due = board.schedules[0].next_at;
    {
        let mut guard = server.office.queue.lock().unwrap();
        guard.as_mut().unwrap().entries[0].job.status = Status::Done;
    }
    server
        .store
        .lock()
        .unwrap()
        .close_thread(DIALOGUE, Some(5))?;
    server.archive_due(u64::MAX)?;
    assert!(!server.store.lock().unwrap().thread(DIALOGUE)?.archived);
    {
        let mut guard = server.office.queue.lock().unwrap();
        let queue = guard.as_mut().unwrap();
        queue.run_schedules(&mut server.store.lock().unwrap(), true, due)?;
        assert_eq!(queue.entries.len(), 2);
        assert_eq!(queue.entries[1].job.status, Status::Queued);
        queue.entries[1].job.status = Status::Done;
    }
    server.archive_due(u64::MAX)?;
    assert!(server.store.lock().unwrap().thread(DIALOGUE)?.archived);
    Ok(())
}

#[test]
fn validate_batch_before_creating_threads_and_keep_retry_idempotent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_runtime, server) = host(dir.path())?;
    let mut a = task("a");
    a.after.push("b".into());
    let mut b = task("b");
    b.after.push("a".into());
    assert!(request(
        &server,
        Action::Enqueue {
            jobs: vec![a.clone()]
        }
    )
    .is_err());
    assert!(request(
        &server,
        Action::Enqueue {
            jobs: vec![a.clone(), b.clone()]
        }
    )
    .is_err());
    b.after.clear();
    b.permission = PermissionMode::Auto;
    assert!(request(
        &server,
        Action::Enqueue {
            jobs: vec![a.clone(), b.clone()]
        }
    )
    .is_err());
    assert_eq!(server.store.lock().unwrap().threads().len(), 1);
    b.permission = PermissionMode::Plan;
    b.held = true;
    let batch = Action::Enqueue { jobs: vec![a, b] };
    let board = request(&server, batch.clone())?;
    assert_eq!(board.jobs[0].status, Status::Blocked);
    assert_eq!(board.jobs[1].status, Status::Held);
    assert!(server.idle());
    assert!(change(&server, "b", Change::After(vec!["a".into()])).is_err());
    assert!(change(&server, "a", Change::After(vec!["missing".into()])).is_err());
    assert_eq!(change(&server, "b", Change::Up)?.jobs[0].id, "b");
    assert_eq!(change(&server, "a", Change::Up)?.jobs[0].id, "a");
    change(&server, "b", Change::Resume)?;
    assert!(!server.idle());
    change(&server, "b", Change::Hold)?;
    change(&server, "b", Change::Cancel)?;
    assert!(server.idle());
    let retry = request(&server, batch)?;
    assert_eq!(retry.jobs[1].file, board.jobs[1].file);
    assert_eq!(retry.jobs[1].status, Status::Cancelled);
    assert_eq!(server.store.lock().unwrap().threads().len(), 3);
    assert!(request(
        &server,
        Action::Enqueue {
            jobs: vec![task("a")]
        }
    )
    .is_err());
    assert_eq!(
        change(&server, "a", Change::After(vec![]))?.jobs[0].status,
        Status::Queued
    );
    Ok(())
}

#[test]
fn background_drains_after_restart_and_obeys_dependencies_without_a_client() -> Result<()> {
    let dir = tempfile::tempdir()?;
    {
        let (_runtime, server) = host(dir.path())?;
        let mut a = task("a");
        a.file = DIALOGUE.into();
        let mut b = task("b");
        b.file = DIALOGUE.into();
        b.after.push(a.id.clone());
        let mut c = task("c");
        c.held = true;
        request(
            &server,
            Action::Enqueue {
                jobs: vec![b, a, c, task("d")],
            },
        )?;
    }
    let (runtime, server) = host(dir.path())?;
    assert!(!server.idle());
    server.start_office();
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(12), async {
            while !server.idle() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
    })?;
    let board = request(&server, Action::List)?;
    assert_eq!(board.jobs.len(), 4);
    assert_eq!(board.jobs[2].status, Status::Held);
    assert_eq!(
        board
            .jobs
            .iter()
            .filter(|j| j.status == Status::Done)
            .count(),
        3,
        "{board:?}"
    );
    let doc = server.store.lock().unwrap().doc(DIALOGUE)?;
    let turns = &doc.room(DIALOGUE, "").unwrap().turns;
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].message, "依頼 a");
    assert_eq!(turns[1].message, "依頼 b");
    assert!(change(&server, "a", Change::Retry).is_err());
    Ok(())
}

#[test]
fn interrupted_or_unrecorded_attempts_need_explicit_retry() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let first = {
        let (_runtime, server) = host(dir.path())?;
        let mut b = task("b");
        b.after.push("a".into());
        request(
            &server,
            Action::Enqueue {
                jobs: vec![task("a"), b, task("c")],
            },
        )?;
        // Claim and persist, but never poll the runners before shutdown.
        server.dispatch()?;
        let jobs = request(&server, Action::List)?.jobs;
        assert_eq!(jobs[0].status, Status::Running);
        assert_eq!(jobs[1].status, Status::Blocked);
        assert_eq!(jobs[2].status, Status::Running);
        server
            .store
            .lock()
            .unwrap()
            .commit(&jobs[2].file, Default::default())?;
        jobs[0].clone()
    };
    let (_runtime, server) = host(dir.path())?;
    server.dispatch()?;
    assert!(server.idle());
    let board = request(&server, Action::List)?;
    assert_eq!(board.jobs[0].status, Status::Attention);
    assert_eq!(board.jobs[1].status, Status::Blocked);
    assert_eq!(board.jobs[2].status, Status::Attention);
    assert!(change(&server, "a", Change::Dismiss)?.jobs[0].seen);
    server.dispatch()?;
    assert!(server.idle());
    let queued = change(&server, "a", Change::Retry)?;
    assert_eq!(queued.jobs[0].generation, first.generation + 1);
    assert!(queued.jobs[0].turn.is_empty());
    assert!(change_at(&server, "a", first.generation, Change::Cancel).is_err());
    server.dispatch()?;
    let retry = request(&server, Action::List)?;
    assert_ne!(retry.jobs[0].turn, first.turn);
    assert_eq!(retry.jobs[0].file, first.file);
    assert_eq!(retry.jobs[0].status, Status::Running);
    let job = &retry.jobs[0];
    assert!(server
        .stop_turn((job.file.clone(), String::new(), job.turn.clone()), false)
        .is_err());
    assert_eq!(job.generation, queued.jobs[0].generation);
    assert!(change_at(&server, "a", first.generation, Change::Cancel).is_err());
    assert!(!server.running.lock().unwrap().is_empty());
    change_at(&server, "a", job.generation, Change::Cancel)?;
    assert!(server.running.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn current_turn_and_usage_include_direct_dialogues_without_double_counting() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_runtime, server) = host(dir.path())?;
    let mut doc = store::Document::default();
    doc.room_mut("")?.turns.push(Turn {
        id: "one".into(),
        phase: Phase::Done,
        message: "first".into(),
        reply: "finished".into(),
        input_tokens: 4,
        output_tokens: 5,
        ..Default::default()
    });
    server.store.lock().unwrap().commit(DIALOGUE, doc.clone())?;
    let first = request(&server, Action::List)?;
    assert_eq!(first.input_tokens, 4);
    assert!(!first.jobs[0].managed);
    assert!(change(&server, &first.jobs[0].id, Change::Dismiss)?.jobs[0].seen);
    doc.room_mut("")?.turns.push(Turn {
        id: "two".into(),
        phase: Phase::Running,
        model: "codex".into(),
        message: "next".into(),
        input_tokens: 8,
        output_tokens: 9,
        progress: vec![ChatUpdate::Message {
            text: "checking".into(),
        }],
        ..Default::default()
    });
    server.store.lock().unwrap().commit(DIALOGUE, doc)?;
    fs::write(server.home.join("routing-usage.json"), "[1,2]")?;
    let next = request(&server, Action::List)?;
    assert_eq!((next.input_tokens, next.output_tokens), (13, 16));
    assert_eq!(next.jobs[0].status, Status::Running);
    assert_eq!(next.jobs[0].detail, "checking");
    assert!(!next.jobs[0].seen);
    assert!(change(&server, &first.jobs[0].id, Change::Dismiss).is_err());
    Ok(())
}

#[test]
fn conflicting_roots_wait_and_changed_bindings_never_dispatch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_runtime, server) = host(dir.path())?;
    let mut a = task("a");
    a.permission = PermissionMode::Auto;
    a.workspaces.push(fuzukue_v3::PRIMARY.into());
    a.message = "[../private] 編集".into();
    assert!(request(
        &server,
        Action::Enqueue {
            jobs: vec![a.clone()]
        }
    )
    .is_err());
    a.message = "編集".into();
    let jobs = request(&server, Action::Enqueue { jobs: vec![a] })?.jobs;
    assert_eq!(jobs[0].workspaces, vec![fuzukue_v3::PRIMARY]);
    {
        let mut store = server.store.lock().unwrap();
        let root = store.folders.development_path(fuzukue_v3::PRIMARY)?;
        store.command_roots.insert(
            "other".into(),
            Claim {
                queued: false,
                roots: vec![root.join("nested")],
                paths: vec![],
            },
        );
        assert!(!store.command_conflict(true, &[dir.path().join("separate")], &[]));
    }
    server.dispatch()?;
    assert_eq!(
        request(&server, Action::List)?.jobs[0].status,
        Status::Queued
    );
    {
        let mut store = server.store.lock().unwrap();
        store.command_roots.clear();
        store.develop(
            &jobs[0].file,
            Some(vec![fuzukue_v3::PRIMARY.into()]),
            vec![],
        )?;
    }
    server.dispatch()?;
    assert_eq!(
        request(&server, Action::List)?.jobs[0].status,
        Status::Attention
    );
    assert!(server.running.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn decisions_block_successors_until_the_owner_resolves_a_finished_reply() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_runtime, server) = host(dir.path())?;
    let mut b = task("b");
    b.after.push("a".into());
    request(
        &server,
        Action::Enqueue {
            jobs: vec![task("a"), b],
        },
    )?;
    server.dispatch()?;
    let file = request(&server, Action::List)?.jobs[0].file.clone();
    {
        let mut store = server.store.lock().unwrap();
        let mut doc = store.doc(&file)?;
        let turn = &mut doc.room_mut("")?.turns[0];
        turn.phase = Phase::Done;
        turn.needs_input = true;
        turn.reply = "AとBのどちら？".into();
        turn.input_tokens = 42;
        store.commit(&file, doc)?;
    }
    let board = request(&server, Action::List)?;
    assert_eq!(board.jobs[0].status, Status::Attention);
    assert!(board.jobs[0].needs_input);
    assert_eq!(board.input_tokens, 42);
    assert!(change(&server, "a", Change::Resolve).is_err());
    for phase in [Phase::Failed, Phase::Done] {
        let mut store = server.store.lock().unwrap();
        let mut doc = store.doc(&file)?;
        doc.room_mut("")?.turns.push(Turn {
            id: format!("followup-{phase:?}"),
            phase,
            demo: Some(server.demo),
            permission: Some(PermissionMode::Plan),
            message: "A".into(),
            reply: "Aを使用".into(),
            ..Default::default()
        });
        store.commit(&file, doc)?;
        drop(store);
        if phase == Phase::Failed {
            assert!(change(&server, "a", Change::Resolve).is_err());
            assert_eq!(
                request(&server, Action::List)?.jobs[1].status,
                Status::Blocked
            );
        }
    }
    let board = change(&server, "a", Change::Resolve)?;
    assert_eq!(board.jobs[0].status, Status::Done);
    assert_eq!(board.jobs[1].status, Status::Queued);
    assert_eq!(board.input_tokens, 42);
    Ok(())
}

#[test]
fn only_explicitly_disjoint_git_areas_can_share_a_queued_root() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_runtime, server) = host(dir.path())?;
    let mut store = server.store.lock().unwrap();
    let root = dir.path().join("repo");
    store.command_roots.insert(
        "other".into(),
        Claim {
            queued: true,
            roots: vec![root.clone()],
            paths: vec!["src".into()],
        },
    );
    let check =
        |root: &Path, paths: &[String]| store.command_conflict(true, &[root.to_path_buf()], paths);
    assert!(check(&root, &[]));
    assert!(check(&root, &["src/file.rs".into()]));
    assert!(check(&root.join("nested"), &["docs".into()]));
    assert!(!check(&root, &["docs".into()]));
    assert!(areas(None, "[docs] test").is_empty());
    assert!(areas(Some(&Default::default()), "[docs] test").is_empty());
    Ok(())
}

#[test]
fn invalid_development_scope_cannot_become_an_unrestricted_direct_run() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_runtime, server) = host(dir.path())?;
    let aliases = vec![fuzukue_v3::PRIMARY.to_owned()];
    server
        .store
        .lock()
        .unwrap()
        .develop(DIALOGUE, None, aliases.clone())?;
    let query = |message: &str| {
        server.ask(
            None,
            None,
            PermissionMode::Auto,
            Some(CommandContext {
                workspaces: aliases.clone(),
                apps: None,
            }),
            false,
            None,
            None,
            DIALOGUE.into(),
            None,
            message.into(),
            "turn".into(),
            None,
            vec![],
            String::new(),
            vec![],
            vec![],
            Default::default(),
            String::new(),
            Default::default(),
            None,
        )
    };
    assert!(query("[../escape] update").is_err());
    assert!(query("[docs] update").is_err());
    let team = fuzukue_v3::AgentRun {
        workers: 1,
        ..Default::default()
    };
    assert!(check_scope(true, Some(&team), "[../escape] update").is_err());
    check_scope(true, Some(&team), "[docs] update")?;
    assert!(request(&server, Action::List)?.jobs.is_empty());
    query("update")?;
    let board = request(&server, Action::List)?;
    assert_eq!(board.jobs[0].workspaces, aliases);
    assert!(board.jobs[0].paths.is_empty());
    Ok(())
}

#[test]
fn corrupt_queue_cannot_execute_or_be_overwritten_by_a_new_request() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().join("state");
    fs::create_dir(&home)?;
    fs::write(home.join("office.json"), "{")?;
    let (_runtime, server) = host(dir.path())?;
    assert!(server.dispatch().is_err());
    assert!(request(
        &server,
        Action::Enqueue {
            jobs: vec![task("a")]
        }
    )
    .is_err());
    assert!(server.idle());
    assert_eq!(server.store.lock().unwrap().threads().len(), 1);
    assert_eq!(fs::read_to_string(home.join("office.json"))?, "{");
    Ok(())
}

#[test]
fn budget_counts_a_turn_once_and_holds_only_the_queue_until_reset() -> Result<()> {
    use fuzukue_v3::office::Budget;
    let dir = tempfile::tempdir()?;
    let (_runtime, server) = host(dir.path())?;
    let settings = |tokens, hours, parallel| Action::Budget {
        budget: Budget {
            tokens,
            hours,
            parallel,
        },
    };
    for invalid in [
        settings(1, 0, 1),
        settings(100, 169, 1),
        settings(1, 1, 0),
        settings(1, 1, 9),
    ] {
        assert!(request(&server, invalid).is_err());
    }
    request(&server, settings(100, 1, 1))?;
    let jobs = request(
        &server,
        Action::Enqueue {
            jobs: vec![task("a"), task("b"), task("c")],
        },
    )?
    .jobs;
    server.dispatch()?;
    let list = request(&server, Action::List)?;
    assert_eq!(
        list.jobs
            .iter()
            .filter(|j| j.status == Status::Running)
            .count(),
        1
    );
    {
        let mut store = server.store.lock().unwrap();
        let file = &jobs[0].file;
        let mut doc = store.doc(file)?;
        let turn = &mut doc.room_mut("")?.turns[0];
        turn.input_tokens = 95;
        turn.output_tokens = 5;
        store.commit(file, doc)?;
    }
    assert_eq!(request(&server, Action::List)?.team.used, 100);
    {
        let mut store = server.store.lock().unwrap();
        let file = &jobs[0].file;
        let mut doc = store.doc(file)?;
        doc.room_mut("")?.turns[0].phase = Phase::Failed;
        store.commit(file, doc)?;
    }
    server.dispatch()?;
    let board = request(&server, Action::List)?;
    assert_eq!(board.team.used, 100);
    assert!(board.jobs[1..]
        .iter()
        .all(|j| j.status == Status::Blocked && j.detail.contains("予算")));
    assert_eq!(change(&server, "a", Change::Retry)?.team.used, 100);
    let mut restored = Queue::read(&server.home)?;
    assert!(restored.next_wake().is_some());
    let deadline = board.team.resets_at;
    assert!(!restored.team.roll(deadline - 1));
    assert!(restored.team.roll(deadline));
    assert_eq!(restored.capacity().used, 0);
    assert_eq!(restored.capacity().slots, 1);
    assert!(restored.next_wake().is_none());
    assert_eq!(request(&server, settings(0, 1, 4))?.team.used, 100);
    Ok(())
}

#[test]
fn legacy_queue_and_explicit_remember_forget_survive_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_runtime, server) = host(dir.path())?;
    let root = fuzukue_v3::PRIMARY.to_owned();
    let remember = |text: &str| Action::Remember {
        workspace: root.clone(),
        text: text.to_owned(),
        skill: false,
    };
    assert!(server.office("other", remember("private")).is_err());
    assert!(request(&server, remember("")).is_err());
    assert!(request(&server, remember(&"x".repeat(2001))).is_err());
    let state = request(&server, remember("prefer examples"))?;
    assert_eq!(state.team.notes.len(), 1);
    assert_eq!(
        request(&server, remember("prefer examples"))?
            .team
            .notes
            .len(),
        1
    );
    drop(server);
    let (_runtime, server) = host(dir.path())?;
    let id = state.team.notes[0].id.clone();
    assert_eq!(request(&server, Action::List)?.team.notes[0].id, id);
    request(&server, Action::Forget { id })?;
    let mut a = task("a");
    a.held = true;
    request(&server, Action::Enqueue { jobs: vec![a] })?;
    let path = server.home.join("office.json");
    drop(server);
    let mut old: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(old["team"]["memory"], serde_json::json!([]));
    old.as_object_mut().unwrap().remove("team");
    let entry = old["entries"][0].as_object_mut().unwrap();
    entry.remove("head");
    entry.remove("answer");
    entry.remove("answer_to");
    for key in [
        "generation",
        "branch",
        "integrated",
        "can_integrate",
        "activity",
        "updated_at",
    ] {
        entry
            .get_mut("job")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(key);
    }
    fs::write(path, serde_json::to_vec(&old)?)?;
    let (_runtime, server) = host(dir.path())?;
    let board = request(&server, Action::List)?;
    assert_eq!(board.jobs[0].status, Status::Held);
    assert_eq!(board.jobs[0].generation, 0);
    assert_eq!(board.team.budget.tokens, 0);
    assert!(board.team.notes.is_empty());
    Ok(())
}

#[test]
fn a_queued_answer_never_drifts_to_an_intervening_turn() -> Result<()> {
    use fuzukue_v3::office::{Answer, Budget};
    let dir = tempfile::tempdir()?;
    let (_runtime, server) = host(dir.path())?;
    let file = request(
        &server,
        Action::Enqueue {
            jobs: vec![task("choice")],
        },
    )?
    .jobs[0]
        .file
        .clone();
    server.dispatch()?;
    let turn = {
        let mut store = server.store.lock().unwrap();
        let mut doc = store.doc(&file)?;
        let t = &mut doc.room_mut("")?.turns[0];
        t.phase = Phase::Done;
        t.reply = "A or B?".into();
        t.needs_input = true;
        t.input_tokens = 10;
        let id = t.id.clone();
        store.commit(&file, doc)?;
        id
    };
    request(
        &server,
        Action::Budget {
            budget: Budget {
                tokens: 1,
                ..Default::default()
            },
        },
    )?;
    let jobs = request(
        &server,
        Action::Answers {
            answers: vec![Answer {
                id: "choice".into(),
                turn,
                message: "B".into(),
            }],
        },
    )?
    .jobs;
    assert_eq!(jobs[0].status, Status::Blocked);
    assert_eq!(jobs[0].generation, 1);
    assert!(change(&server, "choice", Change::Cancel).is_err());
    {
        let mut store = server.store.lock().unwrap();
        let mut doc = store.doc(&file)?;
        doc.room_mut("")?.turns.push(Turn {
            id: "newer".into(),
            phase: Phase::Done,
            message: "new task".into(),
            ..Default::default()
        });
        store.commit(&file, doc)?;
    }
    request(
        &server,
        Action::Budget {
            budget: Budget::default(),
        },
    )?;
    server.dispatch()?;
    let board = request(&server, Action::List)?;
    assert_eq!(board.jobs[0].status, Status::Attention);
    assert!(board.jobs[0].detail.contains("対話が更新"));
    assert!(change_at(&server, "choice", jobs[0].generation, Change::Retry).is_err());
    assert_eq!(
        server
            .store
            .lock()
            .unwrap()
            .doc(&file)?
            .room(&file, "")
            .unwrap()
            .turns
            .len(),
        2
    );
    Ok(())
}
