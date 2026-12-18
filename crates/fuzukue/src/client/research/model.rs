use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use fuzukue_server_protocol::{
    research_desk::{ResearchEvent, ResearchQuestion},
    EventBody as E, WorkerReport,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Draft,
    Accepted,
    Running,
    Waiting,
    Failed,
    Cancelled,
    Complete,
    Unknown,
    Stale,
    Disconnected,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Draft => "research-saved",
            Self::Accepted => "research-accepted",
            Self::Running => "research-working",
            Self::Waiting => "research-waiting",
            Self::Failed => "research-failed",
            Self::Cancelled => "research-cancelled",
            Self::Complete => "research-complete",
            Self::Unknown => "research-unknown",
            Self::Stale => "research-stale",
            Self::Disconnected => "research-disconnected",
        }
    }

    pub(super) fn worker(status: &str) -> Self {
        match status {
            "queued" | "draft" => Self::Accepted,
            "running" => Self::Running,
            "approval" | "question" | "waiting" => Self::Waiting,
            "completed" | "succeeded" | "no_change" => Self::Complete,
            "failed" | "undelivered" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "stale" => Self::Stale,
            "disconnected" => Self::Disconnected,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Connection {
    #[default]
    Unknown,
    Ready,
    Stale,
    Disconnected,
    Unsupported,
}
impl Connection {
    pub fn at(self, checked: Option<Instant>) -> Self {
        if self == Self::Ready && checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(15)) {
            Self::Stale
        } else {
            self
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Post {
    // Quoted retries need another explicit review and fresh source checks.
    #[serde(default)]
    pub manuscript: bool,
    pub id: String,
    pub revision: u64,
    pub text: String,
    pub accepted: Option<u64>,
}

impl Post {
    pub fn action(&self, id: &str) -> fuzukue_server_protocol::research_desk::ResearchAction {
        fuzukue_server_protocol::research_desk::ResearchAction::Post {
            question_id: id.into(),
            expected_revision: self.revision,
            client_request_id: self.id.clone(),
            text: self.text.clone(),
            attachment_ids: vec![],
        }
    }
}

#[derive(Default)]
pub(super) struct History {
    pub cursor: u64,
    pub posts: BTreeMap<u64, Handoff>,
}

// Keep evidence by original handoff, including workers reporting after a later question.
pub(super) struct Outcome {
    pub cursor: u64,
    pub summary: String,
    pub evidence: Vec<fuzukue_server_protocol::WorkerEvidence>,
}

pub(super) struct Handoff {
    pub last_event: u64,
    pub request: String,
    pub text: String,
    pub revision: u64,
    text_only: bool,
    turn: u64,
    desk: State,
    prompts: BTreeMap<String, (String, Option<String>)>,
    workers: BTreeMap<String, State>,
    pub milestones: Vec<String>,
    pub outcomes: Vec<Outcome>,
    pub results: Vec<(u64, String)>,
    reply: String,
    progress: String,
}

impl Handoff {
    pub fn state(&self) -> State {
        if !self.prompts.is_empty() {
            return State::Waiting;
        }
        for state in [
            State::Waiting,
            State::Failed,
            State::Disconnected,
            State::Stale,
            State::Unknown,
            State::Running,
            State::Accepted,
            State::Cancelled,
        ] {
            if self.desk == state || self.workers.values().any(|&s| s == state) {
                return state;
            }
        }
        self.desk
    }

    pub fn brief(&self) -> &str {
        if let Some((prompt, _)) = self.prompts.values().next() {
            return prompt;
        }
        if self.desk == State::Failed && !self.progress.is_empty() {
            return &self.progress;
        }
        if let Some(summary) = self.outcomes.last() {
            return &summary.summary;
        }
        if !self.reply.is_empty() {
            return &self.reply;
        }
        if matches!(self.desk, State::Complete | State::Cancelled) {
            return "";
        }
        &self.progress
    }

    pub fn reply(&self) -> &str {
        &self.reply
    }
}

impl History {
    pub fn confirms(&self, post: &Post) -> bool {
        self.posts.iter().any(|(&cursor, h)| {
            post.accepted.is_none_or(|c| c == cursor)
                && h.text_only
                && h.request == post.id
                && h.text == post.text
                && h.revision == post.revision
        })
    }

    pub fn append(&mut self, events: Vec<ResearchEvent>) {
        for link in events {
            let cursor = link.event.cursor;
            if cursor <= self.cursor {
                continue;
            }
            self.cursor = cursor;
            let key = link.handoff_cursor;
            if key == cursor {
                if let E::UserMessage {
                    client_request_id,
                    text,
                    attachments,
                    regenerates,
                } = link.event.body
                {
                    self.posts.insert(
                        key,
                        Handoff {
                            last_event: cursor,
                            request: client_request_id,
                            text,
                            revision: link.revision,
                            text_only: attachments.is_empty() && regenerates.is_none(),
                            turn: cursor,
                            desk: State::Accepted,
                            prompts: Default::default(),
                            workers: Default::default(),
                            milestones: vec![],
                            outcomes: vec![],
                            results: vec![],
                            reply: String::new(),
                            progress: String::new(),
                        },
                    );
                }
                continue;
            }
            let Some(h) = self.posts.get_mut(&key) else {
                continue;
            };
            h.last_event = cursor;
            if link.turn_cursor > h.turn {
                h.turn = link.turn_cursor;
                h.desk = State::Accepted;
                h.progress.clear();
                h.reply.clear();
            }
            match link.event.body {
                E::Question { prompt_id, text } | E::Approval { prompt_id, text } => {
                    h.prompts.insert(prompt_id, (text, None));
                }
                E::WorkerPrompt {
                    prompt_id,
                    text,
                    job_id,
                    ..
                } => {
                    h.prompts
                        .insert(prompt_id, (text, Some(link.job_id.unwrap_or(job_id))));
                }
                E::Answered { prompt_id, .. }
                | E::ApprovalDecided { prompt_id, .. }
                | E::WorkerAnswered { prompt_id, .. }
                | E::PromptClosed { prompt_id }
                | E::AutoApproved {
                    prompt_id: Some(prompt_id),
                    ..
                } => {
                    h.prompts.remove(&prompt_id);
                }
                E::WorkerStatus { job_id, status, .. } | E::WorkerEvent { job_id, status, .. } => {
                    let job = link.job_id.unwrap_or(job_id);
                    let status = State::worker(&status);
                    if matches!(status, State::Complete | State::Cancelled | State::Failed) {
                        h.prompts
                            .retain(|_, (_, owner)| owner.as_ref() != Some(&job));
                    }
                    h.workers.insert(job, status);
                }
                E::ReplyDelta { text, .. } if link.turn_cursor == h.turn => {
                    h.desk = State::Running;
                    h.reply.push_str(&text);
                }
                E::Progress {
                    worker_report:
                        Some(WorkerReport::Milestone {
                            job_id,
                            message,
                            step,
                            total,
                            ..
                        }),
                    ..
                } => {
                    h.workers
                        .insert(link.job_id.unwrap_or(job_id), State::Running);
                    let label = match step.zip(total) {
                        Some((n, count)) if count > 0 && n <= count => {
                            format!("{n}/{count}   {message}")
                        }
                        _ => message,
                    };
                    h.milestones.push(label);
                }
                E::Progress {
                    worker_report:
                        Some(WorkerReport::Outcome {
                            job_id,
                            outcome,
                            summary,
                            reason,
                            evidence,
                        }),
                    ..
                } => {
                    h.workers
                        .insert(link.job_id.unwrap_or(job_id), State::worker(&outcome));
                    h.outcomes.push(Outcome {
                        cursor,
                        summary: match reason.filter(|s| !s.is_empty()) {
                            Some(reason) => format!("{summary} · {reason}"),
                            None => summary,
                        },
                        evidence,
                    });
                }
                E::Progress {
                    text,
                    worker_report: Some(WorkerReport::BackendDisconnected { .. }),
                } if link.turn_cursor == h.turn => {
                    h.progress = text;
                    h.desk = State::Disconnected;
                }
                E::Progress {
                    text,
                    worker_report: None,
                } if link.turn_cursor == h.turn && link.job_id.is_none() => {
                    h.progress = text;
                    h.desk = State::Running;
                }
                E::ResultLinked { result_id, .. } => h.results.push((cursor, result_id)),
                E::TurnFinished { outcome } if link.turn_cursor == h.turn => {
                    h.prompts.retain(|_, (_, owner)| owner.is_some());
                    h.desk = match outcome.as_str() {
                        "completed" => State::Complete,
                        "failed" => State::Failed,
                        "cancelled" => State::Cancelled,
                        _ => State::Unknown,
                    };
                }
                _ => {}
            }
        }
    }
}

pub(super) struct Entry {
    pub question: ResearchQuestion,
    pub history: History,
}

impl Entry {
    pub fn by_activity(&self) -> Vec<(u64, &Handoff)> {
        let mut posts: Vec<_> = self
            .history
            .posts
            .iter()
            .map(|(&key, h)| (key, h))
            .collect();
        posts.sort_by_key(|(_, h)| std::cmp::Reverse(h.last_event));
        posts
    }

    pub fn state(&self) -> State {
        if self.question.latest_cursor == 0 {
            return State::Draft;
        }
        if self.history.cursor != self.question.latest_cursor {
            return State::Unknown;
        }
        self.history
            .posts
            .last_key_value()
            .map_or(State::Unknown, |(_, h)| h.state())
    }
}
