use tebunko_protocol::{Event, EventBody, Thread};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    User,
    Reply,
    Status,
}

pub(crate) struct Line {
    pub(crate) role: Role,
    pub(crate) text: String,
}

#[derive(Default)]
pub(crate) struct Transcript {
    pub(crate) lines: Vec<Line>,
    pub(crate) cursor: u64,
    pub(crate) active: bool,
    pub(crate) pending: bool,
    reply: Option<usize>,
}

impl Transcript {
    pub(crate) fn from_history(thread: Thread) -> Self {
        let mut transcript = Self::default();
        for event in thread.events {
            transcript.apply(event);
        }
        transcript.active = thread.active;
        transcript.pending = thread.pending.is_some();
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
            EventBody::Question { text, .. } | EventBody::Approval { text, .. } => {
                self.pending = true;
                self.push(Role::Status, text);
            }
            EventBody::Answered { .. } | EventBody::ApprovalDecided { .. } => {
                self.pending = false;
                self.reply = None;
            }
            EventBody::TurnFinished { outcome } => {
                self.active = false;
                self.pending = false;
                self.reply = None;
                if outcome != "completed" {
                    self.push(Role::Status, outcome);
                }
            }
            EventBody::Progress { .. }
            | EventBody::JobLinked { .. }
            | EventBody::ResultLinked { .. } => {}
        }
    }

    fn push(&mut self, role: Role, text: String) {
        self.lines.push(Line { role, text });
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
