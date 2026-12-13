//! Only the model-facing copy is compacted. UI, MCP and store schemas stay intact.
use serde_json::{json, Map, Value};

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
