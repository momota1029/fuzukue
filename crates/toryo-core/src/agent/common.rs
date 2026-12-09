//! Runtime-neutral observations without changing the legacy event stream.

use super::{AgentEvent, AgentInputId, ClaudeStreamEvent};
use crate::EventCursor;
use serde::{Deserialize, Serialize};
use serde_json::Number;

/// A common event, or an original event that has no common representation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CommonAgentEvent {
    TextDelta { command: AgentInputId, text: String },
    ToolStarted { command: AgentInputId, id: String, name: String },
    ToolCompleted { command: AgentInputId, id: String, is_error: Option<bool> },
    Usage {
        command: AgentInputId,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        cache_read_input_tokens: Option<u64>,
        cache_creation_input_tokens: Option<u64>,
        total_cost_usd: Option<Number>,
    },
    Finished {
        command: AgentInputId,
        success: bool,
        end: Option<crate::JobEnd>,
        reason: Option<String>,
        original: Option<super::AgentCommandResult>,
    },
    Original { event: AgentEvent },
}

/// A common event retains the cursor of its original durable event.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommonAgentProgress {
    pub cursor: EventCursor,
    pub event: CommonAgentEvent,
    /// The original event retains native identifiers and details.
    pub original: AgentEvent,
}

impl CommonAgentEvent {
    /// Translate supported native observations, retaining other events unchanged.
    pub fn from_agent(event: AgentEvent) -> Self {
        if let AgentEvent::Native { command, method, details } = &event {
            if method == "claude/stream" {
                if let Ok(observation) = serde_json::from_value(details.clone()) {
                    if let Some(common) = Self::from_claude(*command, observation) {
                        return common;
                    }
                }
            }
            if method == "item/agentMessage/delta" {
                if let Some(text) = details["delta"].as_str() {
                    return Self::TextDelta { command: *command, text: text.to_owned() };
                }
            }
            if matches!(method.as_str(), "item/started" | "item/completed") {
                let item = &details["item"];
                if let (Some(id), Some(name)) = (item["id"].as_str(), item["type"].as_str()) {
                    if matches!(name, "commandExecution" | "fileChange" | "mcpToolCall") {
                        if method == "item/started" {
                            return Self::ToolStarted { command: *command, id: id.into(), name: name.into() };
                        }
                        let is_error = match item["status"].as_str() {
                            Some("completed") => Some(false),
                            Some("failed") => Some(true),
                            _ => None,
                        };
                        return Self::ToolCompleted { command: *command, id: id.into(), is_error };
                    }
                }
            }
        }
        if let AgentEvent::CommandCompleted { result } = &event {
            return Self::Finished {
                command: result.command,
                success: result.end == crate::JobEnd::Exit(0),
                end: Some(result.end),
                reason: result.reason.clone(),
                original: Some(result.clone()),
            };
        }
        Self::Original { event }
    }

    /// Translate a Claude observation when it has a common representation.
    pub fn from_claude(command: AgentInputId, event: ClaudeStreamEvent) -> Option<Self> {
        match event {
            ClaudeStreamEvent::Text { text } => Some(Self::TextDelta { command, text }),
            ClaudeStreamEvent::ToolStarted { id, name } =>
                Some(Self::ToolStarted { command, id, name }),
            ClaudeStreamEvent::ToolCompleted { id, is_error } =>
                Some(Self::ToolCompleted { command, id, is_error: Some(is_error) }),
            ClaudeStreamEvent::Usage {
                input_tokens, output_tokens, cache_read_input_tokens,
                cache_creation_input_tokens, total_cost_usd, ..
            } => Some(Self::Usage {
                command, input_tokens, output_tokens, cache_read_input_tokens,
                cache_creation_input_tokens, total_cost_usd: total_cost_usd.and_then(Number::from_f64),
            }),
            ClaudeStreamEvent::Completed { success, subtype } => Some(Self::Finished {
                command, success, end: None, reason: if success { None } else { subtype }, original: None,
            }),
            ClaudeStreamEvent::Session { .. } | ClaudeStreamEvent::FileEdited { .. }
                | ClaudeStreamEvent::CommandRan { .. } | ClaudeStreamEvent::ShellStarted { .. }
                | ClaudeStreamEvent::ShellResult { .. } | ClaudeStreamEvent::EditStarted { .. }
                | ClaudeStreamEvent::PlanUpdated { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_and_claude_text_have_the_same_shape() {
        let command = AgentInputId(7);
        let codex = CommonAgentEvent::from_agent(AgentEvent::Native {
            command, method: "item/agentMessage/delta".into(),
            details: json!({"delta":"hello"}),
        });
        let claude = CommonAgentEvent::from_claude(command, ClaudeStreamEvent::Text {
            text: "hello".into(),
        }).unwrap();
        assert_eq!(codex, claude);
    }

    #[test]
    fn claude_failure_keeps_its_native_subtype_without_inventing_an_exit() {
        let command = AgentInputId(2);
        assert_eq!(
            CommonAgentEvent::from_claude(command, ClaudeStreamEvent::Completed {
                success: false, subtype: Some("error_during_execution".into()),
            }),
            Some(CommonAgentEvent::Finished {
                command, success: false, end: None,
                reason: Some("error_during_execution".into()), original: None,
            })
        );
    }

    #[test]
    fn unknown_native_events_are_preserved() {
        let original = AgentEvent::Native {
            command: AgentInputId(1), method:"future/event".into(), details:json!({"v":1}),
        };
        assert_eq!(CommonAgentEvent::from_agent(original.clone()),
            CommonAgentEvent::Original { event: original });
    }
}
