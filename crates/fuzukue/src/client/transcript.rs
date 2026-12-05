use fuzukue_server_protocol::{Attachment, Event, EventBody, Pending, PromptKind, Thread};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    User,
    Reply,
    Status,
}

pub(crate) struct Line {
    pub(crate) role: Role,
    pub(crate) text: String,
    pub(crate) result_id: Option<String>,
    pub(crate) attachments: Vec<Attachment>,
}

#[derive(Default)]
pub(crate) struct Transcript {
    pub(crate) lines: Vec<Line>,
    pub(crate) cursor: u64,
    pub(crate) active: bool,
    pub(crate) pending: Option<Pending>,
    pub(crate) progress: Option<String>,
    reply: Option<usize>,
}

impl Transcript {
    pub(crate) fn from_history(thread: Thread) -> Self {
        let mut transcript = Self::default();
        for event in thread.events {
            transcript.apply(event);
        }
        transcript.active = thread.active;
        transcript.pending = thread.pending;
        transcript
    }

    pub(crate) fn apply(&mut self, event: Event) {
        if event.cursor <= self.cursor {
            return;
        }
        self.cursor = event.cursor;
        match event.body {
            EventBody::UserMessage { text, attachments, .. } => {
                self.active = true;
                self.reply = None;
                self.progress = None;
                self.lines.push(Line { role: Role::User, text, attachments, result_id: None });
            }
            EventBody::ReplyDelta { text } => {
                if let Some(index) = self.reply {
                    self.lines[index].text.push_str(&text);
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
                self.pending = Some(Pending {
                    id: prompt_id,
                    kind: PromptKind::Approval,
                });
                self.push(Role::Status, format!("Approval: {text}"));
            }
            EventBody::Answered { prompt_id, text } => {
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.id == prompt_id)
                {
                    self.pending = None;
                }
                self.push(Role::User, text);
                self.reply = None;
            }
            EventBody::ApprovalDecided {
                prompt_id,
                approved,
            } => {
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
                self.reply = None;
            }
            EventBody::PromptClosed { prompt_id } => {
                if self.pending.as_ref().is_some_and(|pending| pending.id == prompt_id) {
                    self.pending = None;
                }
            }
            EventBody::TurnFinished { outcome } => {
                self.active = false;
                self.pending = None;
                self.reply = None;
                let progress = self.progress.take();
                if outcome != "completed" {
                    let text = match (outcome.as_str(), progress) {
                        ("failed", Some(detail)) => format!("Failed: {detail}"),
                        ("failed", None) => "Failed".into(),
                        ("cancelled", _) => "Cancelled".into(),
                        _ => outcome,
                    };
                    self.push(Role::Status, text);
                }
            }
            EventBody::Progress { text } => self.progress = Some(text),
            EventBody::JobLinked {
                toryo_host,
                workspace,
                ..
            } => {
                let location = match workspace {
                    Some(workspace) => format!("{toryo_host} / {workspace}"),
                    None => toryo_host,
                };
                self.push(Role::Status, format!("Project job on {location}"));
                self.progress = Some("Project job accepted".into());
            }
            EventBody::ResultLinked { result_id, .. } => self.lines.push(Line {
                role: Role::Status,
                text: "Project result".into(),
                result_id: Some(result_id),
                attachments: Vec::new(),
            }),
        }
    }

    fn push(&mut self, role: Role, text: String) {
        self.lines.push(Line {
            role,
            text,
            result_id: None,
            attachments: Vec::new(),
        });
    }
}

#[cfg(test)]
#[test]
fn replayed_cursor_does_not_duplicate_a_reply_delta() {
    let mut transcript = Transcript::default();
    for (cursor, text) in [(1, "first "), (1, "first "), (2, "second")] {
        transcript.apply(Event {
            cursor,
            body: EventBody::ReplyDelta { text: text.into() },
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
            },
        },
        Event {
            cursor: 4,
            body: EventBody::ReplyDelta {
                text: "reply".into(),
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
            body: EventBody::Progress { text: text.into() },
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
    assert_eq!(transcript.lines[0].text, "Failed: Workspace closed");
}
