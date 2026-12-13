//! Owner-only snapshots of activity from running jobs.

use crate::{git, ActorId, AgentEvent, Error, JobId, JobState, ToryoCore};

mod redact;
mod retention;
pub use retention::EXPIRY_BATCH;
pub(crate) use retention::RETENTION;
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
    Agent {
        events: usize,
    },
    Command {
        stdout: u64,
        stderr: u64,
        #[serde(default)]
        stdout_filter: LogFilter,
        #[serde(default)]
        stderr_filter: LogFilter,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LogFilter {
    private_key: bool,
    discarding: bool,
    #[serde(default)]
    initialized: bool,
}

impl Cursor {
    /// Compare snapshot positions without comparing stream redaction state.
    pub fn at(self, target: Self) -> bool {
        match (self, target) {
            (
                Self::Command { stdout, stderr, .. },
                Self::Command {
                    stdout: end_out,
                    stderr: end_err,
                    ..
                },
            ) => stdout >= end_out && stderr >= end_err,
            _ => self == target,
        }
    }
}

/// Redact credential-like values from any activity sent to the summary model.
pub fn redact_for_summary(value: &mut Value) {
    redact::value(value);
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Head {
    pub state: JobState,
    pub through: Cursor,
    pub context: Value,
    pub open_questions: usize,
    pub older_claude_shell_history: bool,
    #[serde(default)]
    pub secrets_filtered: bool,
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
                    "configured_test_timeout_ms":agent.shared_test.as_ref().map(|test| test.timeout),
                    "questions":agent.questions.values().collect::<Vec<_>>(),
                })),
                open_questions: agent.questions.len(),
                older_claude_shell_history,
                secrets_filtered: true,
            });
        }
        let directory = self.inner.store.job(entry);
        Ok(Head {
            state,
            through: Cursor::Command {
                stdout: log_boundary(&directory, "stdout")?,
                stderr: log_boundary(&directory, "stderr")?,
                stdout_filter: LogFilter::default(),
                stderr_filter: LogFilter::default(),
            },
            context: limited(json!({"argv":entry.command.argv})),
            open_questions: 0,
            older_claude_shell_history: false,
            secrets_filtered: true,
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
        if entry.result.as_ref().is_some_and(|result| {
            entry
                .work_activity_expires_at
                .unwrap_or(result.expires_at)
                .0
                <= crate::now().0
        }) {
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
                let mut output = None;
                for event in events.iter().take(256) {
                    let streamed = if codex_output_event(event).is_some()
                        || claude_text(event).is_some()
                        || matches!(event, AgentEvent::CommandCompleted { .. })
                    {
                        output
                            .get_or_insert_with(|| DeltaOutput::before(&agent.events[..next]))
                            .observe(event)
                    } else {
                        output.as_mut().and_then(|output| output.observe(event))
                    };
                    if let Some(mut record) =
                        agent_record(event, next.checked_sub(1).and_then(|i| agent.events.get(i)))
                    {
                        if is_delta_event(event) {
                            record["details"]["delta"] = json!(streamed.unwrap_or_default());
                        } else if claude_text(event).is_some() {
                            record["text"] = json!(streamed.unwrap_or_default());
                        } else if let Some(text) = streamed {
                            if matches!(event, AgentEvent::CommandCompleted { .. }) {
                                record["status_text"] = json!(text);
                            } else if record["details"]["item"]["aggregatedOutput"].is_null() {
                                record["details"]["item"]["status_output"] = json!(text);
                            }
                        }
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
            (Cursor::Command { stdout, stderr, .. }, None | Some(Cursor::Command { .. }), None) => {
                let (out, err, mut stdout_filter, mut stderr_filter) = match after {
                    Some(Cursor::Command {
                        stdout,
                        stderr,
                        stdout_filter,
                        stderr_filter,
                    }) => (stdout, stderr, stdout_filter, stderr_filter),
                    _ => (0, 0, LogFilter::default(), LogFilter::default()),
                };
                let directory = self.inner.store.job(entry);
                let mut records = Vec::new();
                let stdout = read_log(
                    &directory,
                    "stdout",
                    out,
                    stdout,
                    &mut stdout_filter,
                    &mut records,
                )?;
                let stderr = read_log(
                    &directory,
                    "stderr",
                    err,
                    stderr,
                    &mut stderr_filter,
                    &mut records,
                )?;
                Ok(Page {
                    through: Cursor::Command {
                        stdout,
                        stderr,
                        stdout_filter,
                        stderr_filter,
                    },
                    records,
                })
            }
            _ => Err(Error::InvalidCursor),
        }
    }
}

const CODEX_DELTA: &str = "item/commandExecution/outputDelta";

fn is_delta_event(event: &AgentEvent) -> bool {
    matches!(event, AgentEvent::Native { method, .. } if method == CODEX_DELTA)
}

fn codex_output_event(event: &AgentEvent) -> Option<(crate::AgentInputId, &str, Option<&str>)> {
    let AgentEvent::Native {
        command,
        method,
        details,
    } = event
    else {
        return None;
    };
    if method == CODEX_DELTA {
        Some((
            *command,
            details["itemId"].as_str()?,
            Some(details["delta"].as_str()?),
        ))
    } else if method == "item/completed" && details["item"]["type"] == "commandExecution" {
        Some((*command, details["item"]["id"].as_str()?, None))
    } else {
        None
    }
}

fn claude_text(event: &AgentEvent) -> Option<(crate::AgentInputId, &str)> {
    match event {
        AgentEvent::Native {
            command,
            method,
            details,
        } if method == "claude/stream" && details["type"] == "text" => {
            Some((*command, details["text"].as_str()?))
        }
        _ => None,
    }
}

#[derive(Default)]
struct DeltaOutput {
    codex: BTreeMap<(crate::AgentInputId, String), redact::Stream>,
    claude: BTreeMap<crate::AgentInputId, redact::Stream>,
}

impl DeltaOutput {
    fn before(events: &[AgentEvent]) -> Self {
        let mut output = Self::default();
        // Native notifications from earlier agent turns cannot continue a line
        // in this turn.
        let start = events
            .iter()
            .rposition(|event| matches!(event, AgentEvent::CommandCompleted { .. }))
            .map_or(0, |end| end + 1);
        for event in &events[start..] {
            output.observe(event);
        }
        output
    }

    fn observe(&mut self, event: &AgentEvent) -> Option<String> {
        let text = if let AgentEvent::CommandCompleted { result } = event {
            self.codex
                .retain(|(command, _), _| *command != result.command);
            self.claude.remove(&result.command)?.push("", true)
        } else if let Some((command, text)) = claude_text(event) {
            self.claude.entry(command).or_default().push(text, false)
        } else {
            let (command, id, delta) = codex_output_event(event)?;
            let key = (command, id.to_owned());
            match delta {
                Some(delta) => self.codex.entry(key).or_default().push(delta, false),
                None => self.codex.remove(&key)?.push("", true),
            }
        };
        (!text.is_empty()).then_some(text)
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

fn limited(mut record: Value) -> Value {
    redact_for_summary(&mut record);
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

// Keep a short unfinished line for the next snapshot. Very long unfinished
// lines can advance, but their pieces are never sent to the model.
fn log_boundary(directory: &Path, stream: &str) -> Result<u64, Error> {
    let Some(mut file) = open_log(directory, stream)? else {
        return Ok(0);
    };
    let end = file.metadata()?.len();
    let start = end.saturating_sub(RECORD_BYTES as u64);
    file.seek(SeekFrom::Start(start))?;
    let mut tail = vec![0; (end - start) as usize];
    file.read_exact(&mut tail)?;
    Ok(tail
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(start, |newline| start + newline as u64 + 1))
}

fn read_log(
    directory: &Path,
    stream: &str,
    from: u64,
    through: u64,
    filter: &mut LogFilter,
    records: &mut Vec<Value>,
) -> Result<u64, Error> {
    // Legacy cursors may already have consumed the trailing partial line.
    let count = through.saturating_sub(from);
    if count == 0 {
        return Ok(from);
    }
    let mut file = open_log(directory, stream)?.ok_or(Error::NotFound)?;
    if !filter.initialized && from > 0 {
        // Cursors recorded before stream filtering have byte offsets only.
        // Recover whether the old offset is inside a private key block.
        let mut prefix = (&mut file).take(from);
        let mut historical = redact::Stream::default();
        let mut buffer = [0; RECORD_BYTES];
        loop {
            let read = prefix.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            historical.push(&String::from_utf8_lossy(&buffer[..read]), false);
        }
        historical.discard_partial();
        filter.private_key = historical.private_key;
    }
    filter.initialized = true;
    let mut discard = filter.discarding;
    if from > 0 {
        file.seek(SeekFrom::Start(from - 1))?;
        let mut previous = [0];
        file.read_exact(&mut previous)?;
        discard |= previous[0] != b'\n';
    }
    let mut bytes = vec![0; count.min(RECORD_BYTES as u64) as usize];
    file.read_exact(&mut bytes)?;
    let mut filtered = redact::Stream::default();
    filtered.private_key = filter.private_key;
    filtered.discarding = discard;
    let output = if let Some(newline) = bytes.iter().rposition(|byte| *byte == b'\n') {
        bytes.truncate(newline + 1);
        filtered.push(&String::from_utf8_lossy(&bytes), false)
    } else {
        // We cannot emit a partial line, including a split credential or a
        // UTF-8 character cut at the byte boundary.
        filtered.push(&String::from_utf8_lossy(&bytes), false);
        filtered.discard_partial();
        if discard || filter.private_key {
            String::new()
        } else {
            "[REDACTED: oversized output line]".to_owned()
        }
    };
    filter.private_key = filtered.private_key;
    filter.discarding = filtered.discarding;
    if !output.is_empty() {
        records.push(limited(json!({"stream":stream,"output":output})));
    }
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
    fn running_work_redacts_split_codex_output_and_keeps_the_error() {
        let delta = |text: &str| AgentEvent::Native {
            command: AgentInputId(1),
            method: CODEX_DELTA.into(),
            details: json!({"itemId":"item","delta":text}),
        };
        let before = [
            delta("password=fixture-"),
            delta("part\n-----BEGIN PRIVATE KEY-----\n"),
        ];
        let mut output = DeltaOutput::before(&before);
        assert_eq!(
            output
                .observe(&delta(
                    "fixture-private-content\n-----END PRIVATE KEY-----\nerror: failed\n"
                ))
                .as_deref(),
            Some("error: failed\n")
        );
        let mut output = DeltaOutput::default();
        assert_eq!(output.observe(&before[0]), None);
        let next = output.observe(&before[1]).unwrap();
        assert!(next.contains("password=[REDACTED]"));
        assert!(!next.contains("fixture-"));
    }

    #[test]
    fn running_work_redacts_key_blocks_across_log_pages() -> Result<(), Error> {
        let temp = tempfile::tempdir()?;
        let stream = "stdout";
        let output = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\ntest failed\n",
            "fixture-private-line\n".repeat(RECORD_BYTES / 15)
        );
        std::fs::write(temp.path().join(stream), &output)?;
        let mut records = Vec::new();
        let mut filter = LogFilter::default();
        let end = log_boundary(temp.path(), stream)?;
        let mut cursor = read_log(temp.path(), stream, 0, end, &mut filter, &mut records)?;
        assert!(filter.private_key);
        while cursor < end {
            cursor = read_log(temp.path(), stream, cursor, end, &mut filter, &mut records)?;
        }
        assert!(!filter.private_key);
        let rendered = serde_json::to_string(&records)?;
        assert!(!rendered.contains("fixture-private-line"));
        assert!(rendered.contains("test failed"));

        // An offset created before redaction may already be inside the block.
        records.clear();
        let mut legacy = LogFilter::default();
        let offset = "-----BEGIN PRIVATE KEY-----\n".len() as u64;
        read_log(temp.path(), stream, offset, end, &mut legacy, &mut records)?;
        assert!(legacy.private_key);
        assert!(records.is_empty());
        Ok(())
    }

    #[test]
    fn running_work_reads_only_log_bytes_inside_the_snapshot() -> Result<(), Error> {
        let temp = tempfile::tempdir()?;
        let stream = "stdout";
        let text = format!("{}\n日本語\n", "x".repeat(RECORD_BYTES - 2));
        std::fs::write(temp.path().join(stream), format!("{text}appended"))?;
        let mut records = Vec::new();
        let mut filter = LogFilter::default();
        let end = log_boundary(temp.path(), stream)?;
        assert_eq!(end, text.len() as u64);
        let first = read_log(temp.path(), stream, 0, end, &mut filter, &mut records)?;
        assert_eq!(first, RECORD_BYTES as u64 - 1);
        assert_eq!(
            read_log(temp.path(), stream, first, end, &mut filter, &mut records)?,
            end
        );
        assert_eq!(records[1]["output"], "日本語\n");
        Ok(())
    }
}
