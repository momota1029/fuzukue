use fuzukue_rich_document::{Document, Element};
use gpui_kit::{
    App, ClipboardItem, Context, Div, Entity, FocusHandle, Role, ScrollHandle, Window,
    base::{ElementExt as _, Selectable as _, StyledExt as _, TextSelection},
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
    },
    div,
    prelude::*,
    px, rgb,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
};

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
use super::Origin;
use super::{Region, Viewer, attr, column};

#[derive(Clone, Copy, Default)]
pub(super) struct Settings {
    size: u8,
    wide: bool,
    text_adjustment: i8,
    width_adjustment: i8,
    alternate_paper: bool,
}

#[derive(Default)]
pub(super) struct Comments {
    open: bool,
    confirm_clear: bool,
    selection: Option<String>,
    draft: Option<(String, Entity<InputState>)>,
    entries: Vec<Comment>,
}

struct Comment {
    quote: String,
    text: String,
}

#[derive(Default)]
pub(super) struct Comparison {
    saved: HashSet<String>,
    draft: Option<HashSet<String>>,
    pub(super) enabled: bool,
}

impl Comparison {
    fn save(&mut self) {
        if let Some(draft) = self.draft.take() {
            self.saved = draft;
            self.enabled = !self.saved.is_empty();
        }
    }
}

pub(super) type ControlFocusMap = RefCell<HashMap<String, Rc<ControlFocus>>>;

pub(super) struct ControlFocus {
    pub(super) handle: FocusHandle,
    was_focused: Cell<bool>,
}

pub(super) fn html_reference(url: &str) -> bool {
    let path = url.split(['#', '?']).next().unwrap_or_default();
    super::figures::relative_reader_path(path)
        && path.rsplit_once('.').is_some_and(|(_, extension)| {
            extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm")
        })
}

pub(super) fn foldable(element: &Element) -> bool {
    element.name == "details"
        || (element.name == "section" && matches!(attr(element, "open"), Some("true" | "false")))
}

pub(super) fn default_open(document: &Document) -> HashSet<usize> {
    document
        .elements()
        .into_iter()
        .filter(|element| foldable(element) && attr(element, "open") == Some("true"))
        .map(|element| element.range.start)
        .collect()
}

fn tags(element: &Element) -> impl Iterator<Item = &str> {
    attr(element, "tags").unwrap_or_default().split_whitespace()
}

fn outline_sections<'a>(
    document: &'a Document,
    elements: &'a [Element],
    depth: usize,
    outline: &mut Vec<(&'a str, &'a str, usize)>,
) {
    for element in elements {
        let mut child_depth = depth;
        if element.name == "section" || attr(element, "outline") == Some("true") {
            if let Some((id, title)) = element
                .id()
                .zip(attr(element, "title"))
                .filter(|(id, title)| !title.is_empty() && document.by_id(id).is_some())
            {
                outline.push((id, title, depth));
                child_depth += 1;
            }
        }
        outline_sections(document, &element.children, child_depth, outline);
    }
}

impl Viewer {
    pub(super) fn reading_only(&self) -> bool {
        self.read_only || self.document.reader().is_some()
    }

    pub(super) fn reader_wide(&self, window: &Window) -> bool {
        let available = window.viewport_size().width - self.horizontal_inset;
        available - self.reference_width(available) >= px(super::WIDE_WIDTH)
    }

    pub(super) fn reader_body_style(&self, body: Div, cx: &Context<Self>) -> Div {
        let reader = self.document.reader().unwrap();
        let wide = self.reader_settings.wide ^ (attr(reader, "width") == Some("wide"));
        let size = match self.reader_settings.size {
            1 => 18.,
            2 => 21.,
            _ => 16.,
        };
        let dark = cx.theme().mode.is_dark() ^ self.reader_settings.alternate_paper;
        let review = self.reader_review_toolbar();
        let width = if wide { 1180. } else { 820. };
        let width = width + f32::from(self.reader_settings.width_adjustment) * 80.;
        body.w_full()
            .min_w_0()
            .max_w(px(width))
            .mx_auto()
            .when(review || attr(reader, "controls") == Some("true"), |body| {
                let size = if review {
                    19. + f32::from(self.reader_settings.text_adjustment)
                } else {
                    size
                };
                body.text_size(px(size))
                    .line_height(gpui_kit::relative(1.6))
            })
            .when(attr(reader, "typography") == Some("serif"), |body| {
                body.font_family(if cfg!(target_os = "linux") {
                    "DejaVu Serif"
                } else {
                    "Georgia"
                })
            })
            .when_some(attr(reader, "paper"), |body, paper| {
                let (background, foreground) = match (paper, dark) {
                    ("warm", true) => (0x24201b, 0xeee7d9),
                    ("warm", false) => (0xfcf8ee, 0x34291f),
                    (_, true) => (0x1d232b, 0xe7edf3),
                    (_, false) => (0xf8f9fa, 0x252e39),
                };
                body.bg(rgb(background)).text_color(rgb(foreground))
            })
    }

    pub(super) fn reader_controls(&self, cx: &Context<Self>) -> Vec<Button> {
        if self.reader_review_toolbar() {
            return self.reader_review_controls(cx);
        }
        let locale = self.locale();
        let reader = self.document.reader().unwrap();
        let wide = self.reader_settings.wide ^ (attr(reader, "width") == Some("wide"));
        let dark = cx.theme().mode.is_dark() ^ self.reader_settings.alternate_paper;
        let keys: Vec<_> = self
            .document
            .elements()
            .into_iter()
            .filter(|element| foldable(element))
            .map(|element| element.range.start)
            .collect();
        let close = keys.iter().any(|key| self.opened_details.contains(key));
        let mut controls = vec![
            Button::new("reader-font-size")
                .label(match self.reader_settings.size {
                    1 => "A＋",
                    2 => "A＋＋",
                    _ => "A",
                })
                .accessibility_label(locale.text("editor-reader-text-size"))
                .outline()
                .small()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reader_settings.size = (this.reader_settings.size + 1) % 3;
                    cx.notify();
                })),
            Button::new("reader-width")
                .label(locale.text(if wide {
                    "editor-reader-narrow"
                } else {
                    "editor-reader-wide"
                }))
                .outline()
                .small()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reader_settings.wide = !this.reader_settings.wide;
                    cx.notify();
                })),
            Button::new("reader-paper")
                .label(locale.text(if dark {
                    "editor-reader-light"
                } else {
                    "editor-reader-dark"
                }))
                .outline()
                .small()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reader_settings.alternate_paper = !this.reader_settings.alternate_paper;
                    cx.notify();
                })),
        ];
        if !keys.is_empty() {
            controls.push(Button::new("reader-fold-all")
                .label(locale.text(if close {
                    "editor-reader-close-all"
                } else {
                    "editor-reader-open-all"
                }))
                .outline()
                .small()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if close {
                        this.opened_details.clear();
                    } else {
                        this.opened_details.extend(keys.iter().copied());
                    }
                    cx.notify();
                })));
        }
        controls
    }

    pub(super) fn reader_review_toolbar(&self) -> bool {
        self.document.reader().and_then(|reader| attr(reader, "controls")) == Some("review")
    }

    fn review_text(&self, en: &str, ja: &str) -> String {
        if self.locale() == fuzukue_i18n::Locale::JAPANESE {
            ja.to_owned()
        } else {
            en.to_owned()
        }
    }

    fn reader_review_controls(&self, cx: &Context<Self>) -> Vec<Button> {
        let dark = cx.theme().mode.is_dark() ^ self.reader_settings.alternate_paper;
        let button = |id, label: String| Button::new(id).label(label).outline().small();
        let mut buttons = Vec::new();
        for (delta, suffix) in [(-1, "−"), (1, "＋")] {
            let (id, name) = if delta < 0 {
                ("reader-smaller-text", self.review_text("Decrease text size", "文字を小さく"))
            } else {
                ("reader-larger-text", self.review_text("Increase text size", "文字を大きく"))
            };
            buttons.push(button(id, format!("A{suffix}")).accessibility_label(name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let size = &mut this.reader_settings.text_adjustment;
                    *size = (*size + delta).clamp(-5, 9);
                    cx.notify();
                })));
        }
        for (delta, suffix) in [(-1, "−"), (1, "＋")] {
            let (id, name) = if delta < 0 {
                ("reader-smaller-width", self.review_text("Decrease reading width", "行幅を狭く"))
            } else {
                ("reader-larger-width", self.review_text("Increase reading width", "行幅を広く"))
            };
            buttons.push(button(id, format!("⇤⇥{suffix}")).accessibility_label(name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let width = &mut this.reader_settings.width_adjustment;
                    *width = (*width + delta).clamp(-7, 4);
                    cx.notify();
                })));
        }
        buttons.extend([
            button("reader-paper", self.locale().text(if dark {
                "editor-reader-light"
            } else {
                "editor-reader-dark"
            }).to_owned())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reader_settings.alternate_paper = !this.reader_settings.alternate_paper;
                    cx.notify();
                })),
            button("reader-comments", format!("{} {}", self.review_text("Comments", "コメント"), self.reader_comments.entries.len()))
                .selected(self.reader_comments.open)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reader_comments.open = !this.reader_comments.open;
                    this.reader_comments.confirm_clear = false;
                    cx.notify();
                })),
            button("reader-copy-comments", self.review_text("Copy to clipboard", "クリップボードにコピー"))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(this.reader_comment_text()));
                    this.notice = Some(this.review_text("Copied", "コピーしました"));
                    cx.notify();
                })),
            button("reader-export-comments", self.review_text("Export comments", "コメントを書き出す"))
                .on_click(cx.listener(|this, _, window, cx| this.export_reader_comments(window, cx))),
        ]);
        buttons
    }

    fn reader_comment_text(&self) -> String {
        let title = self.document.reader().and_then(|reader| attr(reader, "title")).unwrap_or_default();
        self.reader_comments.entries.iter().map(|comment| {
            let text = if comment.text.is_empty() {
                self.review_text("(No comment)", "（コメントなし）")
            } else {
                comment.text.clone()
            };
            format!("{title}\n「{}」\n→ {text}", comment.quote)
        }).collect::<Vec<_>>().join("\n\n")
    }

    fn export_reader_comments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reader_comments.entries.is_empty() {
            self.notice = Some(self.review_text("There are no comments yet", "コメントはまだありません"));
            cx.notify();
            return;
        }
        let contents = format!("{}\n", self.reader_comment_text());
        let directory = self.path.parent().unwrap_or_else(|| std::path::Path::new("."));
        let destination = cx.prompt_for_new_path(directory, Some("reader-comments.txt"));
        cx.spawn_in(window, async move |viewer, cx| {
            let result = match destination.await {
                Ok(Ok(Some(path))) => cx.background_executor().spawn(async move {
                    std::fs::write(path, contents)
                }).await.map_err(|error| error.to_string()),
                Ok(Ok(None)) => return,
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            viewer.update(cx, |this, cx| {
                this.notice = Some(match result {
                    Ok(()) => this.review_text("Comments exported", "コメントを書き出しました"),
                    Err(error) => format!("{} {error}", this.review_text("Could not export comments.", "コメントを書き出せませんでした。")),
                });
                cx.notify();
            }).ok();
        }).detach();
    }

    pub(super) fn reader_comment_panel(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let comments = &self.reader_comments;
        if !comments.open {
            return None;
        }
        let button = |id, label| Button::new(id).label(label).outline().small();
        let mut panel = column()
            .id("reader-comment-panel")
            .max_h(px(240.))
            .overflow_y_scroll()
            .gap_2()
            .p_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background);
        if let Some((quote, input)) = &comments.draft {
            panel = panel
                .child(quote.clone())
                .child(Input::new(input))
                .child(div().flex().flex_wrap().gap_2()
                    .child(button("reader-save-comment", self.review_text("Save", "保存"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some((quote, input)) = this.reader_comments.draft.take() {
                                let text = input.read(cx).value().trim().to_owned();
                                this.reader_comments.entries.push(Comment { quote, text });
                            }
                            cx.notify();
                        })))
                    .child(button("reader-cancel-comment", self.review_text("Cancel", "取消"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reader_comments.draft = None;
                            cx.notify();
                        }))));
        }
        panel = panel.children(comments.entries.iter().enumerate().map(|(index, comment)| {
            column().gap_1()
                .child(comment.quote.clone())
                .child(comment.text.clone())
                .child(Button::new(format!("reader-delete-comment-{index}"))
                    .label(self.review_text("Delete", "削除")).outline().small()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.reader_comments.entries.remove(index);
                        cx.notify();
                    })))
        }));
        Some(panel.child(div().flex().flex_wrap().gap_2()
            .child(button("reader-clear-comments", if comments.confirm_clear {
                self.review_text("Confirm clear all", "全削除を確定")
            } else {
                self.review_text("Clear all", "全部消す")
            }).on_click(cx.listener(|this, _, _, cx| {
                let comments = &mut this.reader_comments;
                if comments.confirm_clear {
                    comments.entries.clear();
                }
                comments.confirm_clear = !comments.confirm_clear && !comments.entries.is_empty();
                cx.notify();
            })))
            .child(button("reader-close-comments", self.review_text("Close", "閉じる"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reader_comments.open = false;
                    this.reader_comments.confirm_clear = false;
                    cx.notify();
                })))))
    }

    pub(super) fn reader_add_comment_button(&self, cx: &Context<Self>) -> Option<Button> {
        if self.reader_comments.selection.is_none() || self.reader_comments.draft.is_some() {
            return None;
        }
        Some(Button::new("reader-add-comment")
            .label(self.review_text("Add comment", "コメントを追加"))
            .outline()
            .small()
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(quote) = this.reader_comments.selection.take() {
                    let input = cx.new(|cx| InputState::new(window, cx));
                    input.update(cx, |input, cx| input.focus(window, cx));
                    this.reader_comments.open = true;
                    this.reader_comments.draft = Some((quote, input));
                    cx.notify();
                }
            })))
    }

    pub(super) fn reader_prepare_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let quote = TextSelection::clipboard_text(window, cx).split_whitespace().collect::<Vec<_>>().join(" ");
        self.reader_comments.selection = (!quote.is_empty()).then_some(quote);
        cx.notify();
    }

    pub(super) fn reader_section(
        &self,
        element: &Element,
        region: Region,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let key = element.range.start;
        let open = !foldable(element) || self.opened_details.contains(&key);
        let heading = div()
            .id(format!("reader-section-title-{key}"))
            .role(Role::Heading)
            .aria_level(2)
            .min_w_0()
            .text_xl()
            .font_semibold()
            .child(attr(element, "title").unwrap_or_default().to_owned());
        column()
            .gap_3()
            .border_t_1()
            .border_color(theme.border)
            .py_4()
            .when(attr(element, "title").is_some(), |section| {
                section.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(heading)
                        .when(foldable(element), |heading| {
                            heading.child(self.fold_button(element, cx))
                        }),
                )
            })
            .when(open, |section| {
                section.child(self.children(element, region, cx))
            })
    }

    fn reader_control_focus(&self, id: &str, cx: &App) -> Rc<ControlFocus> {
        self.reader_control_focus
            .borrow_mut()
            .entry(id.to_owned())
            .or_insert_with(|| {
                Rc::new(ControlFocus {
                    handle: cx.focus_handle(),
                    was_focused: Cell::new(false),
                })
            })
            .clone()
    }

    fn scrollable_reader_control(&self, id: String, button: Button, cx: &Context<Self>) -> Div {
        let focus = self.reader_control_focus(&id, cx);
        Self::focus_visible_control(button, focus, &self.body)
    }

    fn focus_visible_control(button: Button, focus: Rc<ControlFocus>, scroll: &ScrollHandle) -> Div {
        let scroll = scroll.clone();
        div()
            .relative()
            .min_w_0()
            .max_w_full()
            .child(button.track_focus(&focus.handle))
            .on_prepaint(move |bounds, window, cx| {
                let focused = focus.handle.is_focused(window);
                let was_focused = focus.was_focused.replace(focused);
                if !focused || was_focused {
                    return;
                }
                let viewport = scroll.bounds();
                let delta = if bounds.top() < viewport.top() {
                    viewport.top() - bounds.top()
                } else if bounds.bottom() > viewport.bottom() {
                    viewport.bottom() - bounds.bottom()
                } else {
                    return;
                };
                window.defer(cx, move |window, _| {
                    let mut offset = scroll.offset();
                    offset.y = (offset.y + delta).clamp(-scroll.max_offset().y, px(0.));
                    scroll.set_offset(offset);
                    window.refresh();
                });
            })
    }

    fn fold_button(&self, element: &Element, cx: &Context<Self>) -> Div {
        let key = element.range.start;
        let open = self.opened_details.contains(&key);
        let action = self.locale().text(if open {
            "editor-reader-hide"
        } else {
            "editor-reader-show"
        });
        let title = attr(element, "title").unwrap_or_default();
        let id = format!("reader-details-{key}");
        let button = Button::new(id.clone())
            .label(action)
            .accessibility_label(format!("{action} · {title}"))
            .selected(open)
            .outline()
            .small()
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.opened_details.remove(&key) {
                    this.opened_details.insert(key);
                }
                cx.notify();
            }));
        self.scrollable_reader_control(id, button, cx)
    }

    pub(super) fn reader_details(
        &self,
        element: &Element,
        region: Region,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let title = attr(element, "title")
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| self.locale().text("editor-reader-details"));
        column()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .p_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().min_w_0().font_semibold().child(title.to_owned()))
                    .child(self.fold_button(element, cx)),
            )
            .when(
                self.opened_details.contains(&element.range.start),
                |details| details.child(self.children(element, region, cx)),
            )
    }

    pub(super) fn open_reader_target(
        &mut self,
        target: &str,
        anchor: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = target.strip_prefix('#') {
            self.jump(id, Some(anchor), window, cx);
            return;
        }
        if target.split('#').next().is_some_and(|path| {
            super::figures::relative_reader_path(path) && path.ends_with(".md")
        }) {
            #[cfg(all(target_os = "linux", feature = "headless-shot"))]
            if self.remote.is_none() {
                self.open_fixture_reader(target, window, cx);
                return;
            }
            if self.remote.is_some() {
                self.open_origin(target, window, cx);
                return;
            }
        }
        self.reader_target_unavailable(target, cx);
    }

    pub(super) fn reader_target_unavailable(&mut self, target: &str, cx: &mut Context<Self>) {
        let message = self.locale().text("fuzukue-client-original-unavailable");
        self.notice = Some(format!("{message} {target}"));
        cx.notify();
    }

    pub(super) fn reader_views(&self, element: &Element, cx: &Context<Self>) -> Div {
        self.reader_view_links(element, false, cx)
    }

    fn reader_view_links(&self, element: &Element, in_outline: bool, cx: &Context<Self>) -> Div {
        div().child(
            div()
                .id((if in_outline { "reader-outline-views" } else { "reader-views" }, element.range.start))
                .role(Role::Navigation)
                .aria_label(self.locale().text("editor-reader-views"))
                .flex()
                .flex_wrap()
                .gap_2()
                .children(
                    element
                        .children
                        .iter()
                        .filter(|view| view.name == "view")
                        .filter_map(|view| {
                            let title = attr(view, "label")?.to_owned();
                            let active = attr(view, "current") == Some("true");
                            let id = if in_outline {
                                format!("reader-outline-view-{}", view.range.start)
                            } else {
                                format!("reader-view-{}", view.range.start)
                            };
                            let button = Button::new(id.clone())
                                .label(title)
                                .small()
                                .selected(active);
                            if active && !self.reader_review_toolbar() {
                                return Some(button.primary().into_any_element());
                            }
                            let target = if active {
                                None
                            } else {
                                Some(attr(view, "target")?.to_owned())
                            };
                            let anchor = element.range.start;
                            let focus = self.reader_control_focus(&id, cx);
                            let focus_for_click = focus.clone();
                            let button = button
                                    .role(Role::Link)
                                    .outline()
                                    .on_click(cx.listener(move |this, event, window, cx| {
                                        if matches!(event, gpui_kit::ClickEvent::Keyboard(event)
                                            if event.button == gpui_kit::KeyboardButton::Space)
                                        {
                                            let mut offset = this.body.offset();
                                            offset.y = (offset.y - this.body.bounds().size.height)
                                                .max(-this.body.max_offset().y);
                                            this.body.set_offset(offset);
                                            cx.notify();
                                            return;
                                        }
                                        focus_for_click.handle.focus(window, cx);
                                        if let Some(target) = &target {
                                            this.open_reader_target(target, anchor, window, cx);
                                        }
                                    }));
                            Some(if in_outline {
                                Self::focus_visible_control(button, focus, &self.outline_scroll).into_any_element()
                            } else {
                                button.track_focus(&focus.handle).into_any_element()
                            })
                        }),
                ),
        )
    }

    pub(super) fn reader_matches(&self, element: &Element) -> bool {
        let has_tags = tags(element).next().is_some();
        !has_tags
            || ((self.reader_filters.is_empty()
                || tags(element).any(|tag| self.reader_filters.contains(tag)))
                && (!self.comparison.enabled
                    || tags(element).any(|tag| self.comparison.saved.contains(tag))))
    }

    pub(super) fn reader_tag_highlighted(&self, element: &Element) -> bool {
        (self.comparison.enabled || !self.reader_filters.is_empty())
            && tags(element).next().is_some()
            && self.reader_matches(element)
    }

    pub(super) fn reader_filter_controls(&self, element: &Element, cx: &Context<Self>) -> Div {
        let locale = self.locale();
        let comparison_text = |english, japanese| {
            if locale == fuzukue_i18n::Locale::JAPANESE {
                japanese
            } else {
                english
            }
        };
        let key = element.range.start;
        let draft = self.comparison.draft.as_ref();
        let controls = div().flex().flex_wrap().min_w_0().gap_2().children(
            element
                .children
                .iter()
                .filter(|child| child.name == "filter")
                .filter_map(|child| {
                    let tag = attr(child, "tag")?.to_owned();
                    let label = attr(child, "label").unwrap_or(&tag).to_owned();
                    let selected = draft.unwrap_or(&self.reader_filters).contains(&tag);
                    let display = if selected {
                        format!("✓ {label}")
                    } else {
                        label.clone()
                    };
                    let id = format!("reader-filter-{}", child.range.start);
                    let button = Button::new(id.clone())
                        .accessibility_label(label)
                        .small()
                        .outline()
                        .h_auto()
                        .min_h(px(24.))
                        .max_w_full()
                        .py_1()
                        .child(div().min_w_0().whitespace_normal().child(display))
                        .selected(selected)
                        .toggled(selected)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let selection = this
                                .comparison
                                .draft
                                .as_mut()
                                .unwrap_or(&mut this.reader_filters);
                            if !selection.remove(&tag) {
                                selection.insert(tag.clone());
                            }
                            cx.notify();
                        }));
                    Some(self.scrollable_reader_control(id, button, cx))
                }),
        );
        let clear_id = format!("reader-filter-clear-{key}");
        let clear = Button::new(clear_id.clone())
            .label(locale.text("editor-reader-clear-filters"))
            .small()
            .ghost()
            .on_click(cx.listener(|this, _, _, cx| {
                this.comparison
                    .draft
                    .as_mut()
                    .unwrap_or(&mut this.reader_filters)
                    .clear();
                cx.notify();
            }));
        let visible_tags: HashSet<_> = element
            .children
            .iter()
            .filter(|child| child.name == "filter")
            .filter_map(|child| attr(child, "tag").map(str::to_owned))
            .collect();
        let edit_id = format!("reader-comparison-edit-{key}");
        let edit_focus = self.reader_control_focus(&edit_id, cx);
        let edit = Button::new(edit_id.clone())
            .label(if draft.is_some() {
                comparison_text("Save comparison", "比較セットを保存")
            } else {
                comparison_text("Edit comparison", "比較セットを編集")
            })
            .small()
            .outline()
            .on_click(cx.listener(|this, _, _, cx| {
                if this.comparison.draft.is_some() {
                    this.comparison.save();
                } else {
                    this.comparison.draft = Some(this.comparison.saved.clone());
                }
                cx.notify();
            }));
        let actions = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(self.scrollable_reader_control(clear_id, clear, cx))
            .child(self.scrollable_reader_control(edit_id, edit, cx))
            .when(draft.is_some(), |actions| {
                actions
                    .child(
                        Button::new(format!("reader-comparison-all-{key}"))
                            .label(comparison_text("Select all", "すべて選択"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(draft) = &mut this.comparison.draft {
                                    draft.extend(visible_tags.iter().cloned());
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new(format!("reader-comparison-cancel-{key}"))
                            .label(comparison_text("Cancel", "取消"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.comparison.draft = None;
                                edit_focus.handle.focus(window, cx);
                                cx.notify();
                            })),
                    )
            })
            .when(
                draft.is_none() && !self.comparison.saved.is_empty(),
                |actions| {
                    let enabled = self.comparison.enabled;
                    actions.child(
                        Button::new(format!("reader-comparison-show-{key}"))
                            .label(if enabled {
                                comparison_text("✓ Show comparison", "✓ 比較セットを表示")
                            } else {
                                comparison_text("Show comparison", "比較セットを表示")
                            })
                            .small()
                            .outline()
                            .selected(enabled)
                            .toggled(enabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.comparison.enabled = !this.comparison.enabled;
                                cx.notify();
                            })),
                    )
                },
            );
        let elements = self.document.elements();
        let tagged = elements
            .into_iter()
            .filter(|element| tags(element).next().is_some());
        let (matching, total) = tagged.fold((0, 0), |(matching, total), element| {
            (
                matching + usize::from(self.reader_matches(element)),
                total + 1,
            )
        });
        let mut args = fuzukue_i18n::FluentArgs::new();
        args.set("matching", matching);
        args.set("total", total);
        column()
            .min_w_0()
            .gap_2()
            .p_3()
            .border_1()
            .rounded_md()
            .border_color(cx.theme().border)
            .when_some(attr(element, "title"), |panel, title| {
                panel.child(div().font_semibold().child(title.to_owned()))
            })
            .when(draft.is_some(), |panel| {
                panel.child(
                    div()
                        .font_semibold()
                        .child(comparison_text("Comparison set", "比較セット")),
                )
            })
            .child(controls)
            .child(actions)
            .child(
                div()
                    .text_sm()
                    .child(locale.format("editor-reader-filter-count", &args)),
            )
    }

    pub(super) fn reader_tags(&self, element: &Element, cx: &Context<Self>) -> Div {
        div().flex().flex_wrap().gap_2().children(
            element
                .children
                .iter()
                .filter(|tag| tag.name == "tag")
                .filter_map(|tag| {
                    let label = attr(tag, "label")?;
                    Some(
                        div()
                            .min_w_0()
                            .max_w_full()
                            .whitespace_normal()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .text_xs()
                            .bg(cx.theme().muted)
                            .text_color(cx.theme().foreground)
                            .when(attr(tag, "line") == Some("dashed"), |tag| {
                                tag.border_b_1()
                                    .border_dashed()
                                    .border_color(cx.theme().foreground)
                            })
                            .child(label.to_owned()),
                    )
                }),
        )
    }

    pub(super) fn reader_outline_button(&self, cx: &Context<Self>) -> Button {
        Button::new("rich-reader-outline-toggle")
            .track_focus(self.outline_focus.as_ref().expect("compact reader outline focus"))
            .label(self.locale().text("editor-reader-contents"))
            .outline()
            .small()
            .selected(self.outline_open)
            .on_click(cx.listener(|this, _, _, cx| {
                this.outline_open = !this.outline_open;
                cx.notify();
            }))
    }

    pub(super) fn reader_outline(&self) -> Vec<(&str, &str, usize)> {
        let mut outline = Vec::new();
        if let Some(reader) = self.document.reader() {
            if self.reader_review_toolbar() {
                outline.extend(reader.children.iter()
                    .filter(|element| element.name == "section")
                    .filter_map(|element| {
                        let id = element.id().filter(|id| self.document.by_id(id).is_some())?;
                        let title = attr(element, "title").filter(|title| !title.is_empty())?;
                        Some((id, title, 0))
                    }));
            } else {
                outline_sections(&self.document, &reader.children, 0, &mut outline);
            }
        }
        outline
    }

    pub(super) fn reader_frame(&self, content: Div, wide: bool, cx: &Context<Self>) -> Div {
        if self.reader_outline().is_empty() || (!wide && !self.outline_open) {
            return content;
        }
        div()
            .flex()
            .when(!wide, |frame| frame.flex_col())
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(self.reader_outline_panel(wide, cx))
            .child(content)
    }

    pub(super) fn reader_outline_panel(&self, wide: bool, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let reader = self.document.reader().unwrap();
        let reader_start = reader.range.start;
        let views = reader.children.iter().find(|element| element.name == "views");
        div()
            .id("rich-reader-outline")
            .role(Role::Navigation)
            .aria_label(self.locale().text("editor-reader-contents"))
            .flex()
            .flex_col()
            .flex_none()
            .min_h_0()
            .gap_1()
            .p_3()
            .overflow_y_scroll()
            .track_scroll(&self.outline_scroll)
            .bg(theme.muted)
            .border_color(theme.border)
            .when(wide, |nav| {
                nav.w(px(215.)).h_full().border_r_1().child(
                    div()
                        .px_2()
                        .pb_2()
                        .font_semibold()
                        .child(self.locale().text("editor-reader-contents")),
                )
            })
            .when(!wide, |nav| nav.max_h(px(190.)).border_b_1())
            .when_some(views.filter(|_| self.reader_review_toolbar()), |nav, views| {
                nav.child(self.reader_view_links(views, true, cx))
            })
            .children(self.reader_outline().into_iter().map(|(id, title, depth)| {
                let id = id.to_owned();
                let control_id = format!("reader-outline-{id}");
                let button = Button::new(control_id.clone())
                        .label(title.to_owned())
                        .ghost()
                        .small()
                        .selected(self.selected.as_deref() == Some(id.as_str()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.outline_open {
                                if let Some(focus) = &this.outline_focus {
                                    focus.focus(window, cx);
                                }
                            }
                            this.outline_open = false;
                            this.jump(&id, Some(reader_start), window, cx);
                        }));
                let focus = self.reader_control_focus(&control_id, cx);
                div().pl(px((depth.min(3) * 9) as f32))
                    .child(Self::focus_visible_control(button, focus, &self.outline_scroll))
            }))
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    fn open_fixture_reader(&mut self, target: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (path, fragment) = target.split_once('#').unwrap_or((target, ""));
        let Some(path) = super::figures::fixture_path(&self.path, path) else {
            self.reader_target_unavailable(target, cx);
            return;
        };
        let Ok(source) = std::fs::read_to_string(&path) else {
            self.reader_target_unavailable(target, cx);
            return;
        };
        self.origin_focus = window.focused(cx);
        self.origin_offset = Some(self.body.offset());
        self.origin = Some(Origin::Remote(cx.new(|cx| {
            let mut next = Self::from_source(path, self.horizontal_inset, source);
            next.reader_settings = self.reader_settings;
            next.read_only = true;
            if !fragment.is_empty() {
                next.jump(fragment, None, window, cx);
            }
            next.focus_reader(window, cx);
            next
        })));
        self.notice = None;
        cx.notify();
    }
}
