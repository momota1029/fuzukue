//! Local annotations. Only explicit sends use the normal, permission-checked
//! chat pipeline. A citation or a saved draft is never a request.
use super::*;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, ops::Range};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PdfFragment {
    page: u32,
    start: u32,
    length: u32,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PdfLocation {
    version: u8,
    page: u32,
    name: String,
    sha256: String,
    printed: String,
    spans: Vec<PdfFragment>,
}
impl PdfLocation {
    fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 16384 {
            return None;
        }
        let p: Self = serde_json::from_str(raw).ok()?;
        (p.version == 1
            && p.page > 0
            && p.name.len() <= 512
            && p.name.to_ascii_lowercase().ends_with(".pdf")
            && !p.name.contains(['/', '\\'])
            && p.printed.len() <= 64
            && !p
                .name
                .chars()
                .chain(p.printed.chars())
                .any(char::is_control)
            && p.sha256.len() == 64
            && p.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            && p.spans.len() <= 128
            && p.spans.first().is_none_or(|s| s.page == p.page)
            && p.spans.iter().all(|s| {
                s.page >= p.page && s.length > 0 && s.start.checked_add(s.length).is_some()
            }))
        .then_some(p)
    }
    fn caption(&self) -> String {
        let label = if self.printed.is_empty() {
            String::new()
        } else {
            format!(" ({})", self.printed)
        };
        format!(
            "{} · PDF p.{}{} · {:.12}",
            self.name, self.page, label, self.sha256
        )
    }
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Note {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pdf: Option<PdfLocation>,
    #[serde(default)]
    identity: String,
    #[serde(default)]
    resolved: bool,
    #[serde(default)]
    turn: String,
    #[serde(default)]
    heading: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    scope: String,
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
            pdf: None,
            identity: format!("{:032x}", rand::random::<u128>()),
            resolved: false,
            turn: String::new(),
            heading: String::new(),
            label: String::new(),
            scope: String::new(),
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
        self.locate_at(source, &stamp(source))
    }
    fn locate_at(&self, source: &str, revision: &str) -> Option<Range<usize>> {
        if !self.scope.is_empty() || self.quote.is_empty() {
            return None;
        }
        let start = if revision == self.edition {
            self.start
        } else {
            let context = format!("{}{}{}", self.before, self.quote, self.after);
            if !source.contains(&context) && self.quote.chars().count() >= 8 {
                let at = source.find(&self.quote)?;
                return (source.rfind(&self.quote)? == at).then_some(at..at + self.quote.len());
            }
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
    filter: u8,
    here: bool,
    page: usize,
    action: usize,
    expanded: bool,
    answer: Option<usize>,
    target: Option<Note>,
    room_targets: HashMap<usize, Note>,
    search: Option<Input>,
    requests: std::collections::HashMap<String, Vec<Note>>,
    draft_stamp: String,
    last_check: Option<Instant>,
    marks_dirty: bool,
    file: Option<PathBuf>,
    entries: Vec<Note>,
    selected: BTreeSet<usize>,
    editing: Option<(Note, Input)>,
    error: Option<String>,
}
impl Comments {
    #[cfg(test)]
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
        self.marks_dirty = true;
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
                bail!(tr!("nav-no-text"));
            }
            note.identity = format!("{:032x}", rand::random::<u128>());
            notes.insert(0, note);
        }
        self.store(notes)?;
        if remove.is_none() {
            self.editing = None;
            self.drop_draft();
            self.search = None;
            self.filter = 0;
            self.here = false;
        }
        self.answer = None;
        self.page = 0;
        self.selected = self
            .selected
            .iter()
            .filter_map(|&i| match remove {
                None => Some(i + 1),
                Some(j) if i == j => None,
                Some(j) => Some(i - usize::from(i > j)),
            })
            .collect();
        Ok(())
    }
    fn store(&mut self, notes: Vec<Note>) -> Result<()> {
        let file = self.file.as_ref().context(tr!("v3-await-peer"))?;
        let dir = file.parent().unwrap();
        fs::create_dir_all(dir)?;
        let _lock = lock(file)?;
        let disk = Self::read(file)?;
        if self.entries != disk {
            self.entries = disk;
            self.answer = None;
            self.selected.clear();
            bail!(tr!("v3-comments-updated"));
        }
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut tmp, &notes)?;
        tmp.persist(file)?;
        self.error = None;
        self.entries = notes;
        self.marks_dirty = true;
        Ok(())
    }
    fn drop_draft(&mut self) {
        if let Some(path) = self.file.as_ref().map(|p| p.with_extension("draft")) {
            if let Ok(_guard) = lock(&path) {
                if let Ok(data) = fs::read(&path) {
                    if stamp(&data) == self.draft_stamp {
                        let _ = fs::remove_file(path);
                    }
                }
            }
        }
        self.draft_stamp.clear();
    }
    fn import(&mut self, old: &std::path::Path) -> Result<()> {
        if !old.is_file() {
            return Ok(());
        }
        let Some(file) = &self.file else {
            return Ok(());
        };
        let flag = old.with_extension("imported");
        if flag.exists() || old == file {
            return Ok(());
        }
        let mut notes = self.entries.clone();
        for note in Self::read(old)? {
            if !notes.contains(&note) {
                notes.push(note)
            }
        }
        self.store(notes)?;
        fs::write(flag, b"1")?;
        Ok(())
    }
    pub(crate) fn bind_document(
        &mut self,
        profile: &std::path::Path,
        home: &std::path::Path,
        file: &str,
        legacy: &str,
        naming: bool,
    ) {
        self.bind(profile, home, &format!("document\0{file}"), naming);
        if self.error.is_none() {
            if let Some(p) = self.file.clone() {
                let old = p.with_file_name(format!("{}.json", stamp(legacy)));
                if let Err(e) = self.import(&old) {
                    self.error = Some(e.to_string())
                }
            }
        }
    }
    pub(crate) fn rekey(&mut self, old: &str, new: &str) {
        if let Some(v) = self.requests.remove(old) {
            self.requests.insert(new.into(), v);
        }
    }
    pub(crate) fn accepted(&mut self, request: &str, turn: &str) -> bool {
        let Some(sent) = self.requests.remove(request) else {
            return false;
        };
        let mut entries = self.entries.clone();
        for note in entries.iter_mut().filter(|n| sent.contains(n)) {
            note.turn = turn.to_owned()
        }
        if let Err(err) = self.store(entries) {
            self.error = Some(err.to_string())
        }
        true
    }
    pub(crate) fn switch_target(&mut self, old: usize, new: usize) {
        if let Some(note) = self.target.take() {
            self.room_targets.insert(old, note);
        }
        self.target = self.room_targets.remove(&new);
    }
    pub(crate) fn pending(&self, cx: &gpui_kit::App) -> bool {
        self.editing
            .as_ref()
            .is_some_and(|(_, e)| !e.read(cx).text().to_string().trim().is_empty())
    }
}

fn lock(file: &std::path::Path) -> Result<fs::File> {
    let mut name = file.as_os_str().to_owned();
    name.push(".lock");
    let h = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(name)?;
    h.try_lock()
        .map_err(|_| anyhow::anyhow!(tr!("v3-comments-updated")))?;
    Ok(h)
}

fn actions() -> [(&'static str, &'static str, bool); 9] {
    [
        (tr!("nav-comment-action"), "", false),
        (tr!("nav-question-only"), tr!("nav-ask-only"), true),
        (tr!("nav-explanation"), tr!("nav-explain"), true),
        (tr!("nav-suggestion"), tr!("nav-suggest-only"), true),
        (tr!("nav-edit-item"), tr!("nav-revise"), false),
        (tr!("nav-inspection"), tr!("nav-audit"), true),
        (tr!("nav-comparison"), tr!("nav-compare"), true),
        (tr!("nav-one-slide"), tr!("nav-to-slide"), false),
        (tr!("nav-hint-item"), tr!("nav-hint-only"), true),
    ]
}

impl Desk {
    pub(crate) fn refresh_comments(&mut self, w: &mut Window, cx: &mut Cx) {
        if std::mem::take(&mut self.comments.marks_dirty) {
            self.nav_configure(cx)
        }
        let c = &mut self.comments;
        if c.last_check
            .is_some_and(|t| t.elapsed() < Duration::from_millis(800))
            || w.has_marked_text(cx)
        {
            return;
        }
        let Some(file) = c.file.clone() else { return };
        c.last_check = Some(Instant::now());
        if let Ok(entries) = Comments::read(&file) {
            if c.entries != entries {
                c.entries = entries;
                c.marks_dirty = true;
                c.answer = None;
                c.selected.clear();
                cx.notify();
            }
        }
        let path = file.with_extension("draft");
        if let Some((n, e)) = &c.editing {
            let mut n = n.clone();
            n.body = text(e, cx);
            if n.body.is_empty() && c.draft_stamp.is_empty() {
                return;
            }
            let save = || -> Result<String> {
                let bytes = serde_json::to_vec(&n)?;
                let digest = stamp(&bytes);
                if digest == c.draft_stamp {
                    return Ok(digest);
                }
                let dir = path.parent().unwrap();
                fs::create_dir_all(dir)?;
                let _lock = lock(&path)?;
                if fs::read(&path).map(|b| stamp(b)).unwrap_or_default() != c.draft_stamp {
                    bail!(tr!("v3-comments-updated"))
                }
                let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
                std::io::Write::write_all(&mut tmp, &bytes)?;
                tmp.persist(&path)?;
                Ok(digest)
            };
            match save() {
                Ok(hash) => c.draft_stamp = hash,
                Err(e) => c.error = Some(e.to_string()),
            }
        } else if let Ok(bytes) = fs::read(&path) {
            if let Ok(n) = serde_json::from_slice::<Note>(&bytes) {
                c.draft_stamp = stamp(bytes);
                let editor = input(w, cx, &n.body);
                c.editing = Some((n, editor));
                cx.notify();
            }
        }
    }
    fn annotation(&self, selection: bool, cx: &Cx) -> Option<Note> {
        let source = text(&self.source, cx);
        let (heading, label, body, page) = self.comment_context(cx);
        let range = self.paper.read(cx).selected_text(cx).or_else(|| {
            let r = self.source.read(cx).selected_range();
            (self.panes.code() && !r.is_empty()).then_some(r)
        });
        let mut note = if let Some(r) = range {
            Note::from_range(&source, r, page)?
        } else {
            if selection {
                return None;
            }
            if body.is_empty() || body.len() > 8192 {
                return None;
            }
            Note {
                pdf: None,
                identity: format!("{:032x}", rand::random::<u128>()),
                scope: "paragraph".into(),
                quote: body,
                start: 0,
                body: String::new(),
                page,
                edition: stamp(&source),
                before: String::new(),
                after: String::new(),
                resolved: false,
                turn: String::new(),
                heading: String::new(),
                label: String::new(),
            }
        };
        note.heading = heading;
        note.label = label;
        Some(note)
    }
    fn selected_notes(&self, ids: &[usize], cx: &Cx) -> Result<Vec<Note>> {
        let src = text(&self.source, cx);
        let mut list = vec![];
        let hash = stamp(&src);
        for &i in ids {
            let n = self
                .comments
                .entries
                .get(i)
                .context(tr!("v3-comments-updated"))?;
            if let Some(p) = &n.pdf {
                if !self.materials.read(cx).pdf_matches(&p.name, &p.sha256) {
                    bail!(tr!("nav-pdf-check"))
                }
            }
            let pos = if n.scope.is_empty() {
                n.locate_at(&src, &hash)
                    .context(tr!("v3-note-moved"))?
                    .start
            } else if n.scope == "document" {
                0
            } else {
                self.comment_site(&n.label, &n.quote, cx)
                    .context(tr!("v3-note-moved"))?
                    .page
            };
            let key = match n.scope.as_str() {
                "document" => (0, 0, 0),
                "paragraph" => (1, pos, 0),
                _ => (1, n.page, pos),
            };
            list.push((key, n.clone()));
        }
        list.sort_by_key(|(key, _)| *key);
        Ok(list.into_iter().map(|(_, n)| n).collect())
    }
    fn note_text(&self, notes: &[Note]) -> String {
        notes
            .iter()
            .map(|n| {
                let loc = if n.label.is_empty() {
                    n.heading.clone()
                } else {
                    format!("{} [{}]", n.heading, n.label)
                };
                let pdf = n
                    .pdf
                    .as_ref()
                    .map(|p| {
                        format!(
                            "\n{}\nPDFKit UTF-16: {}",
                            p.caption(),
                            p.spans
                                .iter()
                                .map(|s| format!("p.{} {}+{}", s.page, s.start, s.length))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    })
                    .unwrap_or_default();
                format!(
                    "{} · {}{pdf}\n{}",
                    fuzukue_v3::leaf(&self.file),
                    loc,
                    n.citation()
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
    pub(crate) fn attach_selection(&mut self, w: &mut Window, cx: &mut Cx) {
        let target = self.annotation(true, cx);
        if target.is_none()
            && (self.paper.read(cx).selected_text(cx).is_some()
                || (self.panes.code() && !self.source.read(cx).selected_range().is_empty()))
        {
            self.status = tr!("v3-quote-too-long").into();
            return;
        }
        self.comments.target = target;
        self.chatting = true;
        w.focus(&self.prompt.read(cx).focus_handle(cx), cx);
        cx.notify();
    }
    pub(crate) fn target_chip(&self, cx: &Cx) -> Option<AnyElement> {
        let n = self.comments.target.as_ref()?;
        Some(btn(
            "remove-target",
            format!(
                "{} · {}  ×",
                crate::waypoints::short(&n.heading, 22),
                crate::waypoints::short(&n.quote, 20)
            ),
            true,
            cx,
            |s, _, _| s.comments.target = None,
        ))
    }
    pub(crate) fn targeted_message(&self, body: &str, cx: &Cx) -> Result<String> {
        let Some(n) = self.comments.target.as_ref() else {
            return Ok(body.into());
        };
        if n.locate(&text(&self.source, cx)).is_none() {
            bail!(tr!("v3-note-moved"))
        }
        let message = format!("{}\n{}", self.note_text(std::slice::from_ref(n)), body);
        if message.len() > 16384 {
            bail!(tr!("v3-quote-too-long"))
        }
        Ok(message)
    }
    pub(crate) fn clear_targeted(&mut self, message: &str, w: &mut Window, cx: &mut Cx) {
        if !w.has_marked_text(cx)
            && self
                .targeted_message(&self.prompt.read(cx).text().to_string(), cx)
                .as_deref()
                .ok()
                == Some(message)
        {
            self.comments.target = None;
            self.prompt.update(cx, |e, cx| e.set_value("", w, cx));
        }
    }
    fn send_button(&self, key: &str, ids: Vec<usize>, save: bool, cx: &Cx) -> AnyElement {
        let room = self.room_key();
        let turn = self.supplement_target().map(str::to_owned);
        let original: Vec<_> = ids
            .iter()
            .filter_map(|&i| self.comments.entries.get(i).cloned())
            .collect();
        let action = self.comments.action;
        btn(
            key,
            if turn.is_some() {
                tr!("nav-add-steer")
            } else {
                tr!("nav-discuss")
            },
            true,
            cx,
            move |s, w, cx| {
                s.submit_annotations(&room, turn.as_deref(), &original, &ids, save, action, w, cx)
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn submit_annotations(
        &mut self,
        room: &str,
        turn: Option<&str>,
        original: &[Note],
        ids: &[usize],
        save: bool,
        action: usize,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let s = self;
        if w.has_marked_text(cx) || s.paper.read(cx).composing() || s.room_key() != room {
            return;
        }
        if s.supplement_target() != turn {
            s.status = tr!("v3-steer-finished").into();
            return;
        }
        if save {
            if !s.comments.pending(cx) {
                s.status = tr!("nav-no-text").into();
                return;
            }
            if let Err(err) = s.comments.change(None, cx) {
                s.status = err.to_string();
                return;
            }
        } else if !ids
            .iter()
            .filter_map(|&i| s.comments.entries.get(i))
            .eq(original.iter())
        {
            s.status = tr!("v3-comments-updated").into();
            return;
        }
        let notes = match s.selected_notes(if save { &[0] } else { ids }, cx) {
            Ok(notes) if !notes.is_empty() => notes,
            Err(e) => {
                s.status = e.to_string();
                return;
            }
            _ => return,
        };
        let (_, prefix, readonly) = actions()[action];
        let message = format!("{prefix}\n{}", s.note_text(&notes));
        if message.len() > 16384 {
            s.status = tr!("v3-quote-too-long").into();
            return;
        }
        if !s.uploads.pending(room).is_empty()
            || s.uploads.loading(room)
            || s.materials.read(cx).count() > 0
            || s.references.get(room).is_some_and(|v| !v.is_empty())
        {
            s.status = tr!("nav-send-blocked").into();
            return;
        }
        if turn.is_some() && (readonly || !s.accepts_supplement() || s.supplement_sending()) {
            s.status = tr!("v3-steer-unavailable").into();
            return;
        }
        if s.dirty(cx) {
            s.status = tr!("nav-save-before-comment").into();
            return;
        }
        if !s.online || !s.conflicts.is_empty() || s.busy() || s.review.is_some() || s.special() {
            s.status = tr!("v3-waiting").into();
            return;
        }
        let key = format!("{:032x}", rand::random::<u128>());
        s.comments.requests.insert(key.clone(), notes);
        s.dispatch_message(message, Some(key.clone()), readonly, w, cx);
        if !s.comment_queued(&key) {
            s.comments.requests.remove(&key);
        } else {
            s.comments.action = 0;
            s.chatting = true;
        }
    }

    // Exercise the actual queue with a temporary profile. Consume Ask here,
    // before any network worker has an opportunity to process it.
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn check_comment_workflow(&mut self, w: &mut Window, cx: &mut Cx) {
        let room = self.room_key();
        let home = self.config.profile.join("peers/example");
        self.comments
            .bind_document(&self.config.profile, &home, &self.file, &room, false);
        let source = text(&self.source, cx);
        let mut spans = source.char_indices().filter(|(_, c)| !c.is_whitespace());
        let (a, t) = spans.next().unwrap();
        let (b, u) = spans.next().unwrap();
        self.previous = Some(false);
        self.prompt
            .update(cx, |p, cx| p.set_value("Unrelated draft", w, cx));
        for (r, body) in [(a..a + t.len_utf8(), "one"), (b..b + u.len_utf8(), "two")] {
            self.comments.editing =
                Some((Note::from_range(&source, r, 0).unwrap(), input(w, cx, body)));
            self.comments.last_check = None;
            self.refresh_comments(w, cx);
            assert!(self
                .comments
                .file
                .as_ref()
                .unwrap()
                .with_extension("draft")
                .exists());
            self.comments.change(None, cx).unwrap();
            assert!(self.pending.is_none());
        }
        let mut again = Comments::default();
        again.bind_document(&self.config.profile, &home, &self.file, "other-app", false);
        assert!(self.comments.entries == again.entries);
        let snapshot = again.entries.clone();
        self.submit_annotations(&room, None, &snapshot, &[0, 1], false, 1, w, cx);
        let Some(sync::Operation::Ask {
            message,
            permission,
            id,
            attachments,
            selected,
            ..
        }) = self.pending.take()
        else {
            panic!("not queued: {}", self.status)
        };
        assert!(message.find("one").unwrap() < message.find("two").unwrap());
        assert!(!message.contains("Unrelated draft"));
        assert!(attachments.is_empty() && selected.is_empty());
        assert!(matches!(permission, Some(fuzukue_v3::PermissionMode::Plan)));
        assert_eq!(self.prompt.read(cx).text().to_string(), "Unrelated draft");
        assert!(!self.comments.accepted("unrelated", "other"));
        assert!(self.comments.accepted(&id, "answer"));
        assert!(self
            .comments
            .entries
            .iter()
            .all(|n| n.turn == "answer" && !n.resolved));
        assert!(again.store(vec![]).is_err());
        assert_eq!(again.entries.len(), 2);
        self.submit_annotations(&room, None, &snapshot, &[0, 1], false, 1, w, cx);
        assert!(self.pending.is_none());
    }

    pub(super) fn start_note(&mut self, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) {
            return;
        }
        self.open_comments(cx);
        if !self.comments.pending(cx) {
            let Some(note) = self.annotation(false, cx) else {
                self.status = tr!("v3-select-note").into();
                return;
            };
            self.comments.editing = Some((note, input(w, cx, "")));
        }
        if let Some((_, e)) = &self.comments.editing {
            w.focus(&e.read(cx).focus_handle(cx), cx);
        }
    }
    pub(crate) fn reuse_reply(&mut self, id: String, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) {
            return;
        }
        let Some(turn) = self.chat.iter().find(|t| t.id == id && !t.phase.active()) else {
            return;
        };
        let reply = turn.reply.clone();
        if is_dialogue(&self.file) {
            self.compose_request(&format!("> {}\n", reply.replace('\n', "\n> ")), w, cx);
            return;
        }
        let mut origins = self.comments.entries.iter().filter(|n| n.turn == id);
        let origin = origins.next().cloned().filter(|_| origins.next().is_none());
        self.draft_comment(origin, reply, w, cx);
    }
    pub(crate) fn comment_record(
        &mut self,
        at: Option<(String, String, String, usize)>,
        body: String,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let origin = at.and_then(|(heading, label, quote, page)| {
            if quote.trim().is_empty() || quote.len() > 8192 {
                return None;
            }
            let mut note = Note::from_range(&quote, 0..quote.len(), page)?;
            note.scope = "paragraph".into();
            note.heading = heading;
            note.label = label;
            Some(note)
        });
        self.draft_comment(origin, body, w, cx);
    }
    fn draft_comment(&mut self, origin: Option<Note>, body: String, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) {
            return;
        }
        self.open_comments(cx);
        if self.comments.pending(cx) {
            self.status = tr!("v3-save-note").into();
            return;
        }
        let mut note = origin.unwrap_or_else(|| {
            let mut n = Note::from_range("•", 0..3, 0).unwrap();
            n.scope = "document".into();
            n.heading = tr!("nav-whole").into();
            n.quote = fuzukue_v3::leaf(&self.file).into();
            n
        });
        if !note.scope.is_empty() {
            note.edition = stamp(text(&self.source, cx))
        }
        note.turn.clear();
        note.resolved = false;
        note.body.clear();
        let e = input(w, cx, &body);
        w.focus(&e.read(cx).focus_handle(cx), cx);
        self.comments.editing = Some((note, e));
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
    pub(crate) fn private_captions(
        &self,
        cx: &Cx,
    ) -> std::collections::HashMap<usize, Vec<String>> {
        let mut notes = std::collections::HashMap::<usize, Vec<String>>::new();
        let rev = stamp(text(&self.source, cx));
        for n in &self.comments.entries {
            if n.edition == rev && !n.resolved && n.scope != "document" {
                notes.entry(n.page).or_default().push(n.body.clone());
            }
        }
        notes
    }
    pub(super) fn outline_comments(&self, body: &str, key: &str, revision: &str) -> Vec<String> {
        self.comments
            .entries
            .iter()
            .filter(|n| {
                n.scope == "paragraph"
                    && n.label == key
                    && (n.quote == body || !key.is_empty() && !revision.starts_with(&n.edition))
            })
            .map(|n| {
                if !revision.starts_with(&n.edition) {
                    format!("{} · {}", tr!("outline-comment"), tr!("outline-review"))
                } else {
                    format!(
                        "{} · {}{}",
                        tr!("outline-comment"),
                        crate::waypoints::excerpt(&n.body, 90),
                        if n.resolved { " ✓" } else { "" }
                    )
                }
            })
            .collect()
    }
    pub(crate) fn comment_count(&self) -> usize {
        self.comments.entries.iter().filter(|n| !n.resolved).count()
    }
    pub(crate) fn comment_ranges(&self, source: &str) -> Vec<Range<usize>> {
        let hash = stamp(source);
        self.comments
            .entries
            .iter()
            .filter(|n| !n.resolved && n.scope.is_empty())
            .filter_map(|n| n.locate_at(source, &hash))
            .collect()
    }
    fn jump_note(&mut self, n: &Note, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let src = text(&self.source, cx);
        let range = n.locate(&src);
        let site = (n.scope == "paragraph")
            .then(|| self.comment_site(&n.label, &n.quote, cx))
            .flatten();
        if site.is_none() && range.is_none() && n.scope != "document" {
            self.status = tr!("v3-note-moved").into();
            return;
        }
        self.chatting = false;
        self.settings = false;
        self.reveal_body();
        if !self.panes.paper() {
            self.set_panes(Panes::Both, w, cx)
        }
        if let Some(site) = site {
            self.comment_jump(site, w, cx)
        } else if let Some(range) = range {
            let at = range.start;
            self.source
                .update(cx, |e, cx| e.set_selected_range(range, cx));
            self.jump_to_heading(at, w, cx);
        }
    }
    pub(super) fn comment_panel(&self, cx: &Cx) -> AnyElement {
        let c = &self.comments;
        let mut list = v_flex()
            .id("paper-comments")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .gap_2();
        if let Some(err) = &c.error {
            list = list.child(label(err.clone()).whitespace_normal())
        }
        let mut bar = h_flex().flex_none().flex_wrap();
        if let Some((note, e)) = &c.editing {
            list = list
                .child(label(note.heading.clone()).whitespace_normal())
                .child(
                    div()
                        .p_2()
                        .bg(rgb(SOFT))
                        .rounded_md()
                        .child(note.quote.clone()),
                )
                .child(
                    div().h(px(108.)).flex_none().child(
                        Editor::new(e)
                            .w_full()
                            .h_full()
                            .aria_label(tr!("v3-comments")),
                    ),
                );
            if let Some(pdf) = &note.pdf {
                list = list.child(btn(
                    "clear-pdf",
                    format!("{} ×", pdf.caption()),
                    false,
                    cx,
                    |s, _, _| {
                        if let Some((n, _)) = &mut s.comments.editing {
                            n.pdf = None
                        }
                    },
                ));
            } else {
                list = list.child(btn(
                    "attach-pdf",
                    tr!("nav-pdf-attach"),
                    false,
                    cx,
                    |s, _, cx| {
                        let pdf = cx
                            .read_from_clipboard()
                            .and_then(|item| item.text())
                            .and_then(|v| PdfLocation::parse(&v));
                        if let (Some(p), Some((n, _))) = (pdf, &mut s.comments.editing) {
                            if !s.materials.read(cx).pdf_matches(&p.name, &p.sha256) {
                                s.status = tr!("nav-pdf-check").into()
                            }
                            n.pdf = Some(p);
                        } else {
                            s.status = tr!("nav-pdf-invalid").into()
                        }
                    },
                ));
            }
            bar = bar
                .child(btn(
                    "keep-comment",
                    tr!("nav-leave"),
                    false,
                    cx,
                    |s, w, cx| {
                        if !w.has_marked_text(cx) {
                            if let Err(e) = s.comments.change(None, cx) {
                                s.status = e.to_string()
                            }
                        }
                    },
                ))
                .child(self.send_button("send-new", vec![], true, cx))
                .child(btn("cancel-comment", "×", false, cx, |s, w, cx| {
                    if !w.has_marked_text(cx) {
                        s.comments.editing = None;
                        s.comments.drop_draft()
                    }
                }));
        } else {
            bar = bar
                .child(btn(
                    "start-comment",
                    tr!("v3-add-comment"),
                    false,
                    cx,
                    Self::start_note,
                ))
                .child(btn(
                    "document-comment",
                    tr!("nav-whole"),
                    false,
                    cx,
                    |s, w, cx| {
                        if w.has_marked_text(cx) || s.comments.pending(cx) {
                            return;
                        }
                        let editor = input(w, cx, "");
                        w.focus(&editor.read(cx).focus_handle(cx), cx);
                        let mut n = Note::from_range("•", 0..3, 0).unwrap();
                        n.scope = "document".into();
                        n.heading = tr!("nav-whole").into();
                        n.quote = fuzukue_v3::leaf(&s.file).into();
                        n.edition = stamp(text(&s.source, cx));
                        s.comments.editing = Some((n, editor))
                    },
                ));
        }
        bar = bar.child(btn(
            "comment-options",
            format!("{} ▾", actions()[c.action].0),
            c.expanded,
            cx,
            |s, _, _| s.comments.expanded ^= true,
        ));
        list = list.child(bar);
        if c.expanded {
            let mut options = h_flex().flex_none().flex_wrap();
            for (k, (name, _, _)) in actions().iter().enumerate() {
                options = options.child(btn(
                    &format!("comment-intent-{k}"),
                    *name,
                    k == c.action,
                    cx,
                    move |s, _, _| {
                        s.comments.action = k;
                        s.comments.expanded = false
                    },
                ));
            }
            list = list
                .child(options)
                .child(label(tr!("v3-comments-local")).whitespace_normal())
                .child(btn(
                    "legacy-notes",
                    tr!("nav-document-old"),
                    false,
                    cx,
                    |s, _, cx| s.show_reading_note(cx),
                ));
        }
        let source = text(&self.source, cx);
        let revision = stamp(&source);
        let query = c
            .search
            .as_ref()
            .map(|e| text(e, cx).trim().to_lowercase())
            .unwrap_or_default();
        if let Some(field) = &c.search {
            list = list.child(
                div().h(px(38.)).flex_none().child(
                    Editor::new(field)
                        .w_full()
                        .h_full()
                        .aria_label(tr!("nav-find-comments")),
                ),
            );
        }
        // Existing notes may quote a hidden proof or an answer from another
        // page. Keep drafting available, but do not offer these notes for reuse.
        if self.study_restricted() {
            return list
                .child(label(tr!("outline-private")).whitespace_normal())
                .into_any_element();
        }
        let indices: Vec<_> = c
            .entries
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                if !query.is_empty()
                    && ![&n.heading, &n.body, &n.quote]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&query))
                {
                    return false;
                }

                (c.filter == 0 || n.resolved == (c.filter == 2))
                    && (!c.here || (n.page == self.page && n.edition == revision))
            })
            .map(|(i, _)| i)
            .collect();
        if !c.entries.is_empty() {
            let mut filters = h_flex().flex_none().flex_wrap();
            for (k, title) in [tr!("nav-whole"), tr!("nav-open-items"), tr!("nav-finished")]
                .into_iter()
                .enumerate()
            {
                filters = filters.child(btn(
                    &format!("comments-{k}"),
                    title,
                    c.filter == k as u8,
                    cx,
                    move |s, _, _| {
                        s.comments.filter = k as u8;
                        s.comments.selected.clear();
                        s.comments.page = 0;
                    },
                ));
            }
            filters = filters.child(btn(
                "comment-search",
                if c.search.is_none() {
                    tr!("nav-find-comments")
                } else {
                    "×"
                },
                false,
                cx,
                |s, w, cx| {
                    if w.has_marked_text(cx) {
                        return;
                    }
                    s.comments.selected.clear();
                    s.comments.page = 0;
                    if s.comments.search.take().is_none() {
                        let field = input(w, cx, "");
                        cx.observe(&field, |s, _, cx| {
                            s.comments.page = 0;
                            cx.notify()
                        })
                        .detach();
                        w.focus(&field.read(cx).focus_handle(cx), cx);
                        s.comments.search = Some(field);
                    }
                },
            ));
            let all = !indices.is_empty() && indices.iter().all(|i| c.selected.contains(i));
            let selected: Vec<_> = indices
                .iter()
                .copied()
                .filter(|i| c.selected.contains(i))
                .collect();
            let visible = indices.clone();
            filters = filters
                .child(btn(
                    "comment-at",
                    format!("p.{}", self.page + 1),
                    c.here,
                    cx,
                    |s, _, _| {
                        s.comments.here ^= true;
                        s.comments.selected.clear();
                        s.comments.page = 0;
                    },
                ))
                .child(btn(
                    "toggle-comments",
                    if all {
                        tr!("v3-unselect-notes")
                    } else {
                        tr!("v3-select-all-notes")
                    },
                    false,
                    cx,
                    move |s, _, _| {
                        s.comments.selected.clear();
                        if !all {
                            s.comments.selected.extend(visible.iter().copied())
                        }
                    },
                ));
            if !selected.is_empty() {
                filters = filters
                    .child(self.send_button("send-comments", selected.clone(), false, cx))
                    .child(btn(
                        "quote-comments",
                        tr!("v3-quote-notes", count = selected.len()),
                        false,
                        cx,
                        move |s, w, cx| match s.selected_notes(&selected, cx) {
                            Ok(notes) => s.compose_request(&s.note_text(&notes), w, cx),
                            Err(e) => s.status = e.to_string(),
                        },
                    ));
            }
            if c.page > 0 {
                filters = filters.child(btn("notes-prev", "‹", false, cx, |s, _, _| {
                    s.comments.page = s.comments.page.saturating_sub(1)
                }))
            }
            if (c.page + 1) * 15 < indices.len() {
                filters = filters.child(btn("notes-next", "›", false, cx, |s, _, _| {
                    s.comments.page += 1
                }))
            }
            list = list.child(filters);
        }
        let prior = self
            .previous_source
            .as_ref()
            .filter(|old| **old != self.base)
            .map(stamp);
        for &i in indices.iter().skip(c.page * 15).take(15) {
            let n = &c.entries[i];
            let turn = self.chat.iter().find(|t| t.id == n.turn);
            let changed = turn.is_some_and(|t| prior.as_ref() == Some(&t.manuscript));
            let stale = match n.scope.as_str() {
                "document" => false,
                "paragraph" => self.comment_site(&n.label, &n.quote, cx).is_none(),
                _ => n.locate_at(&source, &revision).is_none(),
            };
            let status = if stale {
                tr!("nav-check-position")
            } else if n.resolved {
                tr!("nav-finished")
            } else if let Some(t) = turn {
                if t.phase.active() {
                    tr!("nav-sent")
                } else if t.phase == fuzukue_v3::Phase::Failed {
                    tr!("nav-failed")
                } else if changed {
                    tr!("nav-file-changed")
                } else {
                    tr!("nav-response-ready")
                }
            } else {
                tr!("nav-open-items")
            };
            let target = n.clone();
            let expanded = c.answer == Some(i);
            let mut item = v_flex()
                .flex_none()
                .border_l_2()
                .border_color(rgb(if n.resolved { LINE } else { GREEN }))
                .pl_2()
                .gap_1()
                .child(
                    label(format!(
                        "{status}  {}",
                        crate::waypoints::short(&n.heading, 32)
                    ))
                    .whitespace_normal(),
                )
                .child(
                    div()
                        .id(("comment-jump", i))
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(SOFT)))
                        .child(div().text_sm().text_color(rgb(MUTED)).child(if expanded {
                            n.quote.clone()
                        } else {
                            crate::waypoints::short(&n.quote, 58)
                        }))
                        .child(div().child(n.body.clone()))
                        .on_click(cx.listener(move |s, _, w, cx| s.jump_note(&target, w, cx))),
                );
            let mut tools = h_flex()
                .flex_none()
                .flex_wrap()
                .child(btn(
                    &format!("select-{i}"),
                    if c.selected.contains(&i) {
                        "☑"
                    } else {
                        "☐"
                    },
                    c.selected.contains(&i),
                    cx,
                    move |s, _, _| {
                        if !s.comments.selected.remove(&i) {
                            s.comments.selected.insert(i);
                        }
                    },
                ))
                .child(self.send_button(&format!("send-{i}"), vec![i], false, cx))
                .child(btn(
                    &format!("expand-{i}"),
                    if turn.is_some() {
                        tr!("nav-review-answer")
                    } else {
                        "⋯"
                    },
                    expanded,
                    cx,
                    move |s, _, _| s.comments.answer = (!expanded).then_some(i),
                ));
            if let Some(p) = &n.pdf {
                let verified = self.materials.read(cx).pdf_matches(&p.name, &p.sha256);
                item = item.child(label(p.caption()).whitespace_normal());
                if !verified {
                    item = item.child(label(tr!("nav-pdf-check")).whitespace_normal())
                }
                if expanded {
                    let p = p.clone();
                    tools = tools.child(btn(
                        &format!("copy-pdf-{i}"),
                        tr!("nav-pdf-copy"),
                        false,
                        cx,
                        move |_, _, cx| {
                            if let Ok(data) = serde_json::to_string(&p) {
                                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(data))
                            }
                        },
                    ));
                }
            }
            if expanded {
                let old = n.clone();
                tools = tools.child(btn(
                    &format!("resolve-{i}"),
                    if n.resolved {
                        tr!("nav-reopen")
                    } else {
                        tr!("nav-resolve")
                    },
                    false,
                    cx,
                    move |s, _, _| {
                        let mut notes = s.comments.entries.clone();
                        if notes.get(i) != Some(&old) {
                            return;
                        }
                        notes[i].resolved ^= true;
                        if let Err(e) = s.comments.store(notes) {
                            s.status = e.to_string()
                        } else {
                            s.comments.selected.remove(&i);
                            s.comments.answer = None;
                        }
                    },
                ));
                if stale {
                    let old = n.clone();
                    tools = tools.child(btn(
                        &format!("reanchor-{i}"),
                        tr!("nav-restore-target"),
                        false,
                        cx,
                        move |s, _, cx| {
                            let Some(mut note) = s.annotation(true, cx) else {
                                s.status = tr!("v3-select-note").into();
                                return;
                            };
                            if s.comments.entries.get(i) != Some(&old) {
                                return;
                            }
                            note.identity = old.identity.clone();
                            note.pdf = old.pdf.clone();
                            note.body = old.body.clone();
                            note.turn = old.turn.clone();
                            note.resolved = old.resolved;
                            let mut entries = s.comments.entries.clone();
                            entries[i] = note;
                            if let Err(e) = s.comments.store(entries) {
                                s.status = e.to_string()
                            }
                        },
                    ));
                }
                let old = n.clone();
                tools = tools.child(btn(
                    &format!("remove-{i}"),
                    tr!("v3-remove-note"),
                    false,
                    cx,
                    move |s, _, cx| {
                        if s.comments.entries.get(i) != Some(&old) {
                            return;
                        }
                        if let Err(e) = s.comments.change(Some(i), cx) {
                            s.status = e.to_string()
                        }
                    },
                ));
                if let Some(t) = turn {
                    item = item.child(div().p_2().bg(rgb(SOFT)).child(t.reply.clone()));
                    if prior.as_ref() == Some(&t.manuscript) {
                        tools = tools.child(btn(
                            &format!("comment-changes-{i}"),
                            tr!("nav-old-diff"),
                            false,
                            cx,
                            |s, w, cx| {
                                s.close_chat(w, cx);
                                s.open_changes()
                            },
                        ));
                    }
                    if t.phase == fuzukue_v3::Phase::Proposed {
                        let id = t.id.clone();
                        tools = tools.child(btn(
                            &format!("review-{i}"),
                            tr!("nav-answer-change"),
                            false,
                            cx,
                            move |s, w, cx| s.show_proposal(id.clone(), None, w, cx),
                        ));
                    }
                }
            }
            list = list.child(item.child(tools));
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
    fn pdf_position_has_no_file_authority() {
        let mut value = serde_json::json!({"version":1,"page":2,"name":"example.pdf","printed":"ii",
            "sha256":stamp(b"example"),"spans":[{"page":2,"start":11,"length":5}]});
        assert!(PdfLocation::parse(&value.to_string()).is_some());
        value["name"] = "../example.pdf".into();
        assert!(PdfLocation::parse(&value.to_string()).is_none());
        value["name"] = "example.pdf".into();
        value["spans"][0]["length"] = 0.into();
        assert!(PdfLocation::parse(&value.to_string()).is_none());
    }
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
