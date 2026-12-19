use std::{net::SocketAddr, sync::Arc, time::Duration};

use fuzukue_cards::latex_book::scan;
use fuzukue_server_protocol::{DocumentLocator, DocumentSnapshot, source_reference::{SourceLocation, SourceReference}};
use gpui_kit::base::{Scrollbar, ScrollbarMode};
use sudare_gpui::{Affinity, EditAction, SourceEdit, SourceRange, SudaRe, SudaReOptions, Theme};

use super::*;
use crate::document_content::DocumentFile;
use crate::manuscript_comments::{Anchor, InspectQuestion, Position, Span, StartComment};

const MANUSCRIPT_WIDTH: Pixels = px(840.);
const MAX_INCLUDE_DEPTH: usize = 64;
const MAX_INCLUDE_VISITS: usize = 512;
const MAX_EXPANDED_BYTES: usize = 2 * 1024 * 1024;

#[derive(PartialEq, Eq)]
struct Segment {
    expanded: Range<usize>,
    source_start: usize,
    // The root uses the editor's current draft, including unsaved changes.
    origin: Option<String>,
}

#[derive(Default)]
struct Manuscript {
    text: String,
    segments: Vec<Segment>,
}

impl Manuscript {
    fn beamer(&self) -> Option<(f32, f32, bool)> {
        let (begin, _) = scan::document(&self.text)?;
        let pre = &self.text[..begin.start];
        let mut paper = None;
        let mut absolute = false;
        let mut packages = 0;
        let mut depth = 0usize;
        for token in scan::tokens(pre) {
            let command = &pre[token.clone()];
            match command {
                "{" => depth += 1,
                "}" => depth = depth.checked_sub(1)?,
                _ => {}
            }
            if depth != 0 || !matches!(command, "\\documentclass" | "\\usepackage") {
                continue;
            }
            let (opts, end) = scan::argument(pre, token.end, '[', ']').unwrap_or(("", token.end));
            let (name, finish) = scan::argument(pre, end, '{', '}')?;
            let options: Vec<_> = opts.split(',').map(str::trim).collect();
            if command == "\\documentclass" {
                if name != "beamer" || paper.is_some() {
                    return None;
                }
                paper = Some(
                    match options.iter().find_map(|s| s.strip_prefix("aspectratio=")) {
                        None | Some("43") => (128., 96.),
                        Some("169") => (160., 90.),
                        Some("1610") => (160., 100.),
                        _ => return None,
                    },
                );
            }
            if name.split(',').any(|s| s.trim() == "textpos") {
                packages += 1;
                absolute = options.len() == 2
                    && options.contains(&"absolute")
                    && options.contains(&"overlay")
                    && command == "\\usepackage"
                    && pre[..token.start].rsplit('\n').next()?.trim().is_empty()
                    && pre[finish..]
                        .split('\n')
                        .next()?
                        .split('%')
                        .next()?
                        .trim()
                        .is_empty();
            }
        }
        let (w, h) = paper?;
        let custom = [
            "\\textblockorigin",
            "\\TP",
            "\\geometry",
            "\\paperwidth",
            "\\paperheight",
            "\\usepackage{geometry}",
            "\\PassOptionsToPackage",
            "\\if",
        ];
        Some((
            w,
            h,
            absolute && packages == 1 && !custom.iter().any(|s| self.text.contains(s)),
        ))
    }

    // SudaRe treats a document class or package as an opaque tail, and a
    // document environment as a single node. Mask just the wrappers in the
    // preview, keeping macro definitions and every UTF-8 byte offset intact.
    fn prepare_preview(&mut self) -> (SourceRange, bool) {
        let Some((begin, end)) = scan::document(&self.text) else {
            return (SourceRange::new(0, self.text.len()), false);
        };
        // The structural scanner skips comments too. Only trim whitespace
        // here so a comment can be the first editable line of the document.
        let start = end.start - self.text[begin.end..end.start].trim_start().len();
        let directives = sudare_math::core::preamble_directives(&self.text[..begin.start]);
        // Read the class before masking the file-loading directives.
        let chapters = directives.iter().any(|span| {
            let Some(args) = self.text[span.start..span.end].strip_prefix(r"\documentclass") else {
                return false;
            };
            let (_, at) = scan::argument(args, 0, '[', ']').unwrap_or(("", 0));
            scan::argument(args, at, '{', '}').is_some_and(|(class, _)| {
                matches!(
                    class.trim(),
                    "book" | "report" | "jbook" | "jreport" | "jsbook" | "jsreport"
                        | "ltjsbook" | "ltjsreport" | "bxjsbook" | "bxjsreport"
                        | "amsbook" | "scrbook" | "scrreprt" | "memoir"
                )
            })
        });
        let mut bytes = std::mem::take(&mut self.text).into_bytes();
        let finish = end.start;
        for span in directives.into_iter().map(|d| d.start..d.end).chain([begin, end]) {
            for byte in &mut bytes[span] {
                if !matches!(*byte, b'\n' | b'\r') {
                    *byte = b' ';
                }
            }
        }
        self.text = String::from_utf8(bytes).expect("complete TeX command ranges");
        if let Some(display) = self.with_title(start..finish) {
            *self = display;
            return (SourceRange::new(start, self.text.len()), chapters);
        }
        (SourceRange::new(start, finish), chapters)
    }

    // Only consume literal front matter. In particular a commented, grouped
    // or nested \maketitle is not a request to expand the title.
    fn opening_title(body: &str) -> Option<(Range<usize>, usize)> {
        let mut at = 0;
        let mut abstract_range = None;
        let mut depth = 0usize;
        for token in scan::tokens(body) {
            if token.start < at {
                continue;
            }
            let command = &body[token.clone()];
            if depth > 0 {
                match command {
                    "{" | r"\begin" => depth += 1,
                    "}" | r"\end" => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    let (name, end) = scan::argument(body, token.end, '{', '}')?;
                    if command != r"\end" || name != "abstract" {
                        return None;
                    }
                    abstract_range = Some(at..end);
                    at = scan::whitespace(body, end);
                }
                continue;
            }
            if token.start != at {
                return None;
            }
            match command {
                r"\title" | r"\author" | r"\date" if abstract_range.is_none() => {
                    let (_, end) = scan::argument(body, scan::optional(body, token.end), '{', '}')?;
                    at = scan::whitespace(body, end);
                }
                r"\begin" if abstract_range.is_none() => {
                    let ("abstract", _) = scan::argument(body, token.end, '{', '}')? else {
                        return None;
                    };
                    depth = 1;
                }
                r"\maketitle" => return Some((abstract_range.unwrap_or(at..at), token.end)),
                _ => return None,
            }
        }
        None
    }

    // Put the title above the abstract in either source order. Only the
    // literal arguments and original body own editable byte ranges.
    fn with_title(&self, mut visible: Range<usize>) -> Option<Self> {
        // Look through opening comments for a title, keeping their original
        // source mapping ahead of the generated heading.
        let start = visible.start;
        visible.start = scan::whitespace(&self.text, start).min(visible.end);
        let body = &self.text[visible.clone()];
        let (front, after_title) = Self::opening_title(body)?;
        let mut title = None;
        let mut author = None;
        let mut depth = 0usize;
        let preamble = &self.text[..visible.start + front.start];
        for token in scan::tokens(preamble) {
            let field = match &preamble[token.clone()] {
                "{" => {
                    depth += 1;
                    continue;
                }
                "}" => {
                    depth = depth.saturating_sub(1);
                    continue;
                }
                r"\title" if depth == 0 => &mut title,
                r"\author" if depth == 0 => &mut author,
                _ => continue,
            };
            let at = scan::optional(preamble, token.end);
            if let Some((text, end)) = scan::argument(preamble, at, '{', '}') {
                *field = Some(end - 1 - text.len()..end - 1);
            }
        }
        let mut display = Self::default();
        display.text.push_str(&self.text[..start]);
        display.append_mapped(self, start..visible.start);
        display.text.push_str(r"\section*{");
        display.append_mapped(self, title?);
        display.text.push('}');
        if let Some(author) = author {
            display.text.push('\n');
            display.append_mapped(self, author);
        }
        if !front.is_empty() {
            display.text.push('\n');
            display.append_mapped(self, visible.start + front.start..visible.start + front.end);
        }
        display.append_mapped(self, visible.start + after_title..visible.end);
        Some(display)
    }

    fn append_mapped(&mut self, source: &Self, range: Range<usize>) {
        let base = self.text.len();
        self.text.push_str(&source.text[range.clone()]);
        for segment in &source.segments {
            let start = range.start.max(segment.expanded.start);
            let end = range.end.min(segment.expanded.end);
            if start < end {
                self.segments.push(Segment {
                    expanded: base + (start - range.start)..base + (end - range.start),
                    source_start: segment.source_start + (start - segment.expanded.start),
                    origin: segment.origin.clone(),
                });
            }
        }
    }

    fn append(&mut self, source: &str, range: Range<usize>, origin: Option<&str>) {
        if range.is_empty() && !source.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(&source[range.clone()]);
        self.segments.push(Segment {
            expanded: start..self.text.len(),
            source_start: range.start,
            origin: origin.map(str::to_owned),
        });
    }
}

// SyncTeX has already resolved the inputs. Reuse the same front matter
// projection and validate the visible bytes against the live editor. The
// masked preamble may still contain an older copy of an edited title.
pub(super) fn preview_offset(source: &str, display: &str, byte: usize) -> Option<usize> {
    let mut manuscript = Manuscript::default();
    manuscript.append(source, 0..source.len(), None);
    let (visible, _) = manuscript.prepare_preview();
    // The projected buffer ends at the last visible byte when a title is
    // expanded. Align from that end if an edit changed the preamble length.
    let byte = if visible.end == manuscript.text.len() && visible.start != 0 {
        let prefix = display.strip_suffix(visible.slice(&manuscript.text)?)?;
        visible.start + byte.checked_sub(prefix.len())?
    } else {
        if display.len() != manuscript.text.len()
            || visible.slice(display)? != visible.slice(&manuscript.text)?
        {
            return None;
        }
        byte
    };
    if !(visible.start..=visible.end).contains(&byte) {
        return None;
    }
    let segment = manuscript
        .segments
        .iter()
        .find(|s| s.expanded.start <= byte && byte <= s.expanded.end)?;
    Some(segment.source_start + (byte - segment.expanded.start))
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Input {
    pub(super) file: DocumentFile,
    pub(super) base: DocumentSnapshot,
    pub(super) text: String,
}

impl Input {
    pub(super) fn dirty(&self) -> bool {
        self.text != self.base.text
    }
}

// A raw \input or \include tells SudaRe to stop parsing the rest of the
// manuscript. Show a failed directive as a separate, unmapped comment.
// Keep even a multi-line argument inside the comment, and never comment
// out the prose that follows an inline input.
pub(super) fn unresolved_input(text: &mut String, source: &str, range: Range<usize>) {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("% (!) ");
    text.push_str(&source[range.clone()].replace(['\r', '\n'], " "));
    if !source[range.end..].starts_with(['\r', '\n']) {
        text.push('\n');
    }
}

enum Lookup {
    Missing,
    Unreadable(String),
    Loaded(Arc<Input>),
}

struct Assembly {
    address: SocketAddr,
    root: DocumentLocator,
    lookups: HashMap<String, Lookup>,
    drafts: HashMap<String, Arc<Input>>,
    visits: usize,
    unresolved: bool,
    bytes_left: usize,
    // The lookup cache also holds the base of each draft and inputs which
    // could not be expanded. Bound it independently of projected bytes.
    cache_left: usize,
    manuscript: Manuscript,
}

impl Assembly {
    fn new(address: SocketAddr, root: DocumentLocator) -> Self {
        Self {
            address,
            root,
            lookups: HashMap::new(),
            drafts: HashMap::new(),
            visits: 0,
            unresolved: false,
            bytes_left: MAX_EXPANDED_BYTES,
            cache_left: MAX_EXPANDED_BYTES,
            manuscript: Manuscript::default(),
        }
    }

    async fn expand(
        &mut self,
        file: &DocumentFile,
        source: &str,
        origin: Option<&str>,
        stack: &mut Vec<String>,
    ) {
        stack.push(file.id.clone());
        let mut cursor = 0;
        for (range, name) in scan::literal_inputs(source) {
            self.manuscript.append(source, cursor..range.start, origin);
            cursor = range.end;
            if stack.len() >= MAX_INCLUDE_DEPTH || self.visits >= MAX_INCLUDE_VISITS
                || self.bytes_left < 4
            {
                unresolved_input(&mut self.manuscript.text, source, range);
                continue;
            }
            self.visits += 1;
            let Some(input) = self.input(&file.locator, name).await else {
                unresolved_input(&mut self.manuscript.text, source, range);
                // Exhausting the cache is permanent for this assembly. Retrying
                // every five seconds would re-fetch the same large inputs.
                self.unresolved |= self.cache_left != 0;
                continue;
            };
            let input = self.drafts.get(&input.file.id).cloned().unwrap_or(input);
            if stack.contains(&input.file.id) || input.text.len() + 4 > self.bytes_left {
                unresolved_input(&mut self.manuscript.text, source, range);
                continue;
            }
            self.bytes_left -= input.text.len() + 4;
            let include = source[range.clone()].starts_with(r"\include");
            if include {
                self.manuscript.text.push_str("\n\n");
            }
            let start = self.manuscript.text.len();
            Box::pin(self.expand(&input.file, &input.text, Some(&input.file.id), stack)).await;
            if include {
                self.manuscript.text.push_str("\n\n");
            } else if self.manuscript.text.len() > start && !self.manuscript.text.ends_with('\n') {
                self.manuscript.text.push('\n');
            }
        }
        self.manuscript.append(source, cursor..source.len(), origin);
        stack.pop();
    }

    async fn input(&mut self, local: &DocumentLocator, name: &str) -> Option<Arc<Input>> {
        // Follow v1's lookup order: the manuscript directory, then the including file's directory.
        for base in [&self.root.relative_path, &local.relative_path] {
            let Some(mut path) = sibling_path(base, name) else {
                continue;
            };
            if !path
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("tex"))
            {
                path.push_str(".tex");
            }
            if !self.lookups.contains_key(&path) {
                if self.cache_left == 0 {
                    return None;
                }
                let locator = DocumentLocator {
                    relative_path: path.clone(),
                    ..self.root.clone()
                };
                let lookup = match DocumentFile::resolve(self.address, locator).await {
                    Err(_) => Lookup::Missing,
                    Ok(file) => match file.read_text(self.address).await {
                        Err(_) => Lookup::Unreadable(file.id),
                        Ok(base) => {
                            if base.text.len() > self.cache_left {
                                self.cache_left = 0;
                                return None;
                            }
                            self.cache_left -= base.text.len();
                            Lookup::Loaded(Arc::new(Input {
                                file,
                                text: base.text.clone(),
                                base,
                            }))
                        }
                    },
                };
                self.lookups.insert(path.clone(), lookup);
            }
            // Once a file has been identified, a read error must not
            // redirect edits to a different file with the same name.
            match self.lookups.get(&path)? {
                Lookup::Missing => continue,
                Lookup::Unreadable(id) => {
                    self.unresolved = true;
                    return self.drafts.get(id).cloned();
                }
                Lookup::Loaded(input) => return Some(input.clone()),
            }
        }
        None
    }
}

#[derive(Default)]
struct SourceMap {
    segments: Vec<Segment>,
    visible: SourceRange,
    // After a deletion the inverse is an insertion, possibly at a file boundary.
    // Remember the owner rather than guessing from the current caret on undo.
    undo: Vec<usize>,
    redo: Vec<usize>,
}

impl SourceMap {
    fn owner(&self, range: SourceRange, action: EditAction) -> Option<usize> {
        let covers = |s: &Segment| s.expanded.start <= range.start && range.end <= s.expanded.end;
        let index = match action {
            EditAction::Undo => *self.undo.last()?,
            EditAction::Redo => *self.redo.last()?,
            EditAction::Replace(affinity) => {
                // Ctrl+Home/End clamp to the visible body but retain their
                // outward affinity. A hidden wrapper cannot own that caret.
                // Undo/redo still use the recorded owner after a deletion.
                let mut hits = self.segments.iter().enumerate().filter(|(_, s)| {
                    covers(s)
                        && (s.expanded.is_empty()
                            || self.visible.start == self.visible.end
                            || (s.expanded.end > self.visible.start
                                && s.expanded.start < self.visible.end))
                });
                let (first, _) = hits.next()?;
                let Some((second, _)) = hits.next() else {
                    return Some(first);
                };
                if hits.next().is_some() {
                    return None;
                }
                if affinity == Affinity::Before {
                    first
                } else {
                    second
                }
            }
        };
        covers(self.segments.get(index)?).then_some(index)
    }

    // Validate both coordinate spaces before touching either buffer or history.
    fn replace(
        &mut self,
        display: &str,
        edit: &SourceEdit,
        action: EditAction,
        index: usize,
        source: &mut String,
    ) -> Option<()> {
        let segment = &self.segments[index];
        let start = segment.source_start + (edit.range.start - segment.expanded.start);
        let end = start + (edit.range.end - edit.range.start);
        if source.get(start..end)? != edit.range.slice(display)? {
            return None;
        }
        // A repeated input can project the same bytes more than once. A single
        // SudaRe replacement cannot update all copies atomically.
        let origin = segment.origin.clone();
        if self.segments.iter().enumerate().any(|(i, other)| {
            i != index
                && other.origin == origin
                && (other.source_start == segment.source_start
                    || (other.source_start < segment.source_start + segment.expanded.len()
                        && segment.source_start < other.source_start + other.expanded.len()))
        }) {
            return None;
        }
        source.replace_range(start..end, &edit.replacement);
        let delta = edit.replacement.len() as isize - (end - start) as isize;
        self.visible.end = self.visible.end.saturating_add_signed(delta);
        for (i, other) in self.segments.iter_mut().enumerate() {
            if i > index {
                other.expanded.start = other.expanded.start.saturating_add_signed(delta);
            }
            if i >= index {
                other.expanded.end = other.expanded.end.saturating_add_signed(delta);
            }
            // Title and author can occur in a different order in the preamble.
            if i != index && other.origin == origin && other.source_start >= end {
                other.source_start = other.source_start.saturating_add_signed(delta);
            }
        }
        match action {
            EditAction::Replace(_) => {
                self.undo.push(index);
                self.redo.clear();
            }
            EditAction::Undo => {
                self.undo.pop();
                self.redo.push(index);
            }
            EditAction::Redo => {
                self.redo.pop();
                self.undo.push(index);
            }
        }
        Some(())
    }
}

pub(super) struct Preview {
    view: Entity<SudaRe>,
    map: SourceMap,
    action: Option<Bounds<Pixels>>,
    revealed_question: Option<SourceRange>,
    edits: usize,
    loading: bool,
}

impl Viewer {
    /// SudaRe target for Show in PDF and Insert citation. During include
    /// loading the preview has no editable manuscript or stable source map.
    pub(crate) fn manuscript_input(&self) -> Option<&Entity<SudaRe>> {
        let preview = self.tex_preview.as_ref()?;
        (!preview.loading).then_some(&preview.view)
    }

    pub(super) fn tex_focus(&self, cx: &App) -> Option<gpui_kit::FocusHandle> {
        let preview = self.tex_preview.as_ref()?;
        self.is_editable_text()
            .then(|| preview.view.read(cx).focus_handle(cx))
    }

    pub(super) fn tex_composing(&self, cx: &App) -> bool {
        self.tex_preview
            .as_ref()
            .is_some_and(|preview| preview.view.read(cx).is_composing())
    }

    fn replace_tex(
        &mut self,
        view: &Entity<SudaRe>,
        display: &str,
        edit: &SourceEdit,
        action: EditAction,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_editable_text()
            || self.rename_pending
            || self
                .workspace
                .as_ref()
                .and_then(Workspace::source_input)
                .is_some()
        {
            return false;
        }
        let Some(preview) = self
            .tex_preview
            .as_mut()
            .filter(|p| &p.view == view && !p.loading)
        else {
            return false;
        };
        let map = &mut preview.map;
        let accepted = map
            .owner(edit.range, action)
            .and_then(|index| {
                if let Some(id) = &map.segments[index].origin {
                    let input = Arc::make_mut(self.tex_files.get_mut(id)?);
                    map.replace(display, edit, action, index, &mut input.text)
                } else {
                    let workspace = self.workspace.as_mut()?;
                    let mut text = self.document.source.clone();
                    map.replace(display, edit, action, index, &mut text)?;
                    let base = workspace
                        .draft_base
                        .take()
                        .unwrap_or_else(|| std::mem::take(&mut self.document.source));
                    workspace.draft_base = (base != text).then_some(base);
                    // Keep the active SudaRe entity, its scroll position, and its history.
                    self.document = Document::parse(text);
                    Some(())
                }
            })
            .is_some();
        if accepted {
            preview.edits += 1;
        }
        self.notice = (!accepted).then(|| self.locale().text("fuzukue-client-document-tex-unmapped").into());
        cx.notify();
        accepted
    }

    fn install_manuscript(
        &mut self,
        mut manuscript: Manuscript,
        loading: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let beamer = manuscript
            .beamer()
            .map(|(width_mm, height_mm, absolute)| sudare_gpui::Beamer {
                width_mm,
                height_mm,
                absolute,
                convert: self.locale().text("fuzukue-client-beamer-free").into(),
                hint: self
                    .locale()
                    .text(if absolute {
                        "fuzukue-client-beamer-hint"
                    } else {
                        "fuzukue-client-beamer-flow"
                    })
                    .into(),
            });
        let (range, chapters) = manuscript.prepare_preview();
        let Manuscript { text, segments } = manuscript;
        if self.tex_preview.as_ref().is_some_and(|p| {
            p.loading == loading
                && p.view.read(cx).chapter_numbering() == chapters
                && p.view.read(cx).beamer() == beamer.as_ref()
                && p.view.read(cx).source() == text
                && p.map.segments == segments
        }) {
            return;
        }
        let focused = self.tex_focus(cx).is_some_and(|focus| focus.is_focused(window));
        let editable = self.is_editable_text() && !loading;
        let owner = cx.weak_entity();
        let view = cx.new(|cx| {
            if editable {
                SudaRe::manuscript(
                    text,
                    range,
                    SudaReOptions::default(),
                    move |source, edit, action, cx| {
                        let view = cx.entity();
                        owner
                            .update(cx, |this, cx| this.replace_tex(&view, source, edit, action, cx))
                            .unwrap_or(false)
                    },
                    cx,
                )
            } else {
                SudaRe::preview(text, range, SudaReOptions::default(), cx)
            }
            .with_chapter_numbering(chapters)
            .with_beamer(beamer)
        });
        if editable {
            // Only the complete projection has stable offsets for included files.
            if let Some(previous) = self.workspace.as_mut().and_then(|w| w.previous_manuscript.take()) {
                view.update(cx, |view, cx| view.resume_from(&previous, cx));
            }
            cx.subscribe(&view, |_, _, _: &sudare_gpui::MarginRows, cx| cx.notify()).detach();
            cx.subscribe(&view, |this, view, bounds: &sudare_gpui::SelectionBounds, cx| {
                if let Some(preview) = this.tex_preview.as_mut().filter(|p| p.view == view) {
                    if preview.revealed_question != Some(view.read(cx).selection().range()) {
                        preview.revealed_question = None;
                    }
                    preview.action = bounds.0;
                    cx.notify();
                }
            }).detach();
            cx.subscribe_in(&view, window, |this, view, _: &SourceEdit, window, cx| {
                if !this.tex_preview.as_ref().is_some_and(|p| &p.view == view) {
                    return;
                }
                this.apply_latest_if_clean(window, cx);
                // Undo can make a previously conflicted draft clean. Re-read the
                // includes from disk before resuming their long polls.
                if this.tex_preview.is_some()
                    && !this.tex_files.is_empty()
                    && !this.has_unsaved_changes(cx)
                    && !this.saving()
                {
                    this.load_tex_includes(window, cx);
                }
            })
            .detach();
        }
        if focused {
            view.read(cx).focus_handle(cx).focus(window, cx);
        }
        self.tex_preview = Some(Preview {
            view,
            action: None,
            revealed_question: None,
            edits: 0,
            map: SourceMap {
                segments,
                visible: range,
                ..Default::default()
            },
            loading,
        });
        if editable && self.remote.as_mut().is_some_and(|r| std::mem::take(&mut r.resume_manuscript)) {
            self.restore_desk_position(cx);
        }
        cx.notify();
    }

    fn tex_drafts(&self) -> HashMap<String, Arc<Input>> {
        self.tex_files
            .iter()
            .filter(|(_, input)| input.dirty())
            .map(|(id, input)| (id.clone(), input.clone()))
            .collect()
    }

    pub(super) fn load_tex_includes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote) = &self.remote else { return };
        let address = remote.address;
        let file = remote.file.clone();
        self.tex_task = Some(cx.spawn_in(window, async move |viewer, cx| loop {
            let Ok((source, drafts)) =
                viewer.update_in(cx, |this, _, _| (this.document.source.clone(), this.tex_drafts()))
            else {
                break;
            };
            let mut assembly = Assembly::new(address, file.locator.clone());
            assembly.drafts = drafts;
            assembly.expand(&file, &source, None, &mut Vec::new()).await;
            let Assembly {
                manuscript,
                lookups,
                drafts,
                unresolved,
                ..
            } = assembly;
            let mut files = HashMap::new();
            for input in lookups
                .into_values()
                .filter_map(|lookup| match lookup {
                    Lookup::Loaded(input) => Some(input),
                    _ => None,
                })
                .filter(|input| input.file.id != file.id)
            {
                files.insert(input.file.id.clone(), input);
            }
            let applied = viewer.update_in(cx, |this, window, cx| {
                if this.saving()
                    || this.tex_composing(cx)
                    || this.document.source != source
                    || this.tex_drafts() != drafts
                {
                    return false;
                }
                for (id, draft) in &drafts {
                    let current = files.get(id).map(|input| &input.base);
                    if current.is_none_or(|base| base.revision != draft.base.revision) {
                        this.child_conflict(&draft.file, current, cx);
                    }
                }
                // Never replace an edited projection on a watch notification. An explicit
                // source-mode round trip still assembles the unsaved child drafts.
                let loading = this.tex_preview.as_ref().is_some_and(|p| p.loading);
                if loading || (!this.has_unsaved_changes(cx) && this.tex_files != files) {
                    this.tex_files = files.clone();
                    this.tex_files.extend(drafts);
                    this.install_manuscript(manuscript, false, window, cx);
                }
                true
            });
            match applied {
                Err(_) => break,
                Ok(false) => {
                    smol::Timer::after(Duration::from_millis(300)).await;
                    continue;
                }
                Ok(true) => {}
            }
            let watches = files
                .into_values()
                .map(|input| {
                    Box::pin(async move {
                        input
                            .file
                            .wait_for_change(address, input.base.revision.clone(), |_| {})
                            .await
                    })
                })
                .collect::<Vec<_>>();
            if watches.is_empty() && !unresolved {
                break;
            }
            let wait = async {
                if watches.is_empty() || futures::future::select_all(watches).await.0.is_err() {
                    smol::Timer::after(Duration::from_secs(2)).await;
                }
            };
            if unresolved {
                smol::future::race(wait, async {
                    smol::Timer::after(Duration::from_secs(5)).await;
                })
                .await;
            } else {
                wait.await;
            }
        }));
    }

    pub(super) fn ensure_manuscript(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tex_preview.is_none() {
            let mut manuscript = Manuscript::default();
            manuscript.append(&self.document.source, 0..self.document.source.len(), None);
            let loading = scan::literal_inputs(&self.document.source).next().is_some();
            self.install_manuscript(manuscript, loading, window, cx);
            if loading {
                self.load_tex_includes(window, cx);
            }
        }
    }

    pub(super) fn tex_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.ensure_manuscript(window, cx);
        let view = self.tex_preview.as_ref().unwrap().view.clone();
        let theme = if cx.theme().mode.is_dark() {
            Theme::dark()
        } else {
            Theme::light()
        };
        if *view.read(cx).theme() != theme {
            view.update(cx, |view, cx| view.set_theme(theme, cx));
        }
        let slides = view.read(cx).beamer().is_some();
        let scroll = view.read(cx).scroll_handle().clone();
        // Stay inside the existing 4.2% manuscript gutter. Co-located
        // questions share one mark and remain individually accessible below.
        let width = (scroll.bounds().size.width * 0.042).min(px(28.));
        let mut previous = None;
        let mut marks = vec![];
        for &(byte, y) in &view.read(cx).margin_rows().0 {
            if previous.is_some_and(|last: Pixels| (y - last).abs() < px(20.)) { continue; }
            previous = Some(y);
            marks.push(
                div().id(format!("question-mark-{byte}"))
                    .absolute().left_0().top((y - px(12.)).max(px(0.)))
                    .w(width).h(px(24.)).flex().items_center().justify_center()
                    .cursor_pointer().occlude()
                    .role(Role::Button).aria_label(self.locale().text("research-manuscript-links"))
                    .hover(move |el| el.bg(theme.heading.opacity(0.12)))
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |_, _, window, cx| {
                        if !window.has_marked_text(cx) { cx.emit(InspectQuestion(byte)); }
                    }))
                    .child(div().w(px(5.)).h(px(13.)).rounded_full().bg(theme.heading.opacity(0.7)))
            );
        }
        let action = self.tex_preview.as_ref().filter(|p| p.revealed_question.is_none()).and_then(|p| p.action)
            .filter(|_| self.comment_manuscript(cx).is_some() && !view.read(cx).is_composing())
            .map(|head| {
                let viewport = scroll.bounds().size;
                let left = head.left().clamp(px(0.), (viewport.width - px(110.)).max(px(0.)));
                let top = if head.bottom() + px(52.) <= viewport.height {
                    head.bottom() + px(4.)
                } else {
                    (head.top() - px(50.)).max(px(0.))
                };
                div().absolute().left(left).top(top).occlude()
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .child(
                        touch_button("manuscript-comment")
                            .primary()
                            .label(self.locale().text("editor-comment-add"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(anchor) = this.comment_selection(cx) {
                                    cx.emit(StartComment(anchor));
                                }
                            })),
                    )
            });
        div().flex_1().min_h_0().min_w_0().child(
            div()
                .id("document-tex-preview")
                .size_full()
                .relative()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("document-tex-manuscript")
                        .w_full()
                        .h_full()
                        .map(|page| if slides {
                            page.max_w(px(740.))
                        } else {
                            page.max_w(MANUSCRIPT_WIDTH + Scrollbar::width()).pr(Scrollbar::width())
                        })
                        .min_h(crate::sizes::TOUCH_TARGET)
                        .relative()
                        .child(view)
                        .children(marks)
                        .children(action),
                )
                .when(!slides, |pane| {
                    pane.child(
                        Scrollbar::vertical(&scroll)
                            .id("document-tex-scrollbar")
                            .mode(ScrollbarMode::Always)
                            .styles(|s| {
                                s.thumb(|t| t.bg(theme.text.opacity(0.55)))
                                    .thumb_hover(|t| t.bg(theme.text.opacity(0.75)))
                                    .thumb_active(|t| t.bg(theme.heading))
                            })
                            .viewport_from_layout(),
                    )
                }),
        )
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_tex_bounds(&self, source: &str, cx: &App) -> Option<Bounds<Pixels>> {
        let view = self.tex_preview.as_ref()?.view.read(cx);
        let start = view.source().find(source)?;
        let range = SourceRange::new(start, start + source.len());
        let bounds = view.source_bounds(range)?;
        let (_, fragment) = view.source_at(bounds.center())?;
        (fragment == range).then_some(bounds)
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_manuscript(&self) -> Option<Entity<SudaRe>> {
        Some(self.tex_preview.as_ref()?.view.clone())
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_tex_segments(&self) -> Option<Vec<(usize, usize, usize, Option<&str>)>> {
        let preview = self.tex_preview.as_ref().filter(|p| !p.loading)?;
        preview.map.segments.iter().map(|s| {
            let path = match &s.origin {
                Some(id) => Some(self.tex_files.get(id)?.file.locator.relative_path.as_str()),
                None => None,
            };
            Some((s.expanded.start, s.expanded.end, s.source_start, path))
        }).collect()
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_tex_state<'a>(&'a self, cx: &'a App) -> Option<(Option<&'a str>, &'a str)> {
        let view = self.tex_preview.as_ref()?.view.read(cx);
        Some((
            view.active_formula().and_then(|span| span.slice(view.source())),
            view.selection().range().slice(view.source())?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn book_class_survives_masking_without_moving_source_bytes() {
        for (class, expected) in [("book", true), ("jsbook", true), ("article", false)] {
            let source = format!(
                "% \\documentclass{{book}}\n\\documentclass[11pt]{{{class}}}\n\
                 \\newtheorem{{thm}}{{定理}}[section]\n\\begin{{document}}\n\
                 \\chapter{{序論}}\\label{{intro}}\\ref{{intro}}\\end{{document}}"
            );
            let mut manuscript = Manuscript::default();
            manuscript.append(&source, 0..source.len(), None);
            let (visible, chapters) = manuscript.prepare_preview();
            assert_eq!(chapters, expected);
            assert_eq!(visible.start, source.find(r"\chapter").unwrap());
            assert_eq!(visible.slice(&manuscript.text), visible.slice(&source));
            assert!(manuscript.text.contains(r"\newtheorem{thm}{定理}[section]"));
        }
    }

    #[test]
    fn beamer_requires_literal_class_and_opt_in_positioning() {
        let config = |class: &str, extra: &str| {
            Manuscript {
                text: format!("\\documentclass{{{class}}}\n{extra}\n\\begin{{document}}\n\\end{{document}}"),
                ..Default::default()
            }
            .beamer()
        };
        let package = r"\usepackage[absolute,overlay]{textpos}";
        assert!(config("article", package).is_none());
        assert_eq!(config("beamer", package), Some((128., 96., true)));
        for other in [
            r"% \usepackage[absolute,overlay]{textpos}",
            r"\usepackage{ textpos }",
            r"\usepackage[absolute]{textpos}",
            r"\def\dummy{\usepackage[absolute,overlay]{textpos}}",
        ] {
            assert_eq!(config("beamer", other), Some((128., 96., false)));
        }
        assert_eq!(
            config("beamer", &format!("{package}\n\\textblockorigin{{1mm}}{{1mm}}")),
            Some((128., 96., false))
        );
    }

    fn file(id: &str) -> DocumentFile {
        DocumentFile {
            id: id.into(),
            locator: DocumentLocator {
                toryo_id: "test".into(),
                root_id: "root".into(),
                relative_path: format!("{id}.tex"),
            },
        }
    }

    fn assemble(root: &str, children: &[(&str, &str)]) -> (String, SourceMap) {
        let parent = file("parent");
        let mut assembly = Assembly::new("127.0.0.1:1".parse().unwrap(), parent.locator.clone());
        for (name, source) in children {
            let file = file(name);
            assembly.lookups.insert(
                file.locator.relative_path.clone(),
                Lookup::Loaded(Arc::new(Input {
                    file,
                    base: DocumentSnapshot::new(source.to_string()),
                    text: source.to_string(),
                })),
            );
        }
        // A miss in the fixture must never open a connection.
        assembly.cache_left = 0;
        smol::block_on(assembly.expand(&parent, root, None, &mut Vec::new()));
        let (visible, _) = assembly.manuscript.prepare_preview();
        let Manuscript { text, segments } = assembly.manuscript;
        (
            text,
            SourceMap {
                segments,
                visible,
                ..Default::default()
            },
        )
    }

    fn replacement(display: &str, needle: &str, value: &str) -> SourceEdit {
        let at = display.rfind(needle).unwrap();
        SourceEdit {
            range: SourceRange::new(at, at + needle.len()),
            replacement: value.into(),
        }
    }

    const TYPE: EditAction = EditAction::Replace(Affinity::After);

    #[test]
    fn only_a_missing_master_candidate_falls_back_to_the_chapter_directory() {
        let master = file("原稿/main");
        let chapter = file("原稿/章/概要");
        let first = file("原稿/付録");
        let local = file("原稿/章/付録");
        let mut assembly = Assembly::new("127.0.0.1:1".parse().unwrap(), master.locator);
        assembly.cache_left = 0;
        let input = |file, text: &str| {
            Arc::new(Input {
                file,
                base: DocumentSnapshot::new("保存版".into()),
                text: text.into(),
            })
        };
        let path = first.locator.relative_path.clone();
        assembly.lookups.insert(path.clone(), Lookup::Missing);
        assembly.lookups.insert(
            local.locator.relative_path.clone(),
            Lookup::Loaded(input(local.clone(), "保存版")),
        );
        let resolve = |a: &mut Assembly| smol::block_on(a.input(&chapter.locator, "付録"));
        assert_eq!(resolve(&mut assembly).unwrap().file.id, local.id);
        assembly
            .lookups
            .insert(path, Lookup::Unreadable(first.id.clone()));
        assert!(resolve(&mut assembly).is_none());
        let draft = input(first, "下書き");
        assembly.drafts.insert(draft.file.id.clone(), draft.clone());
        assert!(resolve(&mut assembly).as_ref() == Some(&draft));
    }

    #[test]
    fn only_live_literal_inputs_create_child_segments() {
        let source = concat!(
            "% \\input{除外}\r\n",
            "\\verb|\\input{除外}|\r\n",
            "\\begin{verbatim}\\include{除外}\\end{verbatim}\r\n",
            "進捗 50\\% \\input% 続き\r\n {./章/節} % \\input{除外}\r\n",
        );
        let (display, map) = assemble(source, &[("除外", "誤り"), ("章/節", "正しい本文")]);
        assert_eq!(
            display,
            source.replace("\\input% 続き\r\n {./章/節}", "正しい本文\n")
        );
        let owners = map
            .segments
            .iter()
            .filter_map(|s| s.origin.as_deref())
            .collect::<Vec<_>>();
        assert_eq!(owners, ["章/節"]);
    }

    #[test]
    fn inline_inputs_keep_each_side_of_the_boundary_and_nested_offsets() {
        let root = "親\\input{章/序}終";
        let mut chapter = "冒頭\\input 共通.tex% 注\n結び".to_owned();
        let mut main = root.to_owned();
        let (mut display, mut map) = assemble(
            root,
            &[
                ("章/序", &chapter),
                ("共通", "$a$"),
                ("章/共通", "同名の別稿"),
            ],
        );
        assert_eq!(display, "親冒頭$a$\n% 注\n結び\n終");
        let at = "親".len();
        assert!(map
            .owner(SourceRange::new(0, at + "冒".len()), TYPE)
            .is_none());
        for (affinity, text, origin) in [
            (Affinity::After, "新", Some("章/序")),
            (Affinity::Before, "の", None),
        ] {
            let edit = SourceEdit {
                range: SourceRange::new(at, at),
                replacement: text.into(),
            };
            let action = EditAction::Replace(affinity);
            let i = map.owner(edit.range, action).unwrap();
            assert_eq!(map.segments[i].origin.as_deref(), origin);
            let file = if origin.is_some() {
                &mut chapter
            } else {
                &mut main
            };
            map.replace(&display, &edit, action, i, file).unwrap();
            edit.apply_to(&mut display).unwrap();
        }
        let edit = replacement(&display, "結び", "結論");
        let i = map.owner(edit.range, TYPE).unwrap();
        map.replace(&display, &edit, TYPE, i, &mut chapter).unwrap();
        assert_eq!(chapter, "新冒頭\\input 共通.tex% 注\n結論");
        assert_eq!(main, "親の\\input{章/序}終");
    }

    #[test]
    fn repeated_empty_input_cannot_acquire_a_draft_at_one_occurrence() {
        let (display, mut map) = assemble(r"\input{空}中\input{空}", &[("空", "")]);
        let at = 0;
        let action = EditAction::Replace(Affinity::Before);
        let edit = SourceEdit {
            range: SourceRange::new(at, at),
            replacement: "新".into(),
        };
        let mut child = String::new();
        if let Some(i) = map.owner(edit.range, action) {
            assert!(map
                .replace(&display, &edit, action, i, &mut child)
                .is_none());
        }
        assert!(child.is_empty() && map.undo.is_empty());
    }

    #[test]
    fn visible_child_owns_ctrl_home_and_end_insertions() {
        let master = "\\begin{document}\n\\input{章}\\end{document}";
        let body = "測定値\n";
        let (display, map) = assemble(master, &[("章", body)]);
        let start = display.find("測定値").unwrap();
        for byte in [start, start + body.len()] {
            for affinity in [Affinity::Before, Affinity::After] {
                let at = SourceRange::new(byte, byte);
                let owner = map.owner(at, EditAction::Replace(affinity)).unwrap();
                assert_eq!(map.segments[owner].origin.as_deref(), Some("章"));
            }
        }
    }

    #[test]
    fn unresolved_inputs_do_not_hide_later_math_or_own_edits() {
        for directive in [
            r"\input{不在}",
            r"\include{不在}",
            "\\input% 保留\n{不在}",
            r"\input{巡回}",
        ] {
            let source = format!(
                "\\documentclass{{article}}\n\\begin{{document}}\n前文\n{directive}\n\
                 \\input{{章/測定}}\n\\end{{document}}"
            );
            let (display, mut map) = assemble(
                &source,
                &[
                    ("巡回", r"参照 \input{巡回}"),
                    ("章/測定", "測定値は $x+1$ である。"),
                ],
            );
            let snapshot = sudare_math::core::Snapshot::parse(display.clone());
            assert!(
                snapshot.nodes().iter().any(|node| {
                    node.math_spans().is_some() && node.span.slice(&display) == Some("$x+1$")
                }),
                "{directive}: {:?}",
                snapshot.nodes()
            );
            let name = if directive.contains("巡回") {
                "巡回"
            } else {
                "不在"
            };
            assert!(map
                .owner(replacement(&display, name, "").range, TYPE)
                .is_none());
            let mut child = "測定値は $x+1$ である。".to_owned();
            let edit = replacement(&display, "x+1", "x+2");
            let i = map.owner(edit.range, TYPE).unwrap();
            assert_eq!(map.segments[i].origin.as_deref(), Some("章/測定"));
            map.replace(&display, &edit, TYPE, i, &mut child).unwrap();
            assert_eq!(child, "測定値は $x+2$ である。");
        }
    }

    #[test]
    fn opening_comments_remain_visible_and_mapped_with_or_without_a_title() {
        for title in ["", "\\maketitle\r\n"] {
            let original = format!(
                "\\documentclass{{article}}\r\n\\title{{Title}}\r\n\\begin{{document}}\r\n\
                 % 最初のメモ\r\n{title}本文 50\\% % 行末\r\n\\end{{document}}\r\n"
            );
            let mut manuscript = Manuscript::default();
            manuscript.append(&original, 0..original.len(), None);
            let (visible, _) = manuscript.prepare_preview();
            let body = visible.slice(&manuscript.text).unwrap();
            assert!(body.starts_with("% 最初のメモ\r\n"));
            assert_eq!(body.contains(r"\section*{Title}"), !title.is_empty());
            let (mut display, mut map) = assemble(&original, &[]);
            let mut saved = original.clone();
            for (needle, value) in [("メモ", "注記を変更"), ("行末", "末尾")] {
                let edit = replacement(&display, needle, value);
                let index = map.owner(edit.range, TYPE).unwrap();
                map.replace(&display, &edit, TYPE, index, &mut saved)
                    .unwrap();
                edit.apply_to(&mut display).unwrap();
            }
            assert_eq!(
                saved,
                original
                    .replace("メモ", "注記を変更")
                    .replace("行末", "末尾")
            );
            assert_eq!(assemble(&saved, &[]).0, display);
        }
    }

    #[test]
    fn front_matter_edits_map_in_both_orders_and_survive_reassembly() {
        let summary = "\\begin{abstract}\r\n概要 $n$ and \\input{part}\r\n\\end{abstract}";
        for front in [
            format!("{summary}\r\n% front matter\r\n\\maketitle"),
            format!("\\maketitle\r\n{summary}"),
        ] {
            let mut root = format!(
                "\\documentclass{{article}}\r\n\\author{{Mori}}\\title[Short]{{題名}}\r\n\
                     \\begin{{document}}\r\n{front}\r\n\\section{{Introduction}}\r\n\\end{{document}}\r\n"
            );
            let original = root.clone();
            let mut child = "paths".to_string();
            let (mut display, mut map) = assemble(&root, &[("part", &child)]);
            let visible = &display[display.find(r"\section*").unwrap()..];
            assert!(visible.starts_with("\\section*{題名}\nMori"));
            assert!(!visible.contains(r"\maketitle"));
            for needle in ["題名", "Mori", "概要", "paths", "Introduction"] {
                assert_eq!(visible.matches(needle).count(), 1);
            }
            for (needle, value, origin) in [
                ("題名", "Long title", None),
                ("Mori", "森", None),
                ("概要", "要約文", None),
                ("paths", "trajectories", Some("part")),
                ("Introduction", "序論", None),
            ] {
                let edit = replacement(&display, needle, value);
                let index = map.owner(edit.range, TYPE).unwrap();
                assert_eq!(map.segments[index].origin.as_deref(), origin);
                let source = if origin.is_some() { &mut child } else { &mut root };
                map.replace(&display, &edit, TYPE, index, source).unwrap();
                edit.apply_to(&mut display).unwrap();
            }
            assert_eq!(
                root,
                original
                    .replace("題名", "Long title")
                    .replace("Mori", "森")
                    .replace("概要", "要約文")
                    .replace("Introduction", "序論")
            );
            assert_eq!(child, "trajectories");
            let (reloaded, _) = assemble(&root, &[("part", &child)]);
            assert_eq!(
                &display[display.find(r"\section*").unwrap()..],
                &reloaded[reloaded.find(r"\section*").unwrap()..]
            );
        }
    }

    #[test]
    fn title_break_and_included_math_round_trip_to_their_own_files() {
        let original = r"\documentclass{article}
\newcommand{\measurex}{d_{\mathrm{x}}}
\title[Short]{First\\
Second}
\begin{document}
\maketitle
\input{part}
\end{document}";
        let mut root = original.to_owned();
        let mut child = String::from(r"\begin{proof}$\measurex\preceq\mathcal B_j$\end{proof}");
        let (mut display, mut map) = assemble(&root, &[("part", &child)]);
        assert!(display.contains(r"\newcommand{\measurex}{d_{\mathrm{x}}}"));
        let visible = |s: &str| s.find(r"\section*").unwrap();
        assert!(display[visible(&display)..].starts_with("\\section*{First\\\\\nSecond}"));
        for (needle, value, owner) in [("Second", "次", None), ("B_j", "Y_{12}", Some("part"))] {
            let edit = replacement(&display, needle, value);
            let index = map.owner(edit.range, TYPE).unwrap();
            assert_eq!(map.segments[index].origin.as_deref(), owner);
            let file = if owner.is_some() { &mut child } else { &mut root };
            map.replace(&display, &edit, TYPE, index, file).unwrap();
            edit.apply_to(&mut display).unwrap();
        }
        assert_eq!(root, original.replace("Second", "次"));
        assert_eq!(child, r"\begin{proof}$\measurex\preceq\mathcal Y_{12}$\end{proof}");
        let (reloaded, _) = assemble(&root, &[("part", &child)]);
        assert_eq!(&display[visible(&display)..], &reloaded[visible(&reloaded)..]);
    }

    #[test]
    fn only_expand_literal_opening_title_commands() {
        for body in [
            r"% \maketitle",
            r"\verb|\maketitle|",
            r"{\maketitle}",
            r"\begin{abstract}unfinished\maketitle",
            r"\begin{abstract}nested \maketitle\end{abstract}",
            r"\begin{abstract}summary\end{abstract}\maketitleextra",
        ] {
            assert!(Manuscript::opening_title(body).is_none(), "{body}");
        }
        let (display, _) = assemble(
            r"\begin{document}\title{Title}\author{Writer}\begin{abstract}Text\end{abstract}\maketitle\end{document}",
            &[],
        );
        assert!(display.ends_with("\\section*{Title}\nWriter\n\\begin{abstract}Text\\end{abstract}"));
    }

    #[test]
    fn mixed_edits_keep_original_offsets_and_wrappers() {
        let mut root = String::from(concat!(
            "\\documentclass{article}\r\n\\author{A}\\title{題}\r\n",
            "\\begin{document}\r\n\\maketitle\r\n",
            "before \\input{part}\r\n\\include{other} after\\end{document}\r\n"
        ));
        let original = root.clone();
        let mut part = String::from("本文 $x$\r\n");
        let (mut display, mut map) = assemble(&root, &[("part", &part), ("other", "$y$")]);
        for (needle, value, id) in [
            ("題", "見出し", None),
            ("A", "著者", None),
            ("本文", "本文です", Some("part")),
            ("$x$", "$x^2$", Some("part")),
            ("after", "後", None),
        ] {
            let edit = replacement(&display, needle, value);
            let index = map.owner(edit.range, TYPE).unwrap();
            assert_eq!(map.segments[index].origin.as_deref(), id);
            let source = if id.is_some() { &mut part } else { &mut root };
            map.replace(&display, &edit, TYPE, index, source).unwrap();
            edit.apply_to(&mut display).unwrap();
        }
        assert_eq!(
            root,
            original
                .replace('題', "見出し")
                .replace("{A}", "{著者}")
                .replace("after", "後")
        );
        assert_eq!(part, "本文です $x^2$\r\n");
        let start = display.find("before").unwrap();
        let end = display.find("$y$").unwrap();
        assert!(map.owner(SourceRange::new(start, end), TYPE).is_none());
        let synthetic = replacement(&display, r"\section*{", "");
        assert!(map.owner(synthetic.range, TYPE).is_none());
    }

    #[test]
    fn stale_and_repeated_inputs_refuse_replacements_without_history() {
        let mut source = "abc".to_owned();
        let (display, mut map) = assemble(r"\input{part}\input{part}", &[("part", "abc")]);
        let edit = replacement(&display, "abc", "def");
        let i = map.owner(edit.range, TYPE).unwrap();
        assert!(map.replace(&display, &edit, TYPE, i, &mut source).is_none());
        assert!(map.undo.is_empty());
        assert_eq!(source, "abc");
        let (display, mut map) = assemble(r"\input{part}", &[("part", "xyz")]);
        let edit = replacement(&display, "xyz", "new");
        let i = map.owner(edit.range, TYPE).unwrap();
        assert!(map.replace(&display, &edit, TYPE, i, &mut source).is_none());
        assert_eq!(source, "abc");
        assert!(map.undo.is_empty());
    }

    #[test]
    fn undo_of_child_deletion_at_parent_boundary_keeps_the_owner() {
        let mut source = "子".to_owned();
        let (mut display, mut map) = assemble(r"parent\input{part}", &[("part", &source)]);
        let delete = replacement(&display, "子", "");
        let i = map.owner(delete.range, TYPE).unwrap();
        map.replace(&display, &delete, TYPE, i, &mut source).unwrap();
        delete.apply_to(&mut display).unwrap();
        let undo = SourceEdit {
            range: SourceRange::new(delete.range.start, delete.range.start),
            replacement: "子".into(),
        };
        assert_eq!(map.owner(undo.range, EditAction::Undo), Some(i));
        map.replace(&display, &undo, EditAction::Undo, i, &mut source)
            .unwrap();
        assert_eq!(source, "子");
        assert_eq!(map.owner(delete.range, EditAction::Redo), Some(i));
    }
}

impl gpui_kit::EventEmitter<StartComment> for Viewer {}
impl gpui_kit::EventEmitter<InspectQuestion> for Viewer {}

impl Viewer {
    fn manuscript_mode(&self) -> bool {
        self.is_tex() && self.is_editable_text() && self.origin.is_none()
            && self.workspace.as_ref().is_some_and(|w| w.source_input().is_none())
    }

    // A restored background tab may already have the saved bytes without
    // ever having rendered its manuscript. Start the projection on activation.
    pub(crate) fn prepare_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.manuscript_mode() {
            self.ensure_manuscript(window, cx);
        }
    }

    pub(crate) fn comment_manuscript<'a>(&self, cx: &'a App) -> Option<&'a SudaRe> {
        if !self.manuscript_mode() {
            return None;
        }
        let editor = self.manuscript_input()?.read(cx);
        editor.beamer().is_none().then_some(editor)
    }

    // Project the selection back to the live root and included drafts. Only
    // mapped bytes belong to the author (e.g. not the synthetic title heading).
    fn comment_spans(&self, range: Range<usize>) -> Vec<Span> {
        let Some(preview) = &self.tex_preview else { return Vec::new() };
        preview.map.segments.iter().filter_map(|segment| {
            let start = segment.expanded.start.max(range.start);
            let end = segment.expanded.end.min(range.end);
            if start >= end { return None; }
            Some(Span {
                path: match &segment.origin {
                    None => None,
                    Some(id) => Some(self.tex_files.get(id)?.file.locator.relative_path.clone()),
                },
                start: segment.source_start + (start - segment.expanded.start),
                bytes: start - range.start..end - range.start,
            })
        }).collect()
    }

    // A projection may mask a preamble or expand multiple files. Include
    // the exact backing bytes and identities in this device-local check.
    pub(crate) fn comment_fingerprint(&self, cx: &App) -> Option<String> {
        self.comment_manuscript(cx)?;
        self.projection_fingerprint(cx)
    }

    pub(super) fn projection_fingerprint(&self, cx: &App) -> Option<String> {
        use sha2::{Digest, Sha256};
        let view = self.manuscript_input()?.read(cx);
        let mut hash = Sha256::new();
        let mut add = |value: &str| {
            hash.update((value.len() as u64).to_le_bytes());
            hash.update(value.as_bytes());
        };
        add(view.source());
        add(&self.remote.as_ref()?.file.id);
        add(&self.document.source);
        let mut files: Vec<_> = self.tex_files.values().collect();
        files.sort_by_key(|f| &f.file.id);
        for input in files {
            add(&input.file.id);
            add(&input.text);
        }
        Some(format!("{:x}", hash.finalize()))
    }

    pub(crate) fn comment_selection(&self, cx: &App) -> Option<Anchor> {
        let view = self.comment_manuscript(cx)?;
        if view.is_composing() { return None; }
        let range = view.selection().range();
        let text = range.slice(view.source())?;
        if text.trim().is_empty() { return None; }
        let range = range.start..range.end;
        let anchor = Anchor {
            projection: self.comment_fingerprint(cx),
            spans: self.comment_spans(range.clone()),
            source: fuzukue_proto::CommentSource {
                context: fuzukue_view::comment_anchor::selection_context(view.source(), &range),
                range, text: text.to_owned(),
            },
        };
        (!anchor.quote().trim().is_empty()).then_some(anchor)
    }

    fn comment_slice<'a>(&'a self, anchor: &Anchor, span: &Span) -> Option<(&'a DocumentFile, &'a str, &'a str)> {
        let (file, text, revision) = if let Some(path) = &span.path {
            let mut inputs = self.tex_files.values().filter(|f| &f.file.locator.relative_path == path);
            let input = inputs.next()?;
            if inputs.next().is_some() { return None; }
            (&input.file, &input.text, &input.base.revision)
        } else {
            let remote = self.remote.as_ref()?;
            (&remote.file, &self.document.source, remote.revision.as_ref()?)
        };
        let end = span.start.checked_add(span.bytes.len())?;
        if text.get(span.start..end)? != anchor.source.text.get(span.bytes.clone())? { return None; }
        Some((file, text, revision))
    }

    // For a local edit verify the mapped working bytes here, then reauthorize
    // the base edition separately. A working buffer is never a saved reference.
    pub(crate) fn comment_editions(&self, anchor: &Anchor) -> Option<Vec<(DocumentFile, String)>> {
        let remote = self.remote.as_ref()?;
        let mut files = vec![(remote.file.clone(), remote.revision.clone()?)];
        for span in &anchor.spans {
            let (file, _, revision) = self.comment_slice(anchor, span)?;
            if let Some((known, base)) = files.iter().find(|(known, _)| known.id == file.id) {
                if known != file || base != revision { return None; }
            } else {
                files.push((file.clone(), revision.into()));
            }
        }
        Some(files)
    }

    // Only assert a saved edition when every mapped span can be proved
    // against its full, unchanged backing file. Never hash projected TeX as
    // a saved source (it can include title markup and expanded inputs).
    pub(crate) fn comment_sources(&self, anchor: &Anchor, thread: &str, cx: &App) -> Option<Vec<SourceReference>> {
        if self.has_unsaved_changes(cx) || self.saving() || self.comment_position(anchor, cx) != Position::Current {
            return None;
        }
        anchor.spans.iter().map(|span| {
            let (file, text, revision) = self.comment_slice(anchor, span)?;
            let end = span.start.checked_add(span.bytes.len())?;
            let bytes = [span.start.try_into().ok()?, end.try_into().ok()?].try_into().ok()?;
            let reference = SourceReference::new(thread, file.id.clone(), text.as_bytes(), SourceLocation::Utf8Span { bytes }).ok()?;
            (reference.sha256() == revision).then_some(reference)
        }).collect()
    }

    pub(crate) fn comment_revision(&self) -> Option<(gpui_kit::EntityId, usize)> {
        let preview = self.tex_preview.as_ref()?;
        Some((preview.view.entity_id(), preview.edits))
    }

    pub(crate) fn comment_position(&self, anchor: &Anchor, cx: &App) -> Position {
        let Some(view) = self.comment_manuscript(cx) else { return Position::Missing };
        anchor.locate(view.source(), || self.comment_spans(anchor.source.range.clone()))
    }

    pub(crate) fn jump_to_question(&mut self, anchor: &Anchor, window: &mut Window, cx: &mut Context<Self>) {
        if anchor.projection.is_some() && anchor.projection == self.comment_fingerprint(cx)
            && self.comment_position(anchor, cx) == Position::Current {
            // A return selection already has a question. Keep the floating
            // Comment button off the next line until the selection changes.
            let range = SourceRange::new(anchor.source.range.start, anchor.source.range.end);
            if let Some(preview) = &mut self.tex_preview {
                if preview.view.update(cx, |view, cx| view.reveal_selection(range, window, cx)) {
                    preview.revealed_question = Some(range);
                    cx.notify();
                }
            }
        }
    }

    pub(crate) fn jump_to_comment(&self, anchor: &Anchor, window: &mut Window, cx: &mut App) {
        let range = match self.comment_position(anchor, cx) {
            Position::Current => anchor.source.range.clone(),
            Position::Changed(Some(range)) => range,
            _ => return,
        };
        if let Some(view) = self.manuscript_input() {
            view.update(cx, |view, cx| {
                view.reveal_selection(SourceRange::new(range.start, range.end), window, cx);
            });
        }
    }
}

impl Viewer {
    pub(super) fn desk_tex_child(
        &mut self,
        path: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(preview) = self.tex_preview.as_ref().filter(|p| !p.loading) else {
            return false;
        };
        let Some(segment) = preview.map.segments.iter().find(|s| {
            !s.expanded.is_empty()
                && s.origin
                    .as_ref()
                    .and_then(|id| self.tex_files.get(id))
                    .is_some_and(|f| f.file.locator.relative_path == path)
        }) else {
            return false;
        };
        let range = SourceRange::new(segment.expanded.start, segment.expanded.end);
        preview
            .view
            .update(cx, |view, cx| view.reveal_selection(range, w, cx))
    }
}
