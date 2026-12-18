use super::*;
use std::sync::Barrier;

fn content(text: &str) -> QuestionContent {
    QuestionContent {
        text: text.into(),
        sources: vec![],
        open_points: vec![],
        reviewed_through: 0,
        archived: false,
    }
}

fn race<T: Send>(
    a: &Store,
    b: &Store,
    operation: impl Fn(&Store, usize) -> Result<T> + Sync,
) -> Result<[T; 2]> {
    let start = Barrier::new(2);
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            start.wait();
            operation(b, 1)
        });
        start.wait();
        let local = operation(a, 0);
        Ok([local?, writer.join().unwrap()?])
    })
}

#[test]
fn concurrent_saves_and_duplicate_posts_are_serialized_across_connections() -> Result<()> {
    let home = tempfile::tempdir()?;
    let path = home.path().join("db");
    let a = Store::open(&path)?;
    let b = Store::open(&path)?;
    let id = a.create("Concurrent")?.id;
    let saved = race(&a, &b, |db, _| {
        db.save_question(&id, "q", 0, &content("one"))
    })?;
    assert_eq!(saved, [Action::Accepted(1), Action::Accepted(1)]);
    let edited = race(&a, &b, |db, n| {
        db.save_question(&id, "q", 1, &content(&format!("edit{n}")))
    })?;
    assert!(edited.contains(&Action::Accepted(2)) && edited.contains(&Action::Conflict));
    let sent = race(&a, &b, |db, _| {
        db.admit_post(&id, "same", "ask", &[], Some(("q", 2)))
    })?;
    assert!(sent.contains(&Admission::New(1)) && sent.contains(&Admission::Replay(1)));
    assert_eq!(
        b.admit_post(&id, "same", "changed", &[], Some(("q", 2)))?,
        Admission::Conflict
    );
    assert_eq!(
        a.admit_post(&id, "same", "ask", &[], Some(("q", 1)))?,
        Admission::Conflict
    );
    let turn = a.active_turn(&id)?.unwrap();
    a.checkpoint(
        &turn,
        None,
        None,
        &[EventBody::TurnFinished {
            outcome: "cancelled".into(),
        }],
    )?;
    let sent = race(&a, &b, |db, n| {
        db.admit_post(&id, &format!("new{n}"), "ask", &[], Some(("q", 2)))
    })?;
    assert!(sent.contains(&Admission::New(3)) && sent.contains(&Admission::Busy));
    let (_, events, _) = b.get_question(&id, "q", 0)?.unwrap();
    assert_eq!(
        events.iter().map(|e| e.handoff_cursor).collect::<Vec<_>>(),
        vec![1, 1, 3]
    );
    Ok(())
}

#[test]
fn upgrade_leaves_old_history_alone_and_an_aborted_link_rolls_back_admission() -> Result<()> {
    let home = tempfile::tempdir()?;
    let path = home.path().join("db");
    let old = Store::open(&path)?;
    let thread = old.create("Legacy")?.id;
    old.admit(&thread, "old", "historic")?;
    let turn = old.active_turn(&thread)?.unwrap();
    old.checkpoint(
        &turn,
        None,
        None,
        &[EventBody::TurnFinished {
            outcome: "completed".into(),
        }],
    )?;
    let history = serde_json::to_value(old.get(&thread)?)?;
    old.write(|tx| {
        Ok(tx.execute_batch(
        "DROP TABLE research_events; DROP TABLE research_handoffs; DROP TABLE research_questions;"
    )?)
    })?;
    drop(old);

    let db = Store::open(&path)?;
    assert_eq!(db.admit(&thread, "old", "historic")?, Admission::Replay(1));
    assert!(db.list_questions(&thread, "")?.unwrap().0.is_empty());
    db.save_question(&thread, "q", 0, &content("historic"))?;
    assert_eq!(
        db.admit_post(&thread, "old", "historic", &[], Some(("q", 1)))?,
        Admission::Conflict
    );
    db.write(|tx| {
        Ok(tx.execute_batch(
            "CREATE TEMP TRIGGER interrupt BEFORE INSERT ON research_events
         BEGIN SELECT raise(ABORT, 'injected interruption'); END;",
        )?)
    })?;
    assert!(db
        .admit_post(&thread, "post", "historic", &[], Some(("q", 1)))
        .is_err());
    drop(db);

    let db = Store::open(&path)?;
    assert_eq!(serde_json::to_value(db.get(&thread)?)?, history);
    assert!(db.get_question(&thread, "q", 0)?.unwrap().1.is_empty());
    assert_eq!(
        db.admit_post(&thread, "post", "historic", &[], Some(("q", 1)))?,
        Admission::New(3)
    );
    Ok(())
}

#[test]
fn pages_resume_by_exact_cursor_across_gaps_and_independent_handoffs() -> Result<()> {
    let home = tempfile::tempdir()?;
    let db = Store::open(&home.path().join("db"))?;
    let id = db.create("Pages")?.id;
    for n in 0..18 {
        db.save_question(&id, &format!("q{n:02}"), 0, &content("same"))?;
    }
    let (first, more) = db.list_questions(&id, "")?.unwrap();
    assert!(more);
    let (tail, more) = db
        .list_questions(&id, &first.last().unwrap().question_id)?
        .unwrap();
    assert!(!more);
    assert_eq!(first.len() + tail.len(), 18);
    db.admit_post(&id, "post", "Message", &[], Some(("q00", 1)))?;
    let turn = db.active_turn(&id)?.unwrap();
    db.checkpoint(
        &turn,
        None,
        None,
        &[EventBody::ReplyPreview {
            text: "live".into(),
            replace: false,
        }],
    )?;
    let progress = EventBody::Progress {
        text: "progress".into(),
        worker_report: None,
    };
    db.checkpoint(&turn, None, None, &vec![progress; 50])?;
    db.checkpoint(
        &turn,
        None,
        None,
        &[EventBody::TurnFinished {
            outcome: "completed".into(),
        }],
    )?;
    let (question, events, more) = db.get_question(&id, "q00", 0)?.unwrap();
    assert!(more);
    assert_eq!(question.latest_cursor, 53);
    assert_eq!(events[1].event.cursor, 3);
    let last = events.last().unwrap().event.cursor;
    let (_, tail, more) = db.get_question(&id, "q00", last)?.unwrap();
    assert!(!more);
    assert_eq!(tail.first().unwrap().event.cursor, last + 1);
    assert_eq!(events.len() + tail.len(), 52);
    Ok(())
}

#[test]
fn overview_sweeps_all_pages_and_isolates_equal_ids_and_late_activity() -> Result<()> {
    use fuzukue_server_protocol::{research_desk::OVERVIEW_PAGE, Response};
    let home = tempfile::tempdir()?;
    let path = home.path().join("db");
    let db = Store::open(&path)?;
    let a = db.create("Same")?.id;
    let b = db.create("Same")?.id;
    for n in 0..OVERVIEW_PAGE + 3 {
        db.save_question(&a, &format!("q{n}"), 0, &content("one"))?;
    }
    db.save_question(&b, "q0", 0, &content("two"))?;
    let Response::ResearchOverview { page } = db.research_overview(0, None)? else {
        panic!()
    };
    assert_eq!(page.rows.len(), OVERVIEW_PAGE);
    assert!(page.has_more);
    let Response::ResearchOverview { page: tail } =
        db.research_overview(page.rows.last().unwrap().sequence, Some(page.through))?
    else {
        panic!()
    };
    assert!(!tail.has_more);
    assert_eq!(tail.rows.len(), 4);
    for thread in [&a, &b] {
        assert_eq!(
            db.admit_post(thread, "request", "explicit", &[], Some(("q0", 1)))?,
            Admission::New(1)
        );
        assert_eq!(
            db.admit_post(thread, "request", "explicit", &[], Some(("q0", 1)))?,
            Admission::Replay(1)
        );
        db.checkpoint(
            &db.active_turn(thread)?.unwrap(),
            None,
            None,
            &[EventBody::Progress {
                text: "checking".into(),
                worker_report: None,
            }],
        )?;
    }
    let Response::ResearchOverview { page: delta } = db.research_overview(page.through, None)?
    else {
        panic!()
    };
    assert_eq!(delta.rows.len(), 2);
    assert!(delta
        .rows
        .iter()
        .all(|r| r.activity.running == 1 && r.activity.latest == 2));
    db.checkpoint(
        &db.active_turn(&a)?.unwrap(),
        None,
        None,
        &[
            EventBody::ReplyDelta {
                text: "evidence".into(),
                document_edit: None,
            },
            EventBody::TurnFinished {
                outcome: "completed".into(),
            },
        ],
    )?;
    db.save_question(&a, "q0", 1, &content("edited"))?;
    drop(db);
    let db = Store::open(&path)?;
    let Response::ResearchOverview { page: latest } = db.research_overview(delta.through, None)?
    else {
        panic!()
    };
    assert_eq!(latest.rows.len(), 1);
    assert_eq!(latest.rows[0].thread_id, a);
    assert_eq!(latest.rows[0].activity.outcome, "evidence");
    assert_eq!(latest.rows[0].activity.running, 0);
    assert_eq!(latest.rows[0].text, "edited");
    assert_eq!(db.events_after(&b, 0)?.len(), 2);
    Ok(())
}

#[test]
fn overview_upgrades_existing_links_and_tracks_renames_without_reposting() -> Result<()> {
    use fuzukue_server_protocol::{
        source_reference::{SourceLocation, SourceReference},
        Response,
    };
    let home = tempfile::tempdir()?;
    let path = home.path().join("db");
    let db = Store::open(&path)?;
    let thread = db.create("Before")?.id;
    let mut q = content("Question");
    q.sources.push(
        SourceReference::new(
            &thread,
            "paper",
            b"abc",
            SourceLocation::Utf8Span {
                bytes: [0, 1].try_into().unwrap(),
            },
        )
        .unwrap(),
    );
    db.save_question(&thread, "q", 0, &q)?;
    db.admit_post(&thread, "once", "explicit", &[], Some(("q", 1)))?;
    db.checkpoint(
        &db.active_turn(&thread)?.unwrap(),
        None,
        None,
        &[
            EventBody::ReplyDelta {
                text: "durable".into(),
                document_edit: None,
            },
            EventBody::TurnFinished {
                outcome: "completed".into(),
            },
        ],
    )?;
    db.write(|tx|Ok(tx.execute_batch("DROP TRIGGER research_new; DROP TRIGGER research_edit; DROP TRIGGER research_title; DROP TRIGGER research_dirty; DROP TABLE research_overview; DROP TABLE research_generation;")?))?;
    drop(db);
    let db = Store::open(&path)?;
    let Response::ResearchOverview { page } = db.research_overview(0, None)? else {
        panic!()
    };
    assert_eq!(page.rows[0].sources, ["paper"]);
    assert_eq!(page.rows[0].activity.outcome, "durable");
    db.write(|tx| Ok(tx.execute("UPDATE threads SET title='After' WHERE id=?1", [&thread])?))?;
    let Response::ResearchOverview { page } = db.research_overview(page.through, None)? else {
        panic!()
    };
    assert_eq!(page.rows[0].title, "After");
    assert_eq!(db.events_after(&thread, 0)?.len(), 3);
    Ok(())
}

#[test]
fn plan_admission_reconnect_partial_failure_and_cancel_are_scoped() -> Result<()> {
    use fuzukue_server_protocol::research_desk::{PlanDispatch, PlanDestination};
    let home = tempfile::tempdir()?;
    let path = home.path().join("db");
    let db = Store::open(&path)?;
    let thread = db.create("Synthetic coast")?.id;
    let dest = PlanDestination {
        workspace: "shore".into(), project: "guide".into(), host: "fixture".into(),
        role: Default::default(), selection: ConversationModelSelection {
            model: "fixture".into(), automatic: false, fast: Default::default(), backend: None, effort: None,
        },
        permission: db.plan_permission(&thread)?, limit: 2,
    };
    let step = |n: usize| PlanDispatch {
        request_id: format!("plan-{n:032x}"), instruction: format!("Table {n}"), destination: dest.clone(),
    };
    let a = step(1);
    let other = Store::open(&path)?;
    let replies = race(&db, &other, |db, _| db.dispatch_step(&thread, &a))?;
    assert!(replies.contains(&Admission::New(1)) && replies.contains(&Admission::Replay(1)));
    let mut changed = a.clone();
    changed.destination.project = "other".into();
    assert_eq!(db.dispatch_step(&thread, &changed)?, Admission::Conflict);
    assert!(db.active_turn(&thread)?.is_none());
    assert!(matches!(db.dispatch_step(&thread, &step(2))?, Admission::New(_)));
    assert!(db.dispatch_step(&thread, &step(3)).is_err());
    assert!(db.get_question(&thread, &step(3).request_id, 0)?.is_none());
    drop(db);
    let db = Store::open(&path)?;
    assert_eq!(db.dispatch_step(&thread, &a)?, Admission::Replay(1));
    let jobs = db.active_workers()?;
    assert_eq!(jobs.len(), 2);
    assert_eq!(db.cancel_step(&thread, &a.request_id)?, 1);
    assert_eq!(db.cancel_step(&thread, &a.request_id)?, 1);
    assert_eq!(db.dispatch_step(&thread, &a)?, Admission::Conflict);
    assert_eq!(db.cancel_step(&thread, &step(3).request_id)?, 0);
    assert_eq!(db.dispatch_step(&thread, &step(3))?, Admission::Conflict);
    for job in jobs {
        assert_eq!(db.worker_cancelled(&job.id)?, job.origin == 1);
        let spec: crate::jobs::Delegate = serde_json::from_str(&job.spec)?;
        let spec = serde_json::to_value(spec)?;
        assert!(spec["generation"].is_null() && spec["closes"].is_null());
        assert!(spec["proposal"].is_object());
        db.finish_worker(&job, "failed", "No evidence", None, None, None)?;
    }
    assert!(!db.admit_external_events()?);
    db.set_permission_mode(&thread, PermissionMode::Plan)?;
    assert_eq!(db.dispatch_step(&thread, &step(4))?, Admission::Conflict);
    Ok(())
}
