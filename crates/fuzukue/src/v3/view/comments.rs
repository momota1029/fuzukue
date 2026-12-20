//! Comments live only in the local profile. Selecting one for chat appends
//! its visible quote to the composer and never dispatches a turn.
use super::*;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, ops::Range};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Note {
    quote: String,
    body: String,
    start: usize,
    page: usize,
    edition: String,
    before: String,
    after: String,
}
impl Note {
    fn from_range(source: &str, range: Range<usize>, page: usize) -> Option<Self> {
        let quote = source.get(range.clone())?;
        if quote.trim().is_empty() || quote.len() > 8192 {
            return None;
        }
        let before = source[..range.start]
            .chars()
            .rev()
            .take(16)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let after = source[range.end..].chars().take(16).collect();
        Some(Self {
            quote: quote.into(),
            body: String::new(),
            start: range.start,
            page,
            edition: stamp(source),
            before,
            after,
        })
    }
    fn locate(&self, source: &str) -> Option<Range<usize>> {
        if self.quote.is_empty() {
            return None;
        }
        let start = if stamp(source) == self.edition {
            self.start
        } else {
            let context = format!("{}{}{}", self.before, self.quote, self.after);
            let first = source.find(&context)?;
            if source.rfind(&context)? != first {
                return None;
            }
            first + self.before.len()
        };
        let range = start..start.checked_add(self.quote.len())?;
        (source.get(range.clone())? == self.quote).then_some(range)
    }
    fn citation(&self) -> String {
        format!("> {}\n{}", self.quote.replace('\n', "\n> "), self.body)
    }
}

#[derive(Default)]
pub(crate) struct Comments {
    file: Option<PathBuf>,
    entries: Vec<Note>,
    selected: BTreeSet<usize>,
    editing: Option<(Note, Input)>,
    error: Option<String>,
}
impl Comments {
    fn citations(&self) -> String {
        let mut notes: Vec<_> = self
            .selected
            .iter()
            .rev()
            .filter_map(|&i| self.entries.get(i))
            .collect();
        notes.sort_by_key(|n| n.start);
        notes
            .into_iter()
            .map(Note::citation)
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    // The launcher's loopback port changes between runs. Reuse only the
    // persistent server ID, keeping comments outside the synchronized tree.
    pub(crate) fn bind(
        &mut self,
        profile: &std::path::Path,
        home: &std::path::Path,
        file: &str,
        naming: bool,
    ) {
        let Some(peer) = home.file_name() else { return };
        let path = profile
            .join("comments")
            .join(peer)
            .join(format!("{}.json", stamp(file)));
        let load = || -> Result<Vec<Note>> {
            if naming {
                if let Some(old) = &self.file {
                    if old.is_file() && old != &path {
                        // Naming a server draft must not replace another local
                        // annotation file. Leave the original available on failure.
                        fs::create_dir_all(path.parent().unwrap())?;
                        fs::hard_link(old, &path)?;
                        fs::remove_file(old)?;
                    }
                }
            }
            Self::read(&path)
        };
        let items = load();
        self.error = items.as_ref().err().map(ToString::to_string);
        self.file = Some(path);
        self.entries = items.unwrap_or_default();
        self.selected.clear();
    }
    fn read(file: &std::path::Path) -> Result<Vec<Note>> {
        match fs::read(file) {
            Ok(b) => Ok(serde_json::from_slice(&b)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
            Err(e) => Err(e.into()),
        }
    }
    fn change(&mut self, remove: Option<usize>, cx: &Cx) -> Result<()> {
        let file = self.file.as_ref().context(tr!("v3-await-peer"))?;
        let dir = file.parent().unwrap();
        fs::create_dir_all(dir)?;
        let mut notes = Self::read(file)?;
        if notes != self.entries {
            self.entries = notes;
            self.selected.clear();
            bail!(tr!("v3-comments-updated"));
        }
        if let Some(index) = remove {
            notes.remove(index);
        } else if let Some((note, editor)) = &self.editing {
            let mut note = note.clone();
            note.body = text(editor, cx).trim().to_owned();
            if note.body.is_empty() {
                return Ok(());
            }
            notes.insert(0, note);
        }
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut tmp, &notes)?;
        tmp.persist(file)?;
        self.selected = self
            .selected
            .iter()
            .filter_map(|&i| match remove {
                None => Some(i + 1),
                Some(j) if i == j => None,
                Some(j) => Some(i - usize::from(i > j)),
            })
            .collect();
        self.error = None;
        self.entries = notes;
        if remove.is_none() {
            self.editing = None
        }
        Ok(())
    }
    pub(crate) fn pending(&self, cx: &Cx) -> bool {
        self.editing
            .as_ref()
            .is_some_and(|(_, e)| !text(e, cx).trim().is_empty())
    }
}

impl Desk {
    pub(super) fn start_note(&mut self, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) {
            return;
        }
        self.inbox = "@comments".into();
        if !self.comments.pending(cx) {
            let Some(note) = self
                .paper
                .read(cx)
                .selected_text(cx)
                .and_then(|range| Note::from_range(&text(&self.source, cx), range, self.page))
            else {
                self.status = tr!("v3-select-note").into();
                return;
            };
            self.comments.editing = Some((note, input(w, cx, "")));
        }
        if let Some((_, e)) = &self.comments.editing {
            w.focus(&e.read(cx).focus_handle(cx), cx);
        }
    }
    pub(crate) fn compose_request(&mut self, request: &str, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) {
            return;
        }
        let previous = self.prompt.read(cx).text().to_string();
        let draft = if previous.is_empty() {
            request.to_owned()
        } else {
            format!("{previous}\n\n{request}")
        };
        if draft.len() > 16384 {
            self.status = tr!("v3-quote-too-long").into();
            cx.notify();
            return;
        }
        self.prompt.update(cx, |e, cx| e.set_value(draft, w, cx));
        self.chatting = true;
        if self.foreground {
            w.focus(&self.prompt.read(cx).focus_handle(cx), cx);
        }
        cx.notify();
    }
    pub(super) fn comment_panel(&self, cx: &Cx) -> AnyElement {
        let mut list = v_flex()
            .id("paper-comments")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .gap_3()
            .child(label(tr!("v3-comments-local")).whitespace_normal());
        if let Some(message) = &self.comments.error {
            list = list.child(label(message.clone()))
        }
        if let Some((note, e)) = &self.comments.editing {
            list = list
                .child(
                    div()
                        .p_2()
                        .bg(rgb(SOFT))
                        .rounded_md()
                        .child(note.quote.clone()),
                )
                .child(
                    div().h(px(110.)).flex_none().child(
                        Editor::new(e)
                            .w_full()
                            .h_full()
                            .aria_label(tr!("v3-comments")),
                    ),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(btn("save-comment", tr!("v3-save"), true, cx, |s, w, cx| {
                            if w.has_marked_text(cx) {
                                return;
                            }
                            if let Err(err) = s.comments.change(None, cx) {
                                s.status = err.to_string()
                            }
                        }))
                        .child(btn(
                            "cancel-comment",
                            tr!("v3-dismiss"),
                            false,
                            cx,
                            |s, w, cx| {
                                if !w.has_marked_text(cx) {
                                    s.comments.editing = None
                                }
                            },
                        )),
                );
        } else {
            list = list.child(label(tr!("v3-select-note")).whitespace_normal());
        }
        let selected = self.comments.selected.len();
        if !self.comments.entries.is_empty() {
            let all = selected == self.comments.entries.len();
            list = list.child(
                h_flex()
                    .flex_none()
                    .flex_wrap()
                    .gap_1()
                    .child(btn(
                        "toggle-comments",
                        if all {
                            tr!("v3-unselect-notes")
                        } else {
                            tr!("v3-select-all-notes")
                        },
                        false,
                        cx,
                        |s, _, _| {
                            let n = &mut s.comments;
                            if n.selected.len() == n.entries.len() {
                                n.selected.clear();
                            } else {
                                n.selected = (0..n.entries.len()).collect();
                            }
                        },
                    ))
                    .when(selected > 0, |row| {
                        row.child(btn(
                            "quote-comments",
                            tr!("v3-quote-notes", count = selected),
                            true,
                            cx,
                            |s, w, cx| {
                                let quotes = s.comments.citations();
                                if !quotes.is_empty() {
                                    s.compose_request(&quotes, w, cx)
                                }
                            },
                        ))
                    }),
            );
        }
        for (i, n) in self.comments.entries.iter().enumerate() {
            list = list.child(
                v_flex()
                    .flex_none()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(LINE))
                    .p_2()
                    .gap_2()
                    .child(
                        div()
                            .border_l_2()
                            .border_color(rgb(GREEN))
                            .pl_2()
                            .text_color(rgb(GREEN))
                            .child(n.quote.clone()),
                    )
                    .child(n.body.clone())
                    .child(
                        h_flex()
                            .flex_wrap()
                            .child(btn(
                                &format!("select-note-{i}"),
                                if self.comments.selected.contains(&i) {
                                    tr!("v3-note-selected")
                                } else {
                                    tr!("v3-note-select")
                                },
                                self.comments.selected.contains(&i),
                                cx,
                                move |s, _, _| {
                                    let selected = &mut s.comments.selected;
                                    if !selected.remove(&i) {
                                        selected.insert(i);
                                    }
                                },
                            ))
                            .child(btn(
                                &format!("jump-{i}"),
                                tr!("v3-show-note"),
                                false,
                                cx,
                                move |s, w, cx| {
                                    if w.has_marked_text(cx) {
                                        return;
                                    }
                                    let n = &s.comments.entries[i];
                                    let Some(range) = n.locate(&text(&s.source, cx)) else {
                                        s.status = tr!("v3-note-moved").into();
                                        return;
                                    };
                                    if n.page < s.pages && n.page != s.page {
                                        s.page = n.page;
                                        s.invalidate()
                                    }
                                    s.source.update(cx, |e, cx| e.set_selected_range(range, cx));
                                    s.settings = false;
                                    s.chatting = false;
                                    if !s.panes.paper() {
                                        s.panes = Panes::Both;
                                    }
                                },
                            ))
                            .child(btn(
                                &format!("cite-{i}"),
                                tr!("v3-cite-comment"),
                                true,
                                cx,
                                move |s, w, cx| {
                                    s.compose_request(&s.comments.entries[i].citation(), w, cx)
                                },
                            ))
                            .child(btn(
                                &format!("remove-{i}"),
                                tr!("v3-remove-note"),
                                false,
                                cx,
                                move |s, _, cx| {
                                    if let Err(err) = s.comments.change(Some(i), cx) {
                                        s.status = err.to_string()
                                    }
                                },
                            )),
                    ),
            );
        }
        scroll::Panel {
            id: format!("notes-{}", self.room_key()),
            body: list,
        }
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bulk_quotes_use_source_order_and_only_include_selected_notes() {
        let source = "one\ntwo private three";
        let mut notes = Comments::default();
        for range in [16..21, 8..15, 0..7] {
            let mut note = Note::from_range(source, range, 0).unwrap();
            note.body = format!("check {}", note.start);
            notes.entries.push(note);
        }
        assert!(notes.citations().is_empty());
        notes.selected.extend([0, 2]);
        assert_eq!(
            notes.citations(),
            "> one\n> two\ncheck 0\n\n> three\ncheck 16"
        );
    }
    #[test]
    fn keeps_device_notes_by_server_across_a_draft_rename() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = temp.path();
        let server = profile.join("peers/example");
        let mut notes = Comments::default();
        notes.bind(profile, &server, "draft", false);
        let old = notes.file.clone().unwrap();
        assert!(!old.starts_with(profile.join("peers")));
        fs::create_dir_all(old.parent().unwrap())?;
        fs::write(
            &old,
            serde_json::to_vec(&[Note::from_range("paper", 0..5, 0).unwrap()])?,
        )?;
        notes.bind(profile, &server, "paper.yu", true);
        assert!(!old.exists());
        assert_eq!(notes.entries.len(), 1);
        notes.bind(profile, &profile.join("peers/other"), "paper.yu", false);
        assert!(notes.entries.is_empty());
        let mut fresh = Comments::default();
        fresh.bind(profile, &server, "paper.yu", false);
        assert_eq!(fresh.entries[0].quote, "paper");
        Ok(())
    }
    #[test]
    fn anchor_follows_context_but_rejects_ambiguous_or_changed_text() {
        let text = "ここで語を読む。";
        let mut note = Note::from_range(text, 9..12, 1).unwrap();
        assert_eq!(note.locate(text), Some(9..12));
        assert_eq!(note.locate(&format!("前{text}")), Some(12..15));
        assert!(note.locate(&text.repeat(2)).is_none());
        assert!(note.locate(&text.replace('語', "文")).is_none());
        note.body = "Why?".into();
        assert_eq!(note.citation(), "> 語\nWhy?");
        assert!(Note::from_range(text, 8..12, 1).is_none())
    }
}
