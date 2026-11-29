use std::collections::HashMap;

use fuzukue_proto::{ClientMsg, TEX_EDITOR_PROTOCOL, TexBuildStatus, TexDocument};
use gpui_kit::{Context, IntoElement, SharedString, Window, div, prelude::*, px};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::base::{Selectable as _, StyledExt as _};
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
    pending: Option<(u64, String)>,
    forward: Option<(u64, u64)>,
    resolved: HashMap<String, Resolution>,
    builds: HashMap<String, TexBuildStatus>,
}

struct Resolution {
    roots: Vec<TexDocument>,
    message: Option<String>,
    cards: Vec<fuzukue_proto::TexCardLink>,
}

impl Workbench {
    pub(super) fn resolve_tex_source(&mut self, path: String, root: Option<String>) {
        if self.protocol < TEX_EDITOR_PROTOCOL {
            return;
        }
        let request = self.source.id();
        if self.out.send(ClientMsg::ResolveTex { request, path: path.clone(), root }).is_ok() {
            self.source.tex.pending = Some((request, path));
        }
    }

    pub(super) fn refresh_tex_source(&mut self, path: String) {
        if let Some(resolution) = self.source.tex.resolved.get_mut(&path) {
            resolution.cards.retain(|link| link.lines.is_none());
        }
        self.resolve_tex_source(path, None);
    }

    pub(super) fn on_tex_resolved(&mut self, request: u64, roots: Vec<TexDocument>, message: Option<String>, cards: Vec<fuzukue_proto::TexCardLink>) {
        if self.source.tex.pending.as_ref().is_some_and(|(current, _)| *current == request) {
            let (_, path) = self.source.tex.pending.take().unwrap();
            self.source.tex.resolved.insert(path, Resolution { roots, message, cards });
        }
    }

    fn tex_resolution(&self) -> Option<&Resolution> {
        self.source.tex.resolved.get(self.source.active_path()?)
    }

    pub(super) fn tex_document(&self) -> Option<&TexDocument> {
        let roots = &self.tex_resolution()?.roots;
        (roots.len() == 1).then(|| &roots[0])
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
        if let TexBuildStatus::Built { pdf } = &status {
            let pdf = crate::materials::relative_path(pdf).unwrap_or_else(|| pdf.clone());
            if self.tex_screen() {
                if let Some(previous) = self.tex_document().filter(|doc| doc.root == root && doc.pdf == pdf)
                    .and_then(|doc| doc.existing_pdf.as_ref()).filter(|path| **path != pdf).cloned()
                {
                    self.retain_tex_pdf_position(&previous, &pdf, cx);
                }
            }
            for resolution in self.source.tex.resolved.values_mut() {
                for document in &mut resolution.roots {
                    if document.root == root && document.pdf == pdf {
                        document.existing_pdf = Some(pdf.clone());
                    }
                }
            }
            if !replaying && self.tex_screen() && self.pdf_path.as_deref() == Some(&pdf) && self.pdf.is_some() {
                self.reload_pdf(pdf, cx);
            }
        }
        self.source.tex.builds.insert(root, status);
        cx.notify();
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

    pub(super) fn render_tex_build_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let path = self.source.active_path().unwrap_or_default();
        let mut panel = v_flex().id("tex-editor-build-status").w_full().min_w_0().flex_none().px_3().py_1().gap_1()
            .border_b_1().border_color(theme.sidebar_border).text_xs();
        let Some(resolution) = self.tex_resolution() else {
            return panel.child(div().text_color(theme.muted_foreground).child(tr!("tex-editor-resolving")));
        };
        if let Some(message) = &resolution.message {
            return panel.child(div().child(message.clone()));
        }
        let Some(doc) = self.tex_document() else {
            if resolution.roots.is_empty() {
                return panel.child(tr!("tex-editor-no-root"));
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
            return panel;
        };
        match self.tex_build_status() {
            Some(TexBuildStatus::Building) => panel.child(tr!("tex-editor-building")),
            Some(TexBuildStatus::Built { .. }) => panel.child(tr!("tex-editor-built")),
            Some(TexBuildStatus::Failed { message, diagnostics, log }) => {
                panel = panel.child(div().font_semibold().child(tr!("tex-editor-failed")));
                if diagnostics.is_empty() {
                    panel = panel.child(div().max_h_16().overflow_hidden().child(crate::truncate(message, 600).to_owned()));
                }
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
                panel
            }
            None if doc.existing_pdf.is_none() => panel.child(tr!("tex-editor-no-preview")),
            None => panel.child(div().truncate().text_color(theme.muted_foreground).child(doc.root.clone())),
        }
    }

    pub(super) fn sync_tex_forward(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.source.active_path().map(str::to_owned) else { return };
        let Some(pdf) = self.resolved_tex_pdf().map(str::to_owned) else { return };
        let Some(line) = self.source.material_lines(cx).find_map(|(file, line)| (file == path).then_some(line)) else { return };
        let request = self.source.id();
        if self.out.send(ClientMsg::TexForwardSync { request, pdf, path, line }).is_ok() {
            self.source.tex.forward = Some((request, self.material_generation()));
        }
    }

    pub(super) fn on_tex_forward(&mut self, request: u64, pdf: String, location: Option<(usize, Option<f32>)>, cx: &mut Context<Self>) {
        if self.source.tex.forward != Some((request, self.material_generation()))
            || !self.tex_screen() || self.resolved_tex_pdf() != Some(&pdf)
        {
            return;
        }
        self.source.tex.forward = None;
        if let Some((page, offset)) = location {
            self.materials.narrow_tex = true;
            if let Some((_, view)) = self.pdf.as_ref().filter(|(path, _)| path == &pdf) {
                view.update(cx, |view, cx| {
                    if let (Some(offset), Some(mut anchor)) = (offset, view.reading_position()) {
                        anchor.page = page;
                        anchor.y = (offset - 0.06).max(0.);
                        view.restore_reading_position(anchor, cx);
                    } else {
                        view.reveal_highlight(page, cx);
                    }
                });
            } else {
                self.pdf_goto = Some((pdf, page));
            }
        } else {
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
