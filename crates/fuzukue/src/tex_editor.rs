use std::collections::{HashMap, HashSet};

use fuzukue_proto::{ClientMsg, TEX_EDITOR_PROTOCOL, TexBuildStatus, TexDocument};
use gpui_kit::{AnyElement, Context, IntoElement, SharedString, Window, div, prelude::*, px};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::base::Selectable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants};

use crate::Workbench;

pub(super) fn is_tex_input(path: &str) -> bool {
    std::path::Path::new(path).extension().and_then(|extension| extension.to_str()).is_some_and(|extension| {
        ["tex", "bib", "sty", "cls"].iter().any(|kind| extension.eq_ignore_ascii_case(kind))
    })
}

#[derive(Default)]
pub(super) struct TexEditor {
    pending: HashMap<String, u64>,
    forward: Option<(u64, u64, bool)>,
    forward_center: Option<(String, u64, usize, f32)>,
    pub(super) linked_root: Option<(String, TexDocument)>,
    resolved: HashMap<String, Resolution>,
    builds: HashMap<String, TexBuildStatus>,
    stale_pdfs: HashSet<String>,
    build_details: bool,
    pub(super) line_open: bool,
}

struct Resolution {
    roots: Vec<TexDocument>,
    message: Option<String>,
    cards: Vec<fuzukue_proto::TexCardLink>,
}

impl TexEditor {
    pub(super) fn document(&self, path: &str) -> Option<&TexDocument> {
        let roots = self.resolved.get(path).map(|resolution| resolution.roots.as_slice()).unwrap_or_default();
        if let Some((_, document)) = self.linked_root.as_ref().filter(|(linked, _)| path == linked) {
            return roots.iter().find(|root| root.root == document.root).or(Some(document));
        }
        match roots {
            [document] => Some(document),
            _ => None,
        }
    }

    pub(super) fn disconnect(&mut self) {
        self.pending.clear();
        self.forward = None;
        self.forward_center = None;
    }
}

impl Workbench {
    pub(super) fn resolve_tex_source(&mut self, path: String, root: Option<String>) {
        if root.is_none() && (self.source.tex.resolved.contains_key(&path)
            || self.source.tex.pending.contains_key(&path))
        {
            return;
        }
        self.request_tex_resolution(path, root);
    }

    fn request_tex_resolution(&mut self, path: String, root: Option<String>) {
        if self.protocol < TEX_EDITOR_PROTOCOL { return; }
        let request = self.source.id();
        if self.out.send(ClientMsg::ResolveTex { request, path: path.clone(), root }).is_ok() {
            self.source.tex.pending.insert(path, request);
        }
    }

    pub(super) fn refresh_tex_source(&mut self, path: String) {
        if let Some(resolution) = self.source.tex.resolved.get_mut(&path) {
            resolution.cards.retain(|link| link.lines.is_none());
        }
        self.request_tex_resolution(path, None);
    }

    pub(super) fn on_tex_resolved(&mut self, request: u64, roots: Vec<TexDocument>, message: Option<String>, cards: Vec<fuzukue_proto::TexCardLink>) {
        let Some(path) = self.source.tex.pending.iter()
            .find(|(_, current)| **current == request).map(|(path, _)| path.clone()) else { return };
        self.source.tex.pending.remove(&path);
        if let Some(timing) = &self.workspaces.switch_timing {
            timing.mark("tex_root_applied");
        }
        let root = match roots.as_slice() { [document] if message.is_none() => Some(document.root.as_str()), _ => None };
        self.manuscript_root_resolved(&path, root, roots.is_empty() || message.is_some());
        if message.is_none() || !self.source.tex.resolved.contains_key(&path) {
            self.source.tex.resolved.insert(path, Resolution { roots, message, cards });
        }
    }

    pub(super) fn tex_resolution_pending(&self, path: &str) -> bool {
        self.source.tex.pending.contains_key(path)
    }

    fn tex_resolution(&self) -> Option<&Resolution> {
        self.source.tex.resolved.get(self.source.active_path()?)
    }

    pub(super) fn tex_document(&self) -> Option<&TexDocument> {
        self.source.tex.document(self.source.active_path()?)
    }

    pub(super) fn resolved_tex_pdf(&self) -> Option<&str> {
        let doc = self.tex_document()?;
        doc.existing_pdf.as_deref()
    }

    pub(super) fn tex_pdf_building(&self, pdf: &str) -> bool {
        self.tex_screen() && self.tex_document().is_some_and(|doc| {
            doc.pdf == pdf && matches!(self.source.tex.builds.get(&doc.root), Some(TexBuildStatus::Building))
        })
    }

    pub(super) fn on_tex_build(&mut self, root: String, status: TexBuildStatus, replaying: bool, cx: &mut Context<Self>) {
        if let TexBuildStatus::Built { pdf, .. } = &status {
            self.source.tex.stale_pdfs.remove(&root);
            let pdf = crate::materials::relative_path(pdf).unwrap_or_else(|| pdf.clone());
            if self.tex_screen() {
                if let Some(previous) = self.tex_document().filter(|doc| doc.root == root && doc.pdf == pdf)
                    .and_then(|doc| doc.existing_pdf.as_ref()).filter(|path| **path != pdf).cloned()
                {
                    self.retain_tex_pdf_position(&previous, &pdf, cx);
                }
            }
            if let Some((_, document)) = &mut self.source.tex.linked_root {
                if document.root == root && document.pdf == pdf {
                    document.existing_pdf = Some(pdf.clone());
                }
            }
            for resolution in self.source.tex.resolved.values_mut() {
                for document in &mut resolution.roots {
                    if document.root == root && document.pdf == pdf {
                        document.existing_pdf = Some(pdf.clone());
                    }
                }
            }
            if !replaying && self.tex_screen() && self.pdf_path.as_deref() == Some(&pdf) {
                self.refresh_open_pdf(pdf, cx);
            }
        }
        self.source.tex.builds.insert(root, status);
        cx.notify();
    }

    pub(super) fn render_narrow_tex_toggle(&self, cx: &mut Context<Self>) -> Button {
        let (id, label) = if self.materials.narrow_tex {
            ("tex-editor-source", tr!("material-tex"))
        } else {
            ("tex-editor-pdf", tr!("material-pdf"))
        };
        Button::new(id).ghost().xsmall().compact().flex_none().label(label)
            .on_click(cx.listener(|this, _, _, cx| this.narrow_tex_preview(cx)))
    }

    pub(super) fn render_tex_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pdf = self.materials.narrow_tex;
        let switch = h_flex().flex_none().p_1().gap_1().rounded_md().bg(cx.theme().muted)
            .children([
                ("tex-editor-source", tr!("material-tex"), false),
                ("tex-editor-pdf", tr!("material-pdf"), true),
            ].into_iter().map(|(id, label, show_pdf)| {
                let selected = pdf == show_pdf;
                Button::new(id).label(label).h(px(32.)).min_w(px(48.))
                    .ghost()
                    .when(selected, |button| button.primary())
                    .selected(selected)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.materials.narrow_tex = show_pdf;
                        cx.notify();
                    }))
            }));
        h_flex().flex_none().px_2().py_1()
            .border_b_1().border_color(cx.theme().sidebar_border)
            .child(switch)
    }

    pub(super) fn tex_build_status(&self) -> Option<&TexBuildStatus> {
        self.source.tex.builds.get(&self.tex_document()?.root)
    }

    pub(super) fn tex_dependency_changed(&mut self, path: &str) {
        if let Some(resolution) = self.source.tex.resolved.get(path) {
            self.source.tex.stale_pdfs.extend(resolution.roots.iter().map(|doc| doc.root.clone()));
        }
        if let Some(doc) = self.tex_document().filter(|doc| doc.root == path) {
            self.mark_tex_pdf_stale(&doc.root.clone());
        }
    }

    pub(super) fn mark_tex_pdf_stale(&mut self, root: &str) {
        self.source.tex.stale_pdfs.insert(root.to_owned());
    }

    pub(super) fn render_tex_build_indicator(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let doc = self.tex_document()?;
        let (label, details): (SharedString, _) = match self.tex_build_status() {
            Some(TexBuildStatus::Building) => (tr!("tex-editor-building").into(), false),
            Some(TexBuildStatus::Failed { .. }) => (tr!("tex-editor-failed").into(), true),
            _ if doc.existing_pdf.is_some() && self.source.tex.stale_pdfs.contains(&doc.root) => {
                (tr!("tex-editor-pdf-stale").into(), false)
            }
            Some(TexBuildStatus::Built { tool: Some(tool), .. }) => {
                (tr!("tex-build-success-tool", tool = tool.as_str()).into(), false)
            }
            _ => return None,
        };
        Some(h_flex().id("tex-editor-build-status").gap_1().min_w_0().text_xs()
            .text_color(cx.theme().muted_foreground).child(div().truncate().child(label))
            .when(details, |status| status.child(Button::new("tex-build-details").ghost().xsmall()
                .label(tr!("source-card-details-open")).on_click(cx.listener(|this, _, _, cx| {
                    this.source.tex.build_details = !this.source.tex.build_details;
                    cx.notify();
                }))))
            .into_any_element())
    }

    pub(super) fn render_tex_status_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let path = self.source.active_path().unwrap_or_default();
        let header_height = if self.manuscript_modes_available() { gpui_pdf::PANE_HEADER_HEIGHT } else { px(0.) };
        let mut panel = v_flex().id("tex-editor-status-overlay").absolute().right_3().top(header_height + px(8.)).occlude()
            .w_full().max_w(px(470.)).max_h(px(240.)).overflow_y_scroll()
            .px_3().py_2().gap_1().rounded_lg().border_1().border_color(theme.border)
            .bg(theme.background).shadow_lg().text_xs();
        if self.tex_document().is_none() {
            let Some(resolution) = self.tex_resolution() else {
                return Some(panel.child(div().text_color(theme.muted_foreground).child(tr!("tex-editor-resolving"))).into_any_element());
            };
            if let Some(message) = &resolution.message {
                return Some(panel.child(div().child(message.clone())).into_any_element());
            }
                if resolution.roots.is_empty() {
                    return Some(panel.child(tr!("tex-editor-no-root")).into_any_element());
                }
                panel = panel.child(tr!("tex-editor-choose-root"));
                for (index, document) in resolution.roots.iter().enumerate() {
                    let (path, root) = (path.to_owned(), document.root.clone());
                    panel = panel.child(Button::new(SharedString::from(format!("tex-root-{index}")))
                        .ghost().h(px(32.)).min_w(px(32.)).label(root.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.resolve_tex_source(path.clone(), Some(root.clone()));
                            cx.notify();
                        })));
                }
                return Some(panel.into_any_element());
        }
        let status = self.render_tex_build_indicator(cx)?;
        panel = panel.child(status);
        let Some(TexBuildStatus::Failed { message, diagnostics, log }) = self.tex_build_status()
            .filter(|_| self.source.tex.build_details) else {
                return Some(panel.into_any_element());
            };
        panel = panel.child(div().child(crate::truncate(message, 1200).to_owned()));
        for (index, diagnostic) in diagnostics.iter().enumerate() {
            let (target, line) = (diagnostic.path.clone(), diagnostic.line);
            let label = format!("{}:{} · {}", target, line, diagnostic.message);
            panel = panel.child(h_flex().id(SharedString::from(format!("tex-error-{index}")))
                .h(px(32.)).min_w(px(32.)).px_2().rounded_md()
                .cursor_pointer().text_color(theme.link)
                .hover(|row| row.bg(theme.muted))
                .child(div().min_w_0().truncate().child(label))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_tex_related_source(target.clone(), Some(line..=line), window, cx);
                })));
        }
        if let Some(path) = log.clone() {
            panel = panel.child(Button::new("tex-build-log")
                .secondary().h(px(32.)).min_w(px(32.)).self_start().label(tr!("tex-editor-log"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_workspace_source(path.clone(), None, window, cx);
                })));
        }
        Some(panel.into_any_element())
    }

    pub(super) fn sync_tex_forward(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.source.active_path() else { return };
        let Some(line) = self.source.material_lines(cx).find_map(|(file, line)| (file == path).then_some(line)) else { return };
        self.freeze_source_arrival(cx);
        if let Some(editor) = self.source.active_editor().cloned() {
            editor.update(cx, |editor, cx| {
                editor.center_on_line(editor.cursor_position().line as usize, cx);
            });
        }
        self.request_tex_forward(line, true);
    }

    pub(super) fn request_tex_forward(&mut self, line: usize, explicit: bool) {
        let Some(path) = self.source.active_path().map(str::to_owned) else { return };
        let Some(pdf) = self.resolved_tex_pdf().map(str::to_owned) else { return };
        let request = self.source.id();
        if self.out.send(ClientMsg::TexForwardSync { request, pdf, path, line }).is_ok() {
            self.source.tex.forward = Some((request, self.material_generation(), explicit));
        }
    }

    pub(super) fn cancel_tex_forward(&mut self) {
        self.source.tex.forward = None;
        self.source.tex.forward_center = None;
    }

    pub(super) fn take_tex_pdf_center(&mut self, path: &str) -> Option<(usize, f32)> {
        let (pdf, generation, page, y) = self.source.tex.forward_center.as_ref()?;
        if pdf != path || *generation != self.material_generation() || !self.tex_screen() {
            return None;
        }
        let center = (*page, *y);
        self.source.tex.forward_center = None;
        Some(center)
    }

    pub(super) fn on_tex_forward(&mut self, request: u64, pdf: String, location: Option<(usize, Option<f32>)>, cx: &mut Context<Self>) {
        let Some((pending, generation, explicit)) = self.source.tex.forward else { return };
        if pending != request || generation != self.material_generation() || !self.tex_screen()
            || (explicit && self.source_cards_visible()) || self.resolved_tex_pdf() != Some(&pdf)
        {
            return;
        }
        self.source.tex.forward = None;
        if let Some((page, offset)) = location {
            let y = offset.unwrap_or(0.5);
            if explicit {
                self.materials.narrow_tex = true;
            }
            if let Some((_, view)) = self.pdf.as_ref().filter(|(path, _)| path == &pdf) {
                view.update(cx, |view, cx| view.center_on_position(page, y, cx));
            } else {
                self.source.tex.forward_center = Some((pdf, generation, page, y));
            }
        } else if explicit {
            self.notice = Some(tr!("material-no-source").into());
        }
        cx.notify();
    }

    pub(super) fn tex_card_destination(&self, cx: &gpui_kit::App) -> Option<&fuzukue_proto::TexCardLink> {
        let path = self.source.active_path()?;
        let line = self.source.material_lines(cx).find_map(|(file, line)| (file == path).then_some(line))?;
        let dirty = self.source.material_dirty(path);
        let mut matches = self.tex_resolution()?.cards.iter().filter(|link| {
            link.lines.is_none_or(|(first, last)| !dirty && (first..=last).contains(&line))
        });
        let first = matches.next()?;
        matches.all(|link| link.deck == first.deck && link.card == first.card).then_some(first)
    }

    pub(super) fn render_card_tex_locations(&self, card: &fuzukue_proto::CardView, owner: &gpui_kit::Entity<Self>) -> Vec<Button> {
        self.card_tex_locations(card).into_iter().enumerate().map(|(index, (path, line))| {
            let name = path.rsplit('/').next().unwrap_or(&path);
            let label = line.map_or_else(|| name.to_owned(), |line| format!("{name}:{line}"));
            let owner = owner.downgrade();
            Button::new(SharedString::from(format!("card-tex-location-{}-{index}", card.id)))
                .ghost().xsmall().label(label)
                .tooltip(path.clone())
                .on_click(move |_, window, cx| {
                    let line = line.unwrap_or(1);
                    let _ = owner.update(cx, |this, cx| {
                        this.open_tex_related_source(path.clone(), Some(line..=line), window, cx);
                    });
                })
        }).collect()
    }

    pub(super) fn card_tex_locations(&self, card: &fuzukue_proto::CardView) -> Vec<(String, Option<usize>)> {
        let mut paths: Vec<_> = card.tex.iter().chain(std::iter::once(&card.path))
            .filter(|path| crate::materials::is_tex(path)).cloned().map(|path| (path, None)).collect();
        paths.extend(card.tex_ranges.iter()
            .filter(|range| !self.source.material_dirty(&range.path))
            .map(|range| (range.path.clone(), Some(range.first))));
        paths.sort();
        paths.dedup();
        paths
    }

    pub(super) fn open_tex_related_source(
        &mut self, path: String, lines: Option<std::ops::RangeInclusive<usize>>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        self.open_source_file(path, lines, window, cx);
    }
}
