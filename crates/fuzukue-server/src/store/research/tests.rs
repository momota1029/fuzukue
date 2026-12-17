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
