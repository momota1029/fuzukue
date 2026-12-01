use super::{
    icon_pill, icons::Symbol, math, paper_prose::ProseBody, pill, scroll_list_by_key, App, ClientMsg, CommentTarget,
    Context, Entity, MouseButton, PaperJump, Pixels, Point, ReadPart, ReadRow, ReadText, RightPane, SharedString,
    Window, Workbench,
};
use gpui_kit::base::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin, RangeHighlight, TextViewState,
};
use gpui_kit::base::{
    Disableable as _, InteractiveElementExt as _, ScrollBounce, StyledExt as _, TextSelection,
};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    text::{TextView, TextViewStyle},
    v_flex, ActiveTheme as _, Sizable as _,
};
use gpui_kit::{div, prelude::*, px, rems, Focusable as _, StyleRefinement};
use fuzukue_proto::{DocItem, MathMacro, PdfAuditStatus};
use fuzukue_view::{card_section_ranges, theorem_heading_with_label, truncate, TexMarkdown};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub(super) fn paper_list() -> gpui_kit::ListState {
    // Measure the full document for the thumb, but only paint visible cards.
    gpui_kit::ListState::new(1, gpui_kit::ListAlignment::Top, px(300.)).measure_all()
}

fn reconcile_read_rows(list: &gpui_kit::ListState, old: &[ReadRow], new: &[ReadRow]) {
    if old == new {
        return;
    }
    let offset = list.logical_scroll_top();
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..].iter().rev().zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b).count();
    let old_end = old.len() - suffix;
    let new_end = new.len() - suffix;
    let anchor = if (prefix..old_end).contains(&offset.item_ix) {
        let position = |row: &ReadRow| new.iter().position(|candidate| candidate == row);
        position(&old[offset.item_ix]).map(|index| (index, offset.offset_in_item))
            .or_else(|| {
                if offset.item_ix == 0 {
                    return Some((0, px(0.)));
                }
                old[offset.item_ix + 1..].iter().chain(old[..offset.item_ix].iter().rev())
                    .find_map(position).map(|index| (index, px(0.)))
            })
    } else {
        None
    };
    list.splice(prefix..old_end, new_end - prefix);
    if old.is_empty() || new.is_empty() {
        list.scroll_to(gpui_kit::ListOffset::default());
    } else if let Some((item_ix, offset_in_item)) = anchor {
        list.scroll_to(gpui_kit::ListOffset { item_ix, offset_in_item });
        list.remeasure_items(item_ix..item_ix + 1);
    }
    list.remeasure_items(prefix..new_end);
}

fn paper_extensions(macros: &[MathMacro]) -> MarkdownExtensions {
    paper_surfaces(math::extensions_with_macros(macros))
}

fn paper_surfaces(extensions: MarkdownExtensions) -> MarkdownExtensions {
    extensions.plugin(ItemLabel)
        .block_surface("fuzukue-quote", |window, cx| {
            div()
                .border_l_2()
                .border_color(cx.theme().border)
                .pl(window.text_style().font_size.to_pixels(window.rem_size()) * 0.9)
                .text_color(cx.theme().muted_foreground)
        })
        .block_surface("fuzukue-center", |_, _| div().text_center())
        .block_surface("fuzukue-theorem", |_, cx| theorem_frame(v_flex(), cx))
}

const ITEM_INDENT: f32 = 2.5;

fn comment_quote(id: impl Into<SharedString>, quote: &str) -> TextView {
    TextView::markdown(id.into(), quote.to_owned())
        .w_full()
        .min_w_0()
        .markdown_extensions(math::extensions())
}

/// Card section headings that hold the statement (source document headings).
pub(super) const STATEMENT_HEADINGS: &[&str] = &["", "Statement", "主張"];

pub(super) fn paper_text(view: TextView, cx: &App) -> TextView {
    paper_text_with_macros(view, &[], cx)
}

pub(super) fn paper_text_with_macros(view: TextView, macros: &[MathMacro], cx: &App) -> TextView {
    styled_paper_text(view, paper_extensions(macros), cx)
}

pub(super) fn manuscript_text(view: TextView, title_size: Option<Pixels>, cx: &App) -> TextView {
    let transparent = gpui_kit::transparent_black();
    let mut table = StyleRefinement::default().bg(transparent).border_l_0().border_r_0();
    table.overflow.x = Some(gpui_kit::Overflow::Scroll);
    let mut style = TextViewStyle::default()
        .table(table)
        .table_head(StyleRefinement::default().bg(transparent)
            .font_weight(gpui_kit::FontWeight::SEMIBOLD))
        .table_cell(StyleRefinement::default().border_color(transparent));
    if let Some(size) = title_size {
        style = style.heading_font_size(move |_, _| size);
    }

    let extensions = paper_surfaces(math::manuscript_extensions())
        .block_surface("fuzukue-theorem", |_, _| v_flex())
        .block_surface("fuzukue-caption", |window, cx| {
            let size = window.text_style().font_size.to_pixels(window.rem_size());
            v_flex().text_size(size * 0.88).text_color(cx.theme().muted_foreground)
        });
    styled_paper_text(view, extensions, cx).style(style)
}

fn styled_paper_text(view: TextView, extensions: MarkdownExtensions, cx: &App) -> TextView {
    // List rows measure their children twice. Give the fit-content TextView
    // the column width in both passes, including when a list has a wide item.
    view.w_full()
        .min_w_0()
        .markdown_extensions(extensions)
        .blockquote_style(
            StyleRefinement::default()
                .border_l_0()
                .pl(rems(ITEM_INDENT))
                .text_color(cx.theme().foreground),
        )
}

struct ItemLabel;

impl MarkdownPlugin for ItemLabel {
    fn name(&self) -> &str {
        "fuzukue-item-label"
    }

    fn parse(
        &self,
        node: &markdown::mdast::Node,
        _: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown::mdast::Node::InlineCode(code) = node else {
            return None;
        };
        let label = code.value.strip_prefix(fuzukue_view::ITEM_LABEL_PREFIX)?;
        Some(
            MarkdownNode::new(self.name(), SharedString::from(label.to_owned()))
                .text(format!("{label} ")),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        _: &mut App,
    ) -> Option<InlineElement> {
        let label = node.data::<SharedString>()?.clone();
        // Match the inset on the quote and leave a small gap before the body.
        let gap = context.font_size() * 0.35;
        let width = context.rem_size() * ITEM_INDENT - gap;
        let line = window.text_system().shape_line(
            label.clone(),
            context.font_size(),
            &[context.text_style().to_run(label.len())],
            None,
        );
        let text = div().child(label);
        let element = if line.width <= width {
            div()
                .relative()
                .w(px(1.))
                .h(context.line_height())
                .child(text.absolute().right(gap).w(width).text_right())
        } else {
            text.pr(gap)
        };
        Some(InlineElement::new(element))
    }
}

pub(super) fn theorem_frame(element: gpui_kit::Div, cx: &App) -> gpui_kit::Div {
    let theme = cx.theme();
    element
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted.alpha(0.4))
}

const JOB_FADE: Duration = Duration::from_millis(250);
const EMPTY_REVIEW_DISMISS_DELAY: Duration = Duration::from_secs(8);

pub(super) struct PaperJobResult {
    deck: String,
    failed: bool,
    text: String,
    build_error: Option<String>,
    fade_at: Option<Instant>,
    _timer: Option<gpui_kit::Task<()>>,
}

pub(super) struct ReviewProgress {
    pub details: Option<fuzukue_proto::RunDetails>,
    pub message: String,
    pub model: Option<String>,
    pub failed: bool,
    pub started_at: Option<i64>,
    pub count: Option<usize>,
    pub card: Option<String>,
    pub(super) _dismiss_timer: Option<gpui_kit::Task<()>>,
}

fn can_dismiss_review(started_at: Option<i64>) -> bool {
    started_at.is_none()
}

fn should_auto_dismiss_review(state: &str, failed: bool, count: Option<usize>, card: Option<&str>) -> bool {
    state == "done" && !failed && (count == Some(0) || (count.is_none() && card.is_none()))
}

#[cfg(test)]
mod review_tests {
    use super::{can_dismiss_review, should_auto_dismiss_review};

    #[test]
    fn only_non_running_reviews_can_be_dismissed() {
        assert!(can_dismiss_review(None));
        assert!(!can_dismiss_review(Some(1)));
    }

    #[test]
    fn only_completed_reviews_without_findings_auto_dismiss() {
        assert!(should_auto_dismiss_review("done", false, None, None));
        assert!(should_auto_dismiss_review("done", false, Some(0), None));
        assert!(should_auto_dismiss_review("done", false, Some(0), Some("intro")));
        assert!(!should_auto_dismiss_review("done", false, Some(1), Some("intro")));
        assert!(!should_auto_dismiss_review("done", false, Some(1), None));
        assert!(!should_auto_dismiss_review("done", false, None, Some("intro")));
        assert!(!should_auto_dismiss_review("done", true, Some(0), None));
        for state in ["waiting", "running", "failed", "skipped"] {
            assert!(!should_auto_dismiss_review(state, state == "failed", None, None));
        }
    }
}

pub(super) fn theorem_heading(
    kind: &str,
    id: &str,
    title: &str,
    refs: Option<&fuzukue_proto::DocReferences>,
) -> Option<String> {
    let label = theorem_kind_label(kind, crate::i18n::current())?;
    Some(theorem_heading_with_label(label, id, title, refs))
}

fn theorem_kind_label(kind: &str, locale: fuzukue_i18n::Locale) -> Option<&'static str> {
    let key = match kind {
        "theorem" | "introthm" => "paper-kind-theorem",
        "lemma" => "paper-kind-lemma",
        "proposition" => "paper-kind-proposition",
        "corollary" => "paper-kind-corollary",
        "definition" | "introdef" => "paper-kind-definition",
        "remark" => "paper-kind-remark",
        "example" => "paper-kind-example",
        "question" => "paper-kind-question",
        "axiom" => "paper-kind-axiom",
        "proof" => "paper-kind-proof",
        _ => return None,
    };
    Some(locale.text(key))
}

fn paper_job_name(kind: Option<&str>) -> &'static str {
    match kind {
        Some("lean") => tr!("paper-lean-review"),
        Some("math") => tr!("paper-math-review"),
        Some("output") => tr!("paper-output-review"),
        Some("consistency") => tr!("paper-consistency-review"),
        Some(_) => tr!("paper-writing-review"),
        None => tr!("paper-pdf-build"),
    }
}

pub(super) fn lean_card_progress(
    card: &fuzukue_proto::CardView,
    statuses: &HashMap<String, String>,
) -> Option<(String, bool)> {
    let total = card.lean.len();
    if total == 0 {
        return None;
    }
    let mut proved = 0;
    let mut defined = 0;
    for decl in &card.lean {
        match statuses.get(decl).map(String::as_str) {
            Some("proved") => proved += 1,
            Some("defined") => defined += 1,
            _ => {}
        }
    }
    let checked = proved + defined;
    let label = if defined > 0 || matches!(card.kind.as_str(), "definition" | "introdef") {
        tr!("paper-lean-checked", ok = checked.to_string(), n = total.to_string())
    } else {
        tr!("paper-lean-proved", ok = proved.to_string(), n = total.to_string())
    };
    Some((label, checked == total))
}

/// Space at the right of every card and passage for its comment button.
const COMMENT_GUTTER: Pixels = px(32.);

/// What a draft comment points at, for headings and lists.
fn comment_place(card: &str) -> String {
    match fuzukue_proto::manuscript_comment_path(card) {
        Some("") => tr!("paper-manuscript-text").into(),
        Some(path) => format!("{} · {path}", tr!("paper-manuscript-text")),
        None => format!("[[{card}]]"),
    }
}

/// The key of a draft in `open_comments`. Passages of one file share a
/// comment id, so their anchor text tells them apart.
pub(super) fn open_comment_key(card: &str, source: Option<&fuzukue_proto::CommentSource>) -> String {
    match source.filter(|_| fuzukue_proto::manuscript_comment_path(card).is_some()) {
        Some(source) => format!("{card}\n{}", source.text),
        None => card.to_owned(),
    }
}

pub(super) fn unique_quote(text: &str, quote: &str) -> Option<std::ops::Range<usize>> {
    if quote.is_empty() {
        return None;
    }
    let mut matches = text.match_indices(quote);
    let (start, _) = matches.next()?;
    matches
        .next()
        .is_none()
        .then_some(start..start + quote.len())
}

impl Workbench {
    pub(super) fn research_origin_link(
        &self,
        origin: &fuzukue_proto::ResearchOrigin,
        id: String,
        entity: gpui_kit::Entity<Self>,
        cx: &gpui_kit::App,
    ) -> gpui_kit::AnyElement {
        let origin = origin.clone();
        div().id(SharedString::from(id))
            .text_xs().text_color(cx.theme().link).cursor_pointer()
            .hover(|d| d.underline())
            .child(tr!("paper-research-source", deck = origin.deck.to_string(), card = origin.card.to_string()))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                entity.update(cx, |this, cx| this.open_research_origin(origin.clone(), cx));
            })
            .into_any_element()
    }


    /// 通して読む画面の行とカード本文を更新する。
    pub(super) fn rebuild_read(&mut self, presentation_changed: bool, cx: &mut Context<Self>) {
        self.rebuild_read_views(presentation_changed, None, cx);
    }

    pub(super) fn rebuild_read_card(&mut self, id: &str, cx: &mut Context<Self>) {
        self.rebuild_read_views(false, Some(id), cx);
    }

    fn rebuild_read_views(&mut self, presentation_changed: bool, only: Option<&str>, cx: &mut Context<Self>) {
        let mut rows = vec![ReadRow::Title(self.doc_title.clone())];
        for sec in &self.doc_sections {
            if sec.unmatched {
                rows.push(ReadRow::Unmatched);
            }
            if !sec.title.is_empty() {
                rows.push(ReadRow::Section(sec.title.clone()));
            }
            let mut prose = sec.prose.iter().peekable();
            for (index, item) in sec.items.iter().enumerate() {
                while prose.peek().is_some_and(|prose| prose.before_item <= index) {
                    rows.push(ReadRow::Prose(prose.next().unwrap().text.clone()));
                }
                rows.push(match item {
                    DocItem::Card { id } => ReadRow::Card(id.clone()),
                    DocItem::Subsection { title } => ReadRow::Subsection(title.clone()),
                });
            }
            rows.extend(prose.map(|prose| ReadRow::Prose(prose.text.clone())));
        }
        if presentation_changed || self.read_rows != rows {
            self.reconcile_prose(&rows, presentation_changed);
        }
        let ids: HashSet<_> = rows
            .iter()
            .filter_map(|row| match row {
                ReadRow::Card(id) => Some(id.as_str()),
                _ => None,
            })
            .collect();
        let mut views = HashMap::new();
        let mut changed = HashSet::new();
        for card in self
            .cards
            .iter()
            .filter(|card| ids.contains(card.id.as_str()) && only.is_none_or(|id| id == card.id))
        {
            let uses_tex = super::card_reading::uses_tex(card);
            if !presentation_changed {
                let parts = [false, true].map(|proof| ReadPart { card: card.id.clone(), proof });
                if parts.iter().any(|part| self.read_md.get(part).is_some_and(|text| {
                    text.uses_tex == uses_tex && text.body.as_ref() == card.body
                })) {
                    for part in parts {
                        if let Some(text) = self.read_md.remove(&part) {
                            views.insert(part, text);
                        }
                    }
                    continue;
                }
            }
            let parts = if uses_tex {
                let sections = card_section_ranges(&card.body);
                [STATEMENT_HEADINGS, &["Proof", "証明"][..]].map(|headings| {
                    let mut display = TexMarkdown::default();
                    for (_, range) in sections
                        .iter()
                        .filter(|(heading, _)| headings.contains(heading))
                    {
                        display.append(
                            self.display_card_tex(&card.body[range.clone()]),
                            range.start,
                        );
                    }
                    display
                })
            } else {
                [self.display_card_markdown(&card.body), TexMarkdown::default()]
            };
            let mut body = None;
            for (proof, display) in [false, true].into_iter().zip(parts) {
                if display.markdown.trim().is_empty() {
                    continue;
                }
                let part = ReadPart {
                    card: card.id.clone(),
                    proof,
                };
                let text = self
                    .read_md
                    .remove(&part)
                    .filter(|text| {
                        text.uses_tex == uses_tex && *text.display == display && *text.body == card.body
                    })
                    .unwrap_or_else(|| {
                        changed.insert(card.id.clone());
                        let view = cx.new(|cx| TextViewState::markdown(&display.markdown, cx));
                        let observed = part.clone();
                        let last = std::cell::RefCell::new(None);
                        cx.observe(&view, move |this, view, cx| {
                            if !this
                                .read_md
                                .get(&observed)
                                .is_some_and(|text| text.view == view)
                            {
                                return;
                            }
                            let rendered = view.read(cx).rendered_text();
                            if last.borrow().as_ref() != Some(&rendered) {
                                last.replace(Some(rendered));
                                this.highlight_quotes(&observed, &view, cx);
                                if observed.proof
                                    && this.has_proof_comment(&observed.card, cx)
                                    && this.proof_comments.insert(observed.card.clone())
                                {
                                    this.open_proofs
                                        .entry(this.deck.clone())
                                        .or_default()
                                        .insert(observed.card.clone());
                                }
                                if !observed.proof || this.proof_is_open(&observed.card) {
                                    this.remeasure_card(&observed.card);
                                    cx.notify();
                                }
                            }
                        })
                        .detach();
                        ReadText { display: std::sync::Arc::new(display), view, uses_tex,
                            body: body.get_or_insert_with(|| std::sync::Arc::<str>::from(card.body.as_str())).clone() }
                    });
                views.insert(part, text);
            }
        }

        changed.extend(self.read_md.keys().filter(|part| only.is_none_or(|id| id == part.card)).map(|part| part.card.clone()));
        if let Some(id) = only {
            views.extend(self.read_md.drain().filter(|(part, _)| part.card != id));
        }
        reconcile_read_rows(&self.read_list, &self.read_rows, &rows);
        self.read_rows = rows;
        self.read_md = views;
        if presentation_changed {
            self.read_list.remeasure_items(0..self.read_rows.len());
        } else {
            for card in &changed {
                self.remeasure_card(card);
            }
        }
        self.open_commented_proofs(cx);
        if self
            .comment_popup
            .as_ref()
            .is_some_and(|(target, _)| changed.contains(&target.card))
        {
            self.comment_popup = None;
        }
        if self
            .comment_selection
            .as_ref()
            .is_some_and(|part| changed.contains(&part.card))
        {
            self.comment_selection = None;
        }
    }

    pub(super) fn proof_is_open(&self, card: &str) -> bool {
        self.open_proofs
            .get(&self.deck)
            .is_some_and(|open| open.contains(card))
    }

    fn has_proof_comment(&self, card: &str, cx: &App) -> bool {
        let Some(text) = self.read_md.get(&ReadPart {
            card: card.into(),
            proof: true,
        }) else {
            return false;
        };
        let rendered = text.view.read(cx).rendered_text();
        self.comments
            .iter()
            .filter(|comment| comment.card == card)
            .any(|comment| {
                comment.proof.unwrap_or_else(|| {
                    comment
                        .quote
                        .as_deref()
                        .is_some_and(|quote| !quote.is_empty() && rendered.as_str().contains(quote))
                })
            })
    }

    pub(super) fn open_commented_proofs(&mut self, cx: &App) {
        let cards: Vec<_> = self
            .comments
            .iter()
            .filter(|c| self.has_proof_comment(&c.card, cx))
            .map(|c| c.card.clone())
            .collect();
        let open = self.open_proofs.entry(self.deck.clone()).or_default();
        open.extend(
            cards
                .iter()
                .filter(|card| !self.proof_comments.contains(*card))
                .cloned(),
        );
        self.proof_comments = cards.into_iter().collect();
    }

    pub(super) fn remeasure_card(&self, card: &str) {
        for (ix, row) in self.read_rows.iter().enumerate() {
            if matches!(row, ReadRow::Card(id) if id == card) {
                self.read_list.remeasure_items(ix..ix + 1);
            }
        }
    }

    pub(super) fn read_row_measurement_ready(&self, index: usize, cx: &App) -> bool {
        if let Some(ReadRow::Prose(text)) = self.read_rows.get(index) {
            return self.prose_ready(text, cx);
        }
        let Some(ReadRow::Card(card)) = self.read_rows.get(index) else { return true };
        self.card_body_measured(card) && [false, true].into_iter()
            .filter(|&proof| !proof || self.proof_is_open(card))
            .all(|proof| self.read_md.get(&ReadPart { card: card.clone(), proof }).is_none_or(|text| {
                text.view.read(cx).rendered_text().source() == text.display.markdown
            }))
    }

    pub(super) fn highlight_quotes(
        &self,
        part: &ReadPart,
        view: &Entity<TextViewState>,
        cx: &mut Context<Self>,
    ) {
        let background = cx.theme().link.alpha(0.18);
        let rendered = view.read(cx).rendered_text();
        let read = self.read_md.get(part);
        let display = read.map(|text| &text.display);
        let whole_body = read.is_some_and(|text| !text.uses_tex);
        let body = self
            .cards
            .iter()
            .find(|card| card.id == part.card)
            .map(|card| card.body.as_str());
        let highlights = self
            .comments
            .iter()
            .filter(|item| {
                item.card == part.card
                    && (whole_body || item.proof.is_none_or(|proof| proof == part.proof))
            })
            .filter_map(|item| {
                let from_source = || {
                    let source = item.source.as_ref()?;
                    let body = body?;
                    let display =
                        display.filter(|display| display.markdown == rendered.source())?;
                    let range = if body.get(source.range.clone()) == Some(&source.text) {
                        source.range.clone()
                    } else {
                        unique_quote(body, &source.text)?
                    };
                    rendered.range_for_source(display.markdown_range(range)?)
                };
                let range = from_source()
                    .or_else(|| unique_quote(rendered.as_str(), item.quote.as_deref()?))?;
                Some(RangeHighlight::new(range, background))
            });
        view.update(cx, |state, cx| {
            let _ = state.set_range_highlights(highlights, cx);
        });
    }

    /// The one rule for the comment button: every card, and every manuscript
    /// passage that shows text, takes a comment. Headings do not.
    pub(super) fn row_comment_target(&self, index: usize) -> Option<CommentTarget> {
        match self.read_rows.get(index)? {
            ReadRow::Card(id) => Some(CommentTarget {
                card: id.clone(),
                quote: None,
                source: None,
                proof: false,
            }),
            ReadRow::Prose(text) if self.passage_shown(text) => {
                let Some(ProseBody::Ready { tex, .. }) = self.read_prose.get(text) else {
                    return None;
                };
                let (card, source) =
                    fuzukue_view::comment_anchor::passage_comment_anchor(text, tex, None);
                Some(CommentTarget { card, quote: None, source: Some(source), proof: false })
            }
            _ => None,
        }
    }

    /// The button stays in the layout and the tab order; hover or keyboard
    /// focus makes it visible.
    fn row_comment_button(&self, index: usize, top: Pixels, entity: &Entity<Self>) -> Option<gpui_kit::Div> {
        let target = self.row_comment_target(index)?;
        let id = match &self.read_rows[index] {
            ReadRow::Card(card) => format!("comment-card-{card}"),
            _ => format!("comment-passage-{index}"),
        };
        let entity = entity.clone();
        let label = tr!("paper-comment");
        Some(div().absolute().top(top).right(px(4.)).child(
            Button::new(SharedString::from(id))
                .ghost()
                .xsmall()
                .icon(Symbol::MessageSquare.icon())
                .accessibility_label(label)
                .tooltip(label)
                .opacity(0.)
                .group_hover("paper-row", |style| style.opacity(1.))
                .focus_visible(|style| style.opacity(1.))
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| this.start_comment(target.clone(), window, cx));
                }),
        ))
    }

    /// The disclosure and drafts under a card or passage.
    fn render_row_comments(
        &self,
        index: usize,
        comments: &[usize],
        entity: &Entity<Self>,
        cx: &App,
    ) -> Option<gpui_kit::Div> {
        if comments.is_empty() {
            return None;
        }
        let ids: Vec<_> = comments
            .iter()
            .map(|&i| open_comment_key(&self.comments[i].card, self.comments[i].source.as_ref()))
            .collect();
        let open = ids.iter().any(|id| self.open_comments.contains(id));
        let disclosure_id = match &self.read_rows[index] {
            ReadRow::Card(card) => format!("comments-{card}"),
            _ => format!("comments-passage-{index}"),
        };
        let link = entity.clone();
        let actions = h_flex().child(
            icon_pill(
                disclosure_id,
                if open { Symbol::ChevronDown } else { Symbol::ChevronRight },
                tr!("paper-comment-count", count = comments.len().to_string()),
                cx,
            )
            .on_click(move |_, _, cx| {
                link.update(cx, |this, cx| {
                    for id in &ids {
                        if open {
                            this.open_comments.remove(id);
                        } else {
                            this.open_comments.insert(id.clone());
                        }
                    }
                    this.read_list.remeasure_items(index..index + 1);
                    cx.notify();
                });
            }),
        );
        let mut block = v_flex().w_full().min_w_0().gap_2().child(actions);
        if open {
            for &i in comments {
                block = block.child(self.render_saved_comment(i, &self.comments[i], entity, cx));
            }
        }
        Some(block)
    }

    pub(super) fn comment_popup_pill(
        id: String,
        target: CommentTarget,
        offset: Point<Pixels>,
        entity: &Entity<Self>,
        cx: &App,
    ) -> impl IntoElement {
        let link = entity.clone();
        let dismiss = entity.clone();
        let draft = entity.read(cx).material_card_active(&target.card) && target.quote.is_some();
        let comment = draft.then(|| {
            let entity = entity.clone();
            let target = target.clone();
            pill(format!("{id}-comment"), tr!("paper-comment"), false, cx)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    entity.update(cx, |this, cx| this.start_comment(target.clone(), window, cx));
                    cx.stop_propagation();
                })
        });
        h_flex().id(format!("{id}-actions")).gap_1()
            .absolute().left(offset.x).top(offset.y).shadow_md()
            .on_mouse_down_out(move |_, _, cx| {
                dismiss.update(cx, |this, cx| {
                    this.comment_popup = None;
                    cx.notify();
                });
            })
            .child(pill(id, if draft { tr!("material-draft") } else { tr!("paper-comment") }, true, cx)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    link.update(cx, |this, cx| {
                        if draft {
                            this.draft_card_material(&target, window, cx);
                        } else {
                            this.start_comment(target.clone(), window, cx);
                        }
                    });
                    cx.stop_propagation();
                }))
            .children(comment)
    }

    pub(super) fn render_read_text(
        &self,
        id: &str,
        proof: bool,
        entity: &Entity<Self>,
        cx: &App,
    ) -> Option<impl IntoElement> {
        let part = ReadPart {
            card: id.into(),
            proof,
        };
        let read = self.read_md.get(&part)?;
        let view = &read.view;
        let link = entity.clone();
        let container = div().w_full().min_w_0().relative();
        let container = if read.uses_tex {
            self.appearance.style_paper(container)
        } else {
            self.appearance.style_reading(container)
        };
        let mut text = container
            .capture_any_mouse_down(move |event, window, cx| {
                if event.button == MouseButton::Left
                    && TextSelection::is_selectable_at(event.position, window, cx)
                {
                    link.update(cx, |this, _| {
                        this.prose_selection = None;
                        this.comment_selection = Some(part.clone());
                    });
                }
            })
            .child(self.card_body_text(TextView::new(view), read.uses_tex, cx));
        if let Some((target, offset)) = self
            .comment_popup
            .as_ref()
            .filter(|(target, _)| target.card == id && target.proof == proof)
        {
            text = text.child(Self::comment_popup_pill(
                format!("quote-{id}"),
                target.clone(),
                *offset,
                entity,
                cx,
            ));
        }
        let row_id = SharedString::from(format!("symbol-text-{id}-{proof}"));
        Some(self.symbol_menu(div().id(row_id).w_full().min_w_0().child(text), entity,
            super::symbols::text_lookup(self.deck.clone(), id.to_owned(), read.body.clone(), read.display.clone(), view.clone())))
    }

    pub(super) fn paper_row_ready(&self, index: usize, cx: &App) -> bool {
        if let Some(ReadRow::Prose(text)) = self.read_rows.get(index) {
            return self.prose_ready(text, cx);
        }
        let Some(ReadRow::Card(card)) = self.read_rows.get(index) else {
            return true;
        };
        [false, true].into_iter().all(|proof| {
            (proof && !self.proof_is_open(card))
                || self
                    .read_md
                    .get(&ReadPart {
                        card: card.clone(),
                        proof,
                    })
                    .is_none_or(|text| {
                        text.view.read(cx).rendered_text().source() == text.display.markdown
                    })
        })
    }

    pub(super) fn render_read_pane(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        use crate::pane_resize::PANE_INSET;
        let theme = cx.theme().clone();
        if self.pending_paper_open.as_ref().is_some_and(|(deck, _, _)| {
            deck != &self.deck || self.deck_summaries_pending(deck)
        }) {
            return v_flex().size_full().min_w_0().p_4().text_sm()
                .text_color(theme.muted_foreground).child(tr!("workbench-loading"));
        }
        let entity = cx.entity();
        // A jump to the last screen needs enough space below its target on
        // the first layout. Once rows are measured, keep only the shortfall.
        let tail = self.paper_jump.as_ref().map_or(px(0.), |jump| {
            if jump.pending {
                window.viewport_size().height
            } else {
                jump.tail
            }
        });
        let passage_comments = self.passage_comments();
        let reader = gpui_kit::list(self.read_list.clone(), move |ix, _window, cx| {
            let theme = cx.theme().clone();
            let this = entity.read(cx);
            let Some(row) = this.read_rows.get(ix) else {
                return div().h(tail).into_any_element();
            };
            match row {
                ReadRow::Title(t) => div()
                    .px(PANE_INSET)
                    .pt_6()
                    .pb_2()
                    .text_xl()
                    .child(crate::materials::plain_document_title(t))
                    .into_any_element(),
                ReadRow::Section(t) => div()
                    .px(PANE_INSET)
                    .pt_6()
                    .pb_1()
                    .text_lg()
                    .border_b_1()
                    .border_color(theme.sidebar_border)
                    .child(t.clone())
                    .into_any_element(),
                ReadRow::Subsection(t) => div()
                    .px(PANE_INSET)
                    .pt_4()
                    .text_base()
                    .child(t.clone())
                    .into_any_element(),
                ReadRow::Prose(text) => {
                    let comments = passage_comments.get(&ix).map_or(&[][..], Vec::as_slice);
                    v_flex()
                        .relative()
                        .group("paper-row")
                        .w_full()
                        .min_w_0()
                        .child(this.render_prose(text, &entity, cx).pr(COMMENT_GUTTER))
                        .children(this.render_row_comments(ix, comments, &entity, cx).map(|block| {
                            block.px(PANE_INSET).pb_2()
                        }))
                        .children(this.row_comment_button(ix, px(8.), &entity))
                        .into_any_element()
                }
                ReadRow::Unmatched => div()
                    .px(PANE_INSET)
                    .pt_4()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(tr!("paper-unmatched-cards"))
                    .into_any_element(),
                ReadRow::Card(id) => {
                    let card = this.cards.iter().find(|c| &c.id == id);
                    let theorem = card.and_then(|card| {
                        theorem_heading(&card.kind, id, &card.title, this.doc_references.as_ref())
                    });
                    let boxed = theorem.is_some();
                    let header = theorem.unwrap_or_else(|| match card {
                        Some(c) => format!(
                            "{} · {} · {}",
                            if c.title.is_empty() {
                                c.id.clone()
                            } else {
                                c.title.clone()
                            },
                            c.kind,
                            c.status
                        ),
                        None => tr!("paper-missing-card", id = id.to_string()),
                    });
                    let target = id.clone();
                    let link = entity.clone();
                    let heading = if boxed {
                        TextView::markdown(
                            SharedString::from(format!("theorem-heading-{id}")),
                            this.display_card_tex(&header).markdown,
                        )
                        .markdown_extensions(math::extensions_with_macros(&this.doc_math_macros))
                        .selectable(false)
                        .into_any_element()
                    } else {
                        div().child(header).into_any_element()
                    };
                    let mut statement = v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .group("paper-statement")
                        .when(boxed, |d| theorem_frame(d, cx))
                        .child(
                            div()
                                .id(SharedString::from(format!("read-head-{id}")))
                                .w_full()
                                .min_w_0()
                                .when(boxed, |d| this.appearance.style_paper(d).font_bold())
                                .when(!boxed, |d| d.text_xs().text_color(theme.muted_foreground))
                                .cursor_pointer()
                                .hover(|d| d.text_color(theme.link))
                                .child(heading)
                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                    link.update(cx, |this, cx| {
                                        this.open_card_material(this.deck.clone(), target.clone(), false, None, cx);
                                        this.select(target.clone(), cx);
                                    });
                                }),
                        )
                        .children(card.map(|card| {
                            h_flex()
                                .min_w_0()
                                .flex_wrap()
                                .gap_2()
                                .children(
                                    (boxed && !card.status.is_empty()).then(|| {
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(card.status.clone())
                                    }),
                                )
                                .children(card.edit_body.as_ref()
                                    .filter(|_| this.protocol >= 9 && this.card_editor(id, false).is_none())
                                    .map(|source| Self::card_edit_button(id, false, source, &entity)))
                                .children(card.edit_body.as_ref()
                                    .filter(|_| this.card_editor(id, false).is_none())
                                    .and_then(|source| Self::card_tex_button(id, false, source, &entity)))
                                .children((!card.external && this.card_editor(id, false).is_none() && this.card_editor(id, true).is_none())
                                    .then(|| this.card_history_button(format!("paper-history-{id}"), id, entity.downgrade())).flatten())
                                .children(this.render_card_tex_locations(card, &entity))
                        }));
                    if let Some(origin) = card.and_then(|card| card.research_origin.as_ref()) {
                        statement = statement.child(this.research_origin_link(origin, format!("read-origin-{id}"), entity.clone(), cx));
                    }
                    // Lean の状態をまとめて一言
                    if let Some((c, (label, complete))) = card.and_then(|c| {
                        lean_card_progress(c, &this.lean).map(|progress| (c, progress))
                    }) {
                        let color = if complete {
                            theme.success
                        } else {
                            theme.warning
                        };
                        statement = statement.child(
                            div()
                                .text_xs()
                                .text_color(color)
                                .child(label),
                        );
                        if this.protocol >= fuzukue_proto::LITERATE_LEAN_PROTOCOL {
                            statement = statement.children(c.lean.iter().map(|name| {
                                let name = name.clone();
                                let workbench = entity.clone();
                                div().id(SharedString::from(format!("paper-lean-{id}-{name}")))
                                    .text_xs().text_color(theme.link).cursor_pointer().child(name.clone())
                                    .on_click(move |_, _, cx| {
                                        workbench.update(cx, |this, cx| this.open_card_lean(name.clone(), cx));
                                    })
                            }));
                        }
                    }
                    let statement = if let Some(editor) = this.card_editor(id, false) {
                        statement.child(this.render_card_editor(editor, &entity, px(200.), cx))
                    } else {
                        statement.children(this.render_read_text(id, false, &entity, cx))
                    };
                    let highlighted = this.paper_highlight.as_ref().is_some_and(|(card, _)| card == id);
                    let mut col = v_flex().relative().group("paper-row")
                        .w_full().min_w_0().pl(PANE_INSET).pr(COMMENT_GUTTER).py_4().gap_2()
                        .when(highlighted, |row| row.rounded_lg().bg(theme.link.alpha(0.15)))
                        .child(statement)
                        .children(card.and_then(|_| this.card_body_status(id, &entity, cx)))
                        .children(this.review_markers(id, &entity, cx))
                        .children(card.and_then(|card| {
                            this.card_findings_button(card, format!("paper-review-findings-{id}"), entity.downgrade(), cx)
                        }));
                    if this.read_md.contains_key(&ReadPart { card: id.clone(), proof: true })
                        || (this.protocol >= 9 && card.is_some_and(|card| card.edit_proof.is_some()))
                        || this.card_editor(id, true).is_some() {
                        let open = this.proof_is_open(id);
                        let target = id.clone();
                        let link = entity.clone();
                        col = col.child(
                            h_flex().group("paper-proof").min_w_0().flex_wrap().gap_2().child(
                                icon_pill(
                                    format!("proof-{id}"),
                                    if open { Symbol::ChevronDown } else { Symbol::ChevronRight },
                                    tr!("paper-proof"),
                                    cx,
                                )
                                .on_click(move |_, _, cx| {
                                    link.update(cx, |this, cx| {
                                        let cards =
                                            this.open_proofs.entry(this.deck.clone()).or_default();
                                        if !cards.remove(&target) {
                                            cards.insert(target.clone());
                                        }
                                        this.comment_popup = None;
                                        this.remeasure_card(&target);
                                        cx.notify();
                                    });
                                }),
                            ).children(card.and_then(|card| card.edit_proof.as_ref())
                                .filter(|_| this.protocol >= 9 && open && this.card_editor(id, true).is_none())
                                .map(|source| Self::card_edit_button(id, true, source, &entity)))
                              .children(card.and_then(|card| card.edit_proof.as_ref())
                                .filter(|_| open && this.card_editor(id, true).is_none())
                                .and_then(|source| Self::card_tex_button(id, true, source, &entity))),
                        );
                        if open {
                            col = if let Some(editor) = this.card_editor(id, true) {
                                col.child(this.render_card_editor(editor, &entity, px(200.), cx))
                            } else {
                                col.children(this.render_read_text(id, true, &entity, cx))
                            };
                        }
                    }

                    let comments: Vec<_> = (0..this.comments.len())
                        .filter(|&i| &this.comments[i].card == id)
                        .collect();
                    col.children(this.render_row_comments(ix, &comments, &entity, cx))
                        .children(this.row_comment_button(ix, px(16.), &entity))
                        .into_any_element()
                }
            }
        });
        let n = self.comments.len();
        let mut footer = v_flex()
            .gap_3()
            .p_4()
            .border_t_1()
            .border_color(theme.border);
        if let Some(target) = &self.comment_target {
            footer =
                footer
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(match fuzukue_proto::manuscript_comment_path(&target.card) {
                                        Some(_) => tr!("paper-comment-on-passage", place = comment_place(&target.card)),
                                        None => tr!("paper-comment-on-card", card = target.card.to_string()),
                                    }),
                            )
                            .child(pill("cancel-comment", tr!("paper-close"), false, cx).on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.comment_target = None;
                                    this.comment_input
                                        .update(cx, |input, cx| input.clean(window, cx));
                                    cx.notify();
                                }),
                            )),
                    )
                    .children(target.quote.as_ref().map(|quote| {
                        div()
                            .border_l_2()
                            .border_color(theme.link)
                            .pl_3()
                            .text_sm()
                            .max_h(rems(5.))
                            .pr_4()
                            .text_color(theme.muted_foreground)
                            .child(comment_quote("draft-comment-quote", quote))
                            .overflow_y_scrollbar()
                            .id("draft-comment-quote-scroll")
                    }))
                    .child(Self::composer(
                        &self.comment_input,
                        "add-comment",
                        tr!("paper-add"),
                        tr!("paper-write-a-comment"),
                        Self::add_comment,
                        cx,
                    ));
        }
        let here = self.appearance.send_comments_here() || self.protocol < 6;
        let destination = if here { tr!("paper-send-to-current-thread") } else { tr!("paper-apply-in-a-new-thread") };
        let mut actions = h_flex().gap_2().flex_wrap().child(
            Button::new("send-comments").primary().small().disabled(n == 0)
                .label(tr!("paper-send-comments", n = n.to_string()))
                .tooltip(destination)
                .on_click(cx.listener(move |this, _, _, _| this.send_paper_comments(here))),
        );
        if self.protocol >= 6 && n > 0 {
            let workbench = cx.entity();
            actions = actions.child(
                Button::new("comment-destination").ghost().small()
                    .icon(Symbol::ChevronDown.icon())
                    .tooltip(destination)
                    .accessibility_label(tr!("paper-comment-destination"))
                    .dropdown_menu(move |mut menu, _, _| {
                        for (here, label) in [(true, tr!("paper-send-to-current-thread")), (false, tr!("paper-apply-in-a-new-thread"))] {
                            let workbench = workbench.clone();
                            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                                workbench.update(cx, |this, cx| {
                                    if let Err(error) = this.appearance.remember_comment_destination(here) {
                                        this.notice = Some(tr!("paper-cannot-save-destination", error = error.to_string()).into());
                                    }
                                    this.send_paper_comments(here);
                                    cx.notify();
                                });
                            }));
                        }
                        menu
                    }),
            );
        }
        footer = footer.child(actions).children(
            self.notice
                .clone()
                .map(|n| div().text_xs().text_color(theme.muted_foreground).child(n)),
        );
        let workbench = cx.entity().downgrade();
        let jump = self.paper_jump.as_ref().and_then(|jump| {
            let index = self.read_card_index(&jump.card)?;
            let anchor = self.read_list.logical_scroll_top();
            (jump.pending || (anchor.item_ix == index && anchor.offset_in_item == px(0.)))
                .then(|| (jump.card.clone(), index))
        });
        let proofs: Vec<_> = self
            .read_md
            .keys()
            .filter(|part| part.proof)
            .map(|part| part.card.clone())
            .collect();
        let all_open = proofs.iter().all(|card| self.proof_is_open(card));
        let reviews = self.reviews_visible();
        let pdf = self.paper_pdf_visible();
        let origin = self.material_return_pdf().or_else(|| {
            self.pdf.as_ref().filter(|_| self.from_pdf).map(|(path, _)| path.as_str())
        });
        let return_to_pdf = origin.filter(|_| !pdf && !reviews);
        let show_pdf_switch = return_to_pdf.is_none()
            || self.paper_pdf_path().as_deref() != return_to_pdf;
        let toolbar = h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .flex_wrap()
            .child(pill("paper-show-cards", tr!("paper-card-view"), !pdf && !reviews, cx).on_click(
                cx.listener(|this, _, _, cx| { this.close_reviews(); this.set_paper_pdf(false, cx); }),
            ))
            .when(show_pdf_switch, |bar| bar.child(pill("paper-show-pdf", tr!("paper-pdf-view"), pdf, cx).on_click(
                cx.listener(|this, _, _, cx| { this.close_reviews(); this.set_paper_pdf(true, cx); }),
            )));
        let toolbar = toolbar.when(self.review_reports_available(), |bar| bar.child(
            pill("paper-show-reviews", tr!("review-title"), reviews, cx).on_click(cx.listener(|this, _, _, cx| {
                this.open_reviews(this.deck.clone(), None, cx);
            })),
        ));
        let toolbar = toolbar.children(self.deck_findings_control("paper-review-findings", cx));
        let return_to_pdf = return_to_pdf.map(|path| {
            let path = path.to_owned();
            icon_pill("return-source-pdf", Symbol::ArrowLeft, tr!("paper-back-to-pdf"), cx)
                .on_click(cx.listener(move |this, _, window, cx| this.return_to_material_pdf(path.clone(), window, cx)))
        });
        let toolbar = toolbar.children(return_to_pdf).when(!proofs.is_empty() && !reviews, |toolbar| {
            toolbar.child(
                pill("all-proofs", if all_open { tr!("paper-collapse-all") } else { tr!("paper-expand-all") }, false, cx)
                    .when(pdf, |button| button.opacity(0.45))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.paper_pdf_visible() {
                            return;
                        }
                        let open = this.open_proofs.entry(this.deck.clone()).or_default();
                        if all_open {
                            open.clear();
                        } else {
                            open.extend(proofs.iter().cloned());
                        }
                        this.comment_popup = None;
                        this.read_list.remeasure_items(0..this.read_rows.len());
                        cx.notify();
                    })),
            )
        });
        let breadcrumb = self.files.paper_file.as_ref()
            .filter(|(deck, _)| deck == &self.deck && self.file_browser_supported());
        let card_title = breadcrumb.and_then(|(_, path)| {
            self.cards.iter().find(|card| &card.path == path)
                .map(|card| card.title.trim()).filter(|title| !title.is_empty())
        });
        let paper_title = self.paper_info.as_ref().map(|info| info.title.trim())
            .filter(|title| !title.is_empty()).unwrap_or(&self.doc_title);
        let breadcrumb_title = card_title.map(|title| {
            if paper_title.is_empty() {
                title.to_owned()
            } else {
                format!("{} · {title}", crate::materials::plain_document_title(paper_title))
            }
        });
        let close = self.pane_close_id()
            .filter(|id| matches!(*id, "close-paper" | "close-paper-pdf" | "close-review"))
            .map(|id| self.pane_close_button(id, cx));
        let toolbar_row = h_flex().px(PANE_INSET).py_2().gap_2()
            .border_b_1().border_color(theme.sidebar_border)
            .child(toolbar);
        let pane = v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden();
        let pane = if self.document_cards_selected() {
            pane
        } else if let Some((_, path)) = breadcrumb {
            pane.child(
                h_flex().id("paper-pane-header").px(PANE_INSET).pt_1().gap_2()
                    .child(v_flex().flex_1().min_w_0().gap_1()
                        .children(breadcrumb_title.as_ref().map(|title| {
                            div().id("paper-card-title").font_bold().text_sm().child(title.clone())
                        }))
                        .child(div().text_color(theme.muted_foreground)
                            .child(self.render_file_header(path, "paper-file-breadcrumb", cx))))
                    .children(close),
            ).child(toolbar_row)
        } else {
            pane.child(toolbar_row.id("paper-pane-header").children(close))
        };
        let info = self.paper_info.as_ref().and_then(|info| {
            let title = info.title.trim();
            let status = info.status.trim();
            let show_title = !title.is_empty() && (reviews || pdf || title != self.doc_title)
                && (self.document_cards_selected() || breadcrumb_title.is_none());
            (show_title || !status.is_empty()).then(|| {
                h_flex().id("paper-metadata").min_w_0().gap_3().flex_wrap()
                    .px(PANE_INSET).py_2().border_b_1().border_color(theme.sidebar_border)
                    .children(show_title.then(|| div().text_sm().font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child(crate::materials::plain_document_title(title))))
                    .children((!status.is_empty()).then(|| div().text_xs().text_color(theme.muted_foreground)
                        .child(tr!("paper-metadata-status", status = status))))
            })
        });
        pane.children(info).children(self.render_card_tex_build(cx)).child(if reviews {
                self.render_reviews(cx).into_any_element()
            } else if pdf {
                self.render_paper_pdf(window, cx).into_any_element()
            } else {
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("paper-viewport")
                            .track_focus(&self.paper_focus)
                            .tab_index(0)
                            .relative()
                            .size_full()
                            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                                if this.comment_input.read(cx).focus_handle(cx).is_focused(window)
                                    || this.input.read(cx).focus_handle(cx).is_focused(window)
                                {
                                    return;
                                }
                                if scroll_list_by_key(&this.read_list, &event.keystroke, window) {
                                    if this.paper_jump.take().is_some() {
                                        let end = this.read_rows.len();
                                        this.read_list.remeasure_items(end..end + 1);
                                    }
                                    this.capture_material_positions(cx);
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }))
                            .child(ScrollBounce::new(
                                "paper-scroll",
                                &self.read_list,
                                reader.size_full(),
                            ))
                            .vertical_scrollbar(&self.read_list),
                    )
                    .on_children_prepainted(move |_, window, cx| {
                        let Some(entity) = workbench.upgrade() else { return };
                        let settled_jump = jump.as_ref().and_then(|(card, index)| {
                            entity.read(cx).paper_jump_tail(*index).map(|tail| (card.clone(), *index, tail))
                        });
                        let workbench = workbench.clone();
                        window.defer(cx, move |_, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.load_visible_card_bodies(cx);
                                this.load_visible_prose(cx);
                                if let Some((card, index, tail)) = settled_jump {
                                    this.settle_paper_jump(&card, index, tail, cx);
                                }
                            });
                        });
                    }).into_any_element()
            })
            .children((!reviews).then_some(footer))
    }

    fn render_saved_comment(
        &self, index: usize, comment: &fuzukue_proto::CommentView, entity: &Entity<Self>, cx: &App,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let link = entity.clone();
        let deck = self.deck.clone();
        let draft = comment.clone();
        v_flex()
            .p_3()
            .gap_2()
            .rounded_md()
            .bg(theme.secondary)
            .children(comment.quote.as_ref().map(|quote| {
                div().border_l_2().border_color(theme.link).pl_3()
                    .text_color(theme.muted_foreground)
                    .child(comment_quote(format!("saved-comment-quote-{index}"), quote))
            }))
            .child(h_flex().items_start().gap_3()
                .child(div().flex_1().min_w_0().child(comment.text.clone()))
                .child(pill(format!("rm-comment-{index}"), tr!("paper-delete"), false, cx)
                    .on_click(move |_, window, cx| {
                        link.update(cx, |this, cx| {
                            let command = if this.protocol >= fuzukue_proto::CLOSE_TRASH_PROTOCOL {
                                ClientMsg::Trash { action: fuzukue_proto::TrashAction::Delete {
                                    target: fuzukue_proto::TrashTarget::Comment { deck: deck.clone(), draft: draft.clone() },
                                } }
                            } else {
                                ClientMsg::RemoveComment { deck: deck.clone(), index }
                            };
                            this.confirm_removal(command, draft.text.clone(), window, cx);
                        });
                    })))
    }

    pub(super) fn render_deck_comments(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let entity = cx.entity();
        v_flex().size_full().min_w_0()
            .child(self.pane_heading(
                div().child(tr!("library-deck-comments", deck = self.deck_title(if self.deck.is_empty() { "." } else { &self.deck }))), cx,
            ).px(crate::pane_resize::PANE_INSET).py_2().border_b_1().border_color(theme.sidebar_border))
            .child(div().id("deck-comments").flex_1().min_h_0().overflow_y_scrollbar()
                .child(v_flex().gap_3().p_4().children(self.comments.iter().enumerate().map(|(index, comment)| {
                    let place = match fuzukue_proto::manuscript_comment_path(&comment.card) {
                        Some(_) => comment_place(&comment.card),
                        None => comment.card.clone(),
                    };
                    v_flex().gap_1().child(div().text_xs().child(place))
                        .child(self.render_saved_comment(index, comment, &entity, cx))
                }))))
    }

    fn send_paper_comments(&self, here: bool) {
        if self.comments.is_empty() {
            return;
        }
        let deck = self.deck.clone();
        let session = self.active.clone();
        let command = if here {
            ClientMsg::SendComments { deck, session, confirm: true }
        } else {
            ClientMsg::ApplyComments { deck, origin: session }
        };
        let _ = self.out.send(command);
    }

    pub(super) fn update_paper_job(
        &mut self,
        deck: String,
        kind: Option<String>,
        state: &str,
        message: String,
        cx: &mut Context<Self>,
    ) {
        let name = paper_job_name(kind.as_deref());
        let key = (deck, kind);
        if matches!(state, "cleared" | "discarded") {
            if state == "discarded" {
                self.paper_jobs.remove(&key);
            }
            if self.paper_job_result.as_ref().is_some_and(|result| result.failed && result.deck == key.0) {
                self.paper_job_result = None;
            }
        } else if state == "running" {
            self.paper_jobs.insert(key, message);
        } else {
            self.paper_jobs.remove(&key);
            let deck = if key.0.is_empty() { "." } else { &key.0 };
            let fade_at = (state == "done").then(|| Instant::now() + Duration::from_secs(4));
            let timer = fade_at.map(|fade_at| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(fade_at.saturating_duration_since(Instant::now()))
                        .await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                    cx.background_executor().timer(JOB_FADE).await;
                    let _ = this.update(cx, |this, cx| {
                        this.paper_job_result = None;
                        cx.notify();
                    });
                })
            });
            self.paper_job_result = Some(PaperJobResult {
                deck: key.0.clone(),
                failed: state == "failed",
                text: format!("{name} · {deck} · {}", truncate(&message, 200)),
                build_error: (key.1.is_none() && state == "failed").then_some(message),
                fade_at,
                _timer: timer,
            });
        }
    }

    pub(super) fn paper_pdf_build_error(&self) -> Option<&str> {
        self.paper_job_result.as_ref().filter(|result| result.deck == self.deck)?.build_error.as_deref()
    }

    pub(super) fn update_review_job(
        &mut self, deck: String, kind: String, state: String, mut progress: ReviewProgress,
        cx: &mut Context<Self>,
    ) {
        let key = (deck, kind);
        if matches!(state.as_str(), "superseded" | "cancelled") {
            self.review_jobs.remove(&key);
        } else {
            if state != "running" {
                progress.started_at = None;
            }
            if should_auto_dismiss_review(&state, progress.failed, progress.count, progress.card.as_deref()) {
                let key = key.clone();
                // Replacing or removing the row drops its timer.
                progress._dismiss_timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(EMPTY_REVIEW_DISMISS_DELAY).await;
                    let _ = this.update(cx, |this, cx| {
                        this.review_jobs.remove(&key);
                        cx.notify();
                    });
                }));
            }
            self.review_jobs.insert(key, progress);
        }
        let running = self.review_jobs.values().any(|job| job.started_at.is_some());
        if !running {
            self.review_clock = None;
        } else if self.review_clock.is_none() {
            self.review_clock = Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }));
        }
    }

    pub(super) fn render_paper_jobs(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        if self.paper_jobs.is_empty() && self.paper_job_result.is_none()
            && self.review_jobs.is_empty() && self.pdf_audit.is_empty()
        {
            return None;
        }
        let scroll = window
            .use_keyed_state("paper-jobs-scroll", cx, |_, _| {
                gpui_kit::ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let theme = cx.theme();
        Some(
            div()
                .id("paper-jobs")
                .key_context("WorkbenchJobList")
                .w_full()
                .flex_none()
                .max_h(px(180.))
                .overflow_y_scroll()
                .lock_scroll_axis()
                .track_scroll(&scroll)
                .vertical_scrollbar(&scroll)
                .border_t_1()
                .border_color(theme.border)
                .children(self.paper_jobs.iter().map(|((deck, kind), message)| {
                    let name = paper_job_name(kind.as_deref());
                    let label = if deck.is_empty() { "." } else { deck };
                    let stop = match kind {
                        Some(kind) => ClientMsg::CancelReview {
                            deck: deck.clone(),
                            kind: kind.clone(),
                        },
                        None => ClientMsg::CancelBuild { deck: deck.clone() },
                    };
                    h_flex()
                        .px_4()
                        .py_1()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .child(format!("{name} · {label} · {message}")),
                        )
                        .when(self.protocol >= 3, |row| {
                            row.child(
                                pill(
                                    format!("stop-{}-{deck}", kind.as_deref().unwrap_or("build")),
                                    tr!("paper-stop"),
                                    false,
                                    cx,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, _| {
                                        let _ = this.out.send(stop.clone());
                                    },
                                )),
                            )
                        })
                }))
                .children(self.review_jobs.iter().map(|((deck, kind), job)| {
                    let name = paper_job_name(Some(kind));
                    let label = if deck.is_empty() { "." } else { deck };
                    let state = if job.failed {
                        "failed"
                    } else if job.started_at.is_some() {
                        "running"
                    } else {
                        "waiting"
                    };
                    let heading = tr!("tiers-review-heading", name = name, state = state, deck = label);
                    let mut row = h_flex().px_4().py_1().gap_2().text_xs().text_color(theme.muted_foreground)
                        .child(crate::chat::chat_activity::status_row(&heading, theme.muted_foreground));
                    let mut details = vec![tr!("tiers-role", role = name)];
                    if let Some(runtime) = &job.details {
                        details.extend(crate::chat::run_details(runtime));
                    } else {
                        details.extend(job.model.iter().cloned());
                    }
                    details.push(job.message.clone());
                    row = row.child(crate::chat::job_details(format!("review-details-{kind}-{deck}"), details));
                    if let Some(started) = job.started_at {
                        let seconds = (super::unix_now() - started).max(0);
                        let stop = ClientMsg::CancelReview { deck: deck.clone(), kind: kind.clone() };
                        row = row.child(format!("{}:{:02}", seconds / 60, seconds % 60))
                            .child(pill(format!("stop-{kind}-{deck}"), tr!("paper-stop"), false, cx)
                                .on_click(cx.listener(move |this, _, _, _| { let _ = this.out.send(stop.clone()); })));
                    } else if let (Some(count), Some(card)) = (job.count, job.card.clone()) {
                        let target = deck.clone();
                        row = row.child(pill(format!("review-comments-{kind}-{deck}"), tr!("paper-findings", count = count), false, cx)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_paper_target(target.clone(), Some(card.clone()), true, cx);
                            })));
                    }
                    if can_dismiss_review(job.started_at) {
                        let key = (deck.clone(), kind.clone());
                        let label = tr!("paper-dismiss-review");
                        row = row.child(
                            Button::new(SharedString::from(format!("dismiss-review-{kind}-{deck}")))
                                .ghost().xsmall().flex_none().icon(Symbol::X.icon())
                                .tooltip(label).accessibility_label(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.review_jobs.remove(&key);
                                    cx.notify();
                                })),
                        );
                    }
                    row
                }))
                .children(self.paper_job_result.as_ref().map(|result| {
                    let opacity = result.fade_at.map_or(1., |start| {
                        let elapsed = Instant::now().saturating_duration_since(start);
                        if elapsed.is_zero() || cx.reduce_motion() {
                            return 1.;
                        }
                        window.request_animation_frame();
                        (1. - elapsed.as_secs_f32() / JOB_FADE.as_secs_f32()).max(0.)
                    });
                    div()
                        .opacity(opacity)
                        .px_4()
                        .py_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(result.text.clone())
                }))
                .when(!self.pdf_audit.is_empty(), |pane| pane.child(self.render_pdf_audit(cx))),
        )
    }

    fn render_pdf_audit(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let warning = theme.warning;
        let dismiss = tr!("paper-audit-dismiss");
        let heading = h_flex()
            .justify_between()
            .child(div().font_semibold().child(tr!("paper-audit-title")))
            .child(Button::new("dismiss-pdf-audit").ghost().xsmall().icon(Symbol::X.icon())
                .tooltip(dismiss).accessibility_label(dismiss)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pdf_audit.clear();
                    cx.notify();
                })));
        div()
            .id("pdf-audit")
            .border_t_1()
            .border_color(theme.border)
            .px_4()
            .py_1()
            .text_xs()
            .child(heading)
            .children(self.pdf_audit.iter().map(|audit| {
                let checks = [
                    (tr!("paper-audit-links"), &audit.links),
                    (tr!("paper-audit-bookmarks"), &audit.bookmarks),
                    (tr!("paper-audit-synctex"), &audit.synctex),
                ];
                div().pb_1().child(div().font_semibold().child(audit.pdf.clone()))
                    .children(checks.into_iter().map(|(label, check)| {
                        let status = match check.status {
                            PdfAuditStatus::Pass => tr!("paper-audit-pass"),
                            PdfAuditStatus::Fail => tr!("paper-audit-fail"),
                            PdfAuditStatus::Incomplete => tr!("paper-audit-incomplete"),
                        };
                        div().pl_2()
                            .child(div().text_color(if check.status == PdfAuditStatus::Pass { muted } else { warning })
                                .child(format!("{label} · {status}")))
                            .children(check.findings.iter().map(|finding| {
                                div().pl_2().text_color(muted)
                                    .child(format!("{} · {}", finding.location, finding.detail))
                            }))
                    }))
            }))
    }

    pub(super) fn current_paper_tex(&self) -> Option<&str> {
        let selected_pdf = self.paper_pdf_path();
        let mut entries = self.manuscript_entries().filter(|entry| entry.deck == self.deck);
        let first = entries.next()?;
        if selected_pdf.as_deref() == Some(first.pdf.as_str()) {
            return Some(&first.tex);
        }
        let Some(second) = entries.next() else { return Some(&first.tex) };
        std::iter::once(second).chain(entries)
            .find(|entry| selected_pdf.as_deref() == Some(entry.pdf.as_str()))
            .map(|entry| entry.tex.as_str())
    }

    pub(super) fn open_paper_from_chat(
        &mut self, deck: String, card: Option<String>, cx: &mut Context<Self>,
    ) {
        if let Some(card) = card {
            self.open_card_material(deck, card, false, None, cx);
        } else {
            self.open_paper_target(deck, None, false, cx);
        }
    }

    pub(super) fn open_paper_target(&mut self, deck: String, card: Option<String>, comments: bool, cx: &mut Context<Self>) {
        self.close_reviews();
        self.files.paper_file = None;
        let deck = super::wire_deck(&deck).to_owned();
        self.settings_open = false;
        self.active_tab = self.tabs.iter()
            .find(|tab| tab.deck.as_deref() == Some(&deck)).map(|tab| tab.id.clone());
        self.right = RightPane::Read;
        let previous = self.pending_paper_open.replace((deck.clone(), card, comments));
        let changing_deck = previous.is_some_and(|(pending, _, _)| pending != deck);
        if self.deck == deck && !changing_deck {
            self.finish_paper_open(cx);
        } else {
            let _ = self.out.send(ClientMsg::SelectPaper { deck });
        }
        cx.notify();
    }

    pub(super) fn finish_paper_open(&mut self, cx: &mut Context<Self>) {
        if self.right != RightPane::Read || self.deck_summaries_pending(&self.deck) || !self.pending_paper_open.as_ref()
            .is_some_and(|(deck, _, _)| deck == &self.deck)
        {
            return;
        }
        let (_, card, comments) = self.pending_paper_open.take().unwrap();
        self.paper_highlight = None;
        if let Some(card) = card {
            if self.files.paper_file.is_none() {
                self.files.paper_file = self.cards.iter().find(|entry| entry.id == card)
                    .map(|entry| (self.deck.clone(), entry.path.clone()));
            }
            if self.read_card_index(&card).is_none() {
                if comments {
                    self.right = RightPane::DeckComments;
                } else if self.cards.iter().any(|entry| entry.id == card) {
                    self.select(card, cx);
                }
                return;
            }
            if comments {
                self.open_comments.insert(card.clone());
                if let Some(i) = self.read_card_index(&card) {
                    self.read_list.remeasure_items(i..i + 1);
                }
            }
            let proof = self.material_card_proof(&card);
            self.scroll_paper_to_card(card.clone(), proof, cx);
            self.restore_card_material(&card);
            self.highlight_paper_card(card, cx);
        }
    }

    pub(super) fn highlight_paper_card(&mut self, card: String, cx: &mut Context<Self>) {
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |this, cx| {
                this.paper_highlight = None;
                cx.notify();
            });
        });
        self.paper_highlight = Some((card, timer));
    }

    pub(super) fn scroll_paper_to_card(&mut self, id: String, show_proof: bool, cx: &mut Context<Self>) {
        self.set_paper_pdf(false, cx);
        let Some(index) = self.read_card_index(&id) else {
            self.select(id, cx);
            return;
        };
        if show_proof {
            self.open_proofs
                .entry(self.deck.clone())
                .or_default()
                .insert(id.clone());
            self.remeasure_card(&id);
        }
        self.paper_jump = Some(PaperJump {
            card: id,
            tail: px(0.),
            pending: true,
        });
        self.read_list
            .remeasure_items(self.read_rows.len()..self.read_rows.len() + 1);
        self.read_list.scroll_to(gpui_kit::ListOffset {
            item_ix: index,
            offset_in_item: px(0.),
        });
        self.right = RightPane::Read;
        self.from_pdf = false;
        self.settings_open = false;
        self.comment_popup = None;
        cx.notify();
    }

    fn read_card_index(&self, id: &str) -> Option<usize> {
        self.read_rows
            .iter()
            .position(|row| matches!(row, ReadRow::Card(card) if card == id))
    }

    fn paper_jump_tail(&self, index: usize) -> Option<Pixels> {
        let jump = self.paper_jump.as_ref()?;
        if self.read_list.is_scrollbar_dragging() {
            return None;
        }
        let target = self.read_list.bounds_for_item(index)?;
        let last = self.read_list.bounds_for_item(self.read_rows.len() - 1)?;
        let viewport = self.read_list.viewport_bounds();
        let tail = (viewport.size.height - (last.bottom() - target.top())).max(px(0.));
        (jump.pending || (tail - jump.tail).abs() >= px(1.)).then_some(tail)
    }

    fn settle_paper_jump(
        &mut self,
        card: &str,
        index: usize,
        tail: Pixels,
        cx: &mut Context<Self>,
    ) {
        if self.read_card_index(card) != Some(index) {
            return;
        }
        let Some(jump) = self.paper_jump.as_mut().filter(|jump| jump.card == card) else {
            return;
        };
        jump.tail = tail;
        jump.pending = false;
        let end = self.read_rows.len();
        self.read_list.remeasure_items(end..end + 1);
        self.read_list.scroll_to(gpui_kit::ListOffset {
            item_ix: index,
            offset_in_item: px(0.),
        });
        cx.notify();
    }
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod paper_tests {
    use super::*;
    use gpui_kit::base::text::editor_host::{parse_markdown, BlockNode};
    use gpui_kit::{list, point, size, Bounds, ListOffset, WindowBounds, WindowOptions};

    #[test]
    fn headings_use_each_formal_kind_in_japanese_and_english() {
        let refs = fuzukue_proto::DocReferences {
            labels: [("card:sample".into(), fuzukue_proto::DocReference {
                kind: "Theorem".into(), number: "1.3".into(), page: "2".into(),
                title: String::new(), card: None,
            })].into(),
            ..Default::default()
        };
        for (kind, en, ja) in [
            ("theorem", "Theorem", "定理"), ("introthm", "Theorem", "定理"),
            ("lemma", "Lemma", "補題"), ("proposition", "Proposition", "命題"),
            ("corollary", "Corollary", "系"), ("definition", "Definition", "定義"),
            ("introdef", "Definition", "定義"), ("remark", "Remark", "注意"),
            ("example", "Example", "例"), ("question", "Question", "問い"),
            ("axiom", "Axiom", "公理"), ("proof", "Proof", "証明"),
        ] {
            for (tag, expected) in [("en", en), ("ja", ja)] {
                let locale = fuzukue_i18n::Locale::supported(tag).unwrap();
                let label = theorem_kind_label(kind, locale).unwrap();
                assert_eq!(theorem_heading_with_label(label, "sample", "", Some(&refs)), format!("{expected} 1.3"));
            }
        }
    }

    #[test]
    fn self_update_card_keeps_the_shell_fence_and_its_line_breaks() {
        let card = include_str!("../../../cards/design/self-update.md");
        let start = card.find("## 改名前の監督での入れ替え\n").unwrap();
        let section = &card[start..];
        let close = "\n```\n\n";
        let (before_close, _) = section.split_once(close).unwrap();
        let (_, expected) = before_close.split_once("\n```sh\n").unwrap();
        let section = &section[..before_close.len() + close.len()];
        let sections = card_section_ranges(section);
        let [(heading, range)] = sections.as_slice() else {
            panic!("expected one section, got {sections:?}");
        };
        let mut source = TexMarkdown::unmapped(format!("## {heading}"));
        source.append(fuzukue_view::read_card_tex(&section[range.clone()], None, &[]), range.start);
        let blocks = parse_markdown(&source.markdown, paper_extensions(&[]).into()).unwrap();

        let [BlockNode::Heading { .. }, BlockNode::Paragraph(first), BlockNode::Paragraph(second), BlockNode::CodeBlock(code)] =
            blocks.as_slice()
        else {
            panic!("expected a heading, two paragraphs, and one fenced code block, got:\n{}", source.markdown);
        };
        assert_eq!(code.lang().as_deref(), Some("sh"));
        assert_eq!(code.code().as_ref(), expected);
        assert!(first
            .children()
            .iter()
            .chain(second.children())
            .all(|node| node.as_custom().is_none()));
    }

    #[test]
    fn card_and_chat_keep_math_outside_shell_code() {
        let shell = "echo \"$HOME\"\n前**「コード」**後 $((1 + 2))";
        let input = format!("`echo $HOME` と $x^2$\n\n```sh\n{shell}\n```");
        let card = fuzukue_view::read_card_tex(&input, None, &[]);
        let chat = fuzukue_view::link_card_refs(&input);
        for (source, extensions) in [(card.markdown, paper_extensions(&[])), (chat, math::extensions())] {
            let blocks = parse_markdown(&source, extensions.into()).unwrap();
            let [BlockNode::Paragraph(prose), BlockNode::CodeBlock(code)] = blocks.as_slice() else {
                panic!("expected prose and one fenced code block, got {blocks:?}");
            };
            assert_eq!(code.lang().as_deref(), Some("sh"));
            assert_eq!(code.code().as_ref(), shell);
            let math: Vec<_> = prose.children().iter().filter_map(|node| node.as_custom()).collect();
            assert_eq!(math.len(), 1);
            assert_eq!(math[0].name(), "fuzukue-inline-math");
            assert_eq!(math[0].as_text(), "$x^2$");
            assert!(prose.children().iter().any(|node| node.mark_runs().iter().any(|(range, mark)| {
                mark.code && &node.text()[range.clone()] == "echo $HOME"
            })));
        }
    }

    #[test]
    fn card_tex_keeps_math_and_surfaces_in_the_text_view_document() {
        let source = fuzukue_view::read_card_tex(
            r"
            \begin{introthm}[A title]
            \begin{enumerate}
            \item[(c)] A claim $x$.
            \[
            x = y
            \]
            \end{enumerate}
            \end{introthm}
            \begin{center}Centered text.\end{center}
            ",
            None,
            &[],
        );
        let blocks = parse_markdown(&source.markdown, paper_extensions(&[]).into()).unwrap();
        let [BlockNode::Surface { name, children, .. }, BlockNode::Surface { name: center, .. }] =
            blocks.as_slice()
        else {
            panic!("expected theorem and centered surfaces, got {blocks:?}");
        };
        assert_eq!(name.as_ref(), "fuzukue-theorem");
        assert_eq!(center.as_ref(), "fuzukue-center");
        assert!(children.iter().any(
            |block| matches!(block, BlockNode::Blockquote { children, .. }
            if children.iter().any(|block| matches!(block, BlockNode::Custom { .. })))
        ));
        assert!(!children
            .iter()
            .any(|block| matches!(block, BlockNode::List { .. })));
    }

    struct PaperRows {
        state: gpui_kit::ListState,
        first_height: f32,
    }

    impl Render for PaperRows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let first_height = self.first_height;
            list(self.state.clone(), move |ix, _, _| {
                div()
                    .h(px(if ix == 0 { first_height } else { 40. }))
                    .into_any_element()
            })
            .size_full()
        }
    }

    #[test]
    fn paper_list_preserves_the_jump_when_an_offscreen_row_grows() {
        crate::test_app::headless().run(|cx| {
            let state = paper_list();
            state.reset(12);
            let anchor = ListOffset {
                item_ix: 5,
                offset_in_item: px(0.),
            };
            state.scroll_to(anchor);
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds {
                            origin: point(px(0.), px(0.)),
                            size: size(px(320.), px(120.)),
                        })),
                        show: false,
                        ..Default::default()
                    },
                    |_, cx| {
                        cx.new(|_| PaperRows {
                            state: state.clone(),
                            first_height: 40.,
                        })
                    },
                )
                .expect("open a headless paper list");
            for (first_height, max_offset) in [(40., 360.), (90., 410.), (20., 340.)] {
                window
                    .update(cx, |rows, _, cx| {
                        rows.first_height = first_height;
                        rows.state.remeasure_items(0..1);
                        cx.notify();
                    })
                    .expect("update paper list");
                gpui_kit::AnyWindowHandle::from(window)
                    .update(cx, |_, window, cx| {
                        window.draw(cx).clear(cx);
                    })
                    .expect("draw paper list");
                assert_eq!(state.logical_scroll_top(), anchor);
                let viewport = state.viewport_bounds();
                let target = state.bounds_for_item(5).expect("jump target is measured");
                let next = state.bounds_for_item(6).expect("next row is measured");
                assert_eq!(target.top(), viewport.top());
                assert_eq!(next.top(), target.bottom());
                assert_eq!(state.max_offset_for_scrollbar().y, px(max_offset));
            }
            cx.spawn(async move |cx| {
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }
}
