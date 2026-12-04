use tebunko_protocol::{Event, EventBody, Pending, PromptKind, Thread};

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
}

#[derive(Default)]
pub(crate) struct Transcript {
    pub(crate) lines: Vec<Line>,
    pub(crate) cursor: u64,
    pub(crate) active: bool,
    pub(crate) pending: Option<Pending>,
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
            EventBody::UserMessage { text, .. } => {
                self.active = true;
                self.reply = None;
                self.push(Role::User, text);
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
            EventBody::TurnFinished { outcome } => {
                self.active = false;
                self.pending = None;
                self.reply = None;
                if outcome != "completed" {
                    self.push(Role::Status, outcome);
                }
            }
            EventBody::Progress { text } => self.push(Role::Status, text),
            EventBody::JobLinked { toryo_host, job_id } => {
                self.push(Role::Status, format!("Job {job_id} on {toryo_host}"))
            }
            EventBody::ResultLinked {
                toryo_host,
                job_id,
                result_id,
            } => self.lines.push(Line {
                role: Role::Status,
                text: format!("Result {result_id} for job {job_id} on {toryo_host}"),
                result_id: Some(result_id),
            }),
        }
    }

    fn push(&mut self, role: Role, text: String) {
        self.lines.push(Line {
            role,
            text,
            result_id: None,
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
            },
        },
        Event {
            cursor: 2,
            body: EventBody::JobLinked {
                toryo_host: "host".into(),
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
    assert_eq!(transcript.lines.len(), 5);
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
