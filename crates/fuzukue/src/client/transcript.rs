use std::collections::{HashMap, HashSet};

use fuzukue_i18n::{FluentArgs, Locale};

use super::progress_data::{JobProgress, PendingApproval};

use fuzukue_server_protocol::{Attachment, ConversationBackend, DocumentCreation, DocumentEditReference, Event, EventBody, Pending, PromptKind, Thread, WorkerReport};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    User,
    Reply,
    Status,
    Delegation,
    Error,
}

pub(crate) struct Line {
    pub(super) cursor: u64,
    pub(crate) role: Role,
    pub(crate) text: String,
    pub(crate) result_id: Option<String>,
    pub(crate) attachments: Vec<Attachment>,
}

pub(crate) struct WorkerPrompt {
    pub(crate) pending: Pending,
    pub(crate) approval_choices: Option<Vec<bool>>,
}

// Plain references from a worker. Only ResultLinked supplies a result action.
pub(super) struct ReportEvidence {
    pub labels: Vec<String>,
    pub expanded: bool,
}

#[derive(Default)]
pub(crate) struct Transcript {
    pub(super) job_progress: HashMap<String, JobProgress>,
    pub(super) desk_progress: JobProgress,
    worker_approvals: HashMap<String, String>,
    pub(crate) lines: Vec<Line>,
    pub(super) changed_row: Option<usize>,
    pub(crate) cursor: u64,
    pub(crate) active: bool,
    turn_started: Option<(u64, std::time::Instant)>,
    pub(crate) pending: Option<Pending>,
    pub(crate) permission_mode: fuzukue_server_protocol::PermissionMode,
    pub(crate) progress: Option<String>,
    pub(super) reconnect: Option<ConversationBackend>,
    locale: Option<Locale>,
    reply: Option<usize>,
    reply_preview: Option<usize>,
    regenerate_current_turn: bool,
    replacing_reply: Option<usize>,
    pub(super) regeneratable_reply: Option<usize>,
    pub(super) hidden_replies: HashSet<usize>,
    worker_jobs: HashMap<String, usize>,
    pub(crate) worker_prompts: HashMap<usize, WorkerPrompt>,
    pub(super) report_evidence: HashMap<usize, ReportEvidence>,
    pub(crate) document_candidates: HashMap<usize, DocumentCreation>,
    pub(super) generated_documents: Vec<fuzukue_server_protocol::Document>,
    pub(crate) document_edits: HashMap<usize, DocumentEditReference>,
    creation_ids: HashSet<String>,
    generated_document_ids: HashSet<String>,
}

impl Transcript {
    pub(super) fn from_history_with_context(thread: &Thread, context: &[Event], locale: Locale) -> Self {
        let mut transcript = Self { locale: Some(locale), ..Self::default() };
        for event in context.iter().chain(&thread.events) {
            transcript.apply(event.clone());
        }
        transcript.active = thread.active;
        transcript.pending = thread.pending.clone();
        transcript.permission_mode = thread.permission_mode;
        transcript
    }

    pub(super) fn turn_cursor(&self) -> Option<u64> {
        self.turn_started.filter(|_| self.active).map(|(cursor, _)| cursor)
    }

    pub(super) fn thinking_since(&self) -> Option<(u64, std::time::Instant)> {
        if self.active && self.reply.is_none() {
            self.turn_started
        } else {
            None
        }
    }

    pub(crate) fn apply(&mut self, event: Event) {
        self.changed_row = None;
        if event.cursor <= self.cursor {
            return;
        }
        self.cursor = event.cursor;
        match event.body {
            EventBody::UserMessage { text, attachments, client_request_id, regenerates } => {
                self.reconnect = None;
                self.active = true;
                self.turn_started = Some((self.cursor, std::time::Instant::now()));
                self.regenerate_current_turn = ![fuzukue_server_protocol::research_desk::BREAK_PREFIX, "worker:", "external:", "scheduled:"].iter()
                    .any(|prefix| client_request_id.starts_with(prefix));
                let previous_reply = self.regeneratable_reply.take();
                self.replacing_reply = regenerates.and(previous_reply);
                self.reply = None;
                self.progress = None;
                self.desk_progress.pending.clear();
                if let Some(item) = client_request_id.starts_with(fuzukue_server_protocol::GITHUB_COMMENT_REQUEST_PREFIX)
                    .then(|| serde_json::from_str::<fuzukue_server_protocol::GitHubInboxItem>(&text).ok()).flatten()
                {
                    let locale = self.locale.unwrap_or(Locale::JAPANESE);
                    let mut args = FluentArgs::new();
                    args.set("issue", format!("{} #{}", item.issue.repo, item.issue.number));
                    let heading = if let Some(title) = item.issue_title {
                        format!("{} · {title}",locale.format("github-v2-forwarded-issue",&args))
                    } else {locale.format("github-v2-forwarded", &args)};
                    self.push(Role::Status, format!("{heading}\n{}\n\n{}", super::github::comment_heading(&item.comment), item.comment.body));
                } else if regenerates.is_none() {
                    self.lines.push(Line { cursor: self.cursor, role: Role::User, text, attachments, result_id: None });
                }
            }
            EventBody::ReplyPreview { text, replace } => {
                if let Some(row) = self.reply_preview {
                    if replace {
                        self.lines[row].text.clear();
                    }
                    self.lines[row].text.push_str(&text);
                    self.changed_row = Some(row);
                } else {
                    self.reply_preview = Some(self.lines.len());
                    self.push(Role::Reply, text);
                }
            }
            EventBody::ReplyDelta { text, document_edit } => {
                if let Some(row) = self.reply_preview.take() {
                    self.lines[row].text.clear();
                    self.lines[row].cursor = self.cursor;
                    self.reply = Some(row);
                }
                if let Some(reference) = document_edit {
                    self.regenerate_current_turn = false;
                    self.document_edits.insert(self.reply.unwrap_or(self.lines.len()), reference);
                }
                if let Some(index) = self.reply {
                    self.lines[index].text.push_str(&text);
                    self.changed_row = Some(index);
                } else {
                    self.reply = Some(self.lines.len());
                    self.push(Role::Reply, text);
                }
            }
            EventBody::Question { prompt_id, text } => {
                self.pending = Some(Pending {
                    id: prompt_id,
                    kind: PromptKind::Question,
                });
                self.push(Role::Status, format!("Question: {text}"));
            }
            EventBody::Approval { prompt_id, text } => {
                self.desk_progress.pending.insert(prompt_id.clone(), PendingApproval {
                    row: self.lines.len(), text: text.clone(),
                });
                self.pending = Some(Pending {
                    id: prompt_id,
                    kind: PromptKind::Approval,
                });
                self.diagnostic(Role::Status, "fuzukue-client-approval-needed", text);
            }
            EventBody::Answered { prompt_id, text } => {
                let worker = self.remove_worker_prompt(&prompt_id);
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.id == prompt_id)
                {
                    self.pending = None;
                }
                self.push(Role::User, text);
                if !worker {
                    self.reply = None;
                }
            }
            EventBody::ApprovalDecided {
                prompt_id,
                approved,
            } => {
                let worker = self.remove_worker_prompt(&prompt_id);
                self.resolve_progress_approval(&prompt_id, Some(approved));
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.id == prompt_id)
                {
                    self.pending = None;
                }
                self.push(
                    Role::Status,
                    if approved { "Approved" } else { "Declined" }.into(),
                );
                if !worker {
                    self.reply = None;
                }
            }
            EventBody::PromptClosed { prompt_id } => {
                self.remove_worker_prompt(&prompt_id);
                self.resolve_progress_approval(&prompt_id, None);
                if self.pending.as_ref().is_some_and(|pending| pending.id == prompt_id) {
                    self.pending = None;
                }
            }
            EventBody::PermissionModeChanged { mode } => self.permission_mode = mode,
            EventBody::AutoApproved { .. } => {}
            EventBody::WorkerStatus { job_id, status, title, model, .. } => {
                let locale = self.locale();
                let job = self.job_progress.entry(job_id.clone()).or_default();
                if title.is_some() {
                    job.title = title;
                }
                if model.is_some() {
                    job.model = model;
                }
                let short_id: String = job_id.trim_start_matches("job-").chars().take(8).collect();
                let title = job.title.as_deref().unwrap_or(&short_id);
                let label = match status.as_str() {
                    "draft" => locale.text("fuzukue-client-delegation-draft"),
                    "queued" => locale.text("fuzukue-client-delegation-queued"),
                    "running" => locale.text("fuzukue-client-delegation-running"),
                    "completed" => locale.text("fuzukue-client-delegation-completed"),
                    "cancelled" => locale.text("fuzukue-client-delegation-cancelled"),
                    "failed" => locale.text("fuzukue-client-delegation-failed"),
                    "unreported" => locale.text("fuzukue-client-delegation-unreported"),
                    "undelivered" => locale.text("fuzukue-client-delegation-undelivered"),
                    "stale" => locale.text("fuzukue-client-delegation-stale"),
                    _ => &status,
                };
                let mut args = FluentArgs::new();
                args.set("title", title);
                let heading = locale.format("fuzukue-client-delegation", &args);
                let text = match &job.model {
                    Some(model) => format!("{heading} · {model} · {label}"),
                    None => format!("{heading} · {label}"),
                };
                if let Some(&index) = self.worker_jobs.get(&job_id) {
                    self.lines[index].text = text;
                    self.changed_row = Some(index);
                } else {
                    self.worker_jobs.insert(job_id, self.lines.len());
                    self.push(Role::Delegation, text);
                }
            }
            EventBody::WorkerPrompt { job_id, prompt_id, kind, text, approval_choices } => {
                let pending = Pending { id: prompt_id, kind };

                let row = self.lines.len();
                if pending.kind == PromptKind::Approval {
                    self.worker_approvals.insert(pending.id.clone(), job_id.clone());
                    self.job_progress.entry(job_id).or_default().pending.insert(
                        pending.id.clone(), PendingApproval { row, text: text.clone() },
                    );
                    self.diagnostic(Role::Status, "fuzukue-client-approval-needed", text);
                } else {
                    self.push(Role::Status, format!("Worker question: {text}"));
                }

                self.worker_prompts.insert(row, WorkerPrompt { pending, approval_choices });
            }
            EventBody::WorkerAnswered { prompt_id, text } => {
                self.remove_worker_prompt(&prompt_id);
                self.push(Role::Status, format!("Desk answered: {text}"));
            }
            EventBody::WorkerEvent { status, text, .. } => {
                self.reconnect = None;
                self.active = true;
                self.turn_started = Some((self.cursor, std::time::Instant::now()));
                self.regeneratable_reply = None;
                self.regenerate_current_turn = false;
                self.reply = None;
                self.progress = None;
                if status == "failed" {
                    self.diagnostic(Role::Error, "fuzukue-client-work-failed", text);
                }
            }
            EventBody::TurnFinished { outcome } => {
                self.active = false;
                self.pending = None;
                if let Some(row) = self.reply_preview.take() {
                    self.hidden_replies.insert(row);
                    self.changed_row = Some(row);
                }
                let reply = self.reply.take().filter(|&row| !self.lines[row].text.is_empty());
                let replaced = self.replacing_reply.take();
                if outcome == "completed" && reply.is_some() {
                    if let Some(row) = replaced {
                        self.hidden_replies.insert(row);
                        self.changed_row = Some(row);
                    }
                    self.regeneratable_reply = reply.filter(|_| self.regenerate_current_turn);
                }
                let progress = self.progress.take();
                if outcome != "completed" {
                    let role = if outcome == "failed" { Role::Error } else { Role::Status };
                    let text = match (outcome.as_str(), progress) {
                        ("failed", Some(detail)) => {
                            self.diagnostic(Role::Error, "fuzukue-client-work-failed", detail);
                            return;
                        }
                        ("failed", None) => self.locale().text("fuzukue-client-work-failed").into(),
                        ("cancelled", _) => "Cancelled".into(),
                        _ => outcome,
                    };
                    self.push(role, text);
                }
            }
            EventBody::DocumentCreated { creation } => {
                self.regenerate_current_turn = false;
                if self.creation_ids.insert(creation.event_id.clone()) {
                    self.generated_documents.extend(creation.documents.iter().filter(|document| {
                        !self.generated_document_ids.contains(&document.id)
                    }).cloned());
                    self.generated_document_ids.extend(creation.documents.iter().map(|document| document.id.clone()));
                    if creation.documents.len() > 1 {
                        self.document_candidates.insert(self.lines.len(), creation);
                        self.push(Role::Status, String::new());
                    }
                }
            }
            EventBody::Progress { text, worker_report } => {
                match worker_report {
                    Some(WorkerReport::BackendDisconnected { backend }) => {
                        self.reconnect = Some(backend);
                        self.progress = Some(text);
                    }
                    Some(WorkerReport::Milestone { job_id, message, step, total, .. }) => {
                        let job = self.job_progress.entry(job_id).or_default();
                        job.reported_milestone = Some(message.clone());
                        job.milestone(Some(message), step, total);
                    }
                    Some(WorkerReport::Outcome { job_id, outcome, summary, evidence, reason }) => {
                        self.job_progress.entry(job_id).or_default().outcome_row = Some(self.lines.len());
                        let key = match outcome.as_str() {
                            "succeeded" => "fuzukue-client-outcome-succeeded",
                            "failed" => "fuzukue-client-outcome-failed",
                            "no_change" => "fuzukue-client-outcome-no-change",
                            "cancelled" => "fuzukue-client-outcome-cancelled",
                            "unreported" => "fuzukue-client-outcome-unreported",
                            "needs_user" => "fuzukue-client-outcome-needs-user",
                            _ => "fuzukue-client-outcome-unknown",
                        };
                        let label = self.locale().text(key);
                        let mut line = if summary.is_empty() {
                            label.to_owned()
                        } else {
                            format!("{label} · {summary}")
                        };
                        if let Some(detail) = reason.filter(|s| !s.trim().is_empty() && *s != summary) {
                            line.push_str(&format!("\n{detail}"));
                        }
                        let locale = self.locale();
                        let labels: Vec<_> = evidence.into_iter().filter(|e| !e.id.trim().is_empty())
                            .map(|e| {
                                let kind = match e.kind.as_str() {
                                    "file" => locale.text("chat-report-file"),
                                    "test" => locale.text("chat-report-test"),
                                    "test_log" => locale.text("desk-test-log"),
                                    "check" => locale.text("desk-check"),
                                    "" => locale.text("desk-evidence"),
                                    other => other,
                                };
                                format!("{kind} · {}", e.id)
                            }).collect();
                        if !labels.is_empty() {
                            self.report_evidence.insert(self.lines.len(), ReportEvidence { labels, expanded: false });
                        }
                        self.push(Role::Status, line);
                    }
                    Some(WorkerReport::Activity { job_id, tool, tool_id, completed, total_steps, completed_steps }) => {
                        let job = self.job_progress.entry(job_id).or_default();
                        if total_steps.is_some() {
                            job.milestone(tool, completed_steps, total_steps);
                        } else if completed == Some(true) {
                            job.finish_tool(tool_id.as_deref());
                        } else if let Some(tool) = tool {
                            job.tool(tool_id, tool);
                        }
                    }
                    Some(WorkerReport::FileEdits { .. } | WorkerReport::AllowedCommand { .. }) => {}
                    Some(WorkerReport::Integration { event, .. }) if matches!(
                        event.outcome.as_deref(), Some("promoted" | "needs_user" | "conflict" | "tests_failed")
                    ) => {
                        let label = self.locale().text(if event.outcome.as_deref() == Some("promoted") {
                            "fuzukue-client-integration-integrated"
                        } else if event.outcome.as_deref() == Some("conflict") {
                            "fuzukue-client-integration-rebase"
                        } else {
                            "fuzukue-client-integration-stopped"
                        });
                        let summary = super::work_pane::integration_summary(self.locale(), &event.summary);
                        self.push(Role::Status, format!("{label} · {summary}"));
                    }
                    Some(WorkerReport::Integration { .. } | WorkerReport::Push { .. } | WorkerReport::Unknown) | None => {
                        self.desk_progress.activity = Some(text.clone());
                        self.progress = Some(text);
                    }
                }
            }
            EventBody::JobLinked {
                toryo_host,
                workspace,
                ..
            } => {
                let location = match workspace {
                    Some(workspace) => format!("{toryo_host} / {workspace}"),
                    None => toryo_host,
                };
                let mut args = FluentArgs::new();
                args.set("location", location.as_str());
                self.push(Role::Status, self.locale().format("fuzukue-client-project-job-on", &args));
                self.progress = Some("Project job accepted".into());
            }
            EventBody::ResultLinked { result_id, .. } => self.lines.push(Line {
                cursor: self.cursor,
                role: Role::Status,
                text: self.locale().text("fuzukue-client-project-result").into(),
                result_id: Some(result_id),
                attachments: Vec::new(),
            }),
        }
    }

    fn resolve_progress_approval(&mut self, prompt: &str, decision: Option<bool>) {
        let progress = self.worker_approvals.remove(prompt)
            .and_then(|job| self.job_progress.get_mut(&job))
            .unwrap_or(&mut self.desk_progress);
        let pending = progress.pending.remove(prompt);
        if let (Some(false), Some(pending)) = (decision, pending) {
            progress.denied.push(pending.text);
        }
    }

    fn locale(&self) -> Locale {
        self.locale.unwrap_or_else(|| Locale::supported("en").expect("English locale"))
    }

    fn diagnostic(&mut self, role: Role, label: &str, detail: String) {
        let label = self.locale().text(label);
        let text = if detail.is_empty() { label.to_owned() } else { format!("{label} · {detail}") };
        self.push(role, text);
    }

    fn remove_worker_prompt(&mut self, id: &str) -> bool {
        let row = self.worker_prompts.iter()
            .find_map(|(&row, prompt)| (prompt.pending.id == id).then_some(row));
        if let Some(row) = row {
            self.worker_prompts.remove(&row);
            self.changed_row = Some(row);
        }
        row.is_some()
    }

    fn push(&mut self, role: Role, text: String) {
        self.lines.push(Line {
            cursor: self.cursor,
            role,
            text,
            result_id: None,
            attachments: Vec::new(),
        });
    }
}

#[cfg(test)]
#[test]
fn failed_preview_and_reconnect_action_do_not_carry_into_the_next_request() {
    let mut transcript = Transcript::default();
    let message = |id: &str| EventBody::UserMessage {
        client_request_id: id.into(), text: id.into(), attachments: vec![], regenerates: None,
    };
    for (index, body) in [
        message("first"),
        EventBody::ReplyPreview { text: "unfinished".into(), replace: true },
        EventBody::Progress {
            text: "lost connection".into(),
            worker_report: Some(WorkerReport::BackendDisconnected { backend: ConversationBackend::Codex }),
        },
        EventBody::TurnFinished { outcome: "failed".into() },
        message("second"),
        EventBody::ReplyDelta { text: "second reply".into(), document_edit: None },
        EventBody::TurnFinished { outcome: "completed".into() },
    ].into_iter().enumerate() {
        transcript.apply(Event { cursor: index as u64 + 1, body });
        if index == 3 {
            assert_eq!(transcript.reconnect, Some(ConversationBackend::Codex));
            assert_eq!(transcript.lines.last().unwrap().role, Role::Error);
        }
    }
    assert!(transcript.reconnect.is_none());
    assert!(transcript.hidden_replies.contains(&1));
    assert_eq!(transcript.lines.last().unwrap().text, "second reply");
}

#[cfg(test)]
#[test]
fn desk_preview_updates_the_reply_before_completion_and_is_replaced_by_final_text() {
    let mut transcript = Transcript::default();
    transcript.active = true;
    for (cursor, text, replace, expected) in [
        (1, "Checking tools", true, "Checking tools"),
        (2, "First", true, "First"),
        (3, " draft", false, "First draft"),
    ] {
        transcript.apply(Event {
            cursor,
            body: EventBody::ReplyPreview { text: text.into(), replace },
        });
        assert!(transcript.active);
        assert_eq!(transcript.lines.len(), 1);
        assert_eq!(transcript.lines[0].text, expected);
    }
    transcript.apply(Event {
        cursor: 4,
        body: EventBody::ReplyDelta { text: "Final reply".into(), document_edit: None },
    });
    transcript.apply(Event {
        cursor: 5,
        body: EventBody::TurnFinished { outcome: "completed".into() },
    });
    assert!(!transcript.active);
    assert_eq!(transcript.lines.len(), 1);
    assert_eq!(transcript.lines[0].text, "Final reply");
}

#[cfg(test)]
#[test]
fn project_labels_follow_locale_for_live_events() {
    for tag in ["en", "ja"] {
        let locale = Locale::supported(tag).unwrap();
        let mut args = FluentArgs::new();
        args.set("location", "host / My Project");
        let expected_job = locale.format("fuzukue-client-project-job-on", &args);
        let expected_result = locale.text("fuzukue-client-project-result");
        let mut transcript = Transcript {
            locale: Some(locale),
            ..Transcript::default()
        };
        transcript.apply(Event {
            cursor: 1,
            body: EventBody::JobLinked {
                toryo_host: "host".into(),
                workspace: Some("My Project".into()),
                job_id: "job".into(),
            },
        });
        transcript.apply(Event {
            cursor: 2,
            body: EventBody::ResultLinked {
                toryo_host: "host".into(),
                job_id: "job".into(),
                result_id: "result".into(),
            },
        });
        assert_eq!(transcript.lines[0].text, expected_job);
        assert_eq!(transcript.lines[1].text, expected_result);
        assert_eq!(transcript.lines[1].result_id.as_deref(), Some("result"));
    }
}

#[cfg(test)]
#[test]
fn replayed_cursor_does_not_duplicate_a_reply_delta() {
    let mut transcript = Transcript::default();
    for (cursor, text) in [(1, "first "), (1, "first "), (2, "second")] {
        transcript.apply(Event {
            cursor,
            body: EventBody::ReplyDelta { text: text.into(), document_edit: None },
        });
    }
    assert_eq!(transcript.lines.len(), 1);
    assert_eq!(transcript.lines[0].text, "first second");
    assert_eq!(transcript.cursor, 2);
}

#[cfg(test)]
#[test]
fn replay_preserves_prompt_and_job_progress_without_duplicates() {
    let mut transcript = Transcript::default();
    let events = vec![
        Event {
            cursor: 1,
            body: EventBody::UserMessage {
                client_request_id: "request".into(),
                text: "hello".into(),
                attachments: Vec::new(),
                regenerates: None,
            },
        },
        Event {
            cursor: 2,
            body: EventBody::JobLinked {
                toryo_host: "host".into(),
                workspace: Some("workspace".into()),
                job_id: "job".into(),
            },
        },
        Event {
            cursor: 3,
            body: EventBody::Progress {
                text: "working".into(),
                worker_report: None,
            },
        },
        Event {
            cursor: 4,
            body: EventBody::ReplyDelta {
                text: "reply".into(),
                document_edit: None,
            },
        },
        Event {
            cursor: 5,
            body: EventBody::Question {
                prompt_id: "prompt".into(),
                text: "continue?".into(),
            },
        },
    ];
    for event in events.clone() {
        transcript.apply(event);
    }
    for event in events {
        transcript.apply(event);
    }
    assert_eq!(transcript.cursor, 5);
    assert_eq!(transcript.lines.len(), 4);
    assert_eq!(transcript.lines[1].text, "Project job on host / workspace");
    assert_eq!(transcript.progress.as_deref(), Some("working"));
    assert_eq!(transcript.pending.as_ref().unwrap().id, "prompt");
    transcript.apply(Event {
        cursor: 6,
        body: EventBody::Answered {
            prompt_id: "prompt".into(),
            text: "yes".into(),
        },
    });
    assert!(transcript.pending.is_none());
    assert_eq!(transcript.lines.last().unwrap().text, "yes");
    transcript.apply(Event {
        cursor: 7,
        body: EventBody::ResultLinked {
            toryo_host: "host".into(),
            job_id: "job".into(),
            result_id: "fixture-result".into(),
        },
    });
    transcript.apply(Event {
        cursor: 8,
        body: EventBody::TurnFinished { outcome: "completed".into() },
    });
    assert!(!transcript.active);
    assert!(transcript.pending.is_none());
    assert_eq!(transcript.lines.last().unwrap().result_id.as_deref(), Some("fixture-result"));
}

#[cfg(test)]
#[test]
fn progress_replaces_previous_status_and_failure_remains_in_history() {
    let mut transcript = Transcript::default();
    for (cursor, text) in [(1, "Queued"), (2, "Running"), (3, "Workspace closed")] {
        transcript.apply(Event {
            cursor,
            body: EventBody::Progress { text: text.into(), worker_report: None },
        });
        assert_eq!(transcript.progress.as_deref(), Some(text));
        assert!(transcript.lines.is_empty());
    }
    transcript.apply(Event {
        cursor: 4,
        body: EventBody::TurnFinished {
            outcome: "failed".into(),
        },
    });
    assert!(transcript.progress.is_none());
    assert_eq!(transcript.lines.len(), 1);
    assert_eq!(transcript.lines[0].text, "Failed · Workspace closed");
    assert_eq!(transcript.lines[0].role, Role::Error);
}

#[cfg(test)]
#[test]
fn automatic_approvals_are_hidden_in_chat() {
    let mut transcript = Transcript::default();
    for (cursor, text) in [(1, "cargo test --locked"), (2, "git status --short")] {
        transcript.apply(Event {
            cursor,
            body: EventBody::AutoApproved { text: text.into(), prompt_id: None },
        });
    }
    assert!(transcript.lines.is_empty());
}

#[cfg(test)]
#[test]
fn delegation_updates_one_row_and_keeps_job_metadata() {
    let mut transcript = Transcript { locale: Some(Locale::supported("en").unwrap()), ..Transcript::default() };
    for (cursor, status, title, model, label) in [
        (1, "queued", Some("Review notes"), Some("queued-model"), "Queued"),
        (2, "running", None, Some("actual-model"), "Running"),
        (3, "completed", None, None, "Completed"),
        (4, "undelivered", None, None, "Input not delivered"),
        (5, "stale", None, None, "Result unconfirmed"),
        (6, "unreported", None, None, "No outcome reported"),
    ] {
        transcript.apply(Event {
            cursor,
            body: EventBody::WorkerStatus {
                job_id: "job-a7b1c83d".into(),
                workspace: "sample".into(),
                status: status.into(),
                title: title.map(str::to_owned),
                model: model.map(str::to_owned),
            },
        });
        let expected_model = if cursor == 1 { "queued-model" } else { "actual-model" };
        assert_eq!(transcript.lines.len(), 1);
        assert!(transcript.lines[0].text.starts_with("Delegated: "));
        assert!(transcript.lines[0].text.contains("Review notes"));
        assert!(transcript.lines[0].text.ends_with(&format!(" · {expected_model} · {label}")));
    }
}

#[cfg(test)]
#[test]
fn worker_milestones_update_job_progress() {
    let mut transcript = Transcript::default();
    for (cursor, total, expected) in [(1, None, None), (2, Some(3), Some((2, 3)))] {
        transcript.apply(Event {
            cursor,
            body: EventBody::Progress {
                text: String::new(),
                worker_report: Some(WorkerReport::Milestone {
                    job_id: "job".into(),
                    event_id: cursor.to_string(),
                    message: "Checking".into(),
                    step: Some(2),
                    total,
                }),
            },
        });
        assert!(transcript.progress.is_none());
        let job = &transcript.job_progress["job"];
        assert_eq!(job.milestone.as_deref(), Some("Checking"));
        assert_eq!(job.estimate, expected);
        assert!(transcript.lines.is_empty());
    }
}

#[cfg(test)]
#[test]
fn outcome_references_stay_on_their_own_row_mid_reply_and_on_replay() {
    use fuzukue_server_protocol::WorkerEvidence;
    for locale in [Locale::supported("en").unwrap(), Locale::JAPANESE] {
        let mut t = Transcript { locale: Some(locale), ..Default::default() };
        let delta = |cursor, text: &str| Event {
            cursor, body: EventBody::ReplyDelta { text: text.into(), document_edit: None },
        };
        t.apply(delta(1, "Still "));
        let event = Event { cursor: 2, body: EventBody::Progress {
            text: "legacy".into(),
            worker_report: Some(WorkerReport::Outcome {
                job_id: "scope".into(), outcome: "succeeded".into(), summary: "Scoped".into(),
                reason: Some("Local only".into()),
                evidence: [("file", "src/resolve.rs"), ("test", "inner_wins"), ("ref", "opaque://a"), ("test", " ")]
                    .into_iter().map(|(kind, id)| WorkerEvidence { kind: kind.into(), id: id.into() }).collect(),
            }),
        }};
        t.apply(event.clone());
        t.apply(delta(3, "discussing."));
        t.apply(event);
        assert_eq!(t.lines.len(), 2);
        assert_eq!(t.lines[0].text, "Still discussing.");
        assert!(t.lines[1].text.ends_with("Local only"));
        assert!(t.lines[1].result_id.is_none());
        assert_eq!(t.report_evidence.len(), 1);
        let report = &t.report_evidence[&1];
        assert!(!report.expanded);
        assert_eq!(report.labels, [
            format!("{} · src/resolve.rs", locale.text("chat-report-file")),
            format!("{} · inner_wins", locale.text("chat-report-test")),
            "ref · opaque://a".to_owned(),
        ]);
    }
}

#[cfg(test)]
#[test]
fn worker_outcomes_render_localized_status_and_dedupe_replay() {
    let english = Locale::supported("en").unwrap();
    for locale in [english, Locale::JAPANESE] {
        for (outcome, key) in [
            ("succeeded", "fuzukue-client-outcome-succeeded"),
            ("failed", "fuzukue-client-outcome-failed"),
            ("no_change", "fuzukue-client-outcome-no-change"),
            ("cancelled", "fuzukue-client-outcome-cancelled"),
            ("unreported", "fuzukue-client-outcome-unreported"),
            ("needs_user", "fuzukue-client-outcome-needs-user"),
            ("future_outcome", "fuzukue-client-outcome-unknown"),
        ] {
            let mut transcript = Transcript { locale: Some(locale), ..Transcript::default() };
            let summary = if outcome == "unreported" { "" } else { "Details" };
            let event = Event {
                cursor: 1,
                body: EventBody::Progress {
                    text: String::new(),
                    worker_report: Some(WorkerReport::Outcome {
                        job_id: "job".into(),
                        outcome: outcome.into(),
                        summary: summary.into(),
                        evidence: Vec::new(),
                        reason: None,
                    }),
                },
            };
            transcript.apply(event.clone());
            transcript.apply(event);
            let label = locale.text(key);
            assert_ne!(english.text(key), Locale::JAPANESE.text(key));
            let expected = if summary.is_empty() {
                label.to_owned()
            } else {
                format!("{label} · {summary}")
            };
            assert_eq!(transcript.lines.len(), 1);
            assert_eq!(transcript.lines[0].text, expected);
        }
    }
}
