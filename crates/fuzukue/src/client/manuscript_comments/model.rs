//! Device-local drafts. Neither saving a note nor selecting its destination
//! modifies the manuscript, its server-side parent, or a chat composer.
use std::{
    fs,
    io::ErrorKind,
    net::SocketAddr,
    ops::Range,
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use fuzukue_i18n::Locale;
use fuzukue_proto::CommentSource;
use fuzukue_server_protocol::{DocumentLocator, Request, Response};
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
                    && d.thread.as_ref().is_none_or(|id| !id.is_empty())),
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
                let previous = self.entries.iter().find(|d| d.id == draft.id);
                let current = latest.entries.iter_mut().find(|d| d.id == draft.id);
                ensure!(current.as_deref() == previous);
                if let Some(entry) = current {
                    ensure!(entry.thread == draft.thread);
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

pub(super) enum Change {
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
            let quote = draft.anchor.quote();
            // Choose a fence longer than any backtick run in the original.
            let fence =
                "`".repeat(3.max(1 + quote.split(|c| c != '`').map(str::len).max().unwrap_or(0)));
            text.push_str(&format!(
                "\n\n{}. {path} {status}\n{fence}tex\n{quote}\n{fence}\n{}",
                index + 1,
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
        assert!(
            b.change(path, Change::Delete(b.entries[0].clone()))
                .is_err()
        );
        let file = Book::path(path, a.address, &a.locator).unwrap();
        fs::write(&file, "{").unwrap();
        assert!(a.change(path, Change::Save(draft("2", None))).is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), "{");
    }
}
