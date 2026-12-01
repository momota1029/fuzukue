//! PDF mode for the paper column and its card popup.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};

use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    scroll::ScrollableElement as _,
    text::TextView,
    v_flex, ActiveTheme as _, Sizable as _,
};
use gpui_kit::{
    anchored, deferred, div, point, prelude::*, px, Deferred, Entity, Pixels, Point, SharedString,
};
use gpui_pdf::{Highlight, NormRect, PdfEvent, PdfView};
use fuzukue_proto::{ClientMsg, PdfCardRegion};
use sha2::{Digest, Sha256};

use super::{
    icons::Symbol, paper::{theorem_frame, theorem_heading}, CommentTarget, Context, ReadPart, RightPane, Window,
    Workbench,
};

fn paper_project(deck: &Path) -> &Path {
    if deck.file_name().and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("harness"))
    {
        deck.parent().unwrap_or(deck)
    } else {
        deck
    }
}

fn pdf_build_deck(path: &str) -> Option<&str> {
    if path.starts_with("build/entries/") {
        return Some("");
    }
    if let Some((deck, _)) = path.split_once("/build/entries/") {
        return Some(deck);
    }
    let (parent, _) = path.rsplit_once('/')?;
    if parent == "build" {
        Some("")
    } else {
        parent.strip_suffix("/build")
    }
}

fn manuscript_pdf(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        && !path.parent().into_iter().flat_map(Path::iter).any(|part| {
            part.to_str().is_some_and(|part| matches!(part.to_ascii_lowercase().as_str(),
                "reference" | "references" | "review" | "reviews" | "review-frozen" | "submissions"))
        })
}

fn is_review_material(deck: &Path, file: &Path, materials: &[String]) -> bool {
    let deck = if deck == Path::new(".") { Path::new("") } else { deck };
    file.strip_prefix(deck).is_ok_and(|relative| {
        materials.iter().any(|material| relative == Path::new(material))
    })
}

fn output_pdfs<'a>(deck: &str, pdfs: &'a [String], materials: &[String]) -> Vec<&'a String> {
    let deck = Path::new(deck);
    let roots = [Path::new(""), deck, paper_project(deck)];
    let outputs = roots.into_iter().flat_map(|root| [root.join("output"), root.join("local/output")])
        .collect::<Vec<_>>();
    pdfs.iter().filter(|pdf| {
        let path = Path::new(pdf);
        manuscript_pdf(path) && !is_review_material(deck, path, materials)
            && outputs.iter().any(|output| path.starts_with(output))
    }).collect()
}

fn discover_paper_pdf(
    deck: &str, pdfs: &[String], outputs: &[&String], materials: &[String],
) -> Option<String> {
    let deck = Path::new(deck);
    let project_stem = paper_project(deck).file_name().and_then(|name| name.to_str());
    let outputs: HashSet<_> = outputs.iter().map(|path| path.as_str()).collect();

    let mut matches = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for pdf in pdfs {
        let path = Path::new(pdf);
        if !manuscript_pdf(path) || is_review_material(deck, path, materials) {
            continue;
        }
        let relative = path.strip_prefix(deck).ok();
        let in_output = outputs.contains(pdf.as_str());
        // labo-build names the manuscript for the enclosing project.
        let named_output = in_output && path.file_stem().and_then(|name| name.to_str())
            .zip(project_stem)
            .is_some_and(|(stem, project)| stem.eq_ignore_ascii_case(project));
        let priority = match relative {
            Some(relative) if relative.parent() == Some(Path::new("build")) => 0,
            _ if named_output => 1,
            Some(relative) if relative.parent() == Some(Path::new("")) => 2,
            Some(_) if outputs.is_empty() => 3,
            _ => continue,
        };
        matches[priority].push(pdf);
    }

    match matches.iter().find(|tier| !tier.is_empty())?.as_slice() {
        [pdf] => Some((*pdf).clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_paper_pdf_respects_deck_and_ambiguity() {
        let cases: &[(&str, &[&str], Option<&str>)] = &[
            ("\u{672c}", &["\u{672c}/main.PDF", "other/a.pdf"], Some("\u{672c}/main.PDF")),
            ("\u{672c}", &["\u{672c}/output/\u{539f}\u{7a3f} 1.pdf"], None),
            ("\u{672c}", &["output/\u{5225}\u{306e}\u{540d}\u{524d}.pdf"], None),
            ("\u{672c}", &["\u{672c}/output/\u{672c}.pdf", "local/output/nested/\u{672c}.PDF"], None),
            ("\u{672c}", &["\u{672c}/submissions/revision/paper.pdf", "output/references/\u{672c}.pdf"], None),
            ("\u{672c}", &["\u{672c}/build/a.pdf", "\u{672c}/references/b.pdf"], Some("\u{672c}/build/a.pdf")),
            ("\u{672c}", &["\u{672c}/a.pdf", "\u{672c}/b.pdf"], None),
            ("\u{672c}", &["\u{672c}2/a.pdf"], None),
            ("writing/\u{672c}/harness", &["output/\u{672c}.pdf", "references/\u{6587}\u{732e}.pdf"], Some("output/\u{672c}.pdf")),
            ("local/books/\u{672c}/harness", &["local/output/\u{672c}.PDF"], Some("local/output/\u{672c}.PDF")),
            ("writing/book/harness", &["writing/book/output/book.pdf"], Some("writing/book/output/book.pdf")),
            ("writing/book/harness", &["output/book.pdf", "local/output/BOOK.PDF"], None),
            ("\u{672c}", &["\u{672c}/references/\u{6587}\u{732e}.pdf"], None),
        ];
        for &(deck, paths, expected) in cases {
            let paths = paths.iter().map(|path| (*path).to_owned()).collect::<Vec<_>>();
            let outputs = output_pdfs(deck, &paths, &[]);
            assert_eq!(discover_paper_pdf(deck, &paths, &outputs, &[]).as_deref(), expected, "{deck}: {paths:?}");
        }
    }

    #[test]
    fn declared_review_pdf_is_not_a_manuscript_candidate() {
        let deck = "papers/demo";
        let pdfs = vec!["papers/demo/output/referee.pdf".into()];
        let materials = vec!["output/referee.pdf".into()];
        let outputs = output_pdfs(deck, &pdfs, &materials);
        assert!(outputs.is_empty());
        assert_eq!(discover_paper_pdf(deck, &pdfs, &outputs, &materials), None);
    }
}

pub(super) fn pdf_card_highlight() -> gpui_kit::Hsla {
    // PDF pages retain their paper color in both appearance modes.
    gpui_kit::Hsla::from(gpui_kit::rgb(0xc78000)).opacity(0.42)
}

const PDF_CHOICES: &str = "paper_pdf_choices";

type PdfChoices = HashMap<String, HashMap<String, String>>;

pub(super) struct PaperPdfChoices {
    path: Option<PathBuf>,
    choices: PdfChoices,
}

impl PaperPdfChoices {
    pub(super) fn load(settings_path: Option<PathBuf>) -> Self {
        let path = settings_path.map(|path| path.with_extension("state.toml"));
        let choices = path.as_deref()
            .and_then(|path| crate::settings_file::read(path).ok())
            .as_ref()
            .map(Self::read)
            .unwrap_or_default();
        Self { path, choices }
    }

    fn read(state: &toml::Table) -> PdfChoices {
        state.get(PDF_CHOICES).cloned()
            .and_then(|value| value.try_into().ok())
            .unwrap_or_default()
    }

    fn get(&self, workspace: &str, deck: &str) -> Option<&String> {
        self.choices.get(workspace)?.get(deck)
    }

    fn remember(&mut self, workspace: &str, deck: &str, pdf: &str) -> anyhow::Result<()> {
        self.choices.entry(workspace.to_owned()).or_default().insert(deck.to_owned(), pdf.to_owned());
        if let Some(path) = &self.path {
            crate::settings_file::update(path, |state| {
                let mut choices = Self::read(state);
                choices.entry(workspace.to_owned()).or_default().insert(deck.to_owned(), pdf.to_owned());
                let value = toml::Value::try_from(choices)?;
                if state.get(PDF_CHOICES) == Some(&value) {
                    return Ok(false);
                }
                state.insert(PDF_CHOICES.to_owned(), value);
                Ok(true)
            })?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct PaperPdf {
    pub(super) modified: BTreeMap<String, u64>,
    decks: HashMap<String, bool>,
    maps: HashMap<String, (String, String, Vec<PdfCardRegion>)>,
    selected_paths: HashMap<String, String>,
    requested: HashSet<String>,
    source_lookup: Option<SourceLookup>,
    point: Option<(usize, f32, f32)>,
    quote: Option<(usize, String)>,
    pub(super) popup: Option<PdfPopup>,
    pub(super) selection_comment: Option<(CommentTarget, Point<Pixels>)>,
}

struct SourceLookup {
    pdf: String,
    page: usize,
    y: f32,
    digest: Option<String>,
    generation: u64,
}

pub(super) struct PdfPopup {
    pub(super) card: String,
    proof: bool,
    position: Point<Pixels>,
}

pub(super) fn loaded_pdf_digest(view: &Entity<PdfView>, cx: &gpui_kit::App) -> Option<String> {
    view.read(cx).loaded_bytes().map(|bytes| format!("{:x}", Sha256::digest(bytes)))
}

impl Workbench {
    pub(super) fn paper_pdf_visible(&self) -> bool {
        self.right == RightPane::Read
            && !self.document_cards_selected()
            && !self.settings_open
            && !self.reviews_visible()
            && self.paper_pdf.decks.get(&self.deck).copied()
                .unwrap_or_else(|| self.remembered_paper_output().is_some())
    }

    pub(super) fn set_paper_pdf(&mut self, show: bool, cx: &mut Context<Self>) {
        if show {
            let popup_editor = self.paper_pdf.popup.as_ref().is_some_and(|popup| {
                self.card_editor(&popup.card, false).is_some()
                    || self.card_editor(&popup.card, true).is_some()
            });
            if self.card_editor.is_some() && !popup_editor && !self.paper_pdf_visible() {
                self.notice = Some(tr!("paper-save-or-discard-card-edits-before-switching-views").into());
                cx.notify();
                return;
            }
            self.paper_pdf.decks.insert(self.deck.clone(), true);
            self.notice = None;
        } else {
            self.paper_pdf.decks.insert(self.deck.clone(), false);
            self.paper_pdf.selection_comment = None;
        }
        cx.notify();
    }

    pub(super) fn open_paper_pdf_artifact(
        &mut self,
        deck: String,
        path: String,
        cx: &mut Context<Self>,
    ) {
        self.paper_pdf.selected_paths.insert(deck, path.clone());
        self.open_pdf(path, None, cx);
    }

    pub(super) fn invalidate_paper_pdf_maps(&mut self) {
        self.paper_pdf.requested.clear();
        self.paper_pdf.maps.clear();
        self.paper_pdf.source_lookup = None;
    }

    pub(super) fn refresh_other_paper_pdf(
        &mut self,
        deck: &str,
        rebuilt: &str,
        cx: &mut Context<Self>,
    ) {
        if self.protocol >= 10 && self.deck == deck && self.paper_pdf_visible() {
            if let Some(path) = self.paper_pdf_path().filter(|path| path != rebuilt) {
                self.request_pdf_map(&path, cx);
            }
        }
    }

    pub(super) fn request_current_pdf_map(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.paper_pdf_path().as_deref() == Some(path)
            && !self.paper_jobs.contains_key(&(self.deck.clone(), None))
        {
            self.request_pdf_map(path, cx);
        }
    }

    pub(super) fn ensure_standalone_pdf_map(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.protocol >= 10 && self.material_pdf_visible()
            && self.pdf_digest.is_some() && self.pdf_regions().is_none()
        {
            let deck = if self.tex_screen() && self.protocol >= fuzukue_proto::TEX_EDITOR_PROTOCOL {
                self.tex_document().and_then(|doc| doc.deck.as_deref()).map(crate::wire_deck)
            } else {
                pdf_build_deck(path)
            };
            if let Some(deck) = deck.map(str::to_owned) {
                self.request_pdf_map_for(&deck, path, cx);
            }
        }
    }

    fn request_pdf_map(&mut self, path: &str, cx: &mut Context<Self>) {
        let deck = self.deck.clone();
        self.request_pdf_map_for(&deck, path, cx);
    }

    fn request_pdf_map_for(&mut self, deck: &str, path: &str, cx: &mut Context<Self>) {
        if self.paper_pdf.requested.insert(path.to_owned())
            && self
                .out
                .send(ClientMsg::GetPaperPdfMap {
                    deck: deck.into(),
                    pdf: path.into(),
                })
                .is_err()
        {
            self.paper_pdf.requested.remove(path);
            cx.notify();
        }
    }

    fn remembered_paper_output(&self) -> Option<&String> {
        self.workspaces.active.as_deref()
            .and_then(|workspace| self.paper_pdf_choices.get(workspace, &self.deck))
            .filter(|pdf| self.pdfs.contains(pdf))
    }

    fn review_material_paths(&self) -> &[String] {
        self.paper_info.as_ref().map_or(&[], |info| info.review_materials.as_slice())
    }

    pub(super) fn paper_pdf_path(&self) -> Option<String> {
        if let Some(pdf) = self.paper_pdf.selected_paths.get(&self.deck)
            .or_else(|| self.remembered_paper_output())
            .or_else(|| self.built_pdfs.get(&self.deck))
        {
            return Some(pdf.clone());
        }
        let build = if self.deck.is_empty() {
            "build/".into()
        } else {
            format!("{}/build/", self.deck)
        };
        let materials = self.review_material_paths();
        for name in ["paper.pdf", "full.pdf", "book.pdf"] {
            let path = format!("{build}{name}");
            if self.pdfs.contains(&path)
                && !is_review_material(Path::new(&self.deck), Path::new(&path), materials)
            {
                return Some(path);
            }
        }
        let outputs = output_pdfs(&self.deck, &self.pdfs, materials);
        discover_paper_pdf(&self.deck, &self.pdfs, &outputs, materials).or_else(|| {
            match self.declared_paper_outputs().as_slice() {
                [pdf] => Some((*pdf).clone()),
                _ => None,
            }
        })
    }

    fn choose_paper_output(&mut self, path: String, cx: &mut Context<Self>) {
        let deck = self.deck.clone();
        if let Some(workspace) = self.workspaces.active.as_deref() {
            if let Err(error) = self.paper_pdf_choices.remember(workspace, &deck, &path) {
                eprintln!("Could not save manuscript PDF selection: {error:#}");
            }
        }
        self.open_paper_pdf_artifact(deck, path, cx);
    }

    pub(super) fn ensure_paper_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.paper_pdf_visible() {
            return;
        }
        let Some(path) = self.paper_pdf_path() else {
            return;
        };
        self.remember_paper_pdf_material(&path, cx);
        if self.pdf_path.as_ref() != Some(&path) {
            self.load_pdf(path.clone(), Some(window), cx);
        }
        if let Some((_, view)) = &self.pdf {
            view.update(cx, |pdf, cx| pdf.set_outline_enabled(false, cx));
        }
        if self.protocol >= 10 && !self.paper_pdf.maps.contains_key(&path) {
            self.request_pdf_map(&path, cx);
        }
    }

    pub(super) fn receive_paper_pdf_map(
        &mut self,
        deck: String,
        pdf: String,
        digest: String,
        regions: Vec<PdfCardRegion>,
        rebuilt: bool,
        cx: &mut Context<Self>,
    ) {
        let requested = self.paper_pdf.requested.remove(&pdf);
        if rebuilt {
            self.built_pdfs.insert(deck.clone(), pdf.clone());
        } else if !requested {
            return;
        }
        if rebuilt && self.pdf_path.as_ref() == Some(&pdf) && self.pdf_digest.as_ref() != Some(&digest) {
            if self.pdf.is_some() {
                self.reload_pdf(pdf.clone(), cx);
            } else if rebuilt {
                self.pdf_path = None;
            }
        }
        self.paper_pdf.maps.insert(pdf, (deck, digest, regions));
        self.highlight_pdf_popup(cx);
    }

    pub(super) fn pdf_regions(&self) -> Option<&[PdfCardRegion]> {
        let (_, digest, regions) = self.paper_pdf.maps.get(self.pdf_path.as_ref()?)?;
        (self.pdf_digest.as_ref()? == digest).then_some(regions.as_slice())
    }

    pub(super) fn activate_loaded_pdf(&mut self, path: &str, digest: Option<String>, cx: &mut Context<Self>) {
        self.pdf_digest = digest;
        self.paper_pdf.selection_comment = None;
        self.paper_pdf.point = None;
        self.paper_pdf.quote = None;
        self.highlight_pdf_popup(cx);
        self.ensure_standalone_pdf_map(path, cx);
        cx.notify();
    }

    pub(super) fn on_pdf_event(
        &mut self,
        path: &str,
        view: &Entity<PdfView>,
        event: &PdfEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            PdfEvent::LockChanged => {
                self.activate_loaded_pdf(path, loaded_pdf_digest(view, cx), cx);
            }
            PdfEvent::ReadingPositionChanged => {
                self.capture_material_positions(cx);
                cx.notify();
            }
            PdfEvent::PageClicked { page, x, y, secondary: false, click_count: 1, .. }
                if self.material_pdf_visible() =>
            {
                self.material_navigation_changed();
                self.paper_pdf.point = Some((*page, *x, *y));
                cx.notify();
            }
            PdfEvent::PageClicked {
                page,
                x,
                y,
                position,
                secondary: false,
                click_count: 1,
                ..
            } if self.paper_pdf_visible() => {
                if self.paper_pdf.popup.is_some() {
                    self.dismiss_pdf_popup(cx);
                } else if view.read(cx).page_ready(*page) {
                    self.open_pdf_popup(*page, *x, *y, *position, cx);
                }
            }
            PdfEvent::ViewportClicked if self.paper_pdf_visible() => self.dismiss_pdf_popup(cx),
            PdfEvent::SelectionCleared => {
                let comment = self.paper_pdf.selection_comment.take();
                let quote = self.paper_pdf.quote.take();
                if comment.is_some() || quote.is_some() {
                    cx.notify();
                }
            }
            PdfEvent::PageTextSelected { page, x, y, text, .. }
                if self.material_pdf_visible() && self.pdf_path.as_deref() == Some(path) =>
            {
                self.material_navigation_changed();
                self.paper_pdf.point = Some((*page, *x, *y));
                self.paper_pdf.quote = Some((*page, text.clone()));
                cx.notify();
            }
            PdfEvent::PageTextSelected {
                page,
                x,
                y,
                position,
                text,
            } if self.paper_pdf_visible() && self.pdf_path.as_deref() == Some(path) => {
                // Preserve the draft if the card editor was already open.
                let editing_popup = self.paper_pdf.popup.as_ref().is_some_and(|popup| {
                    self.card_editor(&popup.card, false).is_some()
                        || self.card_editor(&popup.card, true).is_some()
                });
                if !editing_popup {
                    self.dismiss_pdf_popup(cx);
                }
                if let Some((card, proof)) = self.pdf_card_at(*page, *x, *y) {
                    let quote = text.replace('\\', "\\\\").replace('$', "\\$");
                    let target = CommentTarget { card, proof, quote: Some(quote), source: None };
                    self.paper_pdf.selection_comment = Some((target, *position));
                    cx.notify();
                }
            }
            PdfEvent::PageClicked {
                page,
                x,
                y,
                secondary: true,
                click_count: 1,
                ..
            } if self.pdf_lookup_visible(path) => {
                self.material_navigation_changed();
                self.locate_pdf_point(path, *page, *x, *y, cx);
            }
            _ => {}
        }
    }

    pub(super) fn invalidate_material_pdf_map(&mut self, path: &str) {
        self.paper_pdf.maps.remove(path);
        self.paper_pdf.requested.remove(path);
        self.material_navigation_changed();
    }

    pub(super) fn legacy_pdf_lookup_error(&mut self, message: &str) {
        if message.starts_with("synctex") || message.starts_with("pdfinfo") {
            self.paper_pdf.source_lookup = None;
        }
    }

    fn locate_pdf_point(&mut self, path: &str, page: usize, x: f32, y: f32, cx: &mut Context<Self>) {
        if !self.tex_screen() {
            if let Some((deck, card, proof)) = self.mapped_material_card(page, x, y) {
                if deck == self.deck && self.paper_pdf_visible() {
                    self.jump_to_pdf_card(card, proof, cx);
                } else {
                    let standalone = self.right == RightPane::Pdf;
                    self.open_card_material(deck, card, proof, Some((path.into(), page)), cx);
                    self.from_pdf = standalone;
                }
                return;
            }
        }
        // The legacy response identifies only the PDF. Retain the pending
        // request until its reply arrives, even when leaving the originating tab.
        if self.paper_pdf.source_lookup.is_none()
            && self.out.send(ClientMsg::LocatePdf { pdf: path.into(), page, x, y }).is_ok()
        {
            self.paper_pdf.source_lookup = Some(SourceLookup {
                pdf: path.into(), page, y, digest: self.pdf_digest.clone(), generation: self.material_generation(),
            });
        }
    }

    fn mapped_material_card(&self, page: usize, x: f32, y: f32) -> Option<(String, String, bool)> {
        let path = self.pdf_path.as_ref()?;
        let (deck, digest, regions) = self.paper_pdf.maps.get(path)?;
        if self.pdf_digest.as_ref() != Some(digest) {
            return None;
        }
        let region = regions.iter().filter(|region| {
            let [left, top, w, h] = region.rect;
            region.page == page && (left..=left + w).contains(&x) && (top..=top + h).contains(&y)
        }).min_by(|a, b| (a.rect[2] * a.rect[3]).total_cmp(&(b.rect[2] * b.rect[3])))?;
        Some((deck.clone(), region.card.clone(), region.proof))
    }

    pub(super) fn render_material_pdf_actions(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        h_flex().flex_wrap().gap_1()
            .child(Button::new("material-pdf-locate").ghost().xsmall().label(tr!("material-locate"))
                .disabled(self.paper_pdf.point.is_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    if let (Some(path), Some((page, x, y))) = (this.pdf_path.clone(), this.paper_pdf.point) {
                        this.locate_pdf_point(&path, page, x, y, cx);
                    }
                })))
            .when(self.paper_pdf.point.is_some(), |row| row.child(
                Button::new("material-pdf-draft").ghost().xsmall().label(tr!("material-draft"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let (Some(path), Some((page, _, _))) = (this.pdf_path.clone(), this.paper_pdf.point) {
                            let quote = this.paper_pdf.quote.as_ref().and_then(|(from, quote)| (*from == page).then(|| quote.clone()));
                            let location = crate::materials::pdf_quote_location(&path, page);
                            this.draft_material_quote(&location, quote.as_deref().unwrap_or(""), window, cx);
                        }
                    }))))
    }

    fn pdf_lookup_visible(&self, path: &str) -> bool {
        self.pdf_path.as_deref() == Some(path)
            && (self.paper_pdf_visible() || self.material_pdf_visible())
    }

    pub(super) fn on_pdf_source_location(
        &mut self,
        pdf: String,
        file: String,
        line: u64,
        card: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(lookup) = self.paper_pdf.source_lookup.as_ref().filter(|lookup| lookup.pdf == pdf) else { return };
        let current = lookup.generation == self.material_generation()
            && lookup.digest == self.pdf_digest && self.pdf_lookup_visible(&pdf);
        let (page, y) = (lookup.page, lookup.y);
        self.paper_pdf.source_lookup = None;
        if !current {
            return;
        }
        let deck = pdf_build_deck(&pdf).filter(|deck| {
            self.paper_deck(deck) || *deck == self.deck
                || self.paper_pdf.maps.get(&pdf).is_some_and(|(mapped, _, _)| mapped == deck)
        });
        let tex = crate::materials::relative_path(&file).filter(|file| crate::materials::is_tex(file));
        if let Some(file) = tex {
            let line = line as usize;
            if let Some((_, view)) = self.pdf.as_ref().filter(|(path, _)| path == &pdf) {
                view.update(cx, |view, cx| view.center_on_position(page, y, cx));
            }
            self.open_synced_tex(file, crate::source::SourceCenter::SyncTexLine(line), window, cx);
        } else if let (Some(deck), Some(card)) = (deck, card.as_ref()) {
            if self.paper_pdf_visible() && deck == self.deck {
                self.jump_to_pdf_card(card.clone(), file.ends_with("proof.tex"), cx);
            } else {
                self.open_card_material(deck.into(), card.clone(), file.ends_with("proof.tex"), Some((pdf, page)), cx);
            }
        } else if file.is_empty() {
            self.notice = Some(tr!("material-no-source").into());
            cx.notify();
        } else {
            let line = line.to_string();
            self.notice = Some(
                match card {
                    Some(id) => tr!("workbench-source-card-missing", file = file, line = line, id = id),
                    None => tr!("workbench-is-outside-any-card", file = file, line = line),
                }
                .into(),
            );
        }
    }

    fn jump_to_pdf_card(&mut self, card: String, proof: bool, cx: &mut Context<Self>) {
        if let Some(popup) = self.paper_pdf.popup.take() {
            // Keep the popup editor in the paper card view, including proof drafts.
            if self.card_editor(&popup.card, true).is_some() {
                self.open_proofs
                    .entry(self.deck.clone())
                    .or_default()
                    .insert(popup.card.clone());
                self.remeasure_card(&popup.card);
            }
            self.highlight_pdf_popup(cx);
        }
        let show_proof = proof || self.card_editor(&card, true).is_some();
        self.scroll_paper_to_card(card.clone(), show_proof, cx);
        if self.right == RightPane::Read {
            self.highlight_paper_card(card, cx);
        }
        self.from_pdf = false;
        self.notice = None;
    }

    fn pdf_card_at(&self, page: usize, x: f32, y: f32) -> Option<(String, bool)> {
        self.pdf_regions()
            .into_iter()
            .flatten()
            .filter(|region| {
                let [left, top, w, h] = region.rect;
                region.page == page
                    && (left..=left + w).contains(&x)
                    && (top..=top + h).contains(&y)
                    && self.cards.iter().any(|card| card.id == region.card)
            })
            .min_by(|a, b| (a.rect[2] * a.rect[3]).total_cmp(&(b.rect[2] * b.rect[3])))
            .map(|region| (region.card.clone(), region.proof))
    }

    fn open_pdf_popup(
        &mut self,
        page: usize,
        x: f32,
        y: f32,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if let Some((card, proof)) = self.pdf_card_at(page, x, y) {
            self.load_card_content(card.clone(), cx);
            self.paper_pdf.popup = Some(PdfPopup { card, proof, position });
            self.highlight_pdf_popup(cx);
            cx.notify();
        }
    }

    pub(super) fn dismiss_pdf_popup(&mut self, cx: &mut Context<Self>) {
        self.paper_pdf.point = None;
        self.paper_pdf.quote = None;
        if self.paper_pdf.selection_comment.take().is_some() {
            cx.notify();
        }
        let Some(popup) = self.paper_pdf.popup.take() else {
            return;
        };
        if self.card_editor(&popup.card, false).is_some()
            || self.card_editor(&popup.card, true).is_some()
        {
            self.cancel_card_edit(cx);
        }
        self.highlight_pdf_popup(cx);
        cx.notify();
    }

    fn highlight_pdf_popup(&self, cx: &mut Context<Self>) {
        let Some((_, view)) = &self.pdf else { return };
        let color = pdf_card_highlight();
        let highlights = self
            .paper_pdf
            .popup
            .iter()
            .flat_map(|popup| {
                self.pdf_regions()
                    .into_iter()
                    .flatten()
                    .filter(move |region| region.card == popup.card)
                    .enumerate()
                    .map(move |(id, region)| {
                        let [x, y, w, h] = region.rect;
                        Highlight {
                            id: id as u64,
                            page: region.page,
                            region: Some(NormRect { x, y, w, h }),
                            quote: String::new(),
                            occurrence: 0,
                            color,
                        }
                    })
            })
            .collect();
        view.update(cx, |view, cx| view.set_highlights(highlights, cx));
    }

    fn declared_paper_outputs(&self) -> Vec<&String> {
        let mut outputs: Vec<_> = self.tabs.iter().flat_map(|tab| &tab.papers)
            .filter(|paper| paper.decks.contains(&self.deck))
            .flat_map(|paper| &paper.pdfs)
            .filter(|pdf| self.pdfs.contains(pdf))
            .collect();
        outputs.sort_unstable();
        outputs.dedup();
        outputs
    }

    pub(super) fn render_paper_pdf(&self, window: &Window, cx: &mut Context<Self>) -> gpui_kit::Div {
        let path = self.paper_pdf_path();
        let root = path.as_deref().and_then(|path| self.tex_root_for_pdf(path));
        let failure = root.and_then(|root| self.render_tex_failure(root, path.as_deref(), window, cx));
        let outdated = path.as_deref().is_some_and(|path| {
            self.tex_pdf_outdated(path)
                || (root.is_none() && self.paper_pdf_build_error().is_some())
        }).then(|| self.render_outdated_pdf(cx));
        let pane = v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().muted)
            .children(outdated)
            .children(self.paper_pdf_build_error().filter(|_| failure.is_none()).map(|error| {
                let message = format!("{}\n{error}", tr!("pdf-build-failed"));
                self.pdf_diagnostic_panel(&message, &format!("Build: {error}"), path.as_deref(), false, window, cx)
            }))
            .children(failure);
        let entry = path.as_ref().and_then(|pdf| {
            let target = self.tabs.iter().flat_map(|tab| &tab.papers).flat_map(|paper| &paper.tex_entries)
                .find(|target| target.deck == self.deck && target.pdf == *pdf)?;
            Some(Path::new(&target.tex).strip_prefix(&self.deck).ok()?.to_str()?.to_owned())
        });
        let build = Button::new("build-paper-pdf")
            .small()
            .label(tr!("paper-build-pdf"))
            .disabled(self.paper_jobs.contains_key(&(self.deck.clone(), None)))
            .on_click(cx.listener(move |this, _, _, _| {
                let _ = this.out.send(ClientMsg::BuildPaper { deck: this.deck.clone(), entry: entry.clone() });
            }));
        let mut toolbar = h_flex().flex_shrink_0().p_2().gap_2().child(build);
        let declared = self.declared_paper_outputs();
        if declared.len() > 1 {
            use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
            let choices: Vec<_> = declared.into_iter().cloned().collect();
            let entity = cx.weak_entity();
            toolbar = toolbar.child(Button::new("paper-pdf-outputs").small().label(tr!("paper-output-pdfs"))
                .dropdown_menu(move |mut menu, _, _| {
                    for pdf in &choices {
                        let pdf = pdf.clone();
                        let entity = entity.clone();
                        menu = menu.item(PopupMenuItem::new(pdf.clone()).on_click(move |_, _, cx| {
                            let _ = entity.update(cx, |this, cx| this.choose_paper_output(pdf.clone(), cx));
                        }));
                    }
                    menu
                }));
        }
        if let Some((_, view)) = self.pdf.as_ref().filter(|(pdf, _)| Some(pdf) == path.as_ref()) {
            // The viewer fills its parent. Give it only the space below the toolbar
            // so the PDF viewport and its drag-scroll edges stay inside the pane.
            return pane.child(toolbar).child(
                div().flex_1().min_h_0().overflow_hidden().child(view.clone())
            );
        }

        let body = v_flex().flex_1().min_h_0().p_4().gap_2().text_sm()
            .text_color(cx.theme().muted_foreground);
        if path.is_some() {
            return pane.child(toolbar).child(body.children(self.pdf_status.as_ref()
                .map(|status| self.pdf_open_status_panel(status, path.as_deref(), window, cx))));
        }
        let browse = Button::new("choose-paper-pdf")
            .small()
            .label(tr!("paper-choose-pdf"))
            .on_click(cx.listener(|this, _, window, cx| this.open_file_browser(window, cx)));
        let pane = pane.child(toolbar.child(browse));
        let mut candidates = output_pdfs(&self.deck, &self.pdfs, self.review_material_paths());
        candidates.extend(self.declared_paper_outputs());
        candidates.sort_unstable();
        candidates.dedup();
        candidates.sort_by_key(|path| (Reverse(self.paper_pdf.modified.get(*path).copied()), *path));
        if candidates.is_empty() {
            return pane.child(body.child(tr!("paper-no-pdf-has-been-built")));
        }
        pane.child(body.child(tr!("paper-output-pdfs")).child(
            v_flex().flex_1().min_h_0().gap_1().pr_4()
                .children(candidates.into_iter().enumerate().map(|(index, path)| {
                    let path = path.clone();
                    Button::new(SharedString::from(format!("paper-output-pdf-{index}")))
                        .small()
                        .label(path.clone())
                        .on_click(cx.listener(move |this, _, _, cx| this.choose_paper_output(path.clone(), cx)))
                }))
                .overflow_y_scrollbar()
                .id("paper-output-pdfs")
        ))
    }

    pub(super) fn render_pdf_popup(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        if !self.paper_pdf_visible() {
            return None;
        }
        if let Some((target, position)) = &self.paper_pdf.selection_comment {
            let target = target.clone();
            let viewport = window.viewport_size();
            let x = (position.x + px(8.)).clamp(px(8.), (viewport.width - px(128.)).max(px(8.)));
            let y = (position.y + px(8.)).clamp(px(8.), (viewport.height - px(40.)).max(px(8.)));
            return Some(deferred(anchored().position(point(x, y)).child(
                div().id("pdf-selection-comment").occlude().child(
                    Button::new("comment-pdf-selection")
                        .small()
                        .label(tr!("paper-comment"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.paper_pdf.selection_comment = None;
                            this.start_comment(target.clone(), window, cx);
                        })),
                ),
            )).with_priority(1));
        }
        let popup = self.paper_pdf.popup.as_ref()?;
        let id = &popup.card;
        let proof = popup.proof;
        let card = self.cards.iter().find(|card| &card.id == id)?;
        let theme = cx.theme().clone();
        let entity = cx.entity();
        let theorem = theorem_heading(&card.kind, id, &card.title, self.doc_references.as_ref());
        let boxed = theorem.is_some();
        let title = theorem.unwrap_or_else(|| {
            if card.title.is_empty() {
                id.clone()
            } else {
                card.title.clone()
            }
        });
        let title = TextView::markdown(
            SharedString::from(format!("pdf-card-heading-{id}")),
            self.display_card_tex(&title).markdown,
        )
        .markdown_extensions(super::math::extensions_with_macros(&self.doc_math_macros))
        .selectable(false);
        let edit_proof = proof && card.edit_proof.is_some();
        let editor = self.card_editor(id, edit_proof);
        let viewport = window.viewport_size();
        let max_height = viewport.height * 0.65;
        let editor_height = (max_height - px(122.)).clamp(px(96.), px(440.));
        let preview = v_flex()
            .min_w_0()
            .gap_2()
            .when(boxed && !proof && editor.is_none(), |preview| {
                theorem_frame(preview, cx)
            })
            .child(self.appearance.style_paper(div()).font_bold().child(title))
            .when(proof, |preview| {
                preview.child(div().text_sm().child(tr!("paper-proof")))
            })
            .map(|preview| {
                if let Some(editor) = editor {
                    preview.child(self.render_card_editor(editor, &entity, editor_height, cx))
                } else {
                    preview.children(self.render_read_text(id, proof, &entity, cx))
                        .children(self.card_body_status(id, &entity, cx))
                }
            });
        let actions = h_flex().gap_1().flex_wrap()
            .children((!card.external && editor.is_none()).then(|| self.card_history_button(format!("pdf-history-{id}"), id, entity.downgrade())).flatten());
        let source = if edit_proof {
            &card.edit_proof
        } else {
            &card.edit_body
        };
        let actions = actions.children(
            source
                .as_ref()
                .filter(|_| self.protocol >= 9 && editor.is_none())
                .map(|source| {
                    let source = source.clone();
                    let part = ReadPart {
                        card: id.clone(),
                        proof: edit_proof,
                    };
                    Button::new("edit-pdf-card")
                        .small()
                        .label(tr!("paper-edit"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_card_edit(part.clone(), source.clone(), window, cx)
                        }))
                }),
        );
        let target = CommentTarget {
            card: id.clone(),
            quote: None,
            source: None,
            proof,
        };
        let card = id.clone();
        let actions = actions
            .child(
                Button::new("comment-pdf-card")
                    .ghost()
                    .small()
                    .label(tr!("paper-comment"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_comment(target.clone(), window, cx);
                    })),
            )
            .child(
                Button::new("open-pdf-card")
                    .ghost()
                    .small()
                    .label(tr!("paper-open-as-card"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.scroll_paper_to_card(card.clone(), proof, cx)
                    })),
            );
        let margin = px(8.);
        let width = (viewport.width * 0.44)
            .clamp(px(300.), px(560.))
            .min(viewport.width - 2. * margin);
        let right = popup.position.x + px(10.);
        let left = popup.position.x - width - px(10.);
        let max_x = viewport.width - width - margin;
        let x = if right <= max_x { right } else { left }.clamp(margin, max_x);
        let y = (popup.position.y + px(10.))
            .clamp(margin, (viewport.height - max_height - margin).max(margin));
        let panel = v_flex()
            .id("pdf-card-popup")
            .occlude()
            .w(width)
            .max_h(max_height)
            .p_3()
            .gap_2()
            .rounded_lg()
            .shadow_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(
                h_flex().justify_between().child(actions).child(
                    Button::new("close-pdf-card")
                        .ghost()
                        .small()
                        .icon(Symbol::X.icon())
                        .accessibility_label(tr!("paper-close"))
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_pdf_popup(cx))),
                ),
            )
            .child(
                div()
                    .min_h_0()
                    .pr_4()
                    .child(preview)
                    .overflow_y_scrollbar()
                    .id("pdf-card-content"),
            );
        Some(deferred(anchored().position(point(x, y)).child(panel)).with_priority(1))
    }
}
#[cfg(test)]
mod selection_tests;
