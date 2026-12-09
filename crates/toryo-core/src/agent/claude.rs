//! Conversion of documented Claude Code stream-json messages.

mod adapter;
mod launch;
pub use adapter::ClaudeAdapter;
#[cfg(any(unix, windows))]
mod process;
#[cfg(any(unix, windows))]
mod prompts;
pub use launch::{ClaudeLaunch, ClaudePermissionMode};
#[cfg(any(unix, windows))]
pub use process::ClaudeProcess;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Observations decoded from a Claude stream.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClaudeStreamEvent {
    Session { id: String },
    Text { text: String },
    ToolStarted { id: String, name: String },
    ToolCompleted { id: String, is_error: bool },
    FileEdited { path: String },
    EditStarted { id: String, path: String },
    PlanUpdated { completed: u64, total: u64 },
    CommandRan { command: String },
    ShellStarted { id: String, command: String },
    /// Shell or command-tool result as reported by Claude, including failures.
    ShellResult { id: String, command: String, is_error: bool, content: Value },
    Usage {
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        cache_read_input_tokens: Option<u64>,
        cache_creation_input_tokens: Option<u64>,
        total_cost_usd: Option<f64>,
        num_turns: Option<u64>,
    },
    Completed { success: bool, subtype: Option<String> },
}

/// Tracks partial text so the final message does not duplicate streamed deltas.
#[derive(Default)]
pub struct ClaudeStreamDecoder {
    streamed_text: bool,
    emitted_text: bool,
    seen_tools: std::collections::BTreeSet<String>,
    seen_plans: std::collections::BTreeSet<String>,
    edit_paths: std::collections::BTreeMap<String, String>,
    shell_commands: std::collections::BTreeMap<String, (String, bool)>,
}

impl ClaudeStreamDecoder {
    /// Interpret one JSON frame; unrelated metadata is not persisted.
    pub fn decode(&mut self, frame: &Value) -> Vec<ClaudeStreamEvent> {
        let mut events = Vec::new();
        match frame["type"].as_str() {
            Some("system") if frame["subtype"] == "init" => {
                if let Some(id) = frame["session_id"].as_str().filter(|id| !id.is_empty()) {
                    events.push(ClaudeStreamEvent::Session { id: id.to_owned() });
                }
            }
            Some("stream_event") => {
                let event = &frame["event"];
                if event["type"] == "content_block_delta"
                    && event["delta"]["type"] == "text_delta"
                {
                    if let Some(text) = event["delta"]["text"].as_str() {
                        self.streamed_text = true;
                        self.emitted_text = true;
                        events.push(ClaudeStreamEvent::Text { text: text.to_owned() });
                    }
                } else if event["type"] == "content_block_start"
                    && event["content_block"]["type"] == "tool_use"
                {
                    if let (Some(id), Some(name)) = (
                        event["content_block"]["id"].as_str(),
                        event["content_block"]["name"].as_str(),
                    ) {
                        if self.seen_tools.insert(id.to_owned()) {
                            events.push(ClaudeStreamEvent::ToolStarted {
                                id: id.to_owned(), name: name.to_owned(),
                            });
                        }
                    }
                }
            }
            Some("assistant") => {
                if let Some(content) = frame["message"]["content"].as_array() {
                    for item in content {
                        if item["type"] == "text" && !self.streamed_text {
                            if let Some(text) = item["text"].as_str() {
                                self.emitted_text = true;
                                events.push(ClaudeStreamEvent::Text { text: text.to_owned() });
                            }
                        } else if item["type"] == "tool_use" {
                            if let (Some(id), Some(name)) = (item["id"].as_str(), item["name"].as_str()) {
                                if self.seen_tools.insert(id.to_owned()) {
                                    events.push(ClaudeStreamEvent::ToolStarted {
                                        id: id.to_owned(), name: name.to_owned(),
                                    });
                                }
                                if matches!(name, "Edit" | "Write" | "MultiEdit" | "NotebookEdit") {
                                    if let Some(path) = item["input"]["file_path"].as_str()
                                        .or_else(|| item["input"]["notebook_path"].as_str())
                                    {
                                        if !self.edit_paths.contains_key(id) {
                                            events.push(ClaudeStreamEvent::EditStarted {
                                                id: id.to_owned(), path: path.to_owned(),
                                            });
                                            self.edit_paths.insert(id.to_owned(), path.to_owned());
                                        }
                                    }
                                }
                                if name == "TodoWrite" {
                                    if let Some(todos) = item["input"]["todos"].as_array() {
                                        if self.seen_plans.insert(id.to_owned()) {
                                            events.push(ClaudeStreamEvent::PlanUpdated {
                                                completed: todos.iter().filter(|todo| todo["status"] == "completed").count() as u64,
                                                total: todos.len() as u64,
                                            });
                                        }
                                    }
                                }
                                let shell = name == "Bash";
                                let command = if shell {
                                    item["input"]["command"].as_str().map(str::to_owned)
                                } else if crate::work_activity::command_tool(name) {
                                    Some(format!("{name} {}", item["input"]))
                                } else {
                                    None
                                };
                                if let Some(command) = command {
                                    if !self.shell_commands.contains_key(id) {
                                        events.push(ClaudeStreamEvent::ShellStarted {
                                            id: id.to_owned(), command: command.clone(),
                                        });
                                        self.shell_commands.insert(id.to_owned(), (command, shell));
                                    }
                                }
                            }
                        }
                    }
                }
                self.streamed_text = false;
            }
            Some("user") => {
                if let Some(content) = frame["message"]["content"].as_array() {
                    for item in content {
                        if item["type"] == "tool_result" {
                            if let Some(id) = item["tool_use_id"].as_str() {
                                let is_error = item["is_error"].as_bool().unwrap_or(false);
                                events.push(ClaudeStreamEvent::ToolCompleted { id: id.to_owned(), is_error });
                                if let Some(path) = self.edit_paths.remove(id).filter(|_| !is_error) {
                                    events.push(ClaudeStreamEvent::FileEdited { path });
                                }
                                if let Some((command, shell)) = self.shell_commands.remove(id) {
                                    events.push(ClaudeStreamEvent::ShellResult {
                                        id: id.to_owned(), command: command.clone(), is_error,
                                        content: item.get("content").cloned().unwrap_or(Value::Null),
                                    });
                                    if shell && !is_error {
                                        events.push(ClaudeStreamEvent::CommandRan { command });
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Some("result") => {
                if !self.emitted_text {
                    if let Some(text) = frame["result"].as_str() {
                        if !text.is_empty() && frame["is_error"] != true {
                            events.push(ClaudeStreamEvent::Text { text: text.to_owned() });
                        }
                    }
                }
                let usage = &frame["usage"];
                if usage.is_object() {
                    events.push(ClaudeStreamEvent::Usage {
                        input_tokens: usage["input_tokens"].as_u64(),
                        output_tokens: usage["output_tokens"].as_u64(),
                        cache_read_input_tokens: usage["cache_read_input_tokens"].as_u64(),
                        cache_creation_input_tokens: usage["cache_creation_input_tokens"].as_u64(),
                        total_cost_usd: frame["total_cost_usd"].as_f64(),
                        num_turns: frame["num_turns"].as_u64(),
                    });
                }
                events.push(ClaudeStreamEvent::Completed {
                    success: frame["subtype"] == "success" && frame["is_error"] == false,
                    subtype: frame["subtype"].as_str().map(str::to_owned),
                });
                self.streamed_text = false;
                self.emitted_text = false;
                self.seen_tools.clear();
                self.seen_plans.clear();
            }
            _ => {}
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn todo_write_counts_completed_items_once_per_tool_call() {
        let mut decoder = ClaudeStreamDecoder::default();
        let frame = json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"plan","name":"TodoWrite","input":{"todos":[
                {"status":"completed"},{"status":"in_progress"},{"status":"pending"}
            ]}}
        ]}});
        assert!(decoder.decode(&frame).contains(&ClaudeStreamEvent::PlanUpdated { completed: 1, total: 3 }));
        assert!(decoder.decode(&frame).is_empty());
    }

    #[test]
    fn streaming_text_is_not_repeated_by_final_messages() {
        let mut decoder = ClaudeStreamDecoder::default();
        let delta = json!({"type":"stream_event","event":{"type":"content_block_delta",
            "delta":{"type":"text_delta","text":"hello"}}});
        assert_eq!(decoder.decode(&delta), vec![ClaudeStreamEvent::Text {text:"hello".into()}]);
        assert!(decoder.decode(&json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"hello"}]}})).is_empty());
        let events = decoder.decode(&json!({"type":"result","subtype":"success","is_error":false,
            "result":"hello","total_cost_usd":0.5,"num_turns":1,
            "usage":{"input_tokens":2,"output_tokens":3,"cache_read_input_tokens":4,
                     "cache_creation_input_tokens":5}}));
        assert_eq!(events, vec![
            ClaudeStreamEvent::Usage {
                input_tokens:Some(2), output_tokens:Some(3),
                cache_read_input_tokens:Some(4), cache_creation_input_tokens:Some(5), total_cost_usd:Some(0.5),
                num_turns:Some(1),
            },
            ClaudeStreamEvent::Completed {success:true,subtype:Some("success".into())},
        ]);
    }

    #[test]
    fn tool_events_and_later_assistant_messages_are_preserved() {
        let mut decoder = ClaudeStreamDecoder::default();
        let start = json!({"type":"stream_event","event":{"type":"content_block_start",
            "content_block":{"type":"tool_use","id":"tool-1","name":"Read"}}});
        assert_eq!(decoder.decode(&start), vec![ClaudeStreamEvent::ToolStarted {
            id:"tool-1".into(), name:"Read".into(),
        }]);
        assert!(decoder.decode(&json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"tool-1","name":"Read"}]}})).is_empty());
        assert_eq!(decoder.decode(&json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"tool-1"}]}})), vec![
            ClaudeStreamEvent::ToolCompleted {id:"tool-1".into(),is_error:false}
        ]);
        assert_eq!(decoder.decode(&json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"done"}]}})), vec![
            ClaudeStreamEvent::Text {text:"done".into()}
        ]);
    }

    #[test]
    fn shell_results_include_failed_command_and_output() {
        let mut decoder = ClaudeStreamDecoder::default();
        decoder.decode(&json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"failed-shell","name":"Bash","input":{"command":"cargo test"}}
        ]}}));
        assert_eq!(decoder.decode(&json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"failed-shell","is_error":true,
             "content":"test failed: assertion"}
        ]}})), vec![
            ClaudeStreamEvent::ToolCompleted { id: "failed-shell".into(), is_error: true },
            ClaudeStreamEvent::ShellResult { id: "failed-shell".into(), command: "cargo test".into(),
                is_error: true, content: json!("test failed: assertion") },
        ]);
    }

    #[test]
    fn ignores_unrelated_metadata_and_reports_failure() {
        let mut decoder = ClaudeStreamDecoder::default();
        assert!(decoder.decode(&json!({"type":"system","subtype":"informational",
            "unrelated":"discarded"})).is_empty());
        assert_eq!(decoder.decode(&json!({"type":"result","subtype":"error","is_error":true})),
            vec![ClaudeStreamEvent::Completed {success:false,subtype:Some("error".into())}]);
    }
}

#[cfg(test)]
#[test]
fn dogfood_claude_reports_completed_shell_and_edit_tools() {
    use serde_json::json;
    let mut decoder = ClaudeStreamDecoder::default();
    decoder.decode(&json!({"type":"assistant","message":{"content":[
        {"type":"tool_use","id":"shell","name":"Bash","input":{"command":"cargo test"}},
        {"type":"tool_use","id":"edit","name":"Edit","input":{"file_path":"src/lib.rs"}},
        {"type":"tool_use","id":"failed","name":"Write","input":{"file_path":"failed.rs"}}
    ]}}));
    assert_eq!(decoder.decode(&json!({"type":"user","message":{"content":[
        {"type":"tool_result","tool_use_id":"shell"},
        {"type":"tool_result","tool_use_id":"edit"},
        {"type":"tool_result","tool_use_id":"failed","is_error":true}
    ]}})), vec![
        ClaudeStreamEvent::ToolCompleted { id: "shell".into(), is_error: false },
        ClaudeStreamEvent::ShellResult { id: "shell".into(), command: "cargo test".into(), is_error: false, content: Value::Null },
        ClaudeStreamEvent::CommandRan { command: "cargo test".into() },
        ClaudeStreamEvent::ToolCompleted { id: "edit".into(), is_error: false },
        ClaudeStreamEvent::FileEdited { path: "src/lib.rs".into() },
        ClaudeStreamEvent::ToolCompleted { id: "failed".into(), is_error: true },
    ]);
}
