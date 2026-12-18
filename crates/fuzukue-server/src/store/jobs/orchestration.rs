//! Pre-submission scheduling. The immutable spec holds the edges. Until all
//! parents succeed the checkpoint holds only the wait, never a Toryo snapshot.
use super::*;
use std::collections::{BTreeSet, HashMap, HashSet};

pub(super) fn validate(tx: &Transaction<'_>, thread: &str, spec: &Value) -> Result<()> {
    // Only older jobs can be referenced, so the graph is acyclic by construction.
    for parent in spec["after"].as_array().into_iter().flatten() {
        let parent = parent.as_str().context("Expected a job ID in after")?;
        ensure!(
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM worker_jobs WHERE thread_id = ?1 AND id = ?2)",
                params![thread, parent],
                |row| row.get::<_, bool>(0),
            )?,
            "Unknown dependency {parent} in this thread"
        );
    }
    if spec["allow_duplicate"] != true {
        let duplicate = tx
            .query_row(
                "SELECT link.todo_id, job.id FROM todo_worker_jobs link
             JOIN worker_jobs job ON job.id = link.job_id
             WHERE job.thread_id = ?1 AND job.outcome IS NULL AND NOT job.cancelled
               AND link.todo_id IN (SELECT value FROM json_each(?2, '$.closes')
                                    UNION SELECT value FROM json_each(?2, '$.refs'))
             ORDER BY job.rowid LIMIT 1",
                params![thread, spec.to_string()],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((todo, active)) = duplicate {
            anyhow::bail!("TODO {todo} already has active job {active}. Use message_worker or set allow_duplicate=true for intentional parallel work.");
        }
    }
    Ok(())
}

pub(super) fn enqueue(tx: &Transaction<'_>, thread: &str, id: &str, spec: &Value) -> Result<()> {
    todos::link_worker(tx, thread, id, spec)?;
    if spec["after"].as_array().is_some_and(|ids| !ids.is_empty()) {
        tx.execute(
            "UPDATE worker_jobs SET remote = json_object('dependency_state', 'waiting_dependency') WHERE id = ?1",
            [id],
        )?;
        refresh(tx, thread)?;
    }
    Ok(())
}

// Re-evaluate in insertion order in the transaction that changed a parent.
// This also propagates holds down a chain. Held jobs never auto-resume.
pub(super) fn refresh(tx: &Transaction<'_>, thread: &str) -> Result<()> {
    let waiting = tx
        .prepare_cached(
            "SELECT id, spec FROM worker_jobs WHERE thread_id = ?1 AND outcome IS NULL
         AND NOT cancelled AND json_extract(remote, '$.dependency_state') = 'waiting_dependency'
         ORDER BY rowid",
        )?
        .query_map([thread], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, spec) in waiting {
        let mut blocked = Vec::new();
        let mut failed = Vec::new();
        let mut stmt = tx.prepare_cached(
            "SELECT p.id, p.cancelled, p.outcome, json_extract(p.remote, '$.reported_outcome'),
                    json_extract(p.remote, '$.integration.status'), json_extract(p.remote, '$.dependency_state')
             FROM json_each(?1, '$.after') dep JOIN worker_jobs p ON p.id = dep.value AND p.thread_id = ?2",
        )?;
        let mut parents = stmt.query(params![spec, thread])?;
        while let Some(row) = parents.next()? {
            let parent = row.get::<_, String>(0)?;
            let status: Option<String> = row.get(2)?;
            let report: Option<String> = row.get(3)?;
            let integration: Option<String> = row.get(4)?;
            if row.get::<_, bool>(1)? || row.get::<_, Option<String>>(5)?.as_deref() == Some("dependency_held") {
                failed.push(parent);
            } else if status.is_none() {
                blocked.push(parent);
            } else if matches!(status.as_deref(), Some("undelivered" | "stale" | "unreported" | "cancelled"))
                || report.as_deref().is_some_and(|value| !matches!(value, "succeeded" | "no_change"))
                || (status.as_deref() != Some("completed") && integration.as_deref() != Some("integrated"))
            {
                failed.push(parent);
            } else if !matches!(integration.as_deref(), Some("integrated" | "not_applicable") | None)
                || (integration.is_none() && legacy_result(tx, thread, &parent)?.is_some())
            {
                blocked.push(parent);
            } else if report.is_none() && integration.as_deref() != Some("integrated") {
                // A legacy process exit alone is not a successful outcome.
                failed.push(parent);
            }
        }
        let checkpoint = if !failed.is_empty() {
            let text = format!("Held {id} because a dependency failed, was cancelled, has unresolved inputs, lacks a confirmed outcome or is held: {}. Review job_status, then cancel and delegate again if appropriate.", failed.join(", "));
            worker_notice(tx, thread, &id, "dependency_held", &text)?;
            Some(json!({"dependency_state":"dependency_held","blocked_by":failed}))
        } else if !blocked.is_empty() {
            Some(json!({"dependency_state":"waiting_dependency","blocked_by":blocked}))
        } else {
            None
        };
        tx.execute(
            "UPDATE worker_jobs SET remote = ?2 WHERE id = ?1",
            params![id, checkpoint.map(|value| value.to_string())],
        )?;
    }
    Ok(())
}

fn worker_notice(tx: &Transaction<'_>, thread: &str, job: &str, status: &str, text: &str) -> Result<()> {
    let event =
        EventBody::WorkerEvent { job_id: job.into(), status: status.into(), text: text.into(), prompt_id: None };
    enqueue_notice(tx, thread, &format!("{status}-{job}"), &event)
}

fn paths(spec: &Value, remote: &Value) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for list in [
        &remote["live_edit_paths"],
        &remote["git_result"]["changed_paths"],
        &remote["integration"]["result"]["changed_paths"],
        &spec["generation"]["paths"],
    ] {
        for path in list.as_array().into_iter().flatten().filter_map(Value::as_str) {
            paths.insert(path.replace('\\', "/"));
        }
    }
    for word in spec["instruction"].as_str().unwrap_or_default().split_whitespace() {
        let token = word.trim_matches(|c: char| ",;:.!?()[]{}<>`'\"".contains(c));
        let token = token.split(':').next().unwrap_or_default().trim_end_matches('`');
        if token.rsplit_once('.').is_some_and(|(name, ext)| {
            !name.is_empty()
                && ext.starts_with(|c: char| c.is_alphabetic())
                && ext.chars().all(|c| c.is_alphanumeric())
        }) && !word.contains("://")
        {
            paths.insert(token.replace('\\', "/"));
        }
    }
    paths
}

fn same_path(path: &str, pattern: &str) -> bool {
    if let Some((dir, suffix)) = pattern.split_once('*') {
        return path.starts_with(dir) && path.ends_with(suffix);
    }
    path.strip_suffix(pattern).is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('/'))
}

pub(super) fn warn_overlap(tx: &Transaction<'_>, job: &WorkerJob, remote: &Value) -> Result<()> {
    let spec: Value = serde_json::from_str(&job.spec)?;
    if spec["proposal"].is_object() { return Ok(()); }
    let ours = paths(&spec, remote);
    if ours.is_empty() {
        return Ok(());
    }
    let mut peers = tx.prepare(
        "SELECT id, spec, coalesce(remote, '{}') FROM worker_jobs
         WHERE id != ?1 AND outcome IS NULL AND NOT cancelled
           AND ((json_extract(remote, '$.host') = ?2 AND json_extract(remote, '$.input.workspace') = ?3)
             OR (remote IS NULL AND workspace = ?4 AND json_extract(spec, '$.working_directory') IS ?5
               AND NOT EXISTS (SELECT 1 FROM worker_job_drafts d
                               WHERE d.job_id = worker_jobs.id AND d.start_origin IS NULL)))
         ORDER BY rowid",
    )?;
    let mut rows = peers.query(params![
        job.id,
        remote["host"].as_str(),
        remote["input"]["workspace"].as_str(),
        job.workspace,
        spec["working_directory"].as_str()
    ])?;
    let mut warnings = Vec::new();
    while let Some(row) = rows.next()? {
        let theirs = paths(
            &serde_json::from_str(&row.get::<_, String>(1)?)?,
            &serde_json::from_str(&row.get::<_, String>(2)?)?,
        );
        let shared: Vec<_> = ours
            .iter()
            .filter(|path| theirs.iter().any(|other| same_path(path, other) || same_path(other, path)))
            .take(12)
            .cloned()
            .collect();
        if !shared.is_empty() {
            warnings.push(json!({"job_id":row.get::<_, String>(0)?, "paths":shared}));
        }
    }
    if !warnings.is_empty() {
        let text =
            format!("Possible file overlap with other active work. Both jobs continue. {}", json!(warnings));
        worker_notice(tx, &job.thread_id, &job.id, "overlap_warning", &text)?;
    }
    Ok(())
}

impl Store {
    // Several dependents can become ready in the same transaction. Reattach
    // existing work first. A cancellation never needs an execution slot.
    pub(crate) fn dispatchable_workers(&self, claimed: &HashSet<String>, limit: u32) -> Result<Vec<WorkerJob>> {
        let ready = self.active_workers()?;
        let mut used = HashMap::<String, u32>::new();
        for job in &ready {
            if claimed.contains(&job.id) {
                *used.entry(job.thread_id.clone()).or_default() += 1;
            }
        }
        let mut selected = Vec::new();
        for job in ready {
            if claimed.contains(&job.id) {
                continue;
            }
            let count = used.entry(job.thread_id.clone()).or_default();
            if job.remote.is_some() || *count < limit {
                *count += 1;
            } else if !self.worker_cancelled(&job.id)? {
                continue;
            }
            selected.push(job);
        }
        Ok(selected)
    }

    // Follow transitive edges too: an intermediate read-only check may not
    // have a promotion receipt of its own.
    pub(crate) fn promoted_parent(&self, job: &WorkerJob, host: &str, workspace: &str) -> Result<Option<String>> {
        self.read(|conn| {
            Ok(conn
                .query_row(
                    "WITH RECURSIVE parents(id) AS (
                SELECT value FROM json_each(?1, '$.after')
                UNION
                SELECT dep.value FROM parents p JOIN worker_jobs j ON j.id = p.id,
                    json_each(j.spec, '$.after') dep WHERE j.thread_id = ?2
             )
             SELECT json_extract(j.remote, '$.job') FROM parents p JOIN worker_jobs j ON j.id = p.id
             WHERE j.thread_id = ?2 AND json_extract(j.remote, '$.host') = ?3
               AND json_extract(j.remote, '$.workspace') = ?4
               AND json_extract(j.remote, '$.integration.status') = 'integrated'
             ORDER BY j.rowid DESC LIMIT 1",
                    params![job.spec, job.thread_id, host, workspace],
                    |row| row.get(0),
                )
                .optional()?)
        })
    }

    pub(crate) fn integration_peers(
        &self,
        job: &WorkerJob,
        host: &str,
        workspace: &str,
        branch: &str,
    ) -> Result<Vec<String>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT json_extract(remote, '$.job') FROM worker_jobs
                 WHERE id != ?1 AND outcome IS NULL AND NOT cancelled
                   AND json_extract(remote, '$.host') = ?2
                   AND json_extract(remote, '$.input.workspace') = ?3
                   AND json_extract(remote, '$.job') IS NOT NULL
                   AND coalesce(json_extract(remote, '$.integration.config.test'),
                                json_extract(remote, '$.preflight.config.test')) IS NOT NULL
                   AND coalesce(json_extract(remote, '$.integration.config.checkout_branch'),
                                json_extract(remote, '$.preflight.config.checkout_branch'), 'main') = ?4",
            )?;
            let rows = stmt.query_map(params![job.id, host, workspace, branch], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn queue_rebase(&self, thread: &str, id: &str) -> Result<String> {
        self.write(|tx| {
            let origin = live_origin(tx, thread)?;
            ensure!(
                super::super::permission_mode(tx, thread)? != fuzukue_server_protocol::PermissionMode::Plan,
                "Reapplying a result requires a writable permission mode"
            );
            let job = tx
                .query_row(
                    "SELECT workspace, spec FROM worker_jobs WHERE id = ?1 AND thread_id = ?2
                 AND outcome IS NOT NULL AND NOT cancelled AND resolves_job IS NULL
                 AND json_extract(remote, '$.integration.status') = 'stopped'
                 AND json_extract(remote, '$.integration.needs_rebase') = 1",
                    params![id, thread],
                    |row| {
                        Ok(WorkerJob {
                            id: id.into(),
                            thread_id: thread.into(),
                            origin,
                            workspace: row.get(0)?,
                            spec: row.get(1)?,
                            remote: None,
                            resolves_job: None,
                        })
                    },
                )
                .optional()?
                .context("Expected an original needs_rebase result in this thread")?;
            queue_conflict_resolution(tx, &job, &[])?;
            Ok(tx.query_row("SELECT id FROM worker_jobs WHERE resolves_job = ?1", [id], |row| row.get(0))?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(db: &Store, thread: &str, job: &str) -> Result<Value> {
        Ok(serde_json::to_value(db.worker_status(thread, Some(job))?)?[0].clone())
    }

    #[test]
    fn dependency_waits_for_all_parents_and_integration_across_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Work")?.id;
        db.admit(&thread, "go", "Start")?;
        let (a, _) = db.delegate(&thread, "project", &json!({"instruction":"A"}), 2)?;
        let (b, _) = db.delegate(&thread, "project", &json!({"instruction":"B"}), 2)?;
        let spec = json!({"instruction":"C", "after":[a,b]});
        let (c, _) = db.delegate(&thread, "project", &spec, 2)?;
        assert_eq!(db.delegate(&thread, "project", &spec, 2)?, (c.clone(), false));
        assert_eq!(status(&db, &thread, &c)?["status"], "waiting_dependency");
        assert_eq!(db.open_work(&thread)?["jobs"][2]["state"], "waiting_dependency");
        assert_eq!(serde_json::to_value(db.worker_status(&thread, None)?)?[0]["blocked_by"], json!([a, b]));
        let workers = db.active_workers()?;
        assert_eq!(workers.len(), 2);
        db.checkpoint_worker(&workers[0], Some(r#"{"reported_outcome":"no_change"}"#), &[])?;
        db.finish_worker(&workers[0], "completed", "", None, None, None)?;
        assert_eq!(status(&db, &thread, &c)?["blocked_by"], json!([b]));
        let result = json!({"host":"host","job":"remote-b","input":{"workspace":"ws"},
            "reported_outcome":"succeeded", "integration":{"status":"not_started","after":0}});
        db.checkpoint_worker(&workers[1], Some(&result.to_string()), &[])?;
        db.finish_worker(&workers[1], "completed", "", None, None, None)?;
        assert!(db.active_workers()?.is_empty());
        drop(db);
        let db = Store::open(&path)?;
        assert!(db.pending_work(&Default::default(), &Default::default())?.worker.is_none());
        assert!(matches!(db.queue_integration_retry(&thread, &b, Some(0))?, Action::Accepted(_)));
        let retry = db.active_workers()?.pop().unwrap();
        assert_eq!(retry.id, b);
        let mut receipt: Value = serde_json::from_str(retry.remote.as_ref().unwrap())?;
        receipt["integration_retry"] = false.into();
        receipt["integration"] = json!({"status":"integrated","after":5,"reason":"Promoted"});
        db.finish_integration_retry(&retry, &receipt, None, false)?;
        let dependent = db.active_workers()?.pop().unwrap();
        assert_eq!(dependent.id, c);
        assert!(dependent.remote.is_none());
        assert_eq!(db.promoted_parent(&dependent, "host", "ws")?.as_deref(), Some("remote-b"));
        assert!(db.promoted_parent(&dependent, "host", "other")?.is_none());
        assert_eq!(status(&db, &thread, &c)?["status"], "queued");
        let other = db.create("Other")?.id;
        db.admit(&other, "go", "Go")?;
        assert!(db.delegate(&other, "project", &spec, 2).is_err());
        Ok(())
    }

    #[test]
    fn dependents_released_together_share_the_thread_limit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Work")?.id;
        db.admit(&thread, "go", "Start")?;
        let (a, _) = db.delegate(&thread, "p", &json!({"instruction":"A"}), 1)?;
        let (b, _) = db.delegate(&thread, "p", &json!({"instruction":"B","after":[a]}), 1)?;
        let (c, _) = db.delegate(&thread, "p", &json!({"instruction":"C","after":[a]}), 1)?;
        let mut claimed = HashSet::new();
        let parent = db.dispatchable_workers(&claimed, 1)?.pop().unwrap();
        db.checkpoint_worker(&parent, Some(r#"{"reported_outcome":"no_change"}"#), &[])?;
        db.finish_worker(&parent, "completed", "", None, None, None)?;
        let ready = db.dispatchable_workers(&claimed, 1)?;
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].id, b);
        claimed.insert(b);
        assert!(db.dispatchable_workers(&claimed, 1)?.is_empty());
        assert_eq!(status(&db, &thread, &c)?["status"], "queued");
        db.cancel_worker(&thread, &c)?;
        assert_eq!(db.dispatchable_workers(&claimed, 1)?[0].id, c);
        Ok(())
    }

    #[test]
    fn failure_cancellation_and_unreported_success_hold_descendants_once() -> Result<()> {
        for outcome in ["cancelled", "failed", "unreported"] {
            let dir = tempfile::tempdir()?;
            let db = Store::open(&dir.path().join("db"))?;
            let thread = db.create("Work")?.id;
            db.admit(&thread, "go", "Start")?;
            let (a, _) = db.delegate(&thread, "p", &json!({"instruction":"A"}), 1)?;
            let (b, _) = db.delegate(&thread, "p", &json!({"instruction":"B","after":[a]}), 1)?;
            let (c, _) = db.delegate(&thread, "p", &json!({"instruction":"C","after":[b]}), 1)?;
            let parent = db.active_workers()?.pop().unwrap();
            if outcome == "cancelled" {
                db.cancel_worker(&thread, &a)?;
            }
            let checkpoint = json!({"reported_outcome":outcome});
            db.checkpoint_worker(&parent, Some(&checkpoint.to_string()), &[])?;
            let end = if outcome == "unreported" { "completed" } else { outcome };
            db.finish_worker(&parent, end, "", None, None, None)?;
            assert!(db.active_workers()?.is_empty());
            assert_eq!(status(&db, &thread, &b)?["status"], "dependency_held");
            assert_eq!(status(&db, &thread, &c)?["blocked_by"], json!([b]));
            db.write(|tx| refresh(tx, &thread))?;
            db.read(|conn| {
                let count: i64 = conn.query_row(
                    "SELECT count(*) FROM external_events
                    WHERE json_extract(text, '$.status') = 'dependency_held'",
                    [],
                    |row| row.get(0),
                )?;
                assert_eq!(count, 2);
                Ok(())
            })?;
            db.cancel_worker(&thread, &c)?;
            let cancelled = db.active_workers()?.pop().unwrap();
            assert_eq!(cancelled.id, c);
            assert!(db.worker_cancelled(&c)? && cancelled.remote.is_none());
        }
        Ok(())
    }

    #[test]
    fn draft_rechecks_all_todos_and_only_overrides_duplicates() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Draft")?.id;
        db.admit(&thread, "go", "Start")?;
        let origin = db.active_turn(&thread)?.unwrap().cursor;
        let a = db.todo_add(&thread, "A")?;
        let b = db.todo_add(&thread, "B")?;
        db.todo_spec(&thread, a, "Original", false)?;
        let spec = json!({"instruction":"Both", "closes":[a], "refs":[b], "allow_duplicate":true});
        let (draft, _) = db.delegate_with_start(&thread, "p", &spec, 4, false, None)?;
        let (obsolete, _) = db.delegate_with_start(&thread, "p", &json!({
            "instruction":"Original", "closes":[a], "allow_duplicate":true
        }), 4, false, None)?;
        db.todo_spec(&thread, b, "", true)?;
        let err = db.start_draft(&thread, &draft, origin).unwrap_err();
        assert!(err.to_string().contains("waiting"));
        assert_eq!(status(&db, &thread, &draft)?["status"], "draft");
        assert!(db.todo_list(&thread, false)?.iter().all(|todo| todo.evidence.is_none()));
        db.todo_spec(&thread, b, "", false)?;
        db.todo_state(&thread, a, "done", Some("Checked"))?;
        assert!(db.start_draft(&thread, &draft, origin).unwrap_err().to_string().contains("done"));
        assert_eq!(db.todo_list(&thread, true)?[0].evidence.as_deref(), Some("Checked"));
        db.todo_state(&thread, a, "todo", None)?;
        db.todo_spec(&thread, a, " Original ", false)?;
        db.delegate(&thread, "p", &json!({"instruction":"Parallel", "refs":[b]}), 4)?;
        db.start_draft(&thread, &draft, origin)?;
        assert_eq!(db.active_workers()?.len(), 2);

        db.todo_spec(&thread, a, "Revised", false)?;
        drop(db);
        let db = Store::open(&path)?;
        assert!(db.start_draft(&thread, &obsolete, origin).unwrap_err().to_string().contains("changed"));
        assert!(db.draft_spec(&thread, &obsolete).is_ok());
        assert_eq!(db.active_workers()?.len(), 2);
        Ok(())
    }

    #[test]
    fn draft_start_racing_a_revision_cannot_complete_the_new_spec() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Revision")?.id;
        db.admit(&thread, "go", "Start")?;
        let origin = db.active_turn(&thread)?.unwrap().cursor;
        let todo = db.todo_add(&thread, "Item")?;
        let spec = json!({"instruction":"Original", "closes":[todo]});
        let (draft, _) = db.delegate_with_start(&thread, "p", &spec, 1, false, None)?;
        let editor = Store::open(&path)?;
        let barrier = std::sync::Barrier::new(2);
        let (started, edited) = std::thread::scope(|scope| {
            let edit = scope.spawn(|| {
                barrier.wait();
                editor.todo_spec(&thread, todo, "Revised", false)
            });
            barrier.wait();
            (db.start_draft(&thread, &draft, origin), edit.join().unwrap())
        });
        edited?;
        match started {
            Ok(()) => {
                let job = db.active_workers()?.pop().unwrap();
                db.finish_worker(&job, "completed", "Original report", None, None, None)?;
            }
            Err(err) => {
                assert!(err.to_string().contains("changed"));
                assert!(db.draft_spec(&thread, &draft).is_ok());
            }
        }
        let todos = db.todo_list(&thread, true)?;
        assert_eq!(todos[0].spec, "Revised");
        assert_eq!(todos[0].state, "todo");
        assert!(todos[0].evidence.is_none());
        Ok(())
    }

    #[test]
    fn draft_cannot_follow_a_reused_todo_id() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Reused ID")?.id;
        db.admit(&thread, "go", "Start")?;
        let origin = db.active_turn(&thread)?.unwrap().cursor;
        let id = db.todo_add(&thread, "Original")?;
        let spec = json!({"instruction":"Review original", "refs":[id]});
        let (draft, _) = db.delegate_with_start(&thread, "p", &spec, 1, false, None)?;
        db.todo_remove(&thread, id)?;
        assert_eq!(db.todo_add(&thread, "Unrelated")?, id);
        assert!(db.start_draft(&thread, &draft, origin).is_err());
        assert!(db.draft_spec(&thread, &draft).is_ok());
        assert!(db.active_workers()?.is_empty());
        assert!(db.todo_list(&thread, true)?[0].evidence.is_none());
        Ok(())
    }

    #[test]
    fn competing_drafts_claim_one_todo_without_blocking_independent_work() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Drafts")?.id;
        db.admit(&thread, "go", "Start")?;
        let origin = db.active_turn(&thread)?.unwrap().cursor;
        let a = db.todo_add(&thread, "A")?;
        let b = db.todo_add(&thread, "B")?;
        let save = |spec: Value| db.delegate_with_start(&thread, "p", &spec, 3, false, None);
        let (first, _) = save(json!({"instruction":"First", "closes":[a]}))?;
        let (second, _) = save(json!({"instruction":"Second", "refs":[a]}))?;
        let (independent, _) = save(json!({"instruction":"Independent", "closes":[b]}))?;
        let peer = Store::open(&path)?;
        let barrier = std::sync::Barrier::new(2);
        let (one, two) = std::thread::scope(|scope| {
            let other = scope.spawn(|| {
                barrier.wait();
                peer.start_draft(&thread, &second, origin)
            });
            barrier.wait();
            (db.start_draft(&thread, &first, origin), other.join().unwrap())
        });
        let (winner, loser, err) = match (one, two) {
            (Ok(()), Err(err)) => (first, second, err),
            (Err(err), Ok(())) => (second, first, err),
            _ => anyhow::bail!("Expected exactly one draft to start"),
        };
        assert!(err.to_string().contains(&winner));
        assert!(db.draft_spec(&thread, &loser).is_ok());
        db.start_draft(&thread, &independent, origin)?;
        assert_eq!(db.active_workers()?.len(), 2);
        assert_eq!(db.open_work(&thread)?["todo_counts"]["doing"], 2);
        Ok(())
    }

    #[test]
    fn blocked_draft_stays_unlinked_until_all_parents_are_ready() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Dependencies")?.id;
        db.admit(&thread, "go", "Start")?;
        let origin = db.active_turn(&thread)?.unwrap().cursor;
        let parent_todo = db.todo_add(&thread, "Parent")?;
        let child_todo = db.todo_add(&thread, "Child")?;
        let (parent, _) = db.delegate(&thread, "p", &json!({"instruction":"Parent","closes":[parent_todo]}), 3)?;
        let (other, _) = db.delegate(&thread, "p", &json!({"instruction":"Other"}), 3)?;
        let spec = json!({"instruction":"Child", "after":[other,parent], "closes":[child_todo], "allow_duplicate":true});
        let (draft, _) = db.delegate_with_start(&thread, "p", &spec, 3, false, None)?;
        let assert_blocked = || -> Result<()> {
            let before = db.get(&thread)?.unwrap().events.len();
            assert!(db.start_draft(&thread, &draft, origin).unwrap_err().to_string().contains(&parent));
            assert_eq!(db.get(&thread)?.unwrap().events.len(), before);
            assert_eq!(status(&db, &thread, &draft)?["status"], "draft");
            assert!(db.todo_list(&thread, true)?[1].evidence.is_none());
            db.read(|conn| {
                assert!(!conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM todo_worker_jobs WHERE job_id = ?1)
                         OR EXISTS(SELECT 1 FROM external_events WHERE json_extract(text, '$.job_id') = ?1)",
                    [&draft], |row| row.get::<_, bool>(0),
                )?);
                Ok(())
            })
        };
        let workers = db.active_workers()?;
        db.checkpoint_worker(&workers[1], Some(r#"{"reported_outcome":"no_change"}"#), &[])?;
        db.finish_worker(&workers[1], "completed", "", None, None, None)?;
        assert_blocked()?;
        let stopped = json!({"reported_outcome":"succeeded","integration":{"status":"stopped","after":3}});
        db.checkpoint_worker(&workers[0], Some(&stopped.to_string()), &[])?;
        db.finish_worker(&workers[0], "failed", "Integration stopped", None, None, None)?;
        let state = status(&db, &thread, &parent)?;
        assert_eq!(state["status"], "failed");
        assert_eq!(state["implementation"], "implemented");
        assert_eq!(state["integration"]["status"], "stopped");
        assert_eq!(db.todo_list(&thread, true)?[0].state, "done");
        assert_blocked()?;
        assert!(matches!(db.queue_integration_retry(&thread, &parent, Some(3))?, Action::Accepted(_)));
        assert_blocked()?;
        let retry = db.active_workers()?.pop().unwrap();
        let mut receipt: Value = serde_json::from_str(retry.remote.as_ref().unwrap())?;
        receipt["integration_retry"] = false.into();
        receipt["integration"] = json!({"status":"integrated","after":4,"reason":"Promoted"});
        db.finish_integration_retry(&retry, &receipt, None, false)?;
        db.start_draft(&thread, &draft, origin)?;
        assert_eq!(db.active_workers()?[0].id, draft);
        assert_eq!(db.todo_list(&thread, true)?[1].state, "doing");
        Ok(())
    }

    #[test]
    fn duplicate_guard_covers_both_link_types_and_draft_start() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Work")?.id;
        db.admit(&thread, "go", "Start")?;
        let todo = db.todo_add(&thread, "Implement")?;
        let (draft, _) =
            db.delegate_with_start(&thread, "p", &json!({"instruction":"draft", "refs":[todo]}), 3, false, None)?;
        let (id, _) = db.delegate(&thread, "p", &json!({"instruction":"A","closes":[todo]}), 3)?;
        let job = db.active_workers()?.pop().unwrap();
        for state in ["queued", "running", "approval"] {
            if state == "running" {
                db.checkpoint_worker(&job, Some(r#"{"started":true}"#), &[])?;
            } else if state == "approval" {
                db.checkpoint_worker(
                    &job,
                    Some(r#"{"started":true}"#),
                    &[EventBody::WorkerPrompt {
                        job_id: id.clone(),
                        prompt_id: "prompt".into(),
                        kind: PromptKind::Approval,
                        text: "approve".into(),
                        approval_choices: None,
                    }],
                )?;
            }
            assert_eq!(status(&db, &thread, &id)?["status"], state);
            assert_eq!(db.open_work(&thread)?["jobs"][1]["state"], state);
            for link in ["closes", "refs"] {
                let err = db.delegate(&thread, "p", &json!({"instruction":"B", (link):[todo]}), 3).unwrap_err();
                assert!(err.to_string().contains(&id));
            }
        }
        assert!(db.start_draft(&thread, &draft, job.origin).unwrap_err().to_string().contains(&id));
        assert!(db.draft_spec(&thread, &draft).is_ok());
        db.delegate(&thread, "p", &json!({"instruction":"B","refs":[todo],"allow_duplicate":true}), 3)?;
        db.finish_worker(&job, "failed", "", None, None, None)?;
        assert!(db.delegate(&thread, "p", &json!({"instruction":"C","closes":[todo]}), 3).is_err());
        Ok(())
    }

    #[test]
    fn overlap_at_start_is_advisory_scoped_and_durable() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Work")?.id;
        db.admit(&thread, "go", "Start")?;
        let mut first = String::new();
        for (index, ws) in ["ws", "other", "ws"].iter().enumerate() {
            let (id, _) = db.delegate(
                &thread,
                "project",
                &json!({"instruction":format!("Edit docs/{index}.md and `docs/shared.md`.")}),
                3,
            )?;
            let job = db.active_workers()?.into_iter().find(|job| job.id == id).unwrap();
            let remote = json!({"host":"host","job":format!("remote-{index}"),"input":{"workspace":ws},
                "started":true,"live_edit_paths":["/work/docs/2.md"],"preflight":{"config":{"test":{}}}});
            let event = EventBody::WorkerStatus {
                job_id: id.clone(),
                workspace: "project".into(),
                status: "running".into(),
                title: None,
                model: None,
            };
            db.checkpoint_worker(&job, Some(&remote.to_string()), &[event])?;
            let info = status(&db, &thread, &id)?;
            assert_eq!(info["status"], "running");
            if index == 0 {
                first = id;
            }
            if index < 2 {
                assert!(info.get("overlap_warning").is_none());
            } else {
                let text = info["overlap_warning"].as_str().unwrap();
                assert!(text.contains(&first) && text.contains("docs/shared.md") && text.contains("docs/2.md"));
                assert_eq!(db.integration_peers(&job, "host", "ws", "main")?, ["remote-0"]);
                assert!(db.integration_peers(&job, "host", "ws", "side")?.is_empty());
            }
        }
        assert_eq!(db.active_workers()?.len(), 3);
        Ok(())
    }

    #[test]
    fn needs_rebase_exposes_conflicts_and_explicit_followup_is_idempotent() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Work")?.id;
        db.admit(&thread, "go", "Start")?;
        let (id, _) = db.delegate(&thread, "project", &json!({"instruction":"Patch"}), 1)?;
        assert!(db.queue_rebase(&thread, &id).is_err());
        let original = db.active_workers()?.pop().unwrap();
        let stopped = json!({"job":"agent", "host":"host", "reported_outcome":"succeeded",
            "integration":{"after":4, "status":"stopped","needs_rebase":true, "conflicting_paths":["docs/a b.md"]}});
        db.checkpoint_worker(&original, Some(&stopped.to_string()), &[])?;
        db.finish_worker(&original, "failed", "Conflict", None, None, None)?;
        let view = status(&db, &thread, &id)?;
        assert_eq!(view["integration"]["status"], "needs_rebase");
        assert_eq!(view["integration"]["conflicting_paths"], json!(["docs/a b.md"]));
        let follow_up = db.queue_rebase(&thread, &id)?;
        assert_eq!(db.queue_rebase(&thread, &id)?, follow_up);
        let workers = db.active_workers()?;
        assert_eq!(workers.len(), 1);
        assert_eq!(workers[0].id, follow_up);
        assert_eq!(workers[0].resolves_job.as_ref(), Some(&id));
        Ok(())
    }
}
