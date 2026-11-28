use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{anyhow, Result};
use fuzukue_proto::ServerEvent;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{cancellation::Cancelled, hub::WorkerEvent, tiers::Retry};

pub(super) const INSTRUCTIONS: &str = "\n\nFor this bounded edit, act on the assignment and run the required checks. If a check fails, inspect its diagnostic, try a scoped correction, and rerun the same check. Return status complete only when the requested work and verification are complete. Use blocked for an unresolved failure that another worker can investigate, and needs_user for a decision, permission, or external prerequisite. Put what changed, what was checked, or the concrete blocker in detail, in the user's language.";

pub(crate) fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "status": {"type": "string", "enum": ["complete", "blocked", "needs_user"]},
            "detail": {"type": "string"}
        },
        "required": ["status", "detail"],
        "additionalProperties": false
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Complete,
    Blocked,
    NeedsUser,
}

#[derive(Deserialize)]
struct Report {
    status: Status,
    detail: String,
}

#[derive(Debug)]
pub(super) struct NeedsUser(pub(super) String);

impl std::fmt::Display for NeedsUser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NeedsUser {}

#[derive(Default)]
pub(super) struct Evidence {
    calls: HashMap<String, Option<String>>,
    approvals: HashSet<String>,
    failures: BTreeMap<String, String>,
    last_error: Option<String>,
    refused: bool,
}

impl Evidence {
    pub fn begin(&mut self) {
        self.calls.clear();
        self.approvals.clear();
        self.last_error = None;
        self.refused = false;
    }

    pub fn observe(&mut self, event: &WorkerEvent, session: &str, job: &str) {
        match &event.event {
            ServerEvent::ToolCall { session: id, item, actor, name, input }
                if id == session && super::belongs_to_job(item, actor, job) =>
            {
                let check = match name.as_str() {
                    "exec" | "Bash" => input["command"].as_str().and_then(check_command),
                    "fuzukue.run_tests" | "fuzukue.build_paper" | "fuzukue.build_papers" => {
                        Some(format!("{name} {input}"))
                    }
                    _ => None,
                };
                self.calls.insert(item.clone(), check);
            }
            ServerEvent::ToolResult { session: id, item, ok, .. } if id == session => {
                let diagnostic = event.failure_tail.as_deref().unwrap_or_default();
                if let Some(check) = self.calls.remove(item) {
                    if !ok {
                        self.last_error = Some(diagnostic.to_owned());
                    }
                    if let Some(check) = check {
                        if *ok {
                            self.failures.remove(&check);
                        } else {
                            self.failures.insert(check, diagnostic.to_owned());
                        }
                    }
                }
            }
            ServerEvent::ApprovalRequested { session: id, request_id, actor, .. }
                if id == session && super::belongs_to_job(request_id, actor, job) =>
            {
                self.approvals.insert(request_id.clone());
            }
            ServerEvent::ApprovalResolved { request_id, decision, .. } if self.approvals.remove(request_id) => {
                self.refused |= matches!(decision.as_str(), "decline" | "deny" | "cancel" | "cancelled");
            }
            _ => {}
        }
    }

    pub fn result(&self, result: Result<String>) -> Result<String> {
        if result.as_ref().is_err_and(|error| error.is::<Cancelled>() || error.is::<crate::tool_guard::WorkerStopped>()) {
            return result;
        }
        if self.refused || !self.approvals.is_empty() {
            return Err(NeedsUser("A required action was declined or is awaiting approval.".into()).into());
        }
        let report = result.as_ref().ok()
            .and_then(|answer| serde_json::from_str::<Report>(answer).ok())
            .filter(|report| !report.detail.trim().is_empty());
        if let Some(Report { status: Status::NeedsUser, detail }) = report {
            return Err(NeedsUser(detail).into());
        }
        if let Some((check, output)) = self.failures.iter().next() {
            return Err(Retry::Tests(format!("{check}\n{output}")).into());
        }
        let answer = result?;
        match report {
            Some(Report { status: Status::Complete, detail }) => Ok(detail),
            Some(Report { status: Status::Blocked, detail }) => Err(anyhow!("{detail}")),
            Some(Report { status: Status::NeedsUser, .. }) => unreachable!(),
            None => {
                let evidence = self.last_error.as_deref().filter(|text| !text.is_empty()).unwrap_or(answer.trim());
                Err(anyhow!("The worker did not confirm that the edit and its checks were complete. {evidence}"))
            }
        }
    }
}

fn check_command(command: &str) -> Option<String> {
    if let Some(test) = super::test_command(command) {
        return Some(test);
    }
    let mut words = command.split_whitespace();
    let tool = words.next()?.rsplit('/').next()?;
    let action = words.next();
    (matches!(tool, "latexmk" | "pdflatex" | "xelatex" | "lualatex")
        || matches!((tool, action), ("cargo", Some("build" | "check")) | ("lake", Some("build"))))
        .then(|| command.trim().to_owned())
}

pub(crate) fn failed_mcp_check(tool: &str, result: &Value) -> bool {
    let failed = |value: &Value| match tool {
        "run_tests" => value["failed"].as_u64().is_some_and(|count| count > 0)
            || value["runs"].as_array().is_some_and(|runs| runs.iter().any(|run|
                matches!(run["state"].as_str(), Some("failed" | "unavailable" | "cancelled")))),
        "build_paper" => value["ok"] == false,
        "build_papers" => value["summary"]["failed"].as_u64().is_some_and(|count| count > 0),
        _ => false,
    };
    if !matches!(tool, "run_tests" | "build_paper" | "build_papers") {
        return false;
    }
    failed(&result["structuredContent"]) || result["content"].as_array().into_iter().flatten()
        .filter_map(|part| serde_json::from_str::<Value>(part["text"].as_str()?).ok())
        .any(|value| failed(&value))
}
