use super::*;
use fuzukue_v3::{PermissionMode, PRIMARY};

fn fixture(dir: &Path, workspace: bool) -> Result<(Store, Queue)> {
    let root = dir.join("papers");
    fs::create_dir_all(&root)?;
    let mut store = Store::open(&root, &dir.join("state"))?;
    let mut queue = Queue::default();
    let mut job = Reservation {
        id: "base".into(),
        message: "確認".into(),
        held: true,
        ..Reservation::default()
    };
    if workspace {
        job.permission = PermissionMode::Auto;
        job.workspaces = vec![PRIMARY.into()];
    }
    queue.enqueue(&mut store, true, vec![job])?;
    Ok((store, queue))
}

#[test]
fn trigger_ranges_and_calendar() -> Result<()> {
    let interval = Trigger::Interval { minutes: 1 };
    assert_eq!(following(&interval, 0, 90)?, 150);
    assert_eq!(following(&interval, 150, 281)?, 330);
    // 1970-01-01 is a Thursday. Selecting today at the current time must
    // advance to the next occurrence, never schedule a second copy.
    assert_eq!(calendar(chrono::Utc, 0, None, 0, 0)?, 86400);
    assert_eq!(calendar(chrono::Utc, 0, Some(4), 0, 0)?, 7 * 86400);
    assert_eq!(calendar(chrono::Utc, 0, Some(1), 1, 1)?, 4 * 86400 + 3660);
    for bad in [
        Trigger::Interval { minutes: 0 },
        Trigger::Daily {
            hour: 24,
            minute: 0,
        },
        Trigger::Weekly {
            weekday: 0,
            hour: 10,
            minute: 0,
        },
        Trigger::After { id: "prev".into() },
    ] {
        assert!(validate_trigger(&bad, 2).is_err());
    }
    for path in [
        "../out",
        "src/../x",
        "/root",
        ".git/HEAD",
        "target/x",
        "C:/temp",
        "a\\b",
    ] {
        assert!(validate_trigger(&Trigger::Changed { path: path.into() }, 1).is_err());
    }
    assert!(validate_trigger(&interval, 0).is_err());
    assert!(validate_trigger(&interval, 366).is_err());
    Ok(())
}

#[test]
fn missed_ticks_are_coalesced_and_restarts_keep_the_same_cursor() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (mut store, mut q) = fixture(tmp.path(), false)?;
    let timer = Trigger::Interval { minutes: 1 };
    q.schedule(&store, true, "base".into(), timer.clone(), 2)?;
    let due = q.schedules[0].state.next_at;
    q.run_schedules(&mut store, true, due - 1)?;
    assert_eq!(q.entries.len(), 1);
    q.run_schedules(&mut store, true, due + 121)?;
    assert_eq!(q.schedules[0].state.next_at, due + 180);
    let mut q = Queue::read(&store.home)?;
    q.schedule(&store, true, "base".into(), timer.clone(), 2)?;
    q.run_schedules(&mut store, true, due + 241)?;
    assert_eq!(q.entries.len(), 2);
    assert_eq!(q.entries[0].job.status, Status::Held);
    assert_eq!(q.entries[1].job.status, Status::Queued);
    assert_eq!(q.entries[0].job.file, q.entries[1].job.file);
    assert_eq!(
        q.entries[0].request.permission,
        q.entries[1].request.permission
    );
    let first = q.entries[1].job.id.clone();
    assert!(q.schedule(&store, true, first, timer, 2).is_err());
    q.entries[1].job.status = Status::Done;
    q.run_schedules(&mut store, true, due + 241)?;
    assert_eq!(q.schedules[0].state.next_at, due + 300);
    q.run_schedules(&mut store, true, due + 300)?;
    q.run_schedules(&mut store, true, due + 600)?;
    assert_eq!(q.entries.len(), 3);
    assert_eq!(q.schedules[0].state.issued, 2);
    assert_eq!(q.schedules[0].state.next_at, 0);
    assert!(q
        .control_schedule(
            &store,
            true,
            &q.schedules[0].state.generation.clone(),
            ScheduleControl::Resume
        )
        .is_err());
    assert_eq!(Queue::read(&store.home)?.schedules[0].state.issued, 2);
    Ok(())
}

#[test]
fn watch_only_uses_authorised_metadata_and_pauses_on_interruption() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (mut store, mut q) = fixture(tmp.path(), true)?;
    let dir = tmp.path().join("papers/src");
    fs::create_dir_all(&dir)?;
    let watch = Trigger::Changed { path: "src".into() };
    q.schedule(&store, true, "base".into(), watch.clone(), 4)?;
    q.save(&store.home)?;
    let mut q = Queue::read(&store.home)?;
    fs::write(dir.join(".private"), "ignored")?;
    q.run_schedules(&mut store, true, 100)?;
    assert_eq!(q.entries.len(), 1);
    fs::write(dir.join("event"), "untrusted text")?;
    q.run_schedules(&mut store, true, 110)?;
    assert_eq!(q.entries[1].request.message, "確認");
    assert_eq!(q.entries[1].roots, q.entries[0].roots);
    fs::write(dir.join("self"), "own write")?;
    q.entries[1].job.status = Status::Done;
    q.run_schedules(&mut store, true, 111)?;
    q.run_schedules(&mut store, true, 121)?;
    assert_eq!(q.entries.len(), 2);
    fs::write(dir.join("other"), "another change")?;
    q.run_schedules(&mut store, true, 131)?;
    q.entries[2].job.status = Status::Attention;
    q.run_schedules(&mut store, true, 132)?;
    assert!(q.schedules[0].state.paused);
    q.schedule(&store, true, "base".into(), watch, 4)?;
    assert!(q.schedules[0].state.paused);
    assert_eq!(q.schedules[0].delay(&q, 150), None);
    q.control_schedule(
        &store,
        true,
        &q.schedules[0].state.generation.clone(),
        ScheduleControl::Resume,
    )?;
    fs::rename(&dir, tmp.path().join("outside"))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(tmp.path().join("outside"), &dir)?;
    let next = q.schedules[0].poll_at;
    q.run_schedules(&mut store, true, next)?;
    assert!(q.schedules[0].state.paused);
    assert_eq!(q.entries.len(), 3);
    Ok(())
}

#[test]
fn retirement_keeps_referenced_jobs_and_load_rejects_broken_links() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (mut store, mut q) = fixture(tmp.path(), false)?;
    q.entries[0].job.seen = true;
    q.entries[0].job.status = Status::Done;
    for n in 1..MAX_ENTRIES {
        let mut copy = q.entries[0].clone();
        copy.job.id = format!("old-{n}");
        copy.request.id.clone_from(&copy.job.id);
        q.entries.push(copy);
    }
    let dep = Trigger::After { id: "old-1".into() };
    q.schedule(&store, true, "base".into(), dep, 1)?;
    q.enqueue(
        &mut store,
        true,
        vec![Reservation {
            id: "new".into(),
            message: "追加".into(),
            held: true,
            ..Reservation::default()
        }],
    )?;
    let mut q = Queue::read(&store.home)?;
    assert!(q.retired.contains_key("old-2"));
    assert!(q.schedule_entry("base").is_some());
    assert!(q.schedule_entry("old-1").is_some());
    q.run_schedules(&mut store, true, 1)?;
    let rule = &q.schedules[0];
    assert_eq!(rule.state.issued, 1);
    assert_eq!(
        q.schedule_entry(&rule.state.last_job).unwrap().job.after,
        ["old-1"]
    );
    q.schedules[0].state.last_job = "missing".into();
    q.save(&store.home)?;
    assert!(Queue::read(&store.home).is_err());
    Ok(())
}
