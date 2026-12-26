//! Desktop-only work queue. Planning, importing and branching never run jobs.
use super::{AgentRun, PermissionMode};
use serde::{Deserialize, Serialize};

mod schedules;
pub use schedules::{Schedule, ScheduleControl, Trigger};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    List,
    Supervise {
        enabled: bool,
    },
    Handoff {
        id: String,
        turn: String,
        model: String,
    },
    Relay {
        id: String,
        turn: String,
        text: String,
    },
    CodexLimits {
        enabled: bool,
    },
    Budget {
        budget: Budget,
    },
    Answers {
        answers: Vec<Answer>,
    },
    Remember {
        workspace: String,
        text: String,
        skill: bool,
    },
    Forget {
        id: String,
    },
    Integrate {
        id: String,
        turn: String,
    },
    Plan {
        message: String,
        #[serde(default)]
        agents: Option<AgentRun>,
    },
    Enqueue {
        jobs: Vec<Reservation>,
    },
    /// Copy the indicated reservation on future triggers. Keep the original unchanged.
    Schedule {
        id: String,
        trigger: Trigger,
        limit: u32,
    },
    ScheduleControl {
        generation: String,
        control: ScheduleControl,
    },
    Change {
        id: String,
        /// Missing on older clients, which may only act on the first attempt.
        #[serde(default, skip_serializing_if = "super::is_zero")]
        generation: u64,
        change: Change,
    },
    Fork {
        file: String,
        through: String,
    },
    Adopt {
        file: String,
        from: String,
        turn: String,
    },
    Import {
        title: String,
        turns: Vec<Exchange>,
    },
    ImportClaude {
        title: String,
        turns: Vec<Exchange>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Up,
    Down,
    Hold,
    Resume,
    Retry,
    Cancel,
    Dismiss,
    Resolve,
    After(Vec<String>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reservation {
    /// Client-generated idempotency key, also referenced by after.
    pub id: String,
    /// Empty creates a fresh, unbound dialogue.
    pub file: String,
    pub message: String,
    #[serde(default)]
    pub after: Vec<String>,
    #[serde(default)]
    pub agents: Option<AgentRun>,
    #[serde(default)]
    pub permission: PermissionMode,
    #[serde(default)]
    pub workspaces: Vec<String>,
    #[serde(default)]
    pub held: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Queued,
    Held,
    Blocked,
    Running,
    Attention,
    Done,
    Cancelled,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Job {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router_micros: Option<u64>,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub elapsed: u64,
    #[serde(default)]
    pub permission: PermissionMode,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub original_models: Vec<String>,
    #[serde(default)]
    pub checkpoint: String,
    #[serde(default)]
    pub handoff: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub can_relay: bool,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub integrated: bool,
    #[serde(default)]
    pub can_integrate: bool,
    #[serde(default)]
    pub updated_at: u64,
    #[serde(default)]
    pub activity: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<String>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub workers: Vec<super::Worker>,
    #[serde(default)]
    pub needs_input: bool,
    pub id: String,
    /// Stable from queueing through completion, even before a turn exists.
    /// Increments on retry or continuation after an answer.
    #[serde(default)]
    pub generation: u64,
    pub file: String,
    pub turn: String,
    pub title: String,
    pub message: String,
    pub status: Status,
    pub detail: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub after: Vec<String>,
    /// False for direct Ask turns outside the queue.
    pub managed: bool,
    pub seen: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exchange {
    pub message: String,
    pub reply: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Route {
    pub held: bool,
    pub read_only: bool,
    /// Status questions can be answered from the board without a model call.
    pub answer: String,
    pub file: String,
    pub title: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Supervisor {
    pub enabled: bool,
    pub summary: String,
    pub advice: Vec<String>,
    pub scores: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Board {
    #[serde(default)]
    pub supervisor: Supervisor,
    #[serde(default)]
    pub schedules: Vec<Schedule>,
    #[serde(default)]
    pub team: TeamBoard,
    #[serde(default)]
    pub notice: String,
    pub jobs: Vec<Job>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub routes: Vec<Route>,
    /// File to open after Fork, Adopt, Import.
    #[serde(default)]
    pub opened: String,
}

/// User-defined allowance for launching queued jobs, not a billing quota.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub tokens: u64,
    pub hours: u32,
    pub parallel: u8,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            tokens: 0,
            hours: 24,
            parallel: 4,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub id: String,
    pub turn: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub workspace: String,
    pub text: String,
    pub skill: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Suggestion {
    pub workspace: String,
    pub text: String,
    pub count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TeamBoard {
    #[serde(default)]
    pub codex: CodexLimits,
    pub budget: Budget,
    pub used: u64,
    pub resets_at: u64,
    pub notes: Vec<Note>,
    pub suggestions: Vec<Suggestion>,
    pub report: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodexLimits {
    pub enabled: bool,
    pub remaining: Option<u8>,
    pub resets_at: u64,
    pub blocked: bool,
    pub checked_at: u64,
    pub unavailable: bool,
}

/// One optional, explicit reservation prefix. These are literal paths, not
/// globs, shell arguments, Git pathspecs or filesystem capabilities.
pub fn areas(message: &str) -> Vec<String> {
    let Some((list, rest)) = message
        .trim_start()
        .strip_prefix('[')
        .and_then(|s| s.split_once(']'))
    else {
        return vec![];
    };
    if !rest.starts_with(char::is_whitespace) || rest.trim().is_empty() {
        return vec![];
    }
    let mut paths = Vec::new();
    for part in list.split([',', '、']) {
        let path = part.trim().trim_end_matches('/');
        if paths.len() >= 16 || !valid_area(path) {
            return vec![];
        }
        paths.push(path.to_owned());
    }
    paths.sort();
    paths.dedup();
    paths
}

pub fn valid_area(path: &str) -> bool {
    path.len() <= 240
        && !path
            .chars()
            .any(|c| c.is_control() || "\\:<>|*?[]\"".contains(c))
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && part.trim() == part
                && !part.eq_ignore_ascii_case(".git")
        })
}

pub fn covers(area: &str, file: &str) -> bool {
    file == area
        || file
            .strip_prefix(area)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Treat unscoped changes as exclusive. Be conservative even on a host with
/// case-sensitive files, since workspaces can be shared with another OS.
pub fn overlap(left: &[String], right: &[String]) -> bool {
    left.is_empty()
        || right.is_empty()
        || left.iter().any(|item| {
            let item = item.to_lowercase();
            right.iter().any(|other| {
                let other = other.to_lowercase();
                covers(&item, &other) || covers(&other, &item)
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn claude_import_rejects_session_metadata() {
        for request in [
            r#"{"kind":"import_claude","title":"test","turns":[],"session_id":"old"}"#,
            r#"{"kind":"import_claude","title":"test","turns":[],"path":"old.jsonl"}"#,
            r#"{"kind":"import_claude","title":"test","turns":[{"message":"a","reply":"b","permission":"allow_all"}]}"#,
        ] {
            assert!(serde_json::from_str::<Action>(request).is_err());
        }
    }

    #[test]
    fn areas_are_literal_and_directory_aware() {
        let parts = areas("[docs/, src/lib.rs] update");
        assert_eq!(parts, ["docs", "src/lib.rs"]);
        assert!(overlap(&parts, &areas("[DOCS/test.md] update")));
        assert!(!overlap(&parts, &areas("[docs2,src/lib.rs.bak] update")));
        assert!(overlap(&parts, &[]));
        for value in [
            "../file",
            "src/../a",
            "./hello",
            "/absolute",
            "C:/x",
            ".GIT/config",
            "src/*",
            "src//q",
            "a\\b",
            "A.",
        ] {
            assert!(areas(&format!("[{value}] do")).is_empty(), "{value}");
        }
        assert!(!covers("src", "src2/file"));
    }
}
