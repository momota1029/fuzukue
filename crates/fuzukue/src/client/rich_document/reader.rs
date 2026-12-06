use fuzukue_rich_document::{Document, Element};
use gpui_kit::{
    Context, Div, Role, Window,
    base::{Disableable as _, Selectable as _, StyledExt as _},
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
    },
    div,
    prelude::*,
    px, rgb,
};
use std::collections::HashSet;

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
use super::Origin;
use super::{Region, Viewer, attr, column};

#[derive(Clone, Copy, Default)]
pub(super) struct Settings {
    size: u8,
    wide: bool,
    alternate_paper: bool,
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
        body.w_full()
            .min_w_0()
            .max_w(px(if wide { 1180. } else { 820. }))
            .mx_auto()
            .when(attr(reader, "controls") == Some("true"), |body| {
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

    pub(super) fn reader_controls(&self, cx: &Context<Self>) -> [Button; 4] {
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
        [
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
            Button::new("reader-fold-all")
                .label(locale.text(if close {
                    "editor-reader-close-all"
                } else {
                    "editor-reader-open-all"
                }))
                .outline()
                .small()
                .disabled(keys.is_empty())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if close {
                        this.opened_details.clear();
                    } else {
                        this.opened_details.extend(keys.iter().copied());
                    }
                    cx.notify();
                })),
        ]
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

    fn fold_button(&self, element: &Element, cx: &Context<Self>) -> Button {
        let key = element.range.start;
        let open = self.opened_details.contains(&key);
        let action = self.locale().text(if open {
            "editor-reader-hide"
        } else {
            "editor-reader-show"
        });
        let title = attr(element, "title").unwrap_or_default();
        Button::new(format!("reader-details-{key}"))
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
            }))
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
        } else if super::figures::relative_reader_path(target.split('#').next().unwrap_or_default())
            && target
                .split('#')
                .next()
                .is_some_and(|path| path.ends_with(".md"))
        {
            #[cfg(all(target_os = "linux", feature = "headless-shot"))]
            if self.remote.is_none() {
                self.open_fixture_reader(target, window, cx);
                return;
            }
            if self.remote.is_some() {
                self.open_origin(target, window, cx);
            }
        }
    }

    pub(super) fn reader_views(&self, element: &Element, cx: &Context<Self>) -> Div {
        div().child(
            div()
                .id(("reader-views", element.range.start))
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
                            let button = Button::new(format!("reader-view-{}", view.range.start))
                                .label(title)
                                .small()
                                .selected(active);
                            if active {
                                return Some(button.primary());
                            }
                            let target = attr(view, "target")?.to_owned();
                            let anchor = element.range.start;
                            Some(button.outline().on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.open_reader_target(&target, anchor, window, cx);
                                },
                            )))
                        }),
                ),
        )
    }

    pub(super) fn reader_matches(&self, element: &Element) -> bool {
        self.reader_filters.is_empty()
            || attr(element, "tags").is_none_or(|value| value.trim().is_empty())
            || tags(element).any(|tag| self.reader_filters.contains(tag))
    }

    pub(super) fn reader_filter_controls(&self, element: &Element, cx: &Context<Self>) -> Div {
        let elements: Vec<_> = self
            .document
            .elements()
            .into_iter()
            .filter(|element| tags(element).next().is_some())
            .collect();
        let matching = elements
            .iter()
            .filter(|element| self.reader_matches(element))
            .count();
        let mut args = fuzukue_i18n::FluentArgs::new();
        args.set("matching", matching);
        args.set("total", elements.len());
        let controls = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(
                element
                    .children
                    .iter()
                    .filter(|child| child.name == "filter")
                    .filter_map(|child| {
                        let tag = attr(child, "tag")?.to_owned();
                        let label = attr(child, "label").unwrap_or(&tag).to_owned();
                        Some(
                            Button::new(format!("reader-filter-{}", child.range.start))
                                .accessibility_label(label.clone())
                                .small()
                                .h_auto()
                                .min_h(px(24.))
                                .max_w_full()
                                .py_1()
                                .child(div().min_w_0().whitespace_normal().child(label))
                                .outline()
                                .selected(self.reader_filters.contains(&tag))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.reader_filters.remove(&tag) {
                                        this.reader_filters.insert(tag.clone());
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                Button::new(format!("reader-filter-clear-{}", element.range.start))
                    .label(self.locale().text("editor-reader-clear-filters"))
                    .small()
                    .ghost()
                    .disabled(self.reader_filters.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reader_filters.clear();
                        cx.notify();
                    })),
            );
        column()
            .gap_2()
            .p_3()
            .border_1()
            .rounded_md()
            .border_color(cx.theme().border)
            .when_some(attr(element, "title"), |panel, title| {
                panel.child(div().font_semibold().child(title.to_owned()))
            })
            .child(controls)
            .child(
                div()
                    .text_sm()
                    .child(self.locale().format("editor-reader-filter-count", &args)),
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
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .text_xs()
                            .bg(cx.theme().muted)
                            .text_color(cx.theme().foreground)
                            .when(attr(tag, "line") == Some("dashed"), |tag| {
                                tag.border_b_1().border_dashed().border_color(cx.theme().foreground)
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
            outline_sections(&self.document, &reader.children, 0, &mut outline);
        }
        outline
    }

    pub(super) fn reader_frame(&self, content: Div, wide: bool, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let reader_start = self.document.reader().unwrap().range.start;
        let links = self.reader_outline();
        if links.is_empty() || (!wide && !self.outline_open) {
            return content;
        }
        let outline = div()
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
            .children(links.into_iter().map(|(id, title, depth)| {
                let id = id.to_owned();
                div().pl(px((depth.min(3) * 9) as f32)).child(
                    Button::new(format!("reader-outline-{id}"))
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
                        })),
                )
            }));
        div()
            .flex()
            .when(!wide, |frame| frame.flex_col())
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(outline)
            .child(content)
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    fn open_fixture_reader(&mut self, target: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (path, fragment) = target.split_once('#').unwrap_or((target, ""));
        let Some(path) = super::figures::fixture_path(&self.path, path) else {
            self.notice = Some(
                self.locale()
                    .text("fuzukue-client-original-unavailable")
                    .into(),
            );
            cx.notify();
            return;
        };
        let Ok(source) = std::fs::read_to_string(&path) else {
            self.notice = Some(
                self.locale()
                    .text("fuzukue-client-original-unavailable")
                    .into(),
            );
            cx.notify();
            return;
        };
        self.origin_offset = Some(self.body.offset());
        self.origin = Some(Origin::Remote(cx.new(|cx| {
            let mut next = Self::from_source(path, self.horizontal_inset, source);
            next.reader_settings = self.reader_settings;
            next.read_only = true;
            if !fragment.is_empty() {
                next.jump(fragment, None, window, cx);
            }
            next
        })));
        self.notice = None;
        cx.notify();
    }
}
