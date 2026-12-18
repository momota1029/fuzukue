//! Only the model-facing copy is compacted. UI, MCP and store schemas stay intact.
use crate::store::Store;
use anyhow::Result;
use serde_json::{json, Map, Value};

/// A pasted report can name other workspaces. Only unquoted user prose
/// opts into their additional memory scopes.
pub(super) fn workspace_mentions(message: &str) -> String {
    message
        .lines()
        .filter(|line| !line.trim_start().starts_with('>'))
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase()
}

/// The scope list is resolved from the user's request before any progress
/// labels are read. A TODO that names another workspace cannot expand access.
pub(crate) fn add_chat_context(
    input: &mut Value,
    store: &Store,
    thread: &str,
    scopes: &[String],
    message: &str,
) -> Result<()> {
    add_open_todos(input, store, thread)?;
    let mut query = message.to_owned();
    if input["request_source"] == "user" {
        // Short remarks ("I finally got it!") often omit the project name.
        // Rank the usual scoped index with existing labels, never raw job output.
        if let Some(title) = input["thread_title"].as_str() {
            query.push(' ');
            query.push_str(title);
        }
        for label in input["open_todos"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|todo| todo["state"] == "doing")
            .filter_map(|todo| todo["text"].as_str())
            .take(3)
        {
            query.push(' ');
            query.extend(label.chars().take(100));
        }
    }
    input["memory_index"] = serde_json::to_value(store.memory_index(scopes, &query)?)?;
    compact(input);
    Ok(())
}

pub(crate) fn add_open_todos(input: &mut Value, store: &Store, thread: &str) -> Result<()> {
    if let Some(title) = store.manual_thread_title(thread)? {
        input["thread_title"] = Value::String(title);
    }
    // The server can filter mechanical blockers. Only the desk can judge
    // intent and scope from the conversation. This never starts a job.
    let completion = &input["worker_event"];
    let can_pick = input["request_source"] == "user"
        || (input["request_source"] == "worker_event"
            && completion["status"] == "completed"
            && matches!(
                completion["worker_outcome"].as_str(),
                Some("succeeded" | "no_change")
            ));
    let mut unstarted = Vec::new();
    let mut todos = Vec::new();
    let mut job_reports = Map::new();
    let work = store.chat_work(thread)?;
    if !work.jobs.is_empty() {
        input["recent_jobs"] = Value::Array(work.jobs);
    }
    for item in work.items {
        if can_pick
            && item.todo.state == "todo"
            && !item.todo.waiting
            && item.todo.draft_job_ids.is_empty()
            && item.todo.evidence.is_none()
        {
            unstarted.push(item.todo.id);
        }
        let mut row = serde_json::to_value(&item.todo)?;
        // Manual notes, imported history and frozen completions may differ from
        // the current links. Never infer job IDs from free-form report text.
        let evidence = item
            .reports
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if !item.reports.is_empty() && item.todo.evidence.as_deref() == Some(&evidence) {
            row.as_object_mut().unwrap().remove("evidence");
            let mut ids = Vec::new();
            for (id, report) in item.reports {
                ids.push(Value::String(id.clone()));
                job_reports.entry(id).or_insert(Value::String(report));
            }
            row["evidence_job_ids"] = Value::Array(ids);
        }
        todos.push(row);
    }
    if !unstarted.is_empty() {
        input["unstarted_todo_ids"] = json!(unstarted);
    }
    input["open_todos"] = Value::Array(todos);
    if !job_reports.is_empty() {
        omit_notification_body(&input["worker_event"], &mut job_reports);
        input["job_reports"] = Value::Object(job_reports);
    }
    Ok(())
}

// A completion notification carries the full report. Keep the status and
// snapshot header without repeating the (possibly clipped) body.
fn omit_notification_body(event: &Value, reports: &mut Map<String, Value>) {
    let (Some(id), Some(text)) = (event["job_id"].as_str(), event["text"].as_str()) else {
        return;
    };
    let Some(Value::String(report)) = reports.get_mut(id) else {
        return;
    };
    if let Some((header, body)) = report.split_once('\n') {
        if text.trim_start().starts_with(body) {
            report.truncate(header.len());
        }
    }
}

pub(super) fn compact(input: &mut Value) {
    let index = &mut input["memory_index"];
    if let Some(fields) = common_fields(
        &mut index["items"],
        json!({"parent_id":null, "archived":false, "has_children":false}),
    ) {
        index["common_item_fields"] = fields;
    }
    if let Some(fields) = common_fields(
        &mut input["open_todos"],
        json!({"evidence":null, "spec":"", "waiting":false}),
    ) {
        input["open_todo_common_fields"] = fields;
    }
}

// Only lift fields shared by *every* row. Keep all titles, IDs, scopes,
// sharing permissions, states, non-empty specifications and evidence references inline.
fn common_fields(rows: &mut Value, candidates: Value) -> Option<Value> {
    let rows = rows.as_array_mut()?;
    if rows.len() < 4 {
        return None;
    }
    let mut common = Map::new();
    for (key, value) in candidates.as_object()? {
        if rows.iter().all(|row| row.get(key) == Some(value)) {
            common.insert(key.clone(), value.clone());
        }
    }
    if common.is_empty() {
        return None;
    }
    for row in rows {
        if let Some(row) = row.as_object_mut() {
            row.retain(|k, _| !common.contains_key(k));
        }
    }
    Some(Value::Object(common))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_chat_ranks_scoped_plans_but_reports_current_work() -> Result<()> {
        use fuzukue_server_protocol::EventBody;
        let dir = tempfile::tempdir()?;
        let store = Store::open(&dir.path().join("db"))?;
        let a = store.create("Yulang")?.id;
        let b = store.create("mm-CLT")?.id;
        let remember = |scope: &str, title: &str| -> Result<()> {
            store.memory_save(serde_json::from_value(json!({
                "scope":scope,"title":title,"body":"old private plan body"
            }))?)?;
            Ok(())
        };
        remember(
            "workspace:dev",
            "Yulang lookup plan · previously thought verified",
        )?;
        remember("workspace:dev", "Other project")?;
        remember("workspace:paper", "mm-CLT private plan")?;
        let mentions = workspace_mentions("I did it!\n\n> Fix in paper · Running\n  > dev");
        assert!(!mentions.contains("paper") && !mentions.contains("dev"));
        assert!(workspace_mentions("Now fix it in PAPER").contains("paper"));
        store.admit(&a, "one", "Check lookup")?;
        let task = store.todo_add(&a, "Test Yulang lookup before paper")?;
        let (job, _) = store.delegate(
            &a,
            "dev",
            &json!({
                "instruction":"Do not copy raw instructions","closes":[task]
            }),
            2,
        )?;
        let worker = store.active_workers()?.pop().unwrap();
        store.checkpoint_worker(&worker, Some(r#"{"started":true}"#), &[])?;
        let view = |thread: &str, scope: &str| -> Result<Value> {
            let mut input = json!({"request_source":"user"});
            add_chat_context(
                &mut input,
                &store,
                thread,
                &["global".into(), scope.into()],
                "I did it!",
            )?;
            Ok(input)
        };
        let current = view(&a, "workspace:dev")?;
        assert_eq!(
            current["memory_index"]["items"][0]["title"],
            "Yulang lookup plan · previously thought verified"
        );
        assert_eq!(current["open_todos"][0]["state"], "doing");
        assert_eq!(
            current["recent_jobs"][0],
            json!({"job_id":job,"state":"running","todo_ids":[task]})
        );
        for private in ["mm-CLT", "private plan body", "raw instructions"] {
            assert!(!current.to_string().contains(private));
        }
        let paper = view(&b, "workspace:paper")?;
        assert!(!paper.to_string().contains("Yulang") && paper.get("recent_jobs").is_none());
        assert_eq!(paper["open_todos"], json!([]));
        let turn = store.active_turn(&a)?.unwrap();
        store.checkpoint(
            &turn,
            None,
            None,
            &[EventBody::TurnFinished {
                outcome: "completed".into(),
            }],
        )?;
        assert_eq!(store.active_workers()?.len(), 1);
        store.checkpoint_worker(&worker, Some(r#"{"reported_outcome":"succeeded","integration":{"status":"pending","worker_tests":"passed"}}"#), &[])?;
        let pending = view(&a, "workspace:dev")?;
        assert_eq!(pending["recent_jobs"][0]["integration"], "pending");
        assert_eq!(pending["recent_jobs"][0]["worker_tests"], "passed");
        store.checkpoint_worker(&worker, Some(r#"{"reported_outcome":"succeeded","integration":{"status":"stopped","worker_tests":"passed"}}"#), &[])?;
        store.finish_worker(&worker, "completed", "Regression passed", None, None, None)?;
        let after = view(&a, "workspace:dev")?;
        assert_eq!(after["recent_jobs"][0]["state"], "completed");
        assert_eq!(after["recent_jobs"][0]["integration"], "stopped");
        assert_eq!(after["recent_jobs"][0]["worker_tests"], "passed");
        Ok(())
    }

    #[test]
    fn development_chat_reuses_thread_work_and_rechecks_before_start() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let store = Store::open(&path)?;
        let thread = store.create("Yulang development")?.id;
        let other = store.create("Coffee break")?.id;
        store.admit(&thread, "request", "Add a regression and check the docs")?;
        let waiting = store.todo_add(&thread, "Choose binding rules")?;
        store.todo_spec(&thread, waiting, "Pending decision", true)?;
        let ready = store.todo_add(&thread, "Add a regression")?;
        store.todo_spec(&thread, ready, "Use the synthetic example", false)?;
        let docs = store.todo_add(&thread, "Check docs")?;
        let draft = store.todo_add(&thread, "Compare backends")?;
        store.delegate_with_start(&thread, "p", &json!({"closes":[draft]}), 5, false, None)?;
        let cancelled = store.todo_add(&thread, "Do not retry")?;
        store.delegate(&thread, "p", &json!({"closes":[cancelled]}), 5)?;
        let job = store.active_workers()?.pop().unwrap();
        store.finish_worker(&job, "cancelled", "Paused by user", None, None, None)?;
        let busy = store.todo_add(&thread, "Verify scope")?;
        store.delegate(&thread, "p", &json!({"refs":[busy]}), 5)?;
        let done = store.todo_add(&thread, "Already checked")?;
        store.todo_state(&thread, done, "done", Some("Verified"))?;
        drop(store);

        let store = Store::open(&path)?;
        let mut input = json!({"request_source":"user"});
        add_open_todos(&mut input, &store, &thread)?;
        assert_eq!(input["unstarted_todo_ids"], json!([ready, docs]));
        assert_eq!(input["open_todos"][1]["spec"], "Use the synthetic example");
        let mut separate = json!({"request_source":"user"});
        add_open_todos(&mut separate, &store, &other)?;
        assert_eq!(separate["thread_title"], "Coffee break");
        assert_eq!(separate["open_todos"], json!([]));
        assert!(separate.get("unstarted_todo_ids").is_none());

        // A decision or manual completion can race the desk's snapshot.
        let spec = json!({"instruction":"Verify", "closes":[ready], "allow_duplicate":true});
        store.todo_spec(&thread, ready, "Use the synthetic example", true)?;
        assert!(store
            .delegate(&thread, "p", &spec, 5)
            .unwrap_err()
            .to_string()
            .contains("waiting"));
        store.todo_state(&thread, ready, "done", Some("Checked offline"))?;
        assert!(store
            .delegate(&thread, "p", &spec, 5)
            .unwrap_err()
            .to_string()
            .contains("done"));
        store.delegate(&thread, "p", &json!({"closes":[docs],"refs":[ready]}), 5)?;
        let items = store.todo_list(&thread, false)?;
        assert_eq!(items.iter().find(|t| t.id == docs).unwrap().state, "doing");
        assert_eq!(store.active_workers()?.len(), 2);
        Ok(())
    }

    #[test]
    fn only_confirmed_completions_surface_more_work_on_automatic_turns() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(&dir.path().join("db"))?;
        let thread = store.create("Dev")?.id;
        let todo = store.todo_add(&thread, "Check test output")?;
        for (source, status, outcome, suggest) in [
            ("external_event", "completed", "succeeded", false),
            ("scheduled", "completed", "succeeded", false),
            ("worker_event", "cancelled", "succeeded", false),
            ("worker_event", "completed", "unreported", false),
            ("worker_event", "completed", "failed", false),
            ("worker_event", "prompt_overdue", "succeeded", false),
            ("worker_event", "completed", "succeeded", true),
            ("worker_event", "completed", "no_change", true),
        ] {
            let mut input = json!({"request_source":source,
                "worker_event":{"status":status,"worker_outcome":outcome}});
            add_open_todos(&mut input, &store, &thread)?;
            assert_eq!(
                input["unstarted_todo_ids"],
                if suggest { json!([todo]) } else { Value::Null }
            );
        }
        assert!(store.active_workers()?.is_empty());
        Ok(())
    }

    #[test]
    fn three_todos_share_one_job_report_in_the_desk_prompt() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(&dir.path().join("db"))?;
        let thread = store.create("Shared evidence")?.id;
        store.admit(&thread, "request", "Check all three")?;
        let ids = ["One", "Two", "Three"].map(|title| store.todo_add(&thread, title).unwrap());
        let spec = json!({"instruction":"Check", "refs":ids});
        let (job, _) = store.delegate(&thread, "project", &spec, 1)?;
        let worker = store.active_workers()?.pop().unwrap();
        let report = format!(
            "Unique shared report\njob-{:032x}: queued\n{}",
            42,
            "確認済み\n".repeat(140)
        );
        store.finish_worker(&worker, "completed", &report, None, None, None)?;
        let follow_up = json!({"instruction":"Recheck", "refs":[ids[2]]});
        let (later, _) = store.delegate(&thread, "project", &follow_up, 1)?;
        let stored = serde_json::to_value(store.todo_list(&thread, false)?)?;
        assert_eq!(
            stored.to_string().matches("Unique shared report").count(),
            3
        );

        let old = json!({"memory_index":{"items":[]}, "open_todos":stored});
        let mut input = json!({"memory_index":{"items":[]}});
        add_open_todos(&mut input, &store, &thread)?;
        compact(&mut input);
        println!(
            "TODO prompt bytes before={} after={}",
            old.to_string().len(),
            input.to_string().len()
        );
        assert!(input.to_string().len() < old.to_string().len());
        assert_eq!(input.to_string().matches("Unique shared report").count(), 1);
        assert_eq!(input["job_reports"].as_object().unwrap().len(), 2);
        assert_eq!(input["job_reports"][&job], stored[0]["evidence"]);
        assert_eq!(input["job_reports"][&later], format!("{later}: queued"));
        for (i, id) in ids.iter().enumerate() {
            let row = &input["open_todos"][i];
            assert_eq!(row["id"], *id);
            let expected = if i == 2 {
                json!([job, later])
            } else {
                json!([job])
            };
            assert_eq!(row["evidence_job_ids"], expected);
            assert!(row.get("evidence").is_none());
            let reports = row["evidence_job_ids"]
                .as_array()
                .unwrap()
                .iter()
                .map(|id| input["job_reports"][id.as_str().unwrap()].as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(reports.join("\n"), stored[i]["evidence"]);
        }
        assert_eq!(
            serde_json::to_value(store.todo_list(&thread, false)?)?,
            stored
        );

        let mut notification = json!({"worker_event":{"job_id":job,"text":format!("{report}\n\nWorker outcome: unreported.")}});
        add_open_todos(&mut notification, &store, &thread)?;
        assert_eq!(
            notification
                .to_string()
                .matches("Unique shared report")
                .count(),
            1
        );
        assert!(notification["job_reports"][&job]
            .as_str()
            .unwrap()
            .contains("completed"));
        Ok(())
    }

    #[test]
    fn manual_evidence_is_not_treated_as_a_job_report() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(&dir.path().join("db"))?;
        let thread = store.create("Mixed evidence")?.id;
        store.admit(&thread, "request", "Check")?;
        let id = store.todo_add(&thread, "Manual")?;
        let spec = json!({"instruction":"Check", "refs":[id]});
        let (job, _) = store.delegate(&thread, "project", &spec, 1)?;
        let manual = format!("{job}: queued\nManual check");
        store.todo_state(&thread, id, "done", Some(&manual))?;
        let mut input = json!({});
        add_open_todos(&mut input, &store, &thread)?;
        assert!(input.get("job_reports").is_none());
        let row = &input["open_todos"][0];
        assert_eq!(row["evidence"], manual);
        assert!(row.get("evidence_job_ids").is_none());
        Ok(())
    }

    #[test]
    fn prompt_rows_round_trip_without_losing_variations() {
        let items: Vec<_> = (0..16)
            .map(|id| {
                json!({
                    "id": id, "title": format!("研究メモ {id}"), "scope":"workspace:paper",
                    "parent_id": null, "worker_shared":id == 5, "has_children":id == 6,
                    "archived":false,
                })
            })
            .collect();
        let todos: Vec<_> = (0..32)
            .map(|id| {
                json!({
                    "id": id, "text":format!("確認項目 {id}"), "state":"todo",
                    "spec": if id == 9 { "α と β を比較。\n差を明記" } else { "" },
                    "waiting":false, "evidence":null,
                })
            })
            .collect();
        let old = json!({
            "original_request":"保留中の作業は？", "permission_mode":"plan",
            "request_source":"user", "open_todos":todos,
            "memory_index":{"items":items,"more_roots":true,"tidy_suggested":true},
        });
        let mut new = old.clone();
        compact(&mut new);
        assert_eq!(new["memory_index"]["items"][5]["worker_shared"], true);
        assert_eq!(new["memory_index"]["items"][6]["has_children"], true);
        assert_eq!(new["open_todos"][9]["spec"], old["open_todos"][9]["spec"]);
        assert!(new.to_string().len() < old.to_string().len());
        if std::env::var_os("FUZUKUE_PROMPT_SAMPLES").is_some() {
            println!(
                "prompt_sample {}",
                json!({"case":"desk_rows","system":"","old":[old.to_string()],"new":[new.to_string()]})
            );
        }
        for (root, rows, fields) in [
            ("/memory_index", "items", "common_item_fields"),
            ("", "open_todos", "open_todo_common_fields"),
        ] {
            let root = new.pointer_mut(root).unwrap().as_object_mut().unwrap();
            let common = root.remove(fields).unwrap();
            for row in root.get_mut(rows).unwrap().as_array_mut().unwrap() {
                row.as_object_mut()
                    .unwrap()
                    .extend(common.as_object().unwrap().clone());
            }
        }
        assert_eq!(old, new);
    }

    #[test]
    fn small_lists_and_missing_fields_are_unchanged() {
        let old = json!({
            "memory_index":{"items":[{"archived":false}]},
            "open_todos":[{"spec":""},{"spec":""},{"spec":""},{}]
        });
        let mut new = old.clone();
        compact(&mut new);
        assert_eq!(old, new);
    }
}
