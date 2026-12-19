//! The thread of the selected document. Turns arrive in chronological order.
mod diagram;
#[cfg(all(test, target_os = "linux", feature = "headless-shot"))]
mod headless;
mod markup;

use fuzukue_v3::{Phase, Turn, Worker};
use gpui_kit::{
    base::{ElementExt as _, StyledExt as _, TextSelectionScopeId},
    component::{
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        h_flex, v_flex, Icon, Sizable as _,
    },
    div,
    prelude::*,
    px, rgb, AnyElement, App, ClipboardItem, Context, Div, RenderOnce, SharedString, Stateful,
    Window,
};

const INK: u32 = 0x203138;
const MUTED: u32 = 0x657876;
const GREEN: u32 = 0x126759;
const SOFT: u32 = 0xe5f3ee;
const RULE: u32 = 0xe1e8e5;

// Keep a single selection across messages without borrowing the host Desk
// while its render method is running. The identity survives chat polling.
#[derive(IntoElement)]
struct Transcript(Stateful<Div>, String);

impl RenderOnce for Transcript {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scope = *window
            .use_keyed_state(format!("v3-history-selection-{}", self.1), cx, |_, _| {
                TextSelectionScopeId::new()
            })
            .read(cx);
        self.0.text_selection_region(scope)
    }
}

pub fn conversation<T: 'static>(
    key: &str,
    turns: &[Turn],
    demo: bool,
    writing: bool,
    proposal: fn(&mut T, String, &mut Window, &mut Context<T>),
    cx: &mut Context<T>,
) -> AnyElement {
    let mut history = v_flex()
        .id(format!("v3-conversation-{key}"))
        .w_full()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(16.))
        .text_color(rgb(INK))
        .text_size(px(14.))
        .line_height(px(22.));
    if turns.is_empty() {
        return history.child(empty(key, demo, writing)).into_any_element();
    }

    for (index, turn) in turns.iter().rev().enumerate() {
        let reply = SharedString::from(turn.reply.clone());
        let mut entry = v_flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .py(px(16.))
            .gap(px(10.))
            .when(index > 0, |v| v.border_t_1().border_color(rgb(RULE)))
            .child(
                div()
                    .id(format!("v3-question-{}", turn.id))
                    .min_w_0()
                    .ml(px(18.))
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(10.))
                    .bg(rgb(SOFT))
                    .whitespace_normal()
                    .child(markup::message(
                        format!("v3-user-{}", turn.id),
                        turn.message.clone(),
                        true,
                    )),
            )
            .child(header(turn, demo, reply.clone()));

        if !reply.is_empty() {
            entry = entry.child(div().id(format!("v3-answer-{}", turn.id)).min_w_0().child(
                markup::message(format!("v3-reply-{}", turn.id), reply, false),
            ));
        }
        if turn.phase == Phase::Proposed {
            let id = turn.id.clone();
            let style = ButtonCustomVariant::new(cx)
                .color(rgb(GREEN).into())
                .foreground(rgb(GREEN).into())
                .hover(rgb(SOFT).into())
                .active(rgb(RULE).into());
            entry = entry
                .child(
                    div()
                        .whitespace_normal()
                        .text_color(rgb(MUTED))
                        .text_size(px(13.))
                        .child(if turn.document_edit {
                            "差分を確認して、原稿に反映するか選べます。"
                        } else {
                            "内容を確認して、この端末で使うか選べます。"
                        }),
                )
                .child(
                    Button::new(format!("v3-proposal-{id}"))
                        .custom(style)
                        .w_full()
                        .h(px(38.))
                        .icon(
                            Icon::default()
                                .data(include_bytes!("../../assets/icons/file-diff.svg")),
                        )
                        .label("変更案を見る")
                        .accessibility_label("変更案を見る")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            proposal(this, id.clone(), window, cx);
                        })),
                );
        }
        if !turn.tasks.is_empty() {
            entry = entry.child(
                v_flex()
                    .gap(px(10.))
                    .border_l_1()
                    .border_color(rgb(RULE))
                    .pl(px(12.))
                    .children(turn.tasks.iter().enumerate().map(|(n, worker)| {
                        task(format!("v3-worker-{n}-{}", turn.id), worker, turn.phase)
                    })),
            );
        }
        history = history.child(entry);
    }
    Transcript(history, key.to_owned()).into_any_element()
}

fn empty(key: &str, demo: bool, writing: bool) -> Div {
    let (title, prompt) = if fuzukue_v3::is_dialogue(key) {
        ("新しい対話", "予定の整理、メールの下書き、雑談、アプリ作り。\n左上の ＋ から話題ごとにスレッドを分けられます。")
    } else if writing {
        ("原稿について話す", "論調の相談や資料を使った推敲、執筆アプリの改善、雑談も。\n繰り返し使う文体や用語は［執筆方針］に残せます。")
    } else {
        ("原稿について話す", "開いている原稿や選んだ材料について相談できます。\n変更案は差分を確認してから反映できます。")
    };
    v_flex()
        .w_full()
        .flex_1()
        .justify_center()
        .items_center()
        .py(px(24.))
        .gap(px(10.))
        .text_center()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(44.))
                .rounded_full()
                .bg(rgb(SOFT))
                .child(
                    Icon::default()
                        .data(include_bytes!("../../assets/icons/message-square.svg"))
                        .with_size(px(21.))
                        .text_color(rgb(GREEN)),
                ),
        )
        .child(div().font_semibold().child(title))
        .child(
            div()
                .text_size(px(13.))
                .text_color(rgb(MUTED))
                .whitespace_normal()
                .child(prompt),
        )
        .when(demo, |d| {
            d.child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(
                if fuzukue_v3::is_dialogue(key) {
                    "デモ例　予定を整理 ／ メールの下書き ／ 読書記録アプリを作って"
                } else {
                    if writing {
                        "デモ例　執筆方針を確認 ／ 「旧表記」を「新表記」に置換"
                    } else {
                        "デモ例　「旧表記」を「新表記」に置換"
                    }
                },
            ))
        })
}

fn header(turn: &Turn, demo: bool, reply: SharedString) -> Div {
    let status = match turn.phase {
        Phase::Planning => "依頼を確認中".into(),
        Phase::Running if turn.tasks.is_empty() => "返答を準備中".into(),
        Phase::Running => {
            let finished = turn.tasks.iter().filter(|t| t.report.is_some()).count();
            format!("作業中  {finished} / {}", turn.tasks.len())
        }
        Phase::Synthesizing => "結果を整理中".into(),
        Phase::Done => String::new(),
        Phase::Proposed => "提案あり".into(),
        Phase::Failed => "処理に失敗".into(),
    };
    h_flex()
        .w_full()
        .gap(px(6.))
        .text_size(px(13.))
        .line_height(px(18.))
        .child(div().font_semibold().text_color(rgb(GREEN)).child(if demo {
            "デモ"
        } else {
            "fuzukue"
        }))
        .when(!turn.model.is_empty(), |row| {
            row.child(
                div()
                    .truncate()
                    .min_w_0()
                    .text_color(rgb(MUTED))
                    .child(turn.model.clone()),
            )
        })
        .child(div().flex_1())
        .child(
            div()
                .text_color(rgb(if turn.phase.active() { GREEN } else { MUTED }))
                .child(status),
        )
        .when(!reply.is_empty(), |row| {
            row.child(
                Button::new(format!("copy-v3-reply-{}", turn.id))
                    .icon(Icon::default().data(include_bytes!("../../assets/icons/copy.svg")))
                    .tooltip("返答をコピー")
                    .accessibility_label("返答をコピー")
                    .small()
                    .ghost()
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(reply.to_string()))
                    }),
            )
        })
}

fn task(id: String, worker: &Worker, phase: Phase) -> Div {
    let (status, color) = if worker.report.is_some() {
        ("完了", GREEN)
    } else if phase == Phase::Failed {
        ("中断", MUTED)
    } else if worker.started {
        ("作業中", GREEN)
    } else {
        ("待機中", MUTED)
    };
    v_flex()
        .min_w_0()
        .gap(px(3.))
        .line_height(px(20.))
        .child(
            h_flex()
                .items_start()
                .gap(px(8.))
                .child(
                    div().flex_1().min_w_0().whitespace_normal().child(
                        gpui_kit::base::text::TextView::plain(
                            format!("{id}-name"),
                            worker.task.clone(),
                        )
                        .min_w_0(),
                    ),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(color))
                        .text_size(px(12.))
                        .child(status),
                ),
        )
        .when_some(worker.report.as_ref(), |v, text| {
            v.child(
                div()
                    .text_size(px(13.))
                    .text_color(rgb(MUTED))
                    .whitespace_normal()
                    .child(markup::message(format!("{id}-report"), text.clone(), false)),
            )
        })
}
