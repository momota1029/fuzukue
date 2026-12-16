use super::*;
use crate::store::Store;
use serde_json::{json, Value};
use std::path::PathBuf;

struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    path: PathBuf,
    input: Value,
}

impl Fixture {
    fn new() -> Result<Self> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?.join(".fuzukue-dev");
        let home = root.join("server");
        fs::create_dir_all(&home)?;
        File::create_new(root.join("lock"))?;
        let _lease = fuzukue_server_protocol::resident::server_lease(&home)?;
        let path = home.join("conversations.sqlite3");
        let db = Store::open(&path)?;
        let thread = db.create("Sample")?.id;
        let a = db.todo_add(&thread, "A")?;
        let b = db.todo_add(&thread, "B")?;
        db.todo_spec(&thread, b, "Version 1", false)?;
        let input = json!({"thread_id":thread, "items":[
            {"id":a, "text":"A", "spec":"", "evidence":"test A passed"},
            {"id":b, "text":"B", "spec":"Version 1", "evidence":"test B passed"}
        ]});
        Ok(Self {
            _tmp: tmp,
            root,
            path,
            input,
        })
    }

    fn run(&self, apply: bool) -> Result<usize> {
        complete(&self.path, self.input.to_string().as_bytes(), apply)
    }

    fn reject(&self) -> Result<()> {
        let before = fs::read(&self.path)?;
        for mode in [false, true] {
            assert!(self.run(mode).is_err());
            assert!(before == fs::read(&self.path)?);
        }
        Ok(())
    }
}

#[test]
fn dry_run_read_only_then_complete_once_and_retire_worker_links() -> Result<()> {
    let f = Fixture::new()?;
    let db = Store::open(&f.path)?;
    let thread = f.input["thread_id"].as_str().unwrap();
    db.admit(thread, "example", "Review")?;
    db.delegate(
        thread,
        "sample",
        &json!({"instruction":"Review", "refs":[1]}),
        1,
    )?;
    let worker = db.active_workers()?.pop().unwrap();
    db.finish_worker(&worker, "completed", "reviewed", None, None, None)?;
    drop(db);
    Connection::open(&f.path)?.execute("UPDATE turns SET finished=1", [])?;
    let before = fs::read(&f.path)?;
    assert_eq!(f.run(false)?, 2);
    assert!(before == fs::read(&f.path)?);
    assert_eq!(f.run(true)?, 2);
    f.reject()?;
    let db = Store::open(&f.path)?;
    let todos = db.todo_list(thread, true)?;
    assert_eq!(todos.len(), 2);
    for (item, expected) in todos.iter().zip(f.input["items"].as_array().unwrap()) {
        assert_eq!(item.state, "done");
        assert_eq!(item.evidence.as_deref(), expected["evidence"].as_str());
    }
    let eligible: bool =
        Connection::open(&f.path)?
            .query_row("SELECT eligible FROM todo_worker_jobs", [], |r| r.get(0))?;
    assert!(!eligible);
    Ok(())
}

#[test]
fn stale_or_invalid_second_item_rejects_whole_batch() -> Result<()> {
    let mut f = Fixture::new()?;
    let valid = f.input.clone();
    for (key, value) in [
        ("text", json!("Old")),
        ("spec", json!("changed")),
        ("id", json!(44)),
        ("evidence", json!("  ")),
        ("evidence", json!("x".repeat(4097))),
        ("state", json!("done")),
    ] {
        f.input["items"][1][key] = value;
        f.reject()?;
        f.input = valid.clone();
    }
    f.input["items"][1] = valid["items"][0].clone();
    f.reject()?;
    f.input = valid;
    f.input["thread_id"] = json!("unrelated");
    f.reject()?;
    f.input["items"] = json!([]);
    f.reject()?;
    Ok(())
}

#[test]
fn waiting_busy_or_closed_rejected_and_sql_error_rolls_back_batch() -> Result<()> {
    let f = Fixture::new()?;
    let db = Connection::open(&f.path)?;
    for update in ["waiting=1", "waiting=0,state='doing'", "state='done'"] {
        db.execute(&format!("UPDATE thread_todos SET {update} WHERE id=2"), [])?;
        f.reject()?;
    }
    db.execute_batch(
        "UPDATE thread_todos SET state='todo';
        CREATE TRIGGER refuse_second BEFORE UPDATE ON thread_todos
        WHEN OLD.id=2 BEGIN SELECT RAISE(ABORT,'private failure'); END;",
    )?;
    assert!(f.run(true).is_err());
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM thread_todos WHERE state='todo' AND evidence IS NULL",
            [],
            |r| r.get::<_, u32>(0)
        )?,
        2
    );
    Ok(())
}

#[test]
fn held_leases_session_marker_or_work_in_another_thread_refuse_maintenance() -> Result<()> {
    let f = Fixture::new()?;
    let lock = File::open(f.root.join("lock"))?;
    lock.try_lock()?;
    f.reject()?;
    drop(lock);
    let server = fuzukue_server_protocol::resident::server_lease(&f.root.join("server"))?;
    f.reject()?;
    drop(server);
    let marker = f.root.join("mac-run");
    File::create_new(&marker)?;
    f.reject()?;
    fs::remove_file(marker)?;
    let db = Store::open(&f.path)?;
    let other = db.create("Other")?.id;
    db.admit(&other, "other", "Review")?;
    f.reject()?;
    db.delegate(&other, "sample", &json!({"instruction":"Review"}), 1)?;
    drop(db);
    Connection::open(&f.path)?.execute("UPDATE turns SET finished=1", [])?;
    f.reject()?;
    Ok(())
}

#[test]
fn missing_and_unrecognized_databases_never_created_or_upgraded() -> Result<()> {
    let f = Fixture::new()?;
    let db = Connection::open(&f.path)?;
    db.pragma_update(None, "user_version", SCHEMA_VERSION - 1)?;
    f.reject()?;
    db.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    db.pragma_update(None, "application_id", 0)?;
    drop(db);
    f.reject()?;
    fs::remove_file(&f.path)?;
    assert!(f.run(true).is_err());
    assert!(!f.path.try_exists()?);
    Ok(())
}

#[test]
fn resolving_a_hold_requires_exact_waiting_state_and_current_spec() -> Result<()> {
    let mut f = Fixture::new()?;
    f.input["items"][1]["resolved_waiting"] = json!(true);
    f.reject()?;
    let db = Connection::open(&f.path)?;
    db.execute(
        "UPDATE thread_todos SET waiting=1, spec='changed' WHERE id=2",
        [],
    )?;
    f.reject()?;
    f.input["items"][1]["spec"] = json!("changed");
    assert_eq!(f.run(false)?, 2);
    assert!(
        db.query_row("SELECT waiting FROM thread_todos WHERE id=2", [], |r| r
            .get::<_, bool>(0))?
    );
    assert_eq!(f.run(true)?, 2);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM thread_todos WHERE NOT waiting AND state='done'",
            [],
            |r| r.get::<_, i32>(0)
        )?,
        2
    );
    f.reject()
}
