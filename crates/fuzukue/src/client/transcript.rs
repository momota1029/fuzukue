use std::collections::{HashMap, HashSet};

use fuzukue_i18n::{FluentArgs, Locale};

use super::progress_data::{JobProgress, PendingApproval};

use fuzukue_server_protocol::{Attachment, DocumentCreation, DocumentEditReference, Event, EventBody, Pending, PromptKind, Thread, WorkerReport};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    User,
    Reply,
    Status,
    Error,
}

#[derive(Clone, Copy)]
pub(crate) enum WorkKind {
    Activity,
    Approval,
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

#[derive(Default)]
pub(crate) struct Transcript {
    pub(super) job_progress: HashMap<String, JobProgress>,
    pub(super) desk_progress: JobProgress,
    pub(super) detail_jobs: HashMap<usize, String>,
    worker_approvals: HashMap<String, String>,
    pub(crate) lines: Vec<Line>,
    pub(super) changed_row: Option<usize>,
    pub(crate) cursor: u64,
    pub(crate) active: bool,
    pub(crate) pending: Option<Pending>,
    pub(crate) permission_mode: fuzukue_server_protocol::PermissionMode,
    pub(crate) progress: Option<String>,
    locale: Option<Locale>,
    reply: Option<usize>,
    reply_preview: Option<usize>,
    regenerate_current_turn: bool,
    replacing_reply: Option<usize>,
    pub(super) regeneratable_reply: Option<usize>,
    pub(super) hidden_replies: HashSet<usize>,
    worker_jobs: HashMap<String, usize>,
    pub(crate) worker_prompts: HashMap<usize, WorkerPrompt>,
    pub(crate) document_candidates: HashMap<usize, DocumentCreation>,
    pub(super) generated_documents: Vec<fuzukue_server_protocol::Document>,
    pub(crate) document_edits: HashMap<usize, DocumentEditReference>,
    creation_ids: HashSet<String>,
    generated_document_ids: HashSet<String>,
    pub(crate) work_details: Vec<(WorkKind, String)>,
    pub(super) work_detail_cursors: Vec<u64>,
    pub(crate) work_links: HashMap<usize, usize>,
    automatic_summary: Option<(usize, u64)>,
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

    pub(crate) fn apply(&mut self, event: Event) {
        self.changed_row = None;
        if event.cursor <= self.cursor {
            return;
        }
        self.cursor = event.cursor;
        match event.body {
            EventBody::UserMessage { text, attachments, client_request_id, regenerates } => {
                self.active = true;
                self.regenerate_current_turn = !["worker:", "external:", "scheduled:"].iter()
                    .any(|prefix| client_request_id.starts_with(prefix));
                let previous_reply = self.regeneratable_reply.take();
                self.replacing_reply = regenerates.and(previous_reply);
                self.reply = None;
                self.progress = None;
                self.automatic_summary = None;
                self.desk_progress.pending.clear();
                if regenerates.is_none() {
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
                self.work_row(Role::Status, WorkKind::Approval, "fuzukue-client-approval-needed", text);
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
            EventBody::AutoApproved { .. } => {
                let (row, count) = self.automatic_summary.unwrap_or_else(|| {
                    let row = self.lines.len();
                    self.push(Role::Status, String::new());
                    (row, 0)
                });
                let count = count + 1;
                self.automatic_summary = Some((row, count));
                let mut args = FluentArgs::new();
                args.set("count", count);
                self.lines[row].text = self.locale().format("fuzukue-client-auto-approvals", &args);
                self.changed_row = Some(row);
            }
            EventBody::WorkerStatus { job_id, workspace, status } => {
                let short_id: String = job_id.trim_start_matches("job-").chars().take(8).collect();
                let label = match status.as_str() {
                    "draft" => "Draft",
                    "queued" => "Queued",
                    "running" => "Running",
                    "completed" => "Completed",
                    "cancelled" => "Cancelled",
                    "failed" => "Failed",
                    _ => &status,
                };
                let text = format!("Job {short_id} · {workspace} · {label}");
                if let Some(&index) = self.worker_jobs.get(&job_id) {
                    self.lines[index].text = text;
                    self.changed_row = Some(index);
                } else {
                    self.worker_jobs.insert(job_id, self.lines.len());
                    self.push(Role::Status, text);
                }
            }
            EventBody::WorkerPrompt { job_id, prompt_id, kind, text, approval_choices } => {
                let pending = Pending { id: prompt_id, kind };

                let row = self.lines.len();
                if pending.kind == PromptKind::Approval {
                    self.worker_approvals.insert(pending.id.clone(), job_id.clone());
                    self.job_progress.entry(job_id.clone()).or_default().pending.insert(
                        pending.id.clone(), PendingApproval { row, text: text.clone() },
                    );
                    self.detail_jobs.insert(self.work_details.len(), job_id);
                    self.work_row(Role::Status, WorkKind::Approval, "fuzukue-client-approval-needed", text);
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
                self.active = true;
                self.regeneratable_reply = None;
                self.regenerate_current_turn = false;
                self.reply = None;
                self.progress = None;
                self.automatic_summary = None;
                if status == "failed" {
                    self.work_row(Role::Error, WorkKind::Error, "fuzukue-client-work-failed", text);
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
                            self.work_row(Role::Error, WorkKind::Error, "fuzukue-client-work-failed", detail);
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
                let text = match worker_report {
                    Some(WorkerReport::Milestone { job_id, message, step, total, .. }) => {
                        self.job_progress.entry(job_id).or_default().milestone(Some(message.clone()), step, total);
                        match (step, total) {
                            (Some(step), Some(total)) => format!("{message} ({step}/{total})"),
                            _ => message,
                        }
                    }
                    Some(WorkerReport::Outcome { outcome, summary, .. }) => {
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
                        let line = if summary.is_empty() {
                            label.to_owned()
                        } else {
                            format!("{label} · {summary}")
                        };
                        self.push(Role::Status, line.clone());
                        line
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
                        return;
                    }
                    Some(WorkerReport::FileEdits { .. } | WorkerReport::AllowedCommand { .. }) => return,
                    Some(WorkerReport::Integration { .. } | WorkerReport::Push { .. } | WorkerReport::Unknown) | None => {
                        self.desk_progress.activity = Some(text.clone());
                        self.progress = Some(text.clone());
                        text
                    }
                };
                self.push_detail(WorkKind::Activity, text);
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

    fn work_row(&mut self, role: Role, kind: WorkKind, label: &str, detail: String) {
        self.work_links.insert(self.lines.len(), self.work_details.len());
        self.push_detail(kind, detail);
        self.push(role, self.locale().text(label).into());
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

    fn push_detail(&mut self, kind: WorkKind, text: String) {
        self.work_details.push((kind, text));
        self.work_detail_cursors.push(self.cursor);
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
    assert_eq!(transcript.lines[0].text, "Failed");
    assert_eq!(transcript.lines[0].role, Role::Error);
    assert_eq!(transcript.work_details[transcript.work_links[&0]].1, "Workspace closed");
}

#[cfg(test)]
#[test]
fn automatic_commands_are_counted_in_chat() {
    let mut transcript = Transcript::default();
    for (cursor, text) in [(1, "cargo test --locked"), (2, "git status --short")] {
        transcript.apply(Event {
            cursor,
            body: EventBody::AutoApproved { text: text.into(), prompt_id: None },
        });
    }
    assert_eq!(transcript.lines.len(), 1);
    assert_eq!(transcript.lines[0].text, "Auto-approved (2)");
    assert!(transcript.work_details.is_empty());
    assert!(transcript.work_links.is_empty());
}

#[cfg(test)]
#[test]
fn worker_milestones_render_progress_with_both_counts_when_available() {
    let mut transcript = Transcript::default();
    for (cursor, total, expected) in [(1, None, "Checking"), (2, Some(3), "Checking (2/3)")] {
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
        assert_eq!(transcript.work_details.last().unwrap().1, expected);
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
            assert!(matches!(
                transcript.work_details.as_slice(),
                [(WorkKind::Activity, detail)] if detail == &expected
            ));
        }
    }
}
