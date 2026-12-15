use fuzukue_i18n::{FluentArgs, Locale};
use gpui_kit::{
    base::SelectableText,
    component::{
        button::ButtonVariants as _, h_flex, notification::Notification, v_flex, Icon,
        WindowExt as _,
    },
    div,
    prelude::*,
    AnyElement, ClipboardItem, Hsla,
};
use serde_json::Value;

use crate::sizes::touch_button;

struct CopiedMarkdown;

fn markdown_clipboard(source: &str) -> ClipboardItem {
    ClipboardItem::new_string(source.to_owned())
}

pub(super) fn source(
    index: usize,
    thread: &str,
    cursor: u64,
    text: String,
    locale: Locale,
) -> impl IntoElement {
    let label = locale.text("chat-copy-markdown");
    // Row indices are recycled when paging or switching tabs. Keep the
    // selection tied to the actual event and outside the file controls.
    let run = SelectableText::verbatim(format!("source-{thread}-{cursor}"), text.clone())
        .document_order(cursor);
    v_flex()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .id(format!("conversation-user-{index}"))
                .min_w_0()
                .cursor_text()
                .child(run),
        )
        .child(
            h_flex().justify_end().child(
                touch_button(format!("copy-user-{index}"))
                    .icon(Icon::default().data(include_bytes!("../../assets/icons/copy.svg")))
                    .label(label)
                    .accessibility_label(label)
                    .ghost()
                    .on_click(move |_, window, cx| {
                        cx.write_to_clipboard(markdown_clipboard(&text));
                        window.push_notification(
                            Notification::success(locale.text("chat-markdown-copied"))
                                .id::<CopiedMarkdown>(),
                            cx,
                        );
                    }),
            ),
        )
}

fn count(locale: Locale, key: &str, n: usize) -> String {
    let mut args = FluentArgs::new();
    args.set("count", n.to_string());
    locale.format(key, &args)
}

pub(super) fn queue(work: &Value, locale: Locale, muted: Hsla) -> Option<AnyElement> {
    let pending = work["chat_followups"]
        .as_array()
        .filter(|items| !items.is_empty())?;
    // Keep the composer reachable even when many follow-ups are waiting.
    let previews = pending.iter().take(2).map(|item| {
        let text = item["preview"]
            .as_str()
            .unwrap_or_default()
            .replace(['\r', '\n'], " ");
        let files = item["files"].as_u64().unwrap_or_default() as usize;
        h_flex()
            .min_w_0()
            .gap_2()
            .child(div().min_w_0().flex_1().truncate().child(text))
            .when(files > 0, |row| {
                row.child(count(locale, "chat-queued-files", files))
            })
    });
    Some(
        h_flex()
            .id("chat-followups")
            .w_full()
            .gap_2()
            .text_sm()
            .text_color(muted)
            .child(count(locale, "chat-wait-queued-count", pending.len()))
            .child(v_flex().flex_1().min_w_0().children(previews))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ComposerAction, Event, EventBody, Post, Request, Transcript};
    use gpui_kit::{
        base::TextSelection, point, px, AppContext as _, Context, MouseButton, MouseDownEvent,
        MouseMoveEvent, MouseUpEvent, PlatformInput, Render, Window, WindowOptions,
    };

    const MARKDOWN: &str = "  **日本語**  \n\n```rust\n    let x = 1;  \n```\n";

    fn start() -> Transcript {
        let mut chat = Transcript::default();
        chat.apply(Event {
            cursor: 7,
            body: EventBody::UserMessage {
                client_request_id: "first".into(),
                text: MARKDOWN.into(),
                attachments: vec![fuzukue_server_protocol::Attachment {
                    id: "file".into(),
                    thread_id: "notes".into(),
                    name: "notes.txt".into(),
                    media_type: "text/plain".into(),
                    size: 1,
                    uploaded_at: 0,
                }],
                regenerates: None,
                steering: None,
            },
        });
        chat
    }

    #[test]
    fn chat_followup_typing_and_clearing_switch_one_button() {
        use ComposerAction::{Answer, Send, Sending, Stop};
        let active = |text: &str, files: &[bool], sending| {
            ComposerAction::resolve(text, files.iter().copied(), true, false, sending)
        };
        assert_eq!(active("", &[], false), Stop);
        assert_eq!(active("  日本語\n", &[], false), Send { ready: true });
        assert_eq!(active("\t  \n　", &[], false), Stop);
        assert!(!Stop.can_submit());
        assert_eq!(active("追記", &[], true), Sending);
        assert_eq!(active("", &[], true), Sending);
        assert!(!Sending.can_submit());
        assert_eq!(active("", &[], false), Stop);
        let idle = ComposerAction::resolve("", [].into_iter(), false, false, false);
        assert_eq!(idle, Send { ready: false });
        assert!(!idle.can_submit());
        let answer = ComposerAction::resolve("はい", [].into_iter(), true, true, false);
        assert_eq!(answer, Answer { ready: true });
        assert!(answer.can_submit());
    }

    #[test]
    fn chat_followup_attachment_only_keeps_send_while_blocked() {
        use ComposerAction::{Answer, Send, Stop};
        let files = |text: &str, ready: &[bool]| {
            ComposerAction::resolve(text, ready.iter().copied(), true, false, false)
        };
        assert_eq!(files("", &[false]), Send { ready: false });
        assert!(!files("追記", &[true, false]).can_submit());
        assert_eq!(files("　", &[true]), Send { ready: true });
        assert_eq!(files("", &[]), Stop);
        assert_eq!(
            ComposerAction::resolve("", [true].into_iter(), true, true, false),
            Answer { ready: false }
        );
        let post = Post::prepare(None, String::new(), vec!["notes".into()]);
        assert!(matches!(post.request("thread"), Request::PostMessage {
            text, attachment_ids, queue_if_busy: true, ..
        } if text.is_empty() && attachment_ids == ["notes"]));
    }

    #[test]
    fn chat_followup_active_send_retry_and_turn_scoped_stop() {
        let mut chat = start();
        assert!(chat.thinking_since().is_some() && chat.accepts_input());
        chat.apply(Event {
            cursor: 8,
            body: EventBody::ReplyDelta {
                text: "Part".into(),
                document_edit: None,
            },
        });
        assert!(chat.thinking_since().is_none() && chat.accepts_input());
        let post = Post::prepare(None, MARKDOWN.into(), vec!["a".into()]);
        assert!(matches!(post.request("notes"), Request::PostMessage {
            thread_id, text, queue_if_busy: true, ..
        } if thread_id == "notes" && text == MARKDOWN));
        let retry = Post::prepare(Some(&post), MARKDOWN.into(), vec!["a".into()]);
        assert_eq!(retry.id, post.id);
        assert_ne!(
            Post::prepare(Some(&post), MARKDOWN.into(), vec![]).id,
            post.id
        );
        let stop = chat.stop_request("notes");
        chat.apply(Event {
            cursor: 9,
            body: EventBody::Approval {
                prompt_id: "permission".into(),
                text: "Proceed?".into(),
            },
        });
        assert!(!chat.accepts_input() && chat.stop_request("notes").is_some());
        chat.apply(Event {
            cursor: 10,
            body: EventBody::TurnFinished {
                outcome: "cancelled".into(),
            },
        });
        assert!(chat.accepts_input() && chat.stop_request("notes").is_none());
        assert!(
            matches!(stop, Some(Request::Cancel { thread_id, expected_cursor: Some(7) }) if thread_id == "notes")
        );
    }

    struct SourceView;

    impl Render for SourceView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().id("history").focusable().w(px(440.)).child(source(
                0,
                "notes",
                7,
                MARKDOWN.into(),
                Locale::JAPANESE,
            ))
        }
    }

    #[test]
    fn chat_followup_user_selection_and_copy_keep_exact_markdown() {
        let chat = start();
        assert_eq!(
            markdown_clipboard(&chat.lines[0].text).text().as_deref(),
            Some(MARKDOWN)
        );
        crate::test_app::headless()
            .with_assets(gpui_kit::assets::Assets)
            .run(|cx| {
                gpui_kit::init(cx);
                let (handle, _view) = gpui_kit::open_window(
                    WindowOptions {
                        show: false,
                        ..Default::default()
                    },
                    cx,
                    |_, cx| cx.new(|_| SourceView),
                )
                .unwrap();
                cx.update_window(handle.into(), |_, window, cx| {
                    window.draw(cx).clear(cx);
                    window.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            position: point(px(1.), px(8.)),
                            button: MouseButton::Left,
                            click_count: 1,
                            ..Default::default()
                        }),
                        cx,
                    );
                    let end = point(px(260.), px(8.));
                    window.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position: end,
                            pressed_button: Some(MouseButton::Left),
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            position: end,
                            button: MouseButton::Left,
                            click_count: 1,
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.draw(cx).clear(cx);
                    let range = TextSelection::clipboard_text(window, cx);
                    assert_eq!(range.trim_end_matches('\n'), "  **日本語**  ");
                    assert_eq!(range, TextSelection::selected_text(window, cx));
                })
                .unwrap();
                cx.spawn(async move |cx| {
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });
    }
}
