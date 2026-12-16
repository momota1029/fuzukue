//! Only the model-facing copy is compacted. UI, MCP and store schemas stay intact.
use crate::store::Store;
use anyhow::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const INLINE_SPEC_BYTES: usize = 1024;
const BACKLOG_SPEC_BYTES: usize = 3 * INLINE_SPEC_BYTES;
const SHORT_SPEC_BYTES: usize = 96;

pub(super) fn add_open_todos(input: &mut Value, store: &Store, thread: &str) -> Result<()> {
    let mut todos = Vec::new();
    let mut job_reports = Map::new();
    let Some(items) = store.open_todos_with_reports(thread)? else {
        input["open_todos"] = store.prompt_todos(thread)?;
        return Ok(());
    };
    for item in items {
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
    input["open_todos"] = Value::Array(todos);
    if !job_reports.is_empty() {
        let notice = &input["worker_event"];
        for event in std::iter::once(notice).chain(notice["also_completed"].as_array().into_iter().flatten()) {
            omit_notification_body(event, &mut job_reports);
        }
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
    defer_long_specs(input);
    compact_lossless(input);
}

fn compact_lossless(input: &mut Value) {
    if let Some(index) = input.get_mut("memory_index") {
        let mut defaults = json!({"parent_id":null, "archived":false, "has_children":false});
        if let Some(scope) = index["items"][0]["scope"].as_str() {
            defaults["scope"] = json!(scope);
        }
        if let Some(fields) = common_fields(&mut index["items"], defaults) {
            index["common_item_fields"] = fields;
        }
    }
    if let Some(fields) = common_fields(
        &mut input["open_todos"],
        json!({"evidence":null, "spec":"", "waiting":false, "has_evidence":true}),
    ) {
        input["open_todo_common_fields"] = fields;
    }
    share_todo_text(input);
    share_evidence_reports(input);
    share_role_values(input, "automatic_worker_models", "automatic_worker_models_shared");
    share_role_values(input, "automatic_worker_fast", "automatic_worker_fast_shared");
}

// Omit whole specifications, never prefixes that could hide a constraint. Keep
// paused, linked, explicitly named and just-reported work available immediately.
// The desk fetches other long specs by ID before acting on those TODOs.
fn defer_long_specs(input: &mut Value) {
    let Some(rows) = input["open_todos"].as_array() else { return };
    let mut candidates = rows.iter().enumerate().filter(|(_, row)| {
        row["state"] == "todo" && row["waiting"] == false
            && row["spec"].as_str().is_some_and(|spec| spec.len() > SHORT_SPEC_BYTES)
    }).peekable();
    if candidates.peek().is_none() {
        return;
    }
    let request = input["original_request"].as_str().unwrap_or_default();
    let event = &input["worker_event"];
    let mut linked: BTreeSet<i64> = request.split(|c: char| !c.is_ascii_digit())
        .filter_map(|id| id.parse().ok()).collect();
    let jobs = input["dispatch"]["jobs"].as_array().into_iter().flatten();
    let reports = std::iter::once(event).chain(event["also_completed"].as_array().into_iter().flatten());
    for job in jobs.chain(reports.clone()) {
        for key in ["closes", "refs"] {
            linked.extend(job[key].as_array().into_iter().flatten().filter_map(Value::as_i64));
        }
    }
    // Charge only unrelated, inactive work. A named task must never consume
    // another task's allowance or lose a condition partway through a spec.
    let mut remaining = BACKLOG_SPEC_BYTES;
    let deferred: Vec<_> = candidates.filter_map(|(index, row)| {
        let id = row["id"].as_i64()?;
        let title = row["text"].as_str()?;
        let reported = reports.clone().any(|notice| {
            notice["job_id"].as_str().is_some_and(|job| row["last_job_id"] == job)
        });
        if linked.contains(&id) || request.contains(title) || reported {
            return None;
        }
        let len = row["spec"].as_str()?.len();
        if len > INLINE_SPEC_BYTES || len > remaining {
            return Some(index);
        }
        remaining -= len;
        None
    }).collect();
    for index in deferred {
        let fields = input["open_todos"][index].as_object_mut().unwrap();
        fields.remove("spec");
        fields.insert("spec_omitted".into(), Value::Bool(true));
    }
}

// Each reference replaces exactly one original string field. Only publish a
// block when the entire serialized request becomes smaller.
fn share_todo_text(input: &mut Value) {
    let mut counts = BTreeMap::<String, usize>::new();
    if let Some(rows) = input["open_todos"].as_array() {
        for row in rows {
            for field in ["spec", "evidence"] {
                if let Some(value) = row.get(field).and_then(Value::as_str) {
                    if !value.is_empty() {
                        *counts.entry(value.to_owned()).or_default() += 1;
                    }
                }
            }
        }
    }
    for (value, count) in counts {
        if count < 2 { continue; }
        let mut candidate = input.clone();
        let blocks = candidate.as_object_mut().unwrap()
            .entry("open_todo_text_blocks").or_insert_with(|| json!([]));
        let index = blocks.as_array().unwrap().len();
        blocks.as_array_mut().unwrap().push(json!(value));
        for row in candidate["open_todos"].as_array_mut().unwrap() {
            for field in ["spec", "evidence"] {
                if row.get(field).and_then(Value::as_str) == Some(value.as_str()) {
                    let object = row.as_object_mut().unwrap();
                    object.remove(field);
                    object.insert(format!("{field}_ref"), json!(index));
                }
            }
        }
        if candidate.to_string().len() < input.to_string().len() {
            *input = candidate;
        }
    }
}

fn starts_job_report(line: &str) -> bool {
    let bytes = line.as_bytes();
    bytes.starts_with(b"job-")
        && bytes.get(36) == Some(&b':')
        && bytes[4..36].iter().all(u8::is_ascii_hexdigit)
}

fn evidence_parts(evidence: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut offset = 0;
    for line in evidence.split_inclusive('\n') {
        if offset > 0 && starts_job_report(line) {
            // Keep the separator inline so a report can match at any position.
            let separator = if evidence[..offset].ends_with("\r\n") {
                2
            } else {
                1
            };
            let end = offset - separator;
            if start < end {
                parts.push(&evidence[start..end]);
            }
            parts.push(&evidence[end..offset]);
            start = offset;
        }
        offset += line.len();
    }
    parts.push(&evidence[start..]);
    parts
}

fn share_evidence_reports(input: &mut Value) {
    let Some(rows) = input["open_todos"].as_array() else {
        return;
    };
    let histories: Vec<_> = rows
        .iter()
        .enumerate()
        .filter_map(|(row, todo)| {
            let evidence = todo.get("evidence")?.as_str()?;
            Some((row, evidence_parts(evidence)))
        })
        .collect();

    let mut counts = BTreeMap::<&str, usize>::new();
    for (_, parts) in &histories {
        for &part in parts.iter().filter(|part| starts_job_report(part)) {
            *counts.entry(part).or_default() += 1;
        }
    }
    let existing_blocks = input.get("open_todo_text_blocks").and_then(Value::as_array);
    let mut indices = BTreeMap::new();
    if let Some(blocks) = existing_blocks {
        for (index, block) in blocks.iter().enumerate() {
            if let Some(report) = block.as_str().filter(|report| counts.contains_key(report)) {
                indices.insert(report, index);
            }
        }
    }
    let first_new_index = existing_blocks.map_or(0, Vec::len);
    let mut blocks = Vec::new();
    for (report, count) in counts {
        if count > 1 && !indices.contains_key(report) {
            indices.insert(report, first_new_index + blocks.len());
            blocks.push(json!(report));
        }
    }
    if indices.is_empty() {
        return;
    }

    let mut candidate = input.clone();
    for (row, parts) in histories {
        if parts.iter().any(|part| indices.contains_key(part)) {
            let parts: Vec<_> = parts
                .into_iter()
                .map(|part| match indices.get(part) {
                    Some(index) => json!(index),
                    None => json!(part),
                })
                .collect();
            let todo = candidate["open_todos"][row].as_object_mut().unwrap();
            todo.remove("evidence");
            todo.insert("evidence_parts".into(), Value::Array(parts));
        }
    }
    if !blocks.is_empty() {
        candidate
            .as_object_mut()
            .unwrap()
            .entry("open_todo_text_blocks")
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .unwrap()
            .extend(blocks);
    }
    if candidate.to_string().len() < input.to_string().len() {
        *input = candidate;
    }
}

// A group applies its exact value to every named role. Roles not in a group
// remain in the original map, so unequal and sparse capability maps survive.
fn share_role_values(input: &mut Value, key: &str, shared_key: &str) {
    let Some(map) = input.get(key).and_then(Value::as_object) else { return; };
    let mut groups: Vec<(Value, Vec<String>)> = Vec::new();
    for (role, value) in map {
        if let Some((_, roles)) = groups.iter_mut().find(|(item, _)| item == value) {
            roles.push(role.clone());
        } else {
            groups.push((value.clone(), vec![role.clone()]));
        }
    }
    for (value, roles) in groups {
        if roles.len() < 2 { continue; }
        let mut candidate = input.clone();
        for role in &roles {
            candidate[key].as_object_mut().unwrap().remove(role);
        }
        candidate.as_object_mut().unwrap().entry(shared_key)
            .or_insert_with(|| json!([])).as_array_mut().unwrap()
            .push(json!({"roles":roles,"value":value}));
        if candidate[key].as_object().is_some_and(Map::is_empty) {
            candidate.as_object_mut().unwrap().remove(key);
        }
        if candidate.to_string().len() < input.to_string().len() {
            *input = candidate;
        }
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

    fn expand(mut input: Value) -> Value {
        if let Some(common) = input.as_object_mut().unwrap().remove("open_todo_common_fields") {
            for row in input["open_todos"].as_array_mut().unwrap() {
                row.as_object_mut().unwrap().extend(common.as_object().unwrap().clone());
            }
        }
        if let Some(blocks) = input.as_object_mut().unwrap().remove("open_todo_text_blocks") {
            for row in input["open_todos"].as_array_mut().unwrap() {
                for field in ["spec", "evidence"] {
                    if let Some(index) = row.as_object_mut().unwrap().remove(&format!("{field}_ref")) {
                        row[field] = blocks[index.as_u64().unwrap() as usize].clone();
                    }
                }
                if let Some(parts) = row.as_object_mut().unwrap().remove("evidence_parts") {
                    let evidence: String = parts.as_array().unwrap().iter().map(|part| {
                        if let Some(index) = part.as_u64() {
                            blocks[index as usize].as_str().unwrap()
                        } else {
                            part.as_str().unwrap()
                        }
                    }).collect();
                    row["evidence"] = json!(evidence);
                }
            }
        }
        for (key, shared) in [
            ("automatic_worker_models", "automatic_worker_models_shared"),
            ("automatic_worker_fast", "automatic_worker_fast_shared"),
        ] {
            if let Some(groups) = input.as_object_mut().unwrap().remove(shared) {
                for group in groups.as_array().unwrap() {
                    for role in group["roles"].as_array().unwrap() {
                        input[key][role.as_str().unwrap()] = group["value"].clone();
                    }
                }
            }
        }
        input
    }

    #[cfg(unix)]
    #[test]
    fn targeted_todos_recover_specs_evidence_and_handoffs_without_loading_other_rows() -> anyhow::Result<()> {
        use super::super::tools::call;
        let home = tempfile::tempdir()?;
        let server = crate::service::test_fixture(home.path())?;
        let db = &server.store;
        let thread = db.create("Work")?.id;
        let other = db.create("Other")?.id;
        let foreign = db.todo_add(&other, "Not visible")?;
        db.admit(&thread, "request", "Review previous work")?;
        let done = db.todo_add(&thread, "Done")?;
        db.todo_state(&thread, done, "done", Some("Verified"))?;
        let spec = "条件を省略しないこと。".repeat(80);
        let mut items = vec![];
        for n in 0..10 {
            let id = db.todo_add(&thread, &format!("Item {n}"))?;
            db.todo_spec(&thread, id, &format!("{spec} {n}"), false)?;
            items.push(id);
        }
        let report = "Previous findings and caveats. ".repeat(60).trim_end().to_owned();
        let mut last = String::new();
        for n in 0..3 {
            (last, _) = db.delegate(&thread, "local", &json!({
                "instruction":format!("Investigate {n}"), "refs":items
            }), 1)?;
            let job = db.active_workers()?.pop().unwrap();
            db.finish_worker(&job, "completed", &format!("{n}: {report}"), None, None, None)?;
        }
        let list = |args| call(&server, &thread, "todo_list", args, None);
        let full = list(json!({}))?;
        assert_eq!(full, serde_json::to_value(db.todo_list(&thread, false)?)?);
        let mut before = json!({"open_todos":full});
        let mut after = json!({});
        add_open_todos(&mut after, db, &thread)?;
        compact_lossless(&mut before);
        compact(&mut after);
        let old_bytes = before.to_string().len();
        let new_bytes = after.to_string().len();
        println!("todo_prompt_bytes old_compact={old_bytes} on_demand={new_bytes}");
        assert!(new_bytes * 10 < old_bytes);
        assert!(!after.to_string().contains(&report));
        assert_eq!(after["open_todo_common_fields"]["has_evidence"], true);
        let expanded = expand(after);
        let row = &expanded["open_todos"][0];
        assert_eq!(row["id"], items[0]);
        assert_eq!(row["last_job_id"], last);
        assert_eq!(row["has_evidence"], true);
        assert_eq!(row["spec_omitted"], true);
        let job = call(&server, &thread, "job_status", json!({"job_id":last}), None)?;
        assert!(job["handoff"]["text"].as_str().unwrap().contains(&report));
        assert_eq!(list(json!({"ids":[foreign, items[0], items[0], done]}))?, json!([full[0]]));
        let selected = list(json!({"include_done":true, "ids":[items[0], done, foreign]}))?;
        assert_eq!(selected[0]["evidence"], "Verified");
        assert_eq!(selected[1]["spec"], format!("{spec} 0"));
        assert!(selected[1]["evidence"].as_str().unwrap().contains(&report));
        assert_eq!(selected.as_array().unwrap().len(), 2);
        assert_eq!(list(json!({"ids":[]}))?, json!([]));
        assert!(list(json!({"ids":["wrong"]})).is_err());
        assert_eq!(db.first_todo_title(&thread, &[foreign, items[7], done])?.as_deref(), Some("Item 7"));
        assert_eq!(db.first_todo_title(&thread, &[foreign])?, None);
        Ok(())
    }

    #[test]
    fn only_inactive_unmentioned_long_specs_require_a_lookup() {
        let rows: Vec<_> = (1..=10).map(|n| json!({
            "id":n, "text":format!("項目{n}"),
            "spec":if n == 9 { "A".repeat(INLINE_SPEC_BYTES) } else { format!("{n} {}", "条件".repeat(200)) },
            "state":if n == 1 {"doing"} else {"todo"},
            "waiting":n == 2,
        })).collect();
        let original = json!({
            "open_todos":rows,
            "original_request":"#3 と項目4の状況は？",
            "dispatch":{"jobs":[{"state":"draft", "closes":[5], "refs":[6]}]},
            "worker_event":{"job_id":"job-1", "closes":[7], "refs":[8], "text":"Current report"}
        });
        let mut expected = original.clone();
        let deferred = expected["open_todos"][9].as_object_mut().unwrap();
        deferred.remove("spec");
        deferred.insert("spec_omitted".into(), true.into());
        let mut actual = original;
        compact(&mut actual);
        assert_eq!(expand(actual), expected);
    }

    #[test]
    fn an_inactive_backlog_does_not_displace_parallel_handoffs() {
        let rows: Vec<_> = (1..=20).map(|id| json!({
            "id":id, "text":format!("Task-{id}:"),
            "spec":if id == 19 { "short".into() } else { format!("{id} {}", "条件".repeat(120)) },
            "state":if id == 17 { "doing" } else { "todo" }, "waiting":id == 18,
            "last_job_id":format!("job-{id}"),
        })).collect();
        let mut input = json!({
            "open_todos":rows, "original_request":"#12 と Task-13: の状況は？",
            "dispatch":{"jobs":[{"closes":[14],"refs":[15]}]},
            "worker_event":{"job_id":"job-16","also_completed":[{"job_id":"job-20"}]}
        });
        let original = input.clone();
        compact(&mut input);
        assert!(original.to_string().len() > input.to_string().len() + 4500);
        let expanded = expand(input);
        for i in 0..20 {
            let row = &expanded["open_todos"][i];
            if (4..11).contains(&i) {
                assert_eq!(row["spec_omitted"], true);
                assert!(row.get("spec").is_none());
                assert_eq!(row["id"], i+1);
            } else {
                assert_eq!(row, &original["open_todos"][i]);
            }
        }
    }

    #[test]
    fn repeated_capabilities_and_evidence_save_real_serialized_bytes() {
        let models: Map<String, Value> = (0..9).map(|n| (
            format!("model-{n}"), json!(["low", "medium", "high"])
        )).collect();
        let evidence = "Verified exact behavior across the agreed scenarios. ".repeat(90);
        let todos: Vec<_> = (0..12).map(|n| json!({
            "id":n,"text":format!("Task {n}"),"state":"todo",
            "spec":format!("Unique specification {n}"),"waiting":false,
            "evidence":evidence,
        })).collect();
        let old = json!({
            "open_todos":todos,
            "automatic_worker_models":{"light":models,"heavy":models,"bulk":models},
            "automatic_worker_fast":{"light":["model-1","model-2"],"heavy":["model-1","model-2"],"bulk":["model-1","model-2"]}
        });
        let mut new = old.clone();
        compact(&mut new);
        assert_eq!(expand(new.clone()), old);
        let baseline = old.to_string().len();
        let result = new.to_string().len();
        println!("realistic_prompt_bytes baseline={baseline} result={result}");
        assert!(result < baseline);
        assert!(new.get("automatic_worker_models_shared").is_some());
        assert!(new.get("automatic_worker_fast_shared").is_some());
        assert!(new.get("open_todo_text_blocks").is_some());
    }

    #[test]
    fn overlapping_job_histories_round_trip() {
        let shared = format!("job-{:032x}: {}", 1, "確認 α\n引用: \"結果\"\n".repeat(120));
        let later = format!("job-{:032X}: {}", 0xabc, "Another report\n".repeat(160));
        let partial = format!("job-{:032x}: Partial result…", 1);
        let spec = "Repeated specification. ".repeat(20);
        let old = json!({
            "permission_mode":"plan",
            "open_todos":[
                {"id":1, "spec":spec, "evidence":format!("Manual note\r\n{shared}\n{later}")},
                {"id":2, "spec":spec, "evidence":shared},
                {"id":3, "evidence":format!("{later}\r\n{partial}")},
                {"id":4, "evidence":null},
                {"id":5, "waiting":true}
            ]
        });
        let before = old.to_string().len();
        let mut new = old.clone();
        let started = std::time::Instant::now();
        compact(&mut new);
        let elapsed = started.elapsed();
        let after = new.to_string().len();
        println!("overlapping_job_history_bytes before={before} after={after} elapsed={elapsed:?}");
        assert!(after < before);
        assert_eq!(new["open_todo_text_blocks"], json!([spec, shared, later]));
        assert_eq!(new["open_todos"][0]["spec_ref"], 0);
        assert_eq!(new["open_todos"][0]["evidence_parts"], json!(["Manual note", "\r\n", 1, "\n", 2]));
        assert_eq!(new["open_todos"][1]["evidence_parts"], json!([1]));
        assert_eq!(new["open_todos"][2]["evidence_parts"], json!([2, "\r\n", partial]));
        assert_eq!(expand(new), old);
    }

    #[test]
    fn report_candidates_without_savings_leave_evidence_inline() {
        let short = format!("job-{:032x}:", 1);
        let long_header = format!("job-{:032x}:", 2);
        let almost_header = format!("job-{:032x}0:", 3);
        let body = "長い報告本文".repeat(150);
        let old = json!({
            "open_todos":[
                {"evidence":format!("One\n{short}\njob-{:032x}: End", 4)},
                {"evidence":format!("Two\n{short}"), "waiting":true},
                {"evidence":format!("Three {long_header} {body}")},
                {"evidence":format!("Four {long_header} {body}")},
                {"evidence":format!("Five\n{almost_header} {body}")},
                {"evidence":format!("Six\n{almost_header} {body}")}
            ]
        });
        let mut new = old.clone();
        compact(&mut new);
        assert_eq!(new, old);
    }

    #[test]
    fn unequal_sparse_and_short_values_remain_exact() {
        let old = json!({
            "open_todos":[
                {"id":1,"spec":"short","evidence":"short","state":"todo"},
                {"id":2,"spec":"other","evidence":null,"state":"doing"},
                {"id":3,"spec":"short","state":"todo"}
            ],
            "automatic_worker_models":{"light":{"a":["low"]},"heavy":{"b":["high"]}},
            "automatic_worker_fast":{"light":["a"]}
        });
        let mut new = old.clone();
        compact(&mut new);
        assert_eq!(expand(new.clone()), old);
        assert_eq!(new, old);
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
        assert_eq!(new["memory_index"]["common_item_fields"]["scope"], "workspace:paper");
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
