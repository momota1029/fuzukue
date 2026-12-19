use super::*;
use gpui_kit::Focusable as _;
use gpui_kit::{
    base::StyledExt as _,
    component::{h_flex, input::Editor, v_flex, Icon, Sizable as _},
    div, relative, rgb, AnyElement, Div, KeyDownEvent,
};

const INK: u32 = 0x203138;
const MUTED: u32 = 0x657876;
const GREEN: u32 = 0x126759;
const SOFT: u32 = 0xe2f1eb;
const LINE: u32 = 0xdfe6e3;
const PAPER: u32 = 0xffffff;
const BAR: f32 = 54.;
const NEW: &str = include_str!("document.yu");
const SLIDE: &str = include_str!("slides.yu");
macro_rules! icon {
    ($name:literal) => {
        Icon::default()
            .data(include_bytes!(concat!(
                "../../assets/icons/",
                $name,
                ".svg"
            )))
            .with_size(px(16.))
    };
}
fn label(t: impl Into<String>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(MUTED))
        .child(t.into())
}
fn line() -> Div {
    div().w_full().h(px(1.)).flex_none().bg(rgb(LINE))
}
fn btn(
    id: &str,
    title: impl Into<String>,
    on: bool,
    cx: &Cx,
    f: impl Fn(&mut Desk, &mut Window, &mut Cx) + 'static,
) -> AnyElement {
    h_flex()
        .id(id.to_owned())
        .flex_none()
        .h(px(30.))
        .px(px(9.))
        .rounded_md()
        .cursor_pointer()
        .text_size(px(13.))
        .whitespace_nowrap()
        .when(on, |d| {
            d.bg(rgb(SOFT)).text_color(rgb(GREEN)).font_semibold()
        })
        .when(!on, |d| {
            d.text_color(rgb(MUTED))
                .hover(|s| s.bg(rgb(0xedf3f0)).text_color(rgb(INK)))
        })
        .child(title.into())
        .on_click(cx.listener(move |this, _, w, cx| {
            f(this, w, cx);
            cx.notify()
        }))
        .into_any_element()
}
fn bar() -> Div {
    h_flex()
        .w_full()
        .h(px(BAR))
        .flex_none()
        .px_4()
        .gap_2()
        .border_b_1()
        .border_color(rgb(LINE))
}
impl Desk {
    fn rail(&self, cx: &Cx) -> AnyElement {
        let mut files = v_flex()
            .id("files")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(10.))
            .gap_1();
        for (i, file) in self.files.iter().enumerate() {
            let key = file.clone();
            let selected = self.file == *file;
            files = files.child(
                h_flex()
                    .id(format!("file-{i}"))
                    .h(px(40.))
                    .flex_none()
                    .w_full()
                    .gap_2()
                    .px_3()
                    .cursor_pointer()
                    .rounded_md()
                    .text_size(px(14.))
                    .text_color(rgb(if selected { GREEN } else { INK }))
                    .when(selected, |v| v.bg(rgb(0xddeee7)).font_semibold())
                    .when(!selected, |v| v.hover(|s| s.bg(rgb(0xe9efec))))
                    .child(icon!("file-text"))
                    .child(div().flex_1().min_w_0().truncate().child(file.clone()))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.switch(key.clone(), this.active, w, cx)
                    })),
            );
        }
        let mut pane = v_flex()
            .w(px(215.))
            .h_full()
            .flex_none()
            .bg(rgb(0xf7f9f7))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(
                bar()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_center()
                            .size(px(28.))
                            .rounded_md()
                            .bg(rgb(GREEN))
                            .text_color(rgb(PAPER))
                            .child(icon!("book-open")),
                    )
                    .child(div().font_semibold().text_size(px(18.)).child("fuzukue"))
                    .child(label("v3")),
            )
            .child(
                h_flex()
                    .px_4()
                    .pt_4()
                    .pb_2()
                    .justify_between()
                    .child(label("ワークスペース"))
                    .child(btn("new", "＋", self.new_open, cx, |this, _, _| {
                        this.new_open = !this.new_open
                    })),
            )
            .when(self.new_open, |d| {
                d.child(
                    h_flex()
                        .px_3()
                        .pb_2()
                        .child(btn("document", "文書", true, cx, |s, _, cx| {
                            s.create(false, cx)
                        }))
                        .child(btn("slide", "スライド", true, cx, |s, _, cx| {
                            s.create(true, cx)
                        })),
                )
            })
            .child(files);
        if self.apps_open {
            let mut menu = v_flex()
                .id("enabled")
                .max_h(px(270.))
                .overflow_y_scroll()
                .p_2()
                .gap_1();
            for (i, app) in self.apps.iter().enumerate() {
                menu = menu.child(btn(
                    &format!("app-{i}"),
                    app.name.chars().take(15).collect::<String>(),
                    self.active == i,
                    cx,
                    move |s, w, cx| s.switch(s.file.clone(), i, w, cx),
                ));
            }
            pane = pane.child(line()).child(menu.child(btn(
                "acquire",
                "＋ GitHub から追加",
                false,
                cx,
                |s, w, cx| s.acquire(w, cx),
            )));
        }
        pane.child(
            h_flex()
                .px_2()
                .child(btn("github", &self.github, false, cx, |s, _, cx| {
                    s.github(cx)
                }))
                .when(self.apps[self.active].origin.is_some(), |d| {
                    d.child(btn("issue", "＋ Issue", true, cx, |s, w, cx| {
                        s.submit(false, w, cx)
                    }))
                }),
        )
        .child(
            v_flex()
                .px_3()
                .pb_3()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .text_color(rgb(if self.online { GREEN } else { MUTED }))
                        .child(icon!("server"))
                        .child(label(self.config.addr.to_string())),
                )
                .child(label(&self.memory_status)),
        )
        .child(line())
        .child(
            h_flex()
                .h(px(BAR))
                .px_4()
                .gap_2()
                .text_color(rgb(GREEN))
                .child(icon!("library"))
                .child(btn(
                    "apps",
                    self.apps[self.active]
                        .name
                        .chars()
                        .take(12)
                        .collect::<String>(),
                    true,
                    cx,
                    |s, _, _| s.apps_open = !s.apps_open,
                ))
                .child(div().flex_1())
                .child(btn("choose", "⌃", false, cx, |s, _, _| {
                    s.apps_open = !s.apps_open
                })),
        )
        .into_any_element()
    }
    fn create(&mut self, slides: bool, cx: &mut Cx) {
        let stem = if slides { "スライド" } else { "文書" };
        let name = (1..)
            .map(|i| format!("{stem} {i}.yu"))
            .find(|n| !self.files.contains(n))
            .unwrap();
        self.schedule(
            sync::Operation::Create(name, if slides { SLIDE } else { NEW }.into()),
            cx,
        )
    }
    fn node(&self, node: &Node, cx: &Cx) -> AnyElement {
        match node {
            Node::Text { text } => div()
                .font_semibold()
                .text_size(px(14.))
                .child(text.clone())
                .into_any_element(),
            Node::Editor { id, .. } if id == "manuscript" => self.document(cx),
            Node::Editor { id, value, .. } => {
                if let Some(e) = self.app_inputs.get(id) {
                    div()
                        .h(px(145.))
                        .w_full()
                        .overflow_hidden()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(LINE))
                        .child(
                            Editor::new(e)
                                .w_full()
                                .h(relative(1.))
                                .bordered(false)
                                .aria_label(id.clone()),
                        )
                        .into_any_element()
                } else {
                    div()
                        .text_size(px(19.))
                        .child(value.clone())
                        .into_any_element()
                }
            }
            Node::Button { id, title } => {
                let key = id.clone();
                btn(
                    &format!("action-{key}"),
                    title,
                    true,
                    cx,
                    move |s, w, cx| {
                        if s.vm.is_some()
                            && s.app_reply.is_none()
                            && s.app_event.is_none()
                            && s.app_error.is_empty()
                            && !w.has_marked_text(cx)
                        {
                            s.app_error.clear();
                            s.app_event =
                                Some(json!({"op":"click","id":key,"revision":s.frame.revision}));
                        }
                    },
                )
            }
            _ => div()
                .flex()
                .min_w_0()
                .min_h_0()
                .gap_2()
                .when(matches!(node, Node::Row { .. }), |d| d.flex_wrap())
                .when(!matches!(node, Node::Row { .. }), |d| d.flex_col())
                .when(matches!(node, Node::Workspace { .. }), |d| d.size_full())
                .children(node.children().iter().map(|n| self.node(n, cx)))
                .into_any_element(),
        }
    }
    fn inbox(&self, cx: &mut Cx) -> AnyElement {
        let mut tabs = h_flex()
            .id("panes")
            .h(px(BAR))
            .px_3()
            .gap_1()
            .flex_none()
            .overflow_x_scroll();
        let mut content = None;
        for (key, title) in [("chat", "Toryo"), ("materials", "材料")]
            .into_iter()
            .chain(self.frame.screen.iter().filter_map(|n| {
                if let Node::Inbox { id, title, .. } = n {
                    Some((id.as_str(), title.as_str()))
                } else {
                    None
                }
            }))
            .chain([("memory", "記憶")])
        {
            let name = key.to_owned();
            tabs = tabs.child(btn(
                &format!("inbox-{name}"),
                title,
                self.inbox == key,
                cx,
                move |s, _, _| s.inbox = name.clone(),
            ));
        }
        for n in &self.frame.screen {
            if let Node::Inbox { id, .. } = n {
                if self.inbox == *id {
                    content = Some(
                        div()
                            .id("app-view")
                            .p_4()
                            .overflow_y_scroll()
                            .flex_1()
                            .min_h_0()
                            .child(self.node(n, cx))
                            .into_any_element(),
                    )
                }
            }
        }
        if self.inbox == "memory" {
            content = Some(if let Some((_, recall)) = &self.recall {
                recall.clone().into_any_element()
            } else {
                v_flex()
                    .flex_1()
                    .p_4()
                    .child(label("記憶の同期を待っています"))
                    .into_any_element()
            });
        }
        if self.inbox == "materials" {
            let mut list = v_flex()
                .id("materials")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_4()
                .gap_3()
                .child(label("組版に使えるファイル"));
            for name in self.inputs.keys() {
                list = list.child(
                    h_flex()
                        .gap_2()
                        .child(icon!("file-text"))
                        .child(name.clone()),
                )
            }
            if self.inputs.is_empty() {
                list = list.child(label("同じフォルダに資料がありません"))
            }
            content = Some(list.into_any_element());
        }
        v_flex()
            .w(px(310.))
            .h_full()
            .flex_none()
            .bg(rgb(PAPER))
            .border_l_1()
            .border_color(rgb(LINE))
            .child(
                bar()
                    .child(icon!("inbox"))
                    .child(div().font_semibold().text_size(px(16.)).child("Inbox"))
                    .child(div().flex_1())
                    .child(label(if self.demo { "デモ" } else { "Codex" })),
            )
            .when(!self.app_error.is_empty(), |d| {
                d.child(
                    div()
                        .p_3()
                        .text_color(rgb(0x983d2d))
                        .child(self.app_error.clone()),
                )
                .child(btn(
                    "retry",
                    "下書きをコピーして再読込",
                    true,
                    cx,
                    |s, w, cx| {
                        if w.has_marked_text(cx) || s.vm.is_none() {
                            return;
                        }
                        let mut drafts = s.changed_fields(cx);
                        if !drafts.is_empty() {
                            let value = if drafts.len() == 1 {
                                drafts.pop().unwrap().1
                            } else {
                                serde_json::to_string_pretty(&drafts).unwrap()
                            };
                            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(value))
                        }
                        s.app_inputs.clear();
                        s.known.app.clear();
                        s.app_error.clear();
                        s.next_sync = Instant::now();
                    },
                ))
            })
            .child(content.unwrap_or_else(|| {
                conversation::conversation(&self.chat, self.demo, Self::show_proposal, cx)
            }))
            .child(line())
            .child(tabs)
            .into_any_element()
    }
    fn document(&self, _cx: &Cx) -> AnyElement {
        let editing = self.split || !self.layout_error.is_empty();
        let mut canvas = v_flex()
            .id("paper")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_y_scroll()
            .items_center()
            .bg(rgb(0xe9eeeb))
            .px(px(26.))
            .py_5();
        if !self.layout_error.is_empty() {
            canvas = canvas.child(
                div()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(0xfff5e9))
                    .text_color(rgb(0x883f1d))
                    .child(self.layout_error.clone()),
            );
        }
        if self.pages == 0 && self.layout_error.is_empty() {
            canvas = canvas.child(div().pt_12().child(label("紙面を組んでいます…")));
        }
        canvas = canvas.child(
            div()
                .w_full()
                .max_w(px(900.))
                .flex_none()
                .child(self.paper.clone()),
        );
        h_flex()
            .size_full()
            .relative()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .h_full()
                    .overflow_hidden()
                    .when(editing, |d| d.w(relative(0.45)).min_w(px(240.)))
                    .when(!editing, |d| {
                        d.absolute().left_0().top_0().w(px(1.)).opacity(0.)
                    })
                    .child(
                        Editor::new(&self.source)
                            .w_full()
                            .h(relative(1.))
                            .bordered(false)
                            .aria_label("Yumark")
                            .readonly(!self.conflicts.is_empty() || self.known.source.is_empty()),
                    ),
            )
            .child(canvas)
            .into_any_element()
    }
    fn approve(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(Review { source: draft, .. }) = &self.review else {
            return;
        };
        let code = text(draft, cx);
        let result = catalog::install(&self.config.profile, "アプリ", &code)
            .and_then(|path| Application::load(&self.config.profile, &path));
        match result {
            Ok(app) => {
                self.apps.push(app);
                self.switch(self.file.clone(), self.apps.len() - 1, w, cx);
            }
            Err(e) => self.status = format!("{e:#}"),
        }
    }
    fn workspace(&self, cx: &Cx) -> AnyElement {
        if let Some(form) = &self.market {
            return form.clone().into_any_element();
        }
        if let Some(form) = &self.submission {
            return form.clone().into_any_element();
        }
        if let Some((index, merge::Merge::Conflict { local, remote })) = self
            .conflicts
            .iter()
            .enumerate()
            .find(|(_, c)| matches!(c, merge::Merge::Conflict { .. }))
        {
            let mut prefix = String::new();
            let mut suffix = String::new();
            if let Some(merge::Merge::Clean(text)) = self.conflicts[..index].last() {
                let end = text.rsplit('\n').next().unwrap_or("");
                let start = end.char_indices().rev().nth(15).map(|v| v.0).unwrap_or(0);
                prefix.push_str(&end[start..]);
            }
            if let Some(merge::Merge::Clean(text)) = self.conflicts.get(index + 1) {
                suffix.extend(text.chars().take_while(|ch| *ch != '\n').take(16));
            }
            let mut compare = v_flex()
                .id("conflict")
                .size_full()
                .overflow_y_scroll()
                .p_6()
                .gap_3()
                .child("重なった編集を選択")
                .child(label("ほかの箇所は両方の変更を残します。"));
            for (side, value) in [(false, local), (true, remote)] {
                let value = if value.is_empty() {
                    "（削除）"
                } else {
                    value.as_str()
                };
                let snippet = gpui_kit::StyledText::new(format!("{prefix}{value}{suffix}"))
                    .with_highlights([(
                        prefix.len()..prefix.len() + value.len(),
                        gpui_kit::HighlightStyle {
                            background_color: Some(rgb(0xc9e5d7).into()),
                            color: Some(rgb(GREEN).into()),
                            ..Default::default()
                        },
                    )]);
                compare = compare
                    .child(
                        div()
                            .p_3()
                            .bg(rgb(0xf5f8f6))
                            .whitespace_normal()
                            .child(snippet),
                    )
                    .child(btn(
                        if side {
                            "remote-choice"
                        } else {
                            "local-choice"
                        },
                        if side {
                            "サーバー側を使う"
                        } else {
                            "手元の変更を使う"
                        },
                        true,
                        cx,
                        move |s, w, cx| s.resolve(side, w, cx),
                    ));
            }
            return compare.into_any_element();
        }
        if let Some(Review {
            source: proposed,
            diff,
            full,
            ..
        }) = &self.review
        {
            let body = if let Some(change) = diff.as_ref().filter(|_| !*full) {
                div()
                    .id("review-diff")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .bg(rgb(0xf8faf9))
                    .p_4()
                    .whitespace_normal()
                    .line_height(px(21.))
                    .child(change.preview())
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Editor::new(proposed)
                            .w_full()
                            .h(relative(1.))
                            .bordered(false)
                            .readonly(true),
                    )
                    .into_any_element()
            };
            return v_flex()
                .size_full()
                .child(
                    bar()
                        .child("変更案")
                        .when(diff.is_some(), |d| {
                            d.child(btn("patch", "差分", !*full, cx, |s, _, _| {
                                if let Some(r) = &mut s.review {
                                    r.full = false
                                }
                            }))
                            .child(btn(
                                "full",
                                "全文",
                                *full,
                                cx,
                                |s, _, _| {
                                    if let Some(r) = &mut s.review {
                                        r.full = true
                                    }
                                },
                            ))
                        })
                        .when(diff.is_none(), |d| d.child(label("別の版からの提案・全文")))
                        .child(div().flex_1())
                        .when(self.apps[self.active].origin.is_some(), |d| {
                            d.child(btn("pr", "Draft PR", false, cx, |s, w, cx| {
                                s.submit(true, w, cx)
                            }))
                        })
                        .child(btn(
                            "install",
                            "この端末で有効化",
                            true,
                            cx,
                            |s, w, cx| s.approve(w, cx),
                        ))
                        .child(btn("back", "戻る", false, cx, |s, _, _| s.review = None)),
                )
                .child(body)
                .into_any_element();
        }
        if self.file.is_empty() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .child("原稿を開く")
                .child(label("左の ＋ から文書やスライドを作成できます"))
                .into_any_element();
        }
        self.frame
            .screen
            .iter()
            .find(|n| matches!(n, Node::Workspace { .. }))
            .map(|n| self.node(n, cx))
            .unwrap_or_else(|| self.document(cx))
    }
    fn toolbar(&self, cx: &Cx) -> AnyElement {
        let saving = if !self.conflicts.is_empty() {
            "選択待ち"
        } else if self.exporting {
            "書き出し中"
        } else if !self.online {
            "再接続中"
        } else if self.dirty(cx) || self.unconfirmed.is_some() {
            "保存中"
        } else if self.known.source.is_empty() {
            "同期中"
        } else {
            "保存済み"
        };
        bar()
            .child(
                div()
                    .truncate()
                    .min_w_0()
                    .font_semibold()
                    .child(self.file.clone()),
            )
            .child(label(saving))
            .child(div().flex_1())
            .when(
                !self.file.is_empty()
                    && self.market.is_none()
                    && self.review.is_none()
                    && self.submission.is_none(),
                |d| {
                    d.child(btn("pdf", "PDF", false, cx, |s, w, cx| {
                        s.export("pdf", w, cx)
                    }))
                    .child(btn("tex", "TeX", false, cx, |s, w, cx| {
                        s.export("tex", w, cx)
                    }))
                    .child(div().w(px(1.)).h(px(16.)).bg(rgb(LINE)))
                },
            )
            .child(btn("source", "ソース", self.split, cx, |s, _, _| {
                s.split = !s.split
            }))
            .child(btn("local", "手元", !self.remote, cx, |s, _, _| {
                s.remote = false;
                s.invalidate()
            }))
            .child(btn("remote", "サーバー", self.remote, cx, |s, _, _| {
                s.remote = true;
                s.invalidate()
            }))
            .when(self.pages > 1, |d| {
                d.child(btn("prev", "‹", false, cx, |s, _, _| {
                    s.page = s.page.saturating_sub(1);
                    s.invalidate()
                }))
                .child(label(format!("{} / {}", self.page + 1, self.pages)))
                .child(btn("next", "›", false, cx, |s, _, _| {
                    s.page = (s.page + 1).min(s.pages - 1);
                    s.invalidate()
                }))
            })
            .into_any_element()
    }
    fn composer(&self, w: &mut Window, cx: &mut Cx) -> AnyElement {
        let typing = self.prompt.read(cx).focus_handle(cx).is_focused(w)
            || self.prompt.read(cx).text() != "";
        let open = self.chat_open || typing;
        use gpui_kit::base::motion::{Presence, Transition};
        let reveal = Presence::new("v3-chat-presence", open)
            .transition(Transition::new(Duration::from_millis(150)))
            .sample(w, cx);
        let mut d = v_flex()
            .id("composer")
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .bg(rgb(PAPER))
            .border_t_1()
            .border_color(rgb(LINE))
            .px_4()
            .on_hover(cx.listener(|s, over: &bool, _, cx| {
                s.chat_open = *over;
                cx.notify()
            }));
        if reveal.should_render() {
            d = d
                .h(px(BAR + (118. - BAR) * reveal.progress))
                .overflow_hidden()
                .child(
                    h_flex()
                        .h(px(44.))
                        .gap_2()
                        .child(btn("talk", "雑談", !self.make_app, cx, |s, _, _| {
                            s.make_app = false
                        }))
                        .child(btn("make", "アプリ", self.make_app, cx, |s, _, _| {
                            s.make_app = true
                        }))
                        .child(label(if self.make_app {
                            "選んだアプリの定義を添付"
                        } else {
                            "メッセージのみ"
                        })),
                )
                .child(
                    h_flex()
                        .h(px(74.))
                        .pb_2()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .rounded_md()
                                .border_1()
                                .border_color(rgb(LINE))
                                .overflow_hidden()
                                .on_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| {
                                    if event.keystroke.key == "enter"
                                        && (event.keystroke.modifiers.control
                                            || event.keystroke.modifiers.platform)
                                    {
                                        s.ask(w, cx)
                                    }
                                }))
                                .child(sizes::touch_textarea(&self.prompt, "チャット")),
                        )
                        .child(btn("send", "送信 ↑", true, cx, |s, w, cx| s.ask(w, cx))),
                );
        } else {
            d = d.child(
                h_flex()
                    .h(px(BAR))
                    .gap_3()
                    .text_color(rgb(MUTED))
                    .child(icon!("message-square"))
                    .child("チャット")
                    .child(div().flex_1())
                    .child(label("雑談・アプリ作成"))
                    .child(icon!("chevron-up")),
            );
        }
        d.into_any_element()
    }
}
impl Render for Desk {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        h_flex()
            .size_full()
            .text_color(rgb(INK))
            .text_size(px(14.))
            .bg(rgb(PAPER))
            .child(self.rail(cx))
            .child(
                v_flex()
                    .relative()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .child(self.toolbar(cx))
                    .when(!self.status.is_empty(), |d| {
                        d.child(
                            h_flex()
                                .w_full()
                                .px_3()
                                .py_1()
                                .bg(rgb(0xfff4dc))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .child(self.status.clone()),
                                )
                                .child(btn("clear-message", "×", false, cx, |s, _, _| {
                                    s.status.clear()
                                })),
                        )
                    })
                    .child(
                        div()
                            .min_h_0()
                            .flex_1()
                            .w_full()
                            .overflow_hidden()
                            .child(self.workspace(cx)),
                    )
                    .child(div().w_full().h(px(BAR)).flex_none())
                    .child(self.composer(w, cx)),
            )
            .child(self.inbox(cx))
    }
}
