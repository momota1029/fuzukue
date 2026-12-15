use fuzukue_server_protocol::WorkActivity;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Overview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    queued: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started_at_ms: Option<i64>,
    plan: Option<(u64, u64)>,
    active: Vec<(String, WorkActivity)>,
}

impl Overview {
    pub(super) fn observe_state(&mut self, state: &Value) {
        match state.as_str() {
            Some("Queued") if self.started_at_ms.is_none() => self.queued = Some(true),
            Some("Running") => {
                self.queued = Some(false);
                self.started_at_ms.get_or_insert_with(now_ms);
            }
            _ => {}
        }
    }

    pub(super) fn update(&mut self, event: &Value) {
        self.update_details(event["method"].as_str(), &event["details"]);
    }

    pub(crate) fn current(&self) -> Option<&WorkActivity> {
        self.active.last().map(|(_, activity)| activity)
    }

    pub(crate) fn update_details(&mut self, method: Option<&str>, details: &Value) {
        let item = &details["item"];
        let (id, activity) = match method {
            Some("turn/plan/updated") => {
                if let Some(plan) = details["plan"].as_array() {
                    let (done, total) = plan_counts(plan);
                    self.plan = (total > 0).then_some((done, total));
                }
                return;
            }
            Some("item/started") => (
                &item["id"],
                match item["type"].as_str() {
                    Some("commandExecution") => Some(command_activity(item["command"].as_str())),
                    Some("fileChange") => Some(edit_activity(item["changes"][0]["path"].as_str())),
                    Some("mcpToolCall") => item["tool"].as_str().map(tool_activity),
                    Some("webSearch") => Some(WorkActivity::Search),
                    _ => return,
                },
            ),
            Some("item/completed") => (&item["id"], None),
            Some("claude/stream") => (
                &details["id"],
                match details["type"].as_str() {
                    Some("plan_updated") => {
                        if let (Some(done), Some(total)) =
                            (details["completed"].as_u64(), details["total"].as_u64())
                        {
                            self.plan = (total > 0 && done <= total).then_some((done, total));
                        }
                        return;
                    }
                    Some("tool_started") => {
                        let Some(name) = details["name"].as_str() else {
                            return;
                        };
                        if name == "TodoWrite" {
                            return;
                        }
                        Some(tool_activity(name))
                    }
                    Some("shell_started") => Some(command_activity(details["command"].as_str())),
                    Some("edit_started") => Some(edit_activity(details["path"].as_str())),
                    Some("tool_completed") => None,
                    _ => return,
                },
            ),
            Some("turn/completed") => {
                self.active.clear();
                return;
            }
            _ => return,
        };
        if let Some(id) = id.as_str() {
            if let Some(index) = self.active.iter().position(|(key, _)| key == id) {
                if let Some(activity) = activity {
                    self.active[index].1 = activity;
                } else {
                    self.active.remove(index);
                }
            } else if let Some(activity) = activity {
                self.active.push((id.to_owned(), activity));
            }
        }
    }
}

pub(super) fn plan_counts(plan: &[Value]) -> (u64, u64) {
    let done = plan
        .iter()
        .filter(|step| step["status"] == "completed")
        .count();
    (done as u64, plan.len() as u64)
}

fn command_activity(command: Option<&str>) -> WorkActivity {
    let is_test = command.is_some_and(|command| {
        let mut words = command
            .split(|ch: char| ch.is_whitespace() || matches!(ch, '\'' | '"' | ';' | '&' | '|'))
            .filter(|word| !word.is_empty())
            .peekable();
        while let Some(word) = words.next() {
            if matches!(word, "pytest" | "cargo-nextest")
                || matches!(
                    (word, words.peek().copied()),
                    ("cargo", Some("test" | "nextest"))
                        | ("npm" | "pnpm" | "yarn", Some("test"))
                        | ("go", Some("test"))
                )
            {
                return true;
            }
        }
        false
    });
    if is_test {
        WorkActivity::Tests
    } else {
        WorkActivity::Command
    }
}

fn edit_activity(path: Option<&str>) -> WorkActivity {
    let file = path.and_then(|path| path.rsplit(['/', '\\']).find(|part| !part.is_empty()));
    WorkActivity::Edit {
        file: file.map(str::to_owned),
    }
}

fn tool_activity(name: &str) -> WorkActivity {
    match name.rsplit("__").next().unwrap_or(name) {
        "run_tests" => WorkActivity::Tests,
        "Shell" | "Bash" | "exec" | "exec_command" => WorkActivity::Command,
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "apply_patch" => edit_activity(None),
        "Search" | "WebSearch" | "Grep" | "Glob" => WorkActivity::Search,
        _ => WorkActivity::Tool {
            name: name.to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn native_plans_replace_counts_and_can_be_cleared() {
        let mut overview = Overview::default();
        overview.update(&json!({"method":"turn/plan/updated","details":{"plan":[
            {"status":"completed"},{"status":"inProgress"},{"status":"pending"}
        ]}}));
        assert_eq!(overview.plan, Some((1, 3)));
        overview.update(&json!({"method":"claude/stream","details":{
            "type":"plan_updated","completed":2,"total":2
        }}));
        assert_eq!(overview.plan, Some((2, 2)));
        overview.update(&json!({"method":"turn/plan/updated","details":{"plan":[]}}));
        assert_eq!(overview.plan, None);
    }

    #[test]
    fn activity_updates_and_restores_an_overlapping_tool() {
        let mut overview = Overview::default();
        overview.update(&json!({"method":"item/started","details":{"item":{
            "id":"cmd","type":"commandExecution","command":"/bin/bash -lc 'TMPDIR=/tmp cargo test'"
        }}}));
        assert_eq!(overview.active.last().unwrap().1, WorkActivity::Tests);
        overview.update(&json!({"method":"claude/stream","details":{
            "type":"edit_started","id":"edit","path":r"C:\repo\jobs.rs"
        }}));
        assert_eq!(
            overview.active.last().unwrap().1,
            WorkActivity::Edit {
                file: Some("jobs.rs".into())
            }
        );
        overview.update(
            &json!({"method":"claude/stream","details":{"type":"tool_completed","id":"edit"}}),
        );
        assert_eq!(overview.active.last().unwrap().1, WorkActivity::Tests);
        overview.update(&json!({"method":"item/completed","details":{"item":{"id":"cmd"}}}));
        assert!(overview.active.is_empty());
    }
}
