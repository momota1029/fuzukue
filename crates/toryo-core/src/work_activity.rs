//! Owner-only snapshots of activity from running jobs.

use crate::{git, ActorId, AgentEvent, Error, JobId, JobState, ToryoCore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

const PAGE_BYTES: usize = 24 * 1024;
const RECORD_BYTES: usize = 12 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Cursor {
    Agent { events: usize },
    Command { stdout: u64, stderr: u64 },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Head {
    pub state: JobState,
    pub through: Cursor,
    pub context: Value,
    pub open_questions: usize,
    pub older_claude_shell_history: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub through: Cursor,
    pub records: Vec<Value>,
}

fn running(state: JobState) -> bool {
    matches!(state, JobState::Running | JobState::Cancelling)
}

impl ToryoCore {
    pub(crate) fn running_jobs(
        &self,
        actor: &ActorId,
        job: Option<&JobId>,
    ) -> Result<Vec<JobId>, Error> {
        let runtime = self.inner.lock()?;
        Ok(runtime
            .state
            .jobs
            .values()
            .filter(|entry| &entry.job.actor == actor && running(entry.job.state))
            .filter(|entry| job.is_none_or(|id| id == &entry.job.id))
            .map(|entry| entry.job.id.clone())
            .collect())
    }

    pub(crate) fn work_activity_head(&self, actor: &ActorId, job: &JobId) -> Result<Head, Error> {
        let runtime = self.inner.lock()?;
        let entry = runtime.state.job(actor, job)?;
        let state = entry.job.state;
        if let Some(agent) = &entry.agent {
            let (active_commands, older_claude_shell_history) = active_commands(&agent.events);
            return Ok(Head {
                state,
                through: Cursor::Agent {
                    events: agent.events.len(),
                },
                context: limited(json!({
                    "running_agent_turn":agent.active.is_some(),
                    "active_commands":active_commands,
                    "configured_test_argv":agent.shared_test.as_ref().map(|test| &test.argv),
                    "questions":agent.questions.values().collect::<Vec<_>>(),
                })),
                open_questions: agent.questions.len(),
                older_claude_shell_history,
            });
        }
        let directory = self.inner.store.job(entry);
        Ok(Head {
            state,
            through: Cursor::Command {
                stdout: log_size(&directory, "stdout")?,
                stderr: log_size(&directory, "stderr")?,
            },
            context: limited(json!({"argv":entry.command.argv})),
            open_questions: 0,
            older_claude_shell_history: false,
        })
    }

    pub(crate) fn work_activity_page(
        &self,
        actor: &ActorId,
        job: &JobId,
        after: Option<Cursor>,
        through: Cursor,
    ) -> Result<Page, Error> {
        let runtime = self.inner.lock()?;
        let entry = runtime.state.job(actor, job)?;
        if entry
            .result
            .as_ref()
            .is_some_and(|result| result.expires_at.0 <= crate::now().0)
        {
            return Err(Error::ResultExpired);
        }
        match (through, after, &entry.agent) {
            (Cursor::Agent { events: end }, None | Some(Cursor::Agent { .. }), Some(agent)) => {
                let start = match after {
                    Some(Cursor::Agent { events }) => events,
                    _ => 0,
                };
                let events = agent.events.get(start..end).ok_or(Error::InvalidCursor)?;
                let mut records = Vec::new();
                let mut bytes = 0;
                let mut next = start;
                for event in events.iter().take(256) {
                    if let Some(record) =
                        agent_record(event, next.checked_sub(1).and_then(|i| agent.events.get(i)))
                    {
                        let record = limited(record);
                        bytes += record.to_string().len();
                        if bytes > PAGE_BYTES && !records.is_empty() {
                            break;
                        }
                        records.push(record);
                    }
                    next += 1;
                }
                Ok(Page {
                    through: Cursor::Agent { events: next },
                    records,
                })
            }
            (Cursor::Command { stdout, stderr }, None | Some(Cursor::Command { .. }), None) => {
                let (out, err) = match after {
                    Some(Cursor::Command { stdout, stderr }) => (stdout, stderr),
                    _ => (0, 0),
                };
                let directory = self.inner.store.job(entry);
                let mut records = Vec::new();
                let stdout = read_log(&directory, "stdout", out, stdout, &mut records)?;
                let stderr = read_log(&directory, "stderr", err, stderr, &mut records)?;
                Ok(Page {
                    through: Cursor::Command { stdout, stderr },
                    records,
                })
            }
            _ => Err(Error::InvalidCursor),
        }
    }
}

fn active_commands(events: &[AgentEvent]) -> (Vec<&Value>, bool) {
    let mut active = BTreeMap::new();
    let mut legacy_shell_tools = BTreeSet::new();
    for event in events {
        let AgentEvent::Native {
            command,
            method,
            details,
        } = event
        else {
            if let AgentEvent::CommandCompleted { result } = event {
                active.retain(|(command, _), _| command != &result.command);
            }
            continue;
        };
        match method.as_str() {
            "claude/stream" => {
                let Some(id) = details["id"].as_str() else {
                    continue;
                };
                let key = (*command, id);
                match details["type"].as_str() {
                    Some("tool_started") if details["name"] == "Bash" => {
                        legacy_shell_tools.insert(key);
                    }
                    Some("shell_started") => {
                        legacy_shell_tools.remove(&key);
                        active.insert(key, details);
                    }
                    Some("shell_result") => {
                        active.remove(&key);
                    }
                    _ => {}
                }
            }
            "item/started" | "item/completed" => {
                let item = &details["item"];
                let Some(id) = item["id"].as_str() else {
                    continue;
                };
                if item["type"] == "commandExecution"
                    || item["type"] == "mcpToolCall"
                        && item["tool"].as_str().is_some_and(command_tool)
                {
                    let key = (*command, id);
                    if method == "item/started" {
                        active.insert(key, item);
                    } else {
                        active.remove(&key);
                    }
                }
            }
            _ => {}
        }
    }
    (
        active.into_values().collect(),
        !legacy_shell_tools.is_empty(),
    )
}

fn agent_record(event: &AgentEvent, previous: Option<&AgentEvent>) -> Option<Value> {
    match event {
        AgentEvent::Native {
            method, details, ..
        } if method == "claude/stream" => match details["type"].as_str() {
            Some("command_ran")
                if matches!(previous,
                    Some(AgentEvent::Native { details: prior, .. })
                        if prior["type"] == "shell_result" && prior["command"] == details["command"]) =>
            {
                None
            }
            Some("shell_started" | "shell_result" | "command_ran" | "file_edited" | "text") => {
                Some(details.clone())
            }
            _ => None,
        },
        AgentEvent::Native {
            method, details, ..
        } => {
            let item = &details["item"];
            let keep = match method.as_str() {
                "item/started" | "item/completed" => match item["type"].as_str() {
                    Some("commandExecution" | "fileChange" | "agentMessage") => true,
                    Some("mcpToolCall") => item["tool"].as_str().is_some_and(command_tool),
                    _ => false,
                },
                "item/commandExecution/outputDelta" | "error" => true,
                _ => false,
            };
            keep.then(|| json!({"method":method,"details":details}))
        }
        AgentEvent::State { .. }
        | AgentEvent::Question { .. }
        | AgentEvent::QuestionClosed { .. }
        | AgentEvent::CommandCompleted { .. } => Some(json!(event)),
        _ => None,
    }
}

pub(crate) fn command_tool(name: &str) -> bool {
    matches!(
        name.rsplit("__").next(),
        Some("exec" | "run_tests" | "run_recipe" | "TaskOutput" | "BashOutput")
    )
}

fn limited(record: Value) -> Value {
    let mut rendered = record.to_string();
    if rendered.len() <= RECORD_BYTES {
        return record;
    }
    let tail = rendered.ceil_char_boundary(rendered.len() - RECORD_BYTES / 2);
    let ending = rendered.split_off(tail);
    rendered.truncate(rendered.floor_char_boundary(RECORD_BYTES / 2));
    json!({"truncated":true,"excerpt_start":rendered,"excerpt_end":ending})
}

fn open_log(directory: &Path, stream: &str) -> Result<Option<File>, Error> {
    Ok(git::open_regular(directory, Path::new(stream))?)
}

fn log_size(directory: &Path, stream: &str) -> Result<u64, Error> {
    Ok(match open_log(directory, stream)? {
        Some(file) => file.metadata()?.len(),
        None => 0,
    })
}

fn read_log(
    directory: &Path,
    stream: &str,
    from: u64,
    through: u64,
    records: &mut Vec<Value>,
) -> Result<u64, Error> {
    let count = through.checked_sub(from).ok_or(Error::InvalidCursor)?;
    if count == 0 {
        return Ok(from);
    }
    let mut file = open_log(directory, stream)?.ok_or(Error::NotFound)?;
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = vec![0; count.min(RECORD_BYTES as u64) as usize];
    file.read_exact(&mut bytes)?;
    // Leave incomplete UTF-8 at a page boundary for the next page.
    if count > bytes.len() as u64 {
        let end = bytes.len().saturating_sub(4);
        for start in (end..bytes.len()).rev() {
            if let Err(error) = std::str::from_utf8(&bytes[start..]) {
                if error.valid_up_to() == 0 && error.error_len().is_none() {
                    bytes.truncate(start);
                    break;
                }
            }
        }
    }
    records.push(json!({"stream":stream,"output":String::from_utf8_lossy(&bytes)}));
    Ok(from + bytes.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentInputId;

    #[test]
    fn running_work_extracts_failed_codex_command_and_incremental_output() {
        let command = AgentInputId(1);
        let start = AgentEvent::Native {
            command,
            method: "item/started".into(),
            details: json!({
                "item":{"id":"c1","type":"commandExecution","command":"cargo test"},
            }),
        };
        let delta = AgentEvent::Native {
            command,
            method: "item/commandExecution/outputDelta".into(),
            details: json!({
                "itemId":"c1","delta":"test result: FAILED",
            }),
        };
        let end = AgentEvent::Native {
            command,
            method: "item/completed".into(),
            details: json!({
                "item":{"id":"c1","type":"commandExecution","command":"cargo test","exitCode":101,"status":"failed"},
            }),
        };
        assert_eq!(
            agent_record(&delta, Some(&start)).unwrap()["details"]["delta"],
            "test result: FAILED"
        );
        assert_eq!(
            agent_record(&end, Some(&delta)).unwrap()["details"]["item"]["exitCode"],
            101
        );
        let events = [start, delta, end];
        let (active, _) = active_commands(&events[..2]);
        assert_eq!(active[0]["command"], "cargo test");
        assert!(active_commands(&events).0.is_empty());
    }

    #[test]
    fn running_work_distinguishes_legacy_and_current_claude_activity() {
        let native = |details| AgentEvent::Native {
            command: AgentInputId(1),
            method: "claude/stream".into(),
            details,
        };
        let events = [
            native(json!({"type":"tool_started","id":"older","name":"Bash"})),
            native(json!({"type":"tool_started","id":"new","name":"Bash"})),
            native(json!({"type":"shell_started","id":"new","command":"cargo test"})),
            native(
                json!({"type":"shell_result","id":"new","command":"cargo test","is_error":true,"content":"failed"}),
            ),
        ];
        assert!(active_commands(&events).1);
        assert!(!active_commands(&events[1..]).1);
        assert_eq!(
            agent_record(&events[3], Some(&events[2])).unwrap()["content"],
            "failed"
        );
    }

    #[test]
    fn running_work_reads_only_log_bytes_inside_the_snapshot() -> Result<(), Error> {
        let temp = tempfile::tempdir()?;
        let stream = "stdout";
        let text = format!("{}日本語", "x".repeat(RECORD_BYTES - 1));
        std::fs::write(temp.path().join(stream), format!("{text}appended"))?;
        let mut records = Vec::new();
        let end = text.len() as u64;
        let first = read_log(temp.path(), stream, 0, end, &mut records)?;
        assert_eq!(first, RECORD_BYTES as u64 - 1);
        assert_eq!(
            read_log(temp.path(), stream, first, end, &mut records)?,
            end
        );
        assert_eq!(records[1]["output"], "日本語");
        Ok(())
    }
}
