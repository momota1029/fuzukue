//! Private annotations are stored per endpoint. A visit identifies an edition,
//! not a proof certificate. Only user-entered relationships are persisted.
use super::*;
use serde::{Deserialize, Serialize};
use std::fs;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Category {
    Note,
    Question,
    Reread,
    Answer,
    Proof,
    Correction,
    Speaker,
    Source,
    Pair,
    Premise,
    Solved,
    Explained,
}
impl Category {
    const VALUES: [Self; 12] = [
        Self::Note,
        Self::Question,
        Self::Reread,
        Self::Answer,
        Self::Proof,
        Self::Correction,
        Self::Speaker,
        Self::Source,
        Self::Pair,
        Self::Premise,
        Self::Solved,
        Self::Explained,
    ];
    fn title(self) -> &'static str {
        match self {
            Self::Note => tr!("nav-journal"),
            Self::Question => tr!("nav-question"),
            Self::Reread => tr!("nav-review"),
            Self::Answer => tr!("nav-response"),
            Self::Proof => tr!("nav-reconstruct"),
            Self::Correction => tr!("nav-correction"),
            Self::Speaker => tr!("nav-speaker"),
            Self::Source => tr!("nav-original"),
            Self::Pair => tr!("nav-pair"),
            Self::Premise => tr!("nav-premise"),
            Self::Solved => tr!("nav-solved"),
            Self::Explained => tr!("nav-explained"),
        }
    }
    fn linked(self) -> bool {
        matches!(self, Self::Pair | Self::Premise)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct LinkedFile {
    file: String,
    app: String,
    revision: String,
    offset: usize,
    kind: Kind,
    title: String,
}
impl LinkedFile {
    fn address(e: &External) -> Self {
        Self {
            file: e.file.clone(),
            app: e.app.clone(),
            revision: e.revision.to_string(),
            offset: e.offset,
            kind: e.kind,
            title: short(&e.title, 76),
        }
    }
    fn destination(&self) -> Destination {
        // The same revision check as a search hit is required before jumping.
        Destination::External(External {
            file: self.file.clone(),
            app: self.app.clone(),
            revision: Arc::new(self.revision.clone()),
            offset: self.offset,
            kind: self.kind,
            title: self.title.clone(),
            context: String::new(),
            search: String::new(),
        })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    at: Visit,
    other: Option<Visit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    linked_file: Option<LinkedFile>,
    category: Category,
    memo: String,
    selection: String,
}
#[derive(Default)]
pub(super) struct Journal {
    path: Option<PathBuf>,
    entries: Vec<Entry>,
    revision: String,
    draft: Option<(Entry, Input, Option<usize>)>,
    error: Option<String>,
    filter: Option<Category>,
    all: bool,
    page: usize,
}
fn read(path: &std::path::Path) -> Result<Vec<u8>> {
    match fs::read(path) {
        Ok(data) => Ok(data),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(b"[]".to_vec()),
        Err(e) => Err(e.into()),
    }
}
impl Journal {
    pub(super) fn clear_document(&mut self) {
        self.draft = None;
        self.page = 0;
        self.filter = None;
        self.all = false;
    }
    pub(super) fn open(path: PathBuf) -> Self {
        let load = || -> Result<_> {
            let bytes = read(&path)?;
            Ok((serde_json::from_slice::<Vec<Entry>>(&bytes)?, stamp(bytes)))
        };
        match load() {
            Ok((entries, revision)) => Self {
                path: Some(path),
                entries,
                revision,
                ..Default::default()
            },
            Err(e) => Self {
                error: Some(e.to_string()),
                ..Default::default()
            },
        }
    }
    fn save(&mut self, entry: Entry, replace: Option<usize>) -> Result<()> {
        let path = self.path.as_ref().context(tr!("v3-await-peer"))?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        lock.try_lock()?;
        if stamp(read(path)?) != self.revision {
            bail!(tr!("v3-comments-updated"));
        }
        let mut entries = self.entries.clone();
        if let Some(i) = replace {
            if i >= entries.len() {
                bail!(tr!("nav-stale"));
            }
            entries.remove(i);
        }
        entries.insert(0, entry);
        let bytes = serde_json::to_vec(&entries)?;
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        std::io::Write::write_all(&mut tmp, &bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        self.entries = entries;
        self.revision = stamp(bytes);
        self.draft = None;
        self.page = 0;
        self.filter = None;
        Ok(())
    }
}
impl Desk {
    pub(super) fn registered_offsets(&self, other: &External) -> Vec<(usize, usize)> {
        let mut pairs = std::collections::BTreeMap::<usize, HashSet<usize>>::new();
        for e in self.navigator.journal.entries.iter().filter(|e| {
            e.category == Category::Pair
                && e.at.file == self.file
                && e.at.revision == self.navigator.index.revision
        }) {
            let Some(f) = &e.linked_file else { continue };
            if f.file == other.file && f.revision == *other.revision {
                if let [i] = self.navigator.index.resolve(&e.at).as_slice() {
                    pairs
                        .entry(self.navigator.index.paragraph(*i))
                        .or_default()
                        .insert(f.offset);
                }
            }
        }
        pairs
            .into_iter()
            .filter(|(_, offsets)| offsets.len() == 1)
            .map(|(k, v)| (k, *v.iter().next().unwrap()))
            .take(128)
            .collect()
    }
    pub(crate) fn reading_pending(&self, cx: &Cx) -> bool {
        self.navigator
            .journal
            .draft
            .as_ref()
            .is_some_and(|(entry, field, _)| text(field, cx) != entry.memo)
    }
    fn begin_entry(&mut self, category: Category, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx)
            || self.paper.read(cx).composing()
            || !self.nav_live(cx)
            || self.navigator.journal.draft.is_some()
        {
            return;
        }
        let Some(i) = self.nav_here(cx) else {
            return;
        };
        let at = self.nav_visit(i, cx);
        let linked_file = if category.linked() {
            self.note_external().map(LinkedFile::address)
        } else {
            None
        };
        let other = if category.linked() && linked_file.is_none() {
            let Some(v) = self.note_reference().filter(|v| !v.same(&at)) else {
                self.status = tr!("nav-pair-help").into();
                return;
            };
            Some(v)
        } else {
            None
        };
        let selection = self
            .paper
            .read(cx)
            .selected_text(cx)
            .and_then(|r| {
                self.source
                    .read(cx)
                    .text()
                    .to_string()
                    .get(r)
                    .map(|s| short(s, 800))
            })
            .unwrap_or_default();
        let memo = String::new();
        let editor = input(w, cx, "");
        self.navigator.journal.draft = Some((
            Entry {
                at,
                other,
                linked_file,
                category,
                memo,
                selection,
            },
            editor.clone(),
            None,
        ));
        w.focus(&editor.read(cx).focus_handle(cx), cx);
    }
    pub(crate) fn journal_panel(&self, cx: &Cx) -> AnyElement {
        let journal = &self.navigator.journal;
        let mut list = v_flex()
            .size_full()
            .min_h_0()
            .id("reading-journal")
            .overflow_y_scroll()
            .p_2()
            .gap_2();
        if let Some(err) = &journal.error {
            return list.child(label(err.clone())).into_any_element();
        }
        let here = self.nav_here(cx);
        if let Some((entry, field, _)) = &journal.draft {
            list = list.child(label(format!(
                "{} · {}",
                entry.category.title(),
                short(entry.at.safe_name(), 30)
            )));
            if let Some(other) = &entry.other {
                list = list.child(label(format!("→ {}", short(other.safe_name(), 32))));
            }
            if let Some(f) = &entry.linked_file {
                list = list.child(label(format!(
                    "→ {} · {}",
                    fuzukue_v3::leaf(&f.file),
                    short(&f.title, 32)
                )));
            }
            if !entry.selection.is_empty() {
                list = list.child(div().text_sm().child(short(&entry.selection, 180)));
            }
            if entry.category == Category::Source {
                list = list.child(label(tr!("nav-source-help")).whitespace_normal());
            }
            return list
                .child(
                    div().flex_none().h(px(160.)).child(
                        Editor::new(field)
                            .w_full()
                            .h_full()
                            .aria_label(entry.category.title()),
                    ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .child(btn("reading-save", tr!("v3-save"), true, cx, |s, w, cx| {
                            if w.has_marked_text(cx) {
                                return;
                            }
                            let journal = &mut s.navigator.journal;
                            if let Some((mut entry, editor, index)) = journal.draft.clone() {
                                entry.memo = text(&editor, cx);
                                if let Err(err) = journal.save(entry, index) {
                                    s.status = err.to_string();
                                }
                            }
                        }))
                        .child(btn(
                            "reading-cancel",
                            tr!("v3-dismiss"),
                            false,
                            cx,
                            |s, w, cx| {
                                if !w.has_marked_text(cx) {
                                    s.navigator.journal.draft = None;
                                }
                            },
                        )),
                )
                .into_any_element();
        }
        if let Some(i) = here {
            list = list.child(label(short(
                &self.navigator.index.rows[i].safe_caption(),
                40,
            )));
            let mut actions = h_flex().flex_none().flex_wrap();
            for (n, category) in Category::VALUES.into_iter().enumerate() {
                if matches!(
                    category,
                    Category::Note | Category::Question | Category::Correction
                ) {
                    continue;
                }
                actions = actions.child(btn(
                    &format!("note-{n}"),
                    category.title(),
                    false,
                    cx,
                    move |s, w, cx| s.begin_entry(category, w, cx),
                ));
            }
            list = list.child(actions);
        }
        let mut filters = h_flex().flex_none().flex_wrap().child(btn(
            "all-notes",
            tr!("nav-all-files"),
            journal.all,
            cx,
            |s, _, _| {
                let j = &mut s.navigator.journal;
                j.all ^= true;
                j.page = 0;
            },
        ));
        for (n, category) in Category::VALUES
            .into_iter()
            .enumerate()
            .filter(|(_, c)| journal.entries.iter().any(|e| e.category == *c))
        {
            filters = filters.child(btn(
                &format!("filter-notes-{n}"),
                category.title(),
                journal.filter == Some(category),
                cx,
                move |s, _, _| {
                    let j = &mut s.navigator.journal;
                    j.filter = (j.filter != Some(category)).then_some(category);
                    j.page = 0;
                },
            ));
        }
        list = list.child(line()).child(filters);
        let entries: Vec<_> = journal
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                (journal.all
                    || e.at.file == self.file
                    || e.other.as_ref().is_some_and(|v| v.file == self.file)
                    || e.linked_file.as_ref().is_some_and(|v| v.file == self.file))
                    && journal.filter.is_none_or(|c| c == e.category)
            })
            .collect();
        let start = journal.page.min(entries.len().saturating_sub(1) / 12) * 12;
        let mut pages = h_flex().flex_none();
        if start > 0 {
            pages = pages.child(btn("prev-notes", "‹", false, cx, move |s, _, _| {
                s.navigator.journal.page = start / 12 - 1
            }));
        }
        if entries.len() > start + 12 {
            pages = pages.child(btn("next-notes", "›", false, cx, move |s, _, _| {
                s.navigator.journal.page = start / 12 + 1
            }));
        }
        list = list.child(pages);
        for (n, e) in entries.into_iter().skip(start).take(12) {
            let mut row = v_flex().flex_none().gap_1().child(label(format!(
                "{} · {} · {}",
                e.category.title(),
                e.at.app,
                e.at.when()
            )));
            for (k, v) in std::iter::once(&e.at).chain(e.other.iter()).enumerate() {
                let mut dest = v.clone();
                if dest.file == self.file {
                    dest.app = self.tab_app().into();
                }
                let changed = v.file == self.file && v.revision != self.navigator.index.revision;
                let caption = format!(
                    "{}{} · {}",
                    if k == 0 { "" } else { "→ " },
                    fuzukue_v3::leaf(&v.file),
                    short(v.safe_name(), 24)
                );
                row = row.child(
                    div()
                        .id(("journal-address", 2 * n + k))
                        .text_sm()
                        .text_color(rgb(GREEN))
                        .cursor_pointer()
                        .child(caption)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.nav_open(Destination::Saved(dest.clone()), w, cx)
                        })),
                );
                if changed {
                    row = row.child(label(tr!("nav-recheck")));
                    if let [i] = self.navigator.index.resolve(v).as_slice() {
                        let i = *i;
                        let current = &self.navigator.index.rows[i];
                        if !current.concealed()
                            && v.safe_name() == v.title
                            && !v.context.is_empty()
                            && short(&current.body, 120) != v.context
                        {
                            row = row
                                .child(label(tr!("nav-earlier-excerpt")))
                                .child(div().text_sm().child(v.context.clone()))
                                .child(label(tr!("nav-current-excerpt")))
                                .child(div().text_sm().child(short(&current.body, 120)));
                        }
                        let count = self.navigator.index.uses(i).count();
                        if count > 0 {
                            let edition = self.navigator.index.clone();
                            row = row.child(btn(
                                &format!("impact-{n}-{k}"),
                                format!("{} {count}", tr!("nav-uses")),
                                false,
                                cx,
                                move |s, w, cx| {
                                    if Arc::ptr_eq(&edition, &s.navigator.index) {
                                        s.show_uses(i, w, cx);
                                    }
                                },
                            ));
                        }
                    }
                }
            }
            if let Some(f) = &e.linked_file {
                let target = f.destination();
                let name = format!("→ {} · {}", fuzukue_v3::leaf(&f.file), short(&f.title, 32));
                row = row.child(
                    div()
                        .id(("record-file", n))
                        .text_sm()
                        .text_color(rgb(GREEN))
                        .cursor_pointer()
                        .child(name)
                        .on_click(
                            cx.listener(move |s, _, w, cx| s.nav_open(target.clone(), w, cx)),
                        ),
                );
                // The index revision starts with the source stamp and appends
                // a layout stamp. Avoid hashing a whole manuscript per frame.
                if f.file == self.file
                    && (!self.nav_live(cx)
                        || !self.navigator.index.revision.starts_with(&f.revision))
                {
                    row = row.child(label(tr!("nav-recheck")));
                }
            }
            if e.at.file == self.file && !e.memo.trim().is_empty() {
                let content = e.memo.clone();
                let addr = e.at.clone();
                row = row.child(btn(
                    &format!("comment-record-{n}"),
                    tr!("nav-as-comment"),
                    false,
                    cx,
                    move |s, w, cx| {
                        if s.file != addr.file || !s.nav_live(cx) {
                            return;
                        }
                        let idx = &s.navigator.index;
                        let context = match idx.resolve(&addr).as_slice() {
                            [i] if addr.revision == idx.revision && !idx.hidden.contains(i) => {
                                let k = idx.paragraph(*i);
                                let r = &idx.rows[k];
                                Some((
                                    idx.topic(k),
                                    r.key().into(),
                                    r.body.to_string(),
                                    r.site.page,
                                ))
                            }
                            _ => None,
                        };
                        s.comment_record(context, content.clone(), w, cx);
                    },
                ));
            }
            let note = short(&e.memo, 240);
            if !matches!(e.category, Category::Answer | Category::Proof)
                && e.at.safe_name() == e.at.title
            {
                row = row.child(div().text_sm().child(note));
            }
            row = row.child(btn(
                &format!("read-note-{n}"),
                tr!("nav-show"),
                false,
                cx,
                move |s, w, cx| {
                    if w.has_marked_text(cx) {
                        return;
                    }
                    let journal = &mut s.navigator.journal;
                    if let Some(note) = journal.entries.get(n).cloned() {
                        let field = input(w, cx, &note.memo);
                        journal.draft = Some((note, field, Some(n)));
                    }
                },
            ));
            list = list.child(row).child(line());
        }
        list.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_notes_survive_restart_and_reject_stale_writers() -> Result<()> {
        let home = tempfile::tempdir()?;
        let path = home.path().join("notes.json");
        let mut first = Journal::open(path.clone());
        let mut stale = Journal::open(path.clone());
        let part = serde_json::from_value(serde_json::json!({"targets":[{
            "id":1,"level":1,"sites":[{"page":0,"top":10,"bottom":30,"left":20,"right":65}],
            "labels":["one"],"title":"First","uses":[],"contents":[]
        }]}))?;
        let idx = Index::new(vec![part], "a".into(), 1, 200., 250.);
        let at = Visit::new(&idx, 0, "demo.yu", "reader", None);
        let mut entry = Entry {
            at,
            other: None,
            linked_file: None,
            category: Category::Answer,
            memo: "a\nb".into(),
            selection: "line".into(),
        };
        first.save(entry.clone(), None)?;
        entry.memo = "revised".into();
        assert!(stale.save(entry.clone(), None).is_err());
        assert_eq!(Journal::open(path.clone()).entries[0].memo, "a\nb");
        let original = External {
            file: "other.yu".into(),
            app: "reader".into(),
            revision: Arc::new("rev".into()),
            offset: 28,
            kind: Kind::Heading,
            title: "Source".into(),
            context: "unrelated".into(),
            search: "private".into(),
        };
        entry.linked_file = Some(LinkedFile::address(&original));
        first.save(entry, Some(0))?;
        let current = Journal::open(path.clone());
        assert_eq!(current.entries.len(), 1);
        let Destination::External(saved) = current.entries[0]
            .linked_file
            .as_ref()
            .unwrap()
            .destination()
        else {
            panic!()
        };
        assert_eq!(saved.file, "other.yu");
        assert_eq!(saved.offset, 28);
        assert_eq!(*saved.revision, "rev");
        assert!(saved.context.is_empty() && saved.search.is_empty());
        assert_eq!(current.entries[0].memo, "revised");
        fs::write(&path, b"broken")?;
        assert!(Journal::open(path).error.is_some());
        Ok(())
    }
}
