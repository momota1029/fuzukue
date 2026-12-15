//! Only the model-facing copy is compacted. UI, MCP and store schemas stay intact.
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub(super) fn compact(input: &mut Value) {
    if let Some(index) = input.get_mut("memory_index") {
        if let Some(fields) = common_fields(
            &mut index["items"],
            json!({"parent_id":null, "archived":false, "has_children":false}),
        ) {
            index["common_item_fields"] = fields;
        }
    }
    if let Some(fields) = common_fields(
        &mut input["open_todos"],
        json!({"evidence":null, "spec":"", "waiting":false}),
    ) {
        input["open_todo_common_fields"] = fields;
    }
    share_todo_text(input);
    share_evidence_reports(input);
    share_role_values(input, "automatic_worker_models", "automatic_worker_models_shared");
    share_role_values(input, "automatic_worker_fast", "automatic_worker_fast_shared");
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
// sharing permissions, states, non-empty specifications and evidence inline.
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
