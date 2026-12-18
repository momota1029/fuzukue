//! Device-local drafts. Neither saving a note nor selecting its destination
//! modifies the manuscript, its server-side parent, or a chat composer.
use std::{
    fs,
    io::ErrorKind,
    net::SocketAddr,
    ops::Range,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Result};
use fuzukue_i18n::Locale;
use fuzukue_proto::CommentSource;
use fuzukue_server_protocol::{
    research_desk::{QuestionContent, ResearchAction, MAX_SAVE_BYTES},
    source_reference::SourceReference,
    DocumentLocator, Request, Response,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Span {
    pub path: Option<String>,
    pub start: usize,
    /// Bytes relative to the selection, excluding any synthetic title markup.
    pub bytes: Range<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Anchor {
    // Older batch drafts have no edition. They still work as comments, but
    // need an explicit selection before they can be pinned to a question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection: Option<String>,
    pub source: CommentSource,
    pub spans: Vec<Span>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Position {
    Current,
    Changed(Option<Range<usize>>),
    Missing,
}

impl Position {
    pub fn label(&self, locale: Locale) -> Option<&'static str> {
        match self {
            Self::Current => None,
            Self::Changed(_) => Some(locale.text("editor-comment-changed")),
            Self::Missing => Some(locale.text("editor-comment-missing")),
        }
    }
}

impl Anchor {
    #[cfg(test)]
    fn fingerprint(tex: &str) -> String {
        format!("{:x}", Sha256::digest(tex.as_bytes()))
    }

    pub fn pinned(&self, position: Position, fingerprint: &str) -> Position {
        if position == Position::Current && self.projection.as_deref() != Some(fingerprint) {
            // Even if the old offsets happen to match, another edition may
            // have duplicated or replaced the passage.
            Position::Changed(None)
        } else {
            position
        }
    }

    pub fn quote(&self) -> String {
        let mut quote = String::new();
        let mut last = 0;
        for span in &self.spans {
            if last > 0 && span.bytes.start > last {
                quote.push('\n');
            }
            quote.push_str(&self.source.text[span.bytes.clone()]);
            last = span.bytes.end;
        }
        quote
    }

    fn fenced_quote(&self) -> String {
        let quote = self.quote();
        // A literal run of backticks in TeX must stay inside the fence.
        let fence =
            "`".repeat(3.max(1 + quote.split(|c| c != '`').map(str::len).max().unwrap_or(0)));
        format!("{fence}tex\n{quote}\n{fence}")
    }

    fn valid(&self) -> bool {
        self.source.range.len() == self.source.text.len()
            && !self.spans.is_empty()
            && self
                .spans
                .iter()
                .all(|s| !s.bytes.is_empty() && self.source.text.get(s.bytes.clone()).is_some())
            && !self.quote().trim().is_empty()
    }

    // A candidate permits navigation only. Never update a saved anchor merely
    // because similar or identical words occur elsewhere in the manuscript.
    pub fn locate(&self, tex: &str, spans: impl FnOnce() -> Vec<Span>) -> Position {
        let source = &self.source;
        if tex.get(source.range.clone()) == Some(source.text.as_str())
            && fuzukue_view::comment_anchor::selection_context(tex, &source.range) == source.context
            && spans() == self.spans
        {
            return Position::Current;
        }
        // Include overlapping occurrences, e.g. "aa" in "aaa".
        let Some(start) = tex.find(&source.text) else {
            return Position::Missing;
        };
        let next = start + source.text.chars().next().unwrap().len_utf8();
        let unique = !tex[next..].contains(&source.text);
        Position::Changed(unique.then_some(start..start + source.text.len()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Draft {
    pub id: String,
    pub thread: Option<String>,
    pub anchor: Anchor,
    pub note: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Book {
    version: u8,
    address: SocketAddr,
    pub locator: DocumentLocator,
    pub entries: Vec<Draft>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
}

impl Book {
    fn path(profile: &Path, address: SocketAddr, locator: &DocumentLocator) -> Result<PathBuf> {
        let hash = Sha256::digest(serde_json::to_vec(&(address, locator))?);
        Ok(profile
            .join("manuscript-comments")
            .join(format!("{hash:x}.json")))
    }

    pub fn load(profile: &Path, address: SocketAddr, locator: &DocumentLocator) -> Result<Self> {
        let bytes = match fs::read(Self::path(profile, address, locator)?) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Ok(Self {
                    version: 1,
                    address,
                    locator: locator.clone(),
                    entries: Vec::new(),
                    links: Vec::new(),
                });
            }
            Err(e) => return Err(e.into()),
        };
        let saved: Self = serde_json::from_slice(&bytes)?;
        let mut ids = std::collections::HashSet::new();
        ensure!(
            saved.version == 1
                && saved.address == address
                && &saved.locator == locator
                && saved.entries.iter().all(|d| ids.insert(&d.id)
                    && d.anchor.valid()
                    && !d.note.trim().is_empty()
                    && d.thread.as_ref().is_none_or(|id| !id.is_empty()))
                && saved
                    .links
                    .iter()
                    .all(|link| ids.insert(&link.draft.id) && link.valid()),
            "Invalid manuscript comments"
        );
        Ok(saved)
    }

    pub fn review_matches(&self, profile: &Path, address: SocketAddr, thread: &str) -> bool {
        let in_group = |entry: &&Draft| entry.thread.as_deref() == Some(thread);
        self.address == address
            && Self::load(profile, address, &self.locator).is_ok_and(|latest| {
                latest
                    .entries
                    .iter()
                    .filter(in_group)
                    .eq(self.entries.iter().filter(in_group))
            })
    }

    // As for reading notes, serialize edits across windows and replace the
    // JSON atomically. A late receipt only removes the exact entries posted.
    pub fn change(&mut self, profile: &Path, change: Change) -> Result<()> {
        let path = Self::path(profile, self.address, &self.locator)?;
        fs::create_dir_all(path.parent().unwrap())?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.try_lock()?;
        let mut latest = Self::load(profile, self.address, &self.locator)?;
        match change {
            Change::Stage(link) => {
                ensure!(link.valid() && !link.confirmed && link.fits());
                let id = &link.draft.id;
                let old = self.entries.iter().find(|d| &d.id == id);
                ensure!(old == latest.entries.iter().find(|d| &d.id == id));
                ensure!(old.is_none_or(|d| d.thread.is_none() || d.thread == link.draft.thread));
                ensure!(!latest.links.iter().any(|l| &l.draft.id == id));
                // Move exactly one note out of batch admission before I/O.
                latest.entries.retain(|d| &d.id != id);
                latest.links.push(link);
            }
            Change::Restore(link) => {
                ensure!(!link.confirmed && latest.links.contains(&link));
                latest.links.retain(|l| l != &link);
                latest.entries.push(link.draft);
            }
            Change::Confirm(link) => {
                let found = latest
                    .links
                    .iter_mut()
                    .find(|l| **l == link)
                    .ok_or_else(|| anyhow::anyhow!("Question changed"))?;
                found.confirmed = true;
            }
            Change::Attach(link, anchor) => {
                ensure!(anchor.valid() && link.confirmed);
                let found = latest
                    .links
                    .iter_mut()
                    .find(|l| **l == link)
                    .ok_or_else(|| anyhow::anyhow!("Question changed"))?;
                found.attachment = Some(anchor);
            }
            Change::Delivered(batch) => latest.entries.retain(|d| !batch.contains(d)),
            Change::Bind(thread) => {
                ensure!(!thread.is_empty());
                for d in latest
                    .entries
                    .iter_mut()
                    .filter(|d| d.thread.is_none() && self.entries.contains(d))
                {
                    d.thread = Some(thread.clone());
                }
            }
            Change::Save(draft) => {
                ensure!(draft.anchor.valid() && !draft.note.trim().is_empty());
                ensure!(!latest.links.iter().any(|l| l.draft.id == draft.id));
                let previous = self.entries.iter().find(|d| d.id == draft.id);
                let current = latest.entries.iter_mut().find(|d| d.id == draft.id);
                ensure!(current.as_deref() == previous);
                if let Some(entry) = current {
                    ensure!(entry.thread.is_none() || entry.thread == draft.thread);
                    *entry = draft;
                } else {
                    latest.entries.push(draft);
                }
            }
            Change::Delete(draft) => {
                ensure!(latest.entries.contains(&draft));
                latest.entries.retain(|d| d != &draft);
            }
        }
        crate::preferences::save(&path, &latest)?;
        *self = latest;
        Ok(())
    }
}

// A frozen question creation also doubles as the recovery record. The
// local attachment can change without rewriting the pinned question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Link {
    pub draft: Draft,
    pub unsaved: bool,
    pub sources: Vec<SourceReference>,
    pub confirmed: bool,
    pub attachment: Option<Anchor>,
}

impl Link {
    // One editor handoff per question. Even a second window recovering the
    // link after reconciliation must use the same admission key.
    pub fn post(&self) -> crate::research::Post {
        let key = Sha256::digest(format!("manuscript\n{}\n{}", self.thread(), self.draft.id));
        crate::research::Post {
            id: format!("{key:x}")[..32].into(),
            revision: 1,
            text: format!(
                "{}\n\n{}",
                self.draft.note,
                self.draft.anchor.fenced_quote()
            ),
            accepted: None,
            manuscript: true,
        }
    }

    pub fn unsent(&self, q: &fuzukue_server_protocol::research_desk::ResearchQuestion) -> bool {
        q.question_id == self.draft.id
            && q.revision == 1
            && q.latest_cursor == 0
            && q.content == self.content()
    }

    pub fn anchor(&self) -> &Anchor {
        self.attachment.as_ref().unwrap_or(&self.draft.anchor)
    }

    pub fn thread(&self) -> &str {
        self.draft.thread.as_deref().unwrap_or_default()
    }

    fn valid(&self) -> bool {
        !self.thread().is_empty()
            && (1..=128).contains(&self.draft.id.len())
            && self
                .draft
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            && self.draft.anchor.valid()
            && !self.draft.note.trim().is_empty()
            && self.attachment.as_ref().is_none_or(Anchor::valid)
            && (!self.unsaved || self.sources.is_empty())
            && self.sources.iter().all(|r| r.scope() == self.thread())
    }

    fn content(&self) -> QuestionContent {
        QuestionContent {
            text: self.draft.note.clone(),
            open_points: vec![],
            sources: self.sources.clone(),
            reviewed_through: 0,
            archived: false,
        }
    }

    pub fn action(&self) -> ResearchAction {
        ResearchAction::Save {
            question_id: self.draft.id.clone(),
            expected_revision: 0,
            content: self.content(),
        }
    }

    pub fn fits(&self) -> bool {
        serde_json::to_vec(&Request::ResearchDesk {
            thread_id: self.thread().into(),
            action: self.action(),
        })
        .is_ok_and(|frame| frame.len() < MAX_SAVE_BYTES)
    }

    pub fn accepted(&self, response: &Response) -> bool {
        matches!(response, Response::ResearchQuestionSaved { thread_id, question_id, revision: 1 }
            if thread_id == self.thread() && question_id == &self.draft.id)
    }
}

pub(super) enum Change {
    Stage(Link),
    Restore(Link),
    Confirm(Link),
    Attach(Link, Anchor),
    Save(Draft),
    Delete(Draft),
    Bind(String),
    Delivered(Vec<Draft>),
}

pub(super) struct Batch {
    pub request: Request,
    pub entries: Vec<Draft>,
}

impl Batch {
    pub fn new(
        book: &Book,
        thread: &str,
        locale: Locale,
        position: impl Fn(&Anchor) -> Position,
    ) -> Option<Self> {
        let entries: Vec<_> = book
            .entries
            .iter()
            .filter(|d| d.thread.as_deref() == Some(thread))
            .cloned()
            .collect();
        if entries.is_empty() || thread.is_empty() {
            return None;
        }
        let mut text = format!(
            "{} · {}",
            locale.text("editor-reader-comments"),
            book.locator.relative_path
        );
        let mut hash = Sha256::new();
        for (index, draft) in entries.iter().enumerate() {
            hash.update(draft.id.as_bytes());
            let status = position(&draft.anchor).label(locale).unwrap_or("");
            let path = draft
                .anchor
                .spans
                .first()?
                .path
                .as_deref()
                .unwrap_or(&book.locator.relative_path);
            text.push_str(&format!(
                "\n\n{}. {path} {status}\n{}\n{}",
                index + 1,
                draft.anchor.fenced_quote(),
                draft.note
            ));
        }
        // Identical retries (including after a lost receipt and restart)
        // reuse the server's idempotency key. New notes have random IDs.
        hash.update(thread.as_bytes());
        hash.update(text.as_bytes());
        let client_request_id = format!("{:x}", hash.finalize())[..32].to_owned();
        Some(Self {
            entries,
            request: Request::PostMessage {
                thread_id: thread.into(),
                client_request_id,
                text,
                attachment_ids: vec![],
            },
        })
    }

    pub fn accepted(&self, response: &Response) -> bool {
        matches!(response, Response::Accepted { thread_id, .. }
            if self.entries.first().is_some_and(|d| d.thread.as_ref() == Some(thread_id)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    const TEX: &str = "値は \\(a+b\\)。\n\n次に\n\\[z=3\\]\n末尾";

    fn selected(tex: &str, needle: &str) -> Anchor {
        let start = tex.find(needle).unwrap();
        let range = start..start + needle.len();
        Anchor {
            projection: Some(Anchor::fingerprint(tex)),
            source: CommentSource {
                context: fuzukue_view::comment_anchor::selection_context(tex, &range),
                range,
                text: needle.to_owned(),
            },
            spans: vec![Span {
                path: None,
                start,
                bytes: 0..needle.len(),
            }],
        }
    }

    fn draft(id: &str, thread: Option<&str>) -> Draft {
        Draft {
            id: id.to_owned(),
            thread: thread.map(str::to_owned),
            anchor: selected(TEX, &TEX[..TEX.find("\n末尾").unwrap()]),
            note: format!("Review {id}"),
        }
    }

    fn open(path: &Path, name: &str) -> Book {
        Book::load(
            path,
            "127.0.0.1:20".parse().unwrap(),
            &DocumentLocator {
                toryo_id: "fixture".into(),
                root_id: "papers".into(),
                relative_path: name.into(),
            },
        )
        .unwrap()
    }

    #[test]
    fn offsets_and_context_never_reassign_a_changed_or_repeated_selection() {
        let anchor = selected(TEX, r"\(a+b\)");
        assert_eq!(
            anchor.locate(TEX, || anchor.spans.clone()),
            Position::Current
        );
        let shifted = format!("変更\n{TEX}");
        let start = shifted.find(r"\(a+b\)").unwrap();
        assert_eq!(
            anchor.locate(&shifted, Vec::new),
            Position::Changed(Some(start..start + anchor.source.text.len()))
        );
        assert_eq!(
            anchor.locate(&format!("{shifted}{TEX}"), Vec::new),
            Position::Changed(None)
        );
        assert_eq!(anchor.locate("値は $b$", Vec::new), Position::Missing);
        assert_eq!(
            anchor.locate(&TEX.replace("末尾", "変更"), || anchor.spans.clone()),
            Position::Changed(Some(anchor.source.range.clone()))
        );
        let mut other = anchor.spans.clone();
        other[0].path = Some("other.tex".to_owned());
        assert_ne!(anchor.locate(TEX, || other), Position::Current);
        assert_eq!(anchor.quote(), r"\(a+b\)");
    }

    #[test]
    fn reopening_and_binding_preserve_other_manuscripts_and_destinations() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        let mut book = open(path, "main.tex");
        for d in [
            draft("one", None),
            draft("two", Some("A")),
            draft("three", Some("B")),
        ] {
            book.change(path, Change::Save(d)).unwrap();
        }
        let mut book = open(path, "main.tex");
        assert!(open(path, "other.tex").entries.is_empty());
        assert!(Batch::new(&book, "C", Locale::JAPANESE, |_| Position::Current).is_none());
        book.change(path, Change::Bind("A".to_owned())).unwrap();
        let make = || Batch::new(&book, "A", Locale::JAPANESE, |_| Position::Missing).unwrap();
        let batch = make();
        let Request::PostMessage {
            text,
            client_request_id,
            thread_id,
            ..
        } = &batch.request
        else {
            panic!()
        };
        assert_eq!(thread_id, "A");
        assert_eq!(text.matches(&TEX[..TEX.find("\n末尾").unwrap()]).count(), 2);
        assert!(
            text.contains("原稿にないコメント")
                && text.contains("Review one")
                && !text.contains("Review three")
        );
        assert!(
            matches!(make().request, Request::PostMessage { client_request_id: other, .. } if other == *client_request_id)
        );
        assert!(!batch.accepted(&Response::Accepted {
            thread_id: "B".into(),
            cursor: 1
        }));
        assert!(batch.accepted(&Response::Accepted {
            thread_id: "A".into(),
            cursor: 1
        }));
        assert_eq!(open(path, "main.tex").entries.len(), 3);
        let mut second = open(path, "main.tex");
        let mut edited = second.entries[0].clone();
        edited.note.push('!');
        second.change(path, Change::Save(edited.clone())).unwrap();
        assert!(!book.review_matches(path, book.address, "A"));
        assert!(book.review_matches(path, book.address, "B"));
        book.change(path, Change::Delivered(batch.entries)).unwrap();
        assert_eq!(
            open(path, "main.tex").entries,
            [edited.clone(), draft("three", Some("B"))]
        );
        book.change(path, Change::Delete(edited)).unwrap();
        assert_eq!(open(path, "main.tex").entries, [draft("three", Some("B"))]);
    }

    fn link() -> Link {
        Link {
            draft: draft("desk", Some("A")),
            confirmed: false,
            unsaved: true,
            sources: vec![],
            attachment: None,
        }
    }

    #[test]
    fn reviewed_post_has_only_the_question_and_mapped_tex_and_one_stable_key() {
        let dir = tempdir().unwrap();
        let mut book = open(dir.path(), "private.tex");
        let mut link = link();
        link.draft.note = "Is the sign correct?\nCheck zero.".into();
        let quote = "値は \\(x\\)\r\n```";
        link.draft.anchor = selected(&format!("unselected {quote} suffix"), quote);
        link.draft.anchor.spans[0].path = Some("child.tex".into());
        let post = link.post();
        assert_eq!(
            post.text,
            format!("{}\n\n````tex\n{quote}\n````", link.draft.note)
        );
        assert!(post.manuscript && post.accepted.is_none());
        let ResearchAction::Post {
            question_id,
            expected_revision,
            client_request_id,
            text,
            attachment_ids,
        } = post.action(&link.draft.id)
        else {
            panic!()
        };
        assert_eq!((question_id.as_str(), expected_revision), ("desk", 1));
        assert_eq!(client_request_id, post.id);
        assert_eq!(text, post.text);
        assert!(attachment_ids.is_empty());
        let sibling = draft("other", Some("A"));
        book.change(dir.path(), Change::Save(sibling.clone()))
            .unwrap();
        book.change(dir.path(), Change::Stage(link.clone()))
            .unwrap();
        book.change(dir.path(), Change::Confirm(link.clone()))
            .unwrap();
        let reopened = open(dir.path(), "private.tex");
        assert_eq!(reopened.entries, [sibling]);
        assert_eq!(reopened.links[0].post(), post);
        let mut q = fuzukue_server_protocol::research_desk::ResearchQuestion {
            question_id: "desk".into(),
            revision: 1,
            latest_cursor: 0,
            content: link.content(),
        };
        assert!(link.unsent(&q));
        q.latest_cursor = 1;
        assert!(!link.unsent(&q));
        q.latest_cursor = 0;
        q.content.archived = true;
        assert!(!link.unsent(&q));
        q.content.archived = false;
        q.revision += 1;
        assert!(!link.unsent(&q));
        link.draft.thread = Some("B".into());
        assert_ne!(link.post().id, post.id);
    }

    #[test]
    fn interrupted_creation_restarts_with_one_frozen_question_and_keeps_batches() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        let mut book = open(path, "one.tex");
        let mut pending = link();
        let other = draft("other", Some("B"));
        let sibling = draft("same", Some("A"));
        for entry in [pending.draft.clone(), other.clone(), sibling.clone()] {
            book.change(path, Change::Save(entry)).unwrap();
        }
        let mut second = book.clone();
        pending.draft.note = "Does equality hold?".into();
        book.change(path, Change::Stage(pending.clone())).unwrap();
        assert!(second.change(path, Change::Stage(pending.clone())).is_err());
        assert!(book.change(path, Change::Stage(pending.clone())).is_err());
        drop(book);
        let mut loaded = open(path, "one.tex");
        assert_eq!(loaded.entries, [other, sibling.clone()]);
        assert_eq!(loaded.links, [pending.clone()]);
        assert!(open(path, "two.tex").links.is_empty());
        assert!(
            Book::load(path, "127.0.0.1:21".parse().unwrap(), &loaded.locator)
                .unwrap()
                .links
                .is_empty()
        );
        let batch = Batch::new(&loaded, "A", Locale::JAPANESE, |_| Position::Current).unwrap();
        assert_eq!(batch.entries, [sibling]);
        let frozen = serde_json::to_value(loaded.links[0].action()).unwrap();
        assert_eq!(frozen, serde_json::to_value(pending.action()).unwrap());
        assert_eq!(frozen["expected_revision"], 0);
        assert_eq!(frozen["content"]["sources"], serde_json::json!([]));
        assert_eq!(frozen["content"]["text"], pending.draft.note);
        assert!(!frozen.to_string().contains("one.tex"));
        let receipt = |t: &str, id: &str, revision| Response::ResearchQuestionSaved {
            thread_id: t.into(),
            question_id: id.into(),
            revision,
        };
        assert!(!pending.accepted(&receipt("B", "desk", 1)));
        assert!(!pending.accepted(&receipt("A", "other", 1)));
        assert!(!pending.accepted(&receipt("A", "desk", 2)));
        assert!(pending.accepted(&receipt("A", "desk", 1)));
        loaded
            .change(path, Change::Confirm(pending.clone()))
            .unwrap();
        assert!(loaded
            .change(path, Change::Restore(pending.clone()))
            .is_err());
        let mut restarted = open(path, "one.tex");
        assert!(restarted.links[0].confirmed);
        let replacement = selected("別の式", "式");
        restarted
            .change(
                path,
                Change::Attach(restarted.links[0].clone(), replacement.clone()),
            )
            .unwrap();
        let linked = &open(path, "one.tex").links[0];
        assert_eq!(linked.anchor(), &replacement);
        assert_eq!(linked.draft, pending.draft);
        assert_eq!(serde_json::to_value(linked.action()).unwrap(), frozen);
    }

    #[test]
    fn rejected_create_restores_only_that_draft_and_invalid_pins_never_stage() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        let mut book = open(path, "one.tex");
        let mut pending = link();
        book.change(path, Change::Stage(pending.clone())).unwrap();
        book.change(path, Change::Restore(pending.clone())).unwrap();
        assert_eq!(open(path, "one.tex").entries, [pending.draft.clone()]);
        pending.sources.push(
            SourceReference::new(
                "A",
                "doc",
                b"x",
                fuzukue_server_protocol::source_reference::SourceLocation::Utf8Span {
                    bytes: [0, 1].try_into().unwrap(),
                },
            )
            .unwrap(),
        );
        assert!(book.change(path, Change::Stage(pending.clone())).is_err());
        pending.unsaved = false;
        pending.draft.thread = Some("B".into());
        assert!(!pending.valid());
        pending = link();
        pending.draft.note = "界".repeat(MAX_SAVE_BYTES / 3);
        assert!(!pending.fits());
        assert!(book.change(path, Change::Stage(pending)).is_err());
        assert!(open(path, "one.tex").links.is_empty());
    }

    #[test]
    fn changed_edition_never_reuses_an_apparently_exact_location() {
        let text = format!("abc{}abc", " ".repeat(300));
        let anchor = selected(&text, "abc");
        let changed = format!("{text} abc");
        let exact = anchor.locate(&changed, || anchor.spans.clone());
        assert_eq!(exact, Position::Current);
        assert_eq!(
            anchor.pinned(exact, &Anchor::fingerprint(&changed)),
            Position::Changed(None)
        );
        assert_eq!(anchor.locate("gone", Vec::new), Position::Missing);
        assert_eq!(anchor.locate("abc abc", Vec::new), Position::Changed(None));
        let mut old = anchor.clone();
        old.projection = None;
        assert_eq!(
            old.pinned(Position::Current, &Anchor::fingerprint(&text)),
            Position::Changed(None)
        );
    }

    #[test]
    fn conflicting_and_corrupt_files_are_not_overwritten() {
        let dir = tempdir().unwrap();
        let path = dir.path();
        let mut a = open(path, "one.tex");
        a.change(path, Change::Save(draft("1", None))).unwrap();
        let mut b = a.clone();
        let mut changed = a.entries[0].clone();
        changed.note = "new".into();
        a.change(path, Change::Save(changed)).unwrap();
        assert!(b
            .change(path, Change::Delete(b.entries[0].clone()))
            .is_err());
        let file = Book::path(path, a.address, &a.locator).unwrap();
        fs::write(&file, "{").unwrap();
        assert!(a.change(path, Change::Save(draft("2", None))).is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), "{");
    }
}
