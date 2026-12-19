use super::*;
use gpui_kit::base::InteractiveElementExt as _;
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
const BAR: f32 = 48.;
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
            .w(px(222.))
            .h_full()
            .flex_none()
            .bg(rgb(0xf6f8f7))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(
                bar()
                    .child(div().font_semibold().child(if self.file == DIALOGUE {
                        "対話".to_string()
                    } else {
                        self.apps[self.active].name.clone()
                    }))
                    .child(div().flex_1())
                    .child(symbol(
                        "new",
                        "文書・スライドを作成",
                        icon!("plus"),
                        self.new_open,
                        cx,
                        |s, _, _| s.new_open = !s.new_open,
                    )),
            )
            .child(label("ワークスペース").px_4().py_3())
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
                    move |s, w, cx| s.select_app(i, w, cx),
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
        let mut tabs = h_flex()
            .h(px(BAR))
            .px_2()
            .justify_between()
            .flex_none()
            .child(symbol(
                "dialogue",
                "対話",
                icon!("message-square"),
                self.file == DIALOGUE,
                cx,
                |s, w, cx| s.switch(DIALOGUE.into(), 0, w, cx),
            ));
        for (i, icon) in [
            icon!("file-pen-line"),
            icon!("v3-reading"),
            icon!("book-open"),
            icon!("v3-research"),
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.child(symbol(
                &format!("tool-{i}"),
                &self.apps[i].name,
                icon,
                self.file != DIALOGUE && self.active == i,
                cx,
                move |s, w, cx| s.select_app(i, w, cx),
            ));
        }
        pane.when(self.apps[self.active].origin.is_some(), |d| {
            d.child(btn("issue", "＋ Issue", false, cx, |s, w, cx| {
                s.submit(false, w, cx)
            }))
        })
        .child(line())
        .child(tabs.child(symbol(
            "apps",
            "アプリ一覧・GitHub から追加",
            icon!("panels-top-left"),
            self.apps_open || self.active >= 4,
            cx,
            |s, _, _| s.apps_open = !s.apps_open,
        )))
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
                        .h(px(if self.active == 0 { 145. } else { 84. }))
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
        let mut section = "TODO";
        for (key, title, pic) in [
            ("todo", "TODO", icon!("v3-todo")),
            ("materials", "材料", icon!("folder")),
        ]
        .into_iter()
        .filter(|(key, ..)| self.file != DIALOGUE || *key == "todo")
        .chain(self.frame.screen.iter().filter_map(|n| {
            if let Node::Inbox { id, title, .. } = n {
                let pic = match id.as_str() {
                    "chapters" => icon!("layout-list"),
                    "inquiry" => icon!("v3-research"),
                    "passage" => icon!("v3-reading"),
                    "cards" | "evidence" => icon!("library"),
                    "relations" => icon!("git-branch"),
                    "review" => icon!("file-diff"),
                    _ => icon!("file-pen-line"),
                };
                Some((id.as_str(), title.as_str(), pic))
            } else {
                None
            }
        })) {
            let name = key.to_owned();
            if self.inbox == name {
                section = title
            }
            tabs = tabs.child(symbol(
                &format!("inbox-{name}"),
                title,
                pic,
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
        if self.inbox == "materials" {
            content = Some(self.materials.clone().into_any_element())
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
                    .child(label(section)),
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
            .child(content.unwrap_or_else(|| self.tasks(cx)))
            .when(
                !self.special()
                    && self.file != DIALOGUE
                    && !self.file.is_empty()
                    && matches!(self.active, 1..=3)
                    && self.sheet.0 <= self.sheet.1,
                |d| {
                    let request = ["", "解説を生成", "本を生成", "研究ノートを生成"][self.active];
                    d.child(h_flex().p_2().child(btn(
                        "generate",
                        request,
                        true,
                        cx,
                        move |s, w, cx| {
                            if w.has_marked_text(cx) {
                                return;
                            }
                            if s.prompt.read(cx).text() == "" {
                                s.prompt.update(cx, |e, cx| e.set_value(request, w, cx));
                                s.ask(w, cx)
                            } else {
                                s.chatting = true;
                            }
                        },
                    )))
                },
            )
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
        if let Some(base) = self.review.as_ref().and_then(|r| r.manuscript.as_ref()) {
            let old = text(&self.source, cx);
            if self.busy()
                || self.dirty(cx)
                || w.has_marked_text(cx)
                || self.known.source != *base
                || stamp(&old) != *base
            {
                self.status = "原稿が更新されました。変更案は会話に残っています".into();
                return;
            }
            self.review = None;
            self.chatting = false;
            self.chat_open = false;
            self.source.update(cx, |s, cx| {
                s.focus(w, cx);
                s.replace_range_atomically(0..old.len(), &code, w, cx);
            });
            return;
        }
        let result = catalog::install(&self.config.profile, "アプリ", &code)
            .and_then(|path| Application::load(&self.config.profile, &path));
        match result {
            Ok(app) => {
                self.apps.push(app);
                self.select_app(self.apps.len() - 1, w, cx);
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
            manuscript,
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
                        .when(
                            manuscript.is_none() && self.apps[self.active].origin.is_some(),
                            |d| {
                                d.child(btn("pr", "Draft PR", false, cx, |s, w, cx| {
                                    s.submit(true, w, cx)
                                }))
                            },
                        )
                        .when(
                            manuscript.is_none()
                                || diff.is_some()
                                    && manuscript.as_ref() == Some(&self.known.source),
                            |d| {
                                d.child(btn(
                                    "install",
                                    if manuscript.is_some() {
                                        "原稿に反映"
                                    } else {
                                        "この端末で有効化"
                                    },
                                    true,
                                    cx,
                                    |s, w, cx| s.approve(w, cx),
                                ))
                            },
                        )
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

    fn tasks(&self, cx: &Cx) -> AnyElement {
        let mut list = v_flex()
            .id("todo")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .gap_3();
        let mut any = false;
        for turn in self.chat.iter().rev().filter(|t| {
            !t.tasks.is_empty()
                || matches!(
                    t.phase,
                    fuzukue_v3::Phase::Proposed | fuzukue_v3::Phase::Failed
                )
        }) {
            any = true;
            list = list.child(
                div()
                    .text_size(px(14.))
                    .font_semibold()
                    .whitespace_normal()
                    .child(turn.message.clone()),
            );
            for task in &turn.tasks {
                list = list.child(
                    h_flex()
                        .items_start()
                        .gap_2()
                        .text_color(rgb(if task.report.is_some() { GREEN } else { MUTED }))
                        .child(if task.report.is_some() {
                            icon!("check")
                        } else {
                            icon!("minus")
                        })
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(px(13.))
                                .child(task.task.clone()),
                        ),
                )
            }
            if turn.phase == fuzukue_v3::Phase::Proposed {
                let id = turn.id.clone();
                list = list.child(btn(
                    &format!("task-{id}"),
                    if turn.document_edit {
                        "原稿の変更案"
                    } else {
                        "アプリの変更案"
                    },
                    true,
                    cx,
                    move |s, w, cx| s.show_proposal(id.clone(), w, cx),
                ));
            } else if turn.phase == fuzukue_v3::Phase::Failed {
                list = list.child(label(turn.reply.clone()).whitespace_normal());
            }
            list = list.child(line());
        }
        if !any {
            list = list
                .child(
                    h_flex()
                        .gap_2()
                        .text_color(rgb(MUTED))
                        .child(icon!("v3-todo"))
                        .child("進行中の作業はありません"),
                )
                .child(
                    label("対話から依頼した作業の進捗と変更案がここに並びます。")
                        .whitespace_normal(),
                );
        }
        list.into_any_element()
    }
    fn special(&self) -> bool {
        self.settings
            || self.review.is_some()
            || self.market.is_some()
            || self.submission.is_some()
            || !self.conflicts.is_empty()
    }
    fn dialogue(&self) -> bool {
        self.file == DIALOGUE || self.chatting
    }
    fn close_chat(&mut self, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) {
            return;
        }
        w.blur(cx);
        self.chatting = false;
        self.chat_open = false;
        if self.file == DIALOGUE {
            self.select_app(self.last_app, w, cx)
        }
        cx.notify()
    }
    fn toolbar(&self, cx: &Cx) -> AnyElement {
        if self.settings {
            return bar()
                .child("設定")
                .child(div().flex_1())
                .child(btn("back-settings", "閉じる", false, cx, |s, _, _| {
                    s.settings = false
                }))
                .into_any_element();
        }
        let dialogue = self.dialogue() && !self.special();
        let saving = if !self.conflicts.is_empty() {
            "選択待ち"
        } else if self.exporting {
            "書き出し中"
        } else if !self.online {
            "再接続中"
        } else if self.known.source.is_empty() {
            "同期中"
        } else {
            ""
        };
        bar()
            .when(dialogue, |d| d.child(icon!("message-square")).child("対話"))
            .when(self.file != DIALOGUE, |d| {
                d.child(
                    div()
                        .truncate()
                        .min_w_0()
                        .font_semibold()
                        .child(self.file.clone()),
                )
            })
            .child(label(saving))
            .child(div().flex_1())
            .when(dialogue, |d| {
                d.child(label(if self.demo { "デモ" } else { "Codex" }))
                    .when(self.file != DIALOGUE || !self.files.is_empty(), |d| {
                        d.child(btn("exit-chat", "原稿に戻る", true, cx, |s, w, cx| {
                            s.close_chat(w, cx)
                        }))
                    })
            })
            .when(!dialogue && !self.file.is_empty() && !self.special(), |d| {
                d.when(self.pages > 1, |d| {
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
                .child(symbol(
                    "source",
                    "原稿のコード",
                    icon!("v3-code"),
                    self.split,
                    cx,
                    |s, _, _| s.split = !s.split,
                ))
                .child(div().w(px(1.)).h(px(16.)).bg(rgb(LINE)))
                .child(btn("pdf", "PDF", false, cx, |s, w, cx| {
                    s.export("pdf", w, cx)
                }))
                .child(btn("tex", "TeX", false, cx, |s, w, cx| {
                    s.export("tex", w, cx)
                }))
            })
            .into_any_element()
    }
    fn composer(&self, w: &mut Window, cx: &mut Cx) -> AnyElement {
        let open = self.chat_open || self.dialogue();
        use gpui_kit::base::motion::{Presence, Transition};
        let reveal = Presence::new("v3-chat-presence", open)
            .transition(Transition::new(Duration::from_millis(140)))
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
        if reveal.should_render() || self.dialogue() {
            let height = if self.dialogue() {
                110.
            } else {
                BAR + (110. - BAR) * reveal.progress
            };
            let count = self.materials.read(cx).count();
            d = d
                .h(px(height))
                .overflow_hidden()
                .pt_2()
                .child(
                    h_flex()
                        .h(px(72.))
                        .flex_none()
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
                                .child(sizes::touch_textarea(&self.prompt, "メッセージを入力")),
                        )
                        .child(btn("send", "送信 ↑", true, cx, |s, w, cx| s.ask(w, cx))),
                )
                .child(
                    h_flex()
                        .h(px(26.))
                        .gap_2()
                        .when(count > 0, |d| {
                            d.child(btn(
                                "unpin",
                                format!("材料 {count} 件 ×"),
                                false,
                                cx,
                                |s, _, cx| s.materials.update(cx, |m, cx| m.clear(cx)),
                            ))
                        })
                        .child(div().flex_1())
                        .child(label("Ctrl + Enter")),
                );
        } else {
            d = d
                .on_click(cx.listener(|s, _, w, cx| {
                    s.chatting = true;
                    w.focus(&s.prompt.read(cx).focus_handle(cx), cx);
                    cx.notify()
                }))
                .child(
                    h_flex()
                        .h(px(BAR))
                        .gap_3()
                        .text_color(rgb(MUTED))
                        .child(icon!("message-square"))
                        .child("対話")
                        .child(div().flex_1())
                        .child(icon!("chevron-up")),
                );
        }
        d.into_any_element()
    }
    fn title(&self, w: &mut Window, cx: &mut Cx) -> AnyElement {
        use gpui_kit::{assets::IconName, MouseButton, WindowControlArea as Area};
        let drag = w.use_keyed_state("v3-title-drag", cx, |_, _| std::cell::Cell::new(false));
        let title = if self.file == DIALOGUE {
            "対話".to_owned()
        } else {
            self.apps[self.active].name.clone()
        };
        let bar = h_flex()
            .h(px(40.))
            .flex_none()
            .px_2()
            .border_b_1()
            .border_color(rgb(LINE))
            .bg(rgb(0xf6f8f7))
            .when(cfg!(target_os = "macos"), |d| d.pl(px(82.)))
            .child(
                h_flex()
                    .h_full()
                    .flex_1()
                    .id("v3-title")
                    .gap_2()
                    .px_2()
                    .window_control_area(Area::Drag)
                    .on_double_click(|_, w, _| {
                        if !cfg!(target_os = "windows") {
                            w.zoom_window()
                        }
                    })
                    .on_mouse_down(MouseButton::Left, {
                        let drag = drag.clone();
                        move |_, _, cx| drag.read(cx).set(true)
                    })
                    .on_mouse_move(move |ev, w, cx| {
                        if drag.read(cx).replace(false)
                            && ev.pressed_button == Some(MouseButton::Left)
                            && !cfg!(target_os = "windows")
                        {
                            w.start_window_move()
                        }
                    })
                    .child(
                        h_flex()
                            .size(px(24.))
                            .justify_center()
                            .rounded_md()
                            .bg(rgb(GREEN))
                            .text_color(rgb(PAPER))
                            .child(icon!("book-open")),
                    )
                    .child(div().font_semibold().child("fuzukue"))
                    .child(label(" / "))
                    .child(label(title)),
            )
            .child(symbol(
                "settings",
                "設定・共通の記憶",
                icon!("settings"),
                self.settings,
                cx,
                |s, w, cx| {
                    s.settings = !s.settings;
                    w.blur(cx)
                },
            ));
        if cfg!(target_os = "macos") {
            return bar.into_any_element();
        }
        let controls = w.window_controls();
        let wrap = |area, icon| {
            div()
                .when(cfg!(target_os = "windows"), |d| d.window_control_area(area))
                .child(icon)
        };
        bar.when(controls.minimize, |d| {
            d.child(wrap(
                Area::Min,
                symbol(
                    "min",
                    "最小化",
                    Icon::new(IconName::WindowMinimize),
                    false,
                    cx,
                    |_, w, _| w.minimize_window(),
                ),
            ))
        })
        .when(controls.maximize, |d| {
            d.child(wrap(
                Area::Max,
                symbol(
                    "max",
                    if w.is_maximized() {
                        "元に戻す"
                    } else {
                        "最大化"
                    },
                    Icon::new(if w.is_maximized() {
                        IconName::WindowRestore
                    } else {
                        IconName::WindowMaximize
                    }),
                    false,
                    cx,
                    |_, w, _| w.zoom_window(),
                ),
            ))
        })
        .child(wrap(
            Area::Close,
            symbol(
                "close",
                "閉じる",
                Icon::new(IconName::WindowClose),
                false,
                cx,
                |s, w, cx| {
                    if s.can_close(cx) {
                        w.remove_window()
                    }
                },
            ),
        ))
        .into_any_element()
    }
}
fn symbol(
    id: &str,
    title: &str,
    icon: Icon,
    active: bool,
    cx: &Cx,
    f: impl Fn(&mut Desk, &mut Window, &mut Cx) + 'static,
) -> AnyElement {
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    div()
        .flex_none()
        .rounded_md()
        .when(active, |d| d.bg(rgb(SOFT)))
        .child(
            Button::new(id.to_owned())
                .ghost()
                .size(px(33.))
                .icon(
                    icon.with_size(px(18.))
                        .text_color(rgb(if active { GREEN } else { MUTED })),
                )
                .tooltip(title.to_owned())
                .accessibility_label(title.to_owned())
                .on_click(cx.listener(move |s, _, w, cx| {
                    f(s, w, cx);
                    cx.notify()
                })),
        )
        .into_any_element()
}
impl Render for Desk {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        if self.prompt.read(cx).focus_handle(cx).is_focused(w) && !self.special() {
            self.chatting = true
        }
        let content = if self.settings {
            let mut panel = v_flex()
                .size_full()
                .p_5()
                .gap_3()
                .child(
                    h_flex()
                        .gap_2()
                        .child(icon!("server"))
                        .child(label(self.config.addr.to_string()))
                        .child(btn("github", &self.github, false, cx, |s, _, cx| {
                            s.github(cx)
                        })),
                )
                .child(line())
                .child(
                    div()
                        .font_semibold()
                        .child(format!("共通の{}", self.memory_status)),
                );
            if let Some((_, recall)) = &self.recall {
                panel = panel.child(recall.clone())
            }
            panel.into_any_element()
        } else if self.dialogue() && !self.special() {
            conversation::conversation(&self.chat, self.demo, Self::show_proposal, cx)
        } else {
            self.workspace(cx)
        };
        let center = v_flex()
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
                v_flex()
                    .min_h_0()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(content),
            )
            .when(!self.special() && !self.file.is_empty(), |d| {
                d.child(
                    div()
                        .w_full()
                        .h(px(if self.dialogue() { 110. } else { BAR }))
                        .flex_none(),
                )
                .child(self.composer(w, cx))
            });
        v_flex()
            .id("v3-desk")
            .size_full()
            .text_color(rgb(INK))
            .text_size(px(14.))
            .bg(rgb(PAPER))
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, w, cx| {
                if ev.keystroke.key == "escape" && s.dialogue() && !s.special() {
                    s.close_chat(w, cx)
                }
            }))
            .child(self.title(w, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.rail(cx))
                    .child(center)
                    .child(self.inbox(cx)),
            )
    }
}
