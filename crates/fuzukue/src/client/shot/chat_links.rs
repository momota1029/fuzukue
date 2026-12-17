//! Exercise conversation_row and its production handler. Only the desktop
//! launcher is a fixture, supplied by shot.sh in an isolated PATH.
use std::{fs, time::Duration};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{Event, EventBody, Thread};
use gpui_kit::{
    base::TextSelection, point, px, AppContext as _, AsyncApp, ListAlignment, ListState,
    MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, TouchEvent, TouchId, TouchPhase,
};

use super::{sidebar_resize::mouse_drag, Runner};
use crate::transcript::{Line, Role, Transcript};

const HTTP: &str = "http://example.invalid/notes";
const HTTPS: &str = "https://example.invalid/a%20b?x=1&y=2#section";
const LONG: &str = "https://example.invalid/reports/observations/weekly-summary/review-2026/charts/temperatures?day=1&unit=celsius";

impl Runner {
    pub(super) async fn verify_chat_links(&self, cx: &mut AsyncApp) -> Result<()> {
        let log = std::env::var("FUZUKUE_SHOT_BROWSER_LOG").context("Missing isolated browser")?;
        fs::write(&log, "")?;
        let root = std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?;
        let path = fuzukue_view::encode_file_path(&root);
        self.wait(cx, "initial tabs", |view| !view.tab_busy && !view.fetching)
            .await?;
        self.update(cx, |view, window, cx| {
            view.load_threads(Some("Chat links".into()), window, cx);
        })?;
        self.wait(cx, "new chat", |v| v.transcript.is_some() && !v.tab_busy)
            .await?;

        self.resize_scenario(cx, 1280., 860.).await?;
        let question = format!("[観測API記録][notes] を確認したい\n\n[notes]: {HTTP}");
        let answer = format!("{LONG}。こちらが今週の記録だよ。");
        self.chat_exchange(cx, &question, &answer, false)?;
        // Wait until the second delta has reflowed the first, partial URL.
        self.wait_multiline_reply(cx).await?;
        self.capture(cx, "chat-links.png")?;
        // Selecting across the Japanese/Latin gap keeps the hidden target.
        self.link_gesture(cx, 0, Gesture::Select)?;
        self.key(cx, "ctrl-c")?;
        let selected = self.update(cx, |_, _, cx| {
            cx.read_from_clipboard().and_then(|item| item.text())
        })?;
        ensure!(
            selected
                .as_deref()
                .is_some_and(|s| s.contains("測A") && s.contains(HTTP)),
            "Missing user link or added spacing in selection: {selected:?}"
        );
        ensure!(
            fs::read_to_string(&log)?.is_empty(),
            "Drag opened a user link"
        );
        self.link_gesture(cx, 0, Gesture::Tap)?;
        self.wait(cx, "live user link", |_| {
            fs::read_to_string(&log).is_ok_and(|s| s == format!("{HTTP}\n"))
        })
        .await?;
        self.link_gesture(cx, 1, Gesture::Mouse(MouseButton::Left))?;
        self.wait(cx, "live reply URL without Japanese punctuation", |_| {
            fs::read_to_string(&log).is_ok_and(|s| s == format!("{HTTP}\n{LONG}\n"))
        })
        .await?;

        self.resize_scenario(cx, 480., 860.).await?;
        // Reuse the row indices but change both targets on history restore.
        let restored = LONG.replace("weekly-summary", "monthly-report");
        self.chat_exchange(
            cx,
            &format!("{HTTPS}、ここも見てね"),
            &format!("{restored}。こちらが今月の記録だよ。"),
            true,
        )?;
        self.capture(cx, "chat-links-narrow.png")?;
        self.link_gesture(cx, 1, Gesture::WrappedTap)?;
        self.wait(cx, "restored reply wrapped URL", |_| {
            fs::read_to_string(&log).is_ok_and(|s| s == format!("{HTTP}\n{LONG}\n{restored}\n"))
        })
        .await?;
        self.link_gesture(cx, 0, Gesture::Mouse(MouseButton::Left))?;
        self.wait(cx, "restored user URL", |_| {
            fs::read_to_string(&log)
                .is_ok_and(|s| s == format!("{HTTP}\n{LONG}\n{restored}\n{HTTPS}\n"))
        })
        .await?;
        fs::write(&log, "")?;
        self.link_gesture(cx, 0, Gesture::WrappedTap)?;
        self.wait(cx, "restored user wrapped URL", |_| {
            fs::read_to_string(&log).is_ok_and(|s| s == format!("{HTTPS}\n"))
        })
        .await?;
        fs::write(&log, "")?;
        self.resize_scenario(cx, 1280., 860.).await?;

        self.link_rows(
            cx,
            &[
                format!("[HTTP notes]({HTTP})"),
                format!("[HTTPS reference]({HTTPS})"),
                "[Unavailable browser](https://example.invalid/failure)".into(),
                "[Unsupported link](shell:AppsFolder)".into(),
            ],
        )?;
        self.link_gesture(cx, 0, Gesture::ReleaseOnly)?;
        self.link_gesture(cx, 0, Gesture::Mouse(MouseButton::Right))?;
        self.link_gesture(cx, 1, Gesture::Select)?;
        self.capture(cx, "chat-link-selection.png")?;
        self.key(cx, "ctrl-c")?;
        let copied = self.update(cx, |_, _, cx| {
            cx.read_from_clipboard().and_then(|item| item.text())
        })?;
        ensure!(
            copied.as_deref().is_some_and(|s| s.contains(HTTPS)),
            "Missing Markdown target: {copied:?}"
        );
        // A tap on a previously selected link must work without a second tap.
        self.link_gesture(cx, 1, Gesture::Tap)?;
        self.wait(cx, "tap after selection", |_| {
            fs::read_to_string(&log).is_ok_and(|s| s == format!("{HTTPS}\n"))
        })
        .await?;
        fs::write(&log, "")?;
        self.link_gesture(cx, 0, Gesture::Mouse(MouseButton::Left))?;
        self.wait(cx, "HTTP handoff", |_| {
            fs::read_to_string(&log).is_ok_and(|s| s == format!("{HTTP}\n"))
        })
        .await?;
        self.link_gesture(cx, 1, Gesture::Mouse(MouseButton::Middle))?;
        self.wait(cx, "HTTPS handoff", |_| {
            fs::read_to_string(&log).is_ok_and(|s| s == format!("{HTTP}\n{HTTPS}\n"))
        })
        .await?;
        self.link_gesture(cx, 2, Gesture::Tap)?;
        self.wait_link_warning(cx).await?;
        self.capture(cx, "chat-link-browser-error.png")?;
        self.link_gesture(cx, 3, Gesture::Mouse(MouseButton::Left))?;
        self.wait_link_warning(cx).await?;
        self.capture(cx, "chat-link-unsupported.png")?;

        let review = format!("file://{path}/target/job-sample/ja/comment-review.png");
        self.chat_exchange(
            cx,
            &format!("[見つからない画像]({review}.missing.png)"),
            &format!("[![コメントの確認](thumbnail.png)]({review})"),
            true,
        )?;
        self.link_gesture(cx, 1, Gesture::Mouse(MouseButton::Left))?;
        self.wait_visible(cx, "files-right-preview-image").await?;
        self.capture(cx, "chat-link-review.png")?;
        self.link_gesture(cx, 0, Gesture::Tap)?;
        self.wait_link_warning(cx).await?;
        self.assert_visible(cx, "files-right-preview-image", true)?;
        self.capture(cx, "chat-link-missing-image.png")?;

        self.link_rows(
            cx,
            &[
                format!("[DELIVERY.md]({path}/DELIVERY.md)"),
                format!("![図 1.png](file://{path}/%E5%9B%B3%201.png)"),
                "[Field notes](./notes/chapter2/field-notes.md)".into(),
                format!("[Missing file]({path}/unavailable.md)"),
            ],
        )?;
        self.link_gesture(cx, 0, Gesture::Mouse(MouseButton::Left))?;
        self.wait_visible(cx, "files-right-preview-text").await?;
        self.capture(cx, "chat-link-delivery.png")?;
        self.link_gesture(cx, 1, Gesture::Tap)?;
        self.wait_visible(cx, "files-right-preview-image").await?;
        self.update(cx, |_, window, _| {
            let preview = window
                .shot_element_bounds("files-right-preview")
                .context("Missing preview")?;
            let image = window
                .shot_element_bounds("files-right-preview-image")
                .context("Missing image")?;
            ensure!(
                image.bottom() <= preview.bottom() && image.right() <= preview.right(),
                "Chat image was clipped: image {image:?}, preview {preview:?}"
            );
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "chat-link-image.png")?;
        self.link_gesture(cx, 2, Gesture::Mouse(MouseButton::Left))?;
        self.wait_visible(cx, "files-right-preview-text").await?;
        self.capture(cx, "chat-link-relative.png")?;
        self.link_gesture(cx, 3, Gesture::Mouse(MouseButton::Left))?;
        self.wait_link_warning(cx).await?;
        self.assert_visible(cx, "files-right-preview-text", true)?;
        self.capture(cx, "chat-link-unavailable.png")?;
        // Desk reports also include the complete file URL with no Markdown.
        self.link_rows(cx, &[format!("{review}。")])?;
        self.link_gesture(cx, 0, Gesture::Tap)?;
        self.wait_visible(cx, "files-right-preview-image").await?;
        self.chat_exchange(cx, &format!("`{HTTP}`"), &format!("`{HTTPS}`"), true)?;
        self.link_gesture(cx, 0, Gesture::Mouse(MouseButton::Left))?;
        self.link_gesture(cx, 1, Gesture::Tap)?;
        self.link_rows(cx, &vec![format!("[Scroll here]({HTTP})"); 18])?;
        self.wait_visible(cx, "conversation-reply-1").await?;
        self.link_gesture(cx, 1, Gesture::Select)?;
        self.link_gesture(cx, 2, Gesture::Pan)?;
        self.wait(cx, "history scroll over a link", |view| {
            view.scroll.scroll_px_offset_for_scrollbar().y < px(-1.)
        })
        .await?;
        ensure!(
            fs::read_to_string(log)?
                == format!("{HTTP}\n{HTTPS}\nhttps://example.invalid/failure\n"),
            "Unexpected browser dispatch from chat"
        );
        Ok(())
    }

    pub(super) fn chat_exchange(
        &self,
        cx: &mut AsyncApp,
        question: &str,
        answer: &str,
        restored: bool,
    ) -> Result<()> {
        let split = answer.floor_char_boundary(8);
        let events = [
            EventBody::UserMessage {
                text: question.into(),
                client_request_id: "chat-links".into(),
                regenerates: None,
                attachments: vec![],
            },
            EventBody::ReplyDelta {
                text: answer[..split].into(),
                document_edit: None,
            },
            EventBody::ReplyDelta {
                text: answer[split..].into(),
                document_edit: None,
            },
            EventBody::TurnFinished {
                outcome: "completed".into(),
            },
        ]
        .into_iter()
        .enumerate()
        .map(|(i, body)| Event {
            cursor: i as u64 + 1,
            body,
        })
        .collect::<Vec<_>>();
        if restored {
            return self.update(cx, |view, window, cx| {
                let thread = Thread {
                    id: view.selected.clone().unwrap(),
                    title: "Chat links".into(),
                    active: false,
                    permission_mode: Default::default(),
                    pending: None,
                    events,
                };
                let opening = view.selected_opening.clone().unwrap();
                view.install_replay_snapshot(&opening, &thread, window, cx);
            });
        }
        for event in events {
            self.update(cx, |view, _, cx| {
                view.apply_transcript_event(event);
                cx.notify();
            })?;
            self.update_window_for_link_frame(cx)?;
        }
        Ok(())
    }

    fn update_window_for_link_frame(&self, cx: &mut AsyncApp) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
        })
    }

    pub(super) async fn wait_multiline_reply(&self, cx: &mut AsyncApp) -> Result<()> {
        for _ in 0..100 {
            self.update_window_for_link_frame(cx)?;
            if self.update(cx, |_, window, _| {
                window
                    .shot_element_bounds("conversation-reply-1")
                    .is_some_and(|bounds| bounds.size.height > px(36.))
            })? {
                return Ok(());
            }
            smol::Timer::after(Duration::from_millis(20)).await;
        }
        anyhow::bail!("Reply did not reach its second line")
    }

    fn link_rows(&self, cx: &mut AsyncApp, rows: &[String]) -> Result<()> {
        self.update(cx, |view, _, cx| {
            let mut chat = Transcript::default();
            for text in rows {
                chat.lines.push(Line {
                    cursor: chat.lines.len() as u64 + 1,
                    role: Role::Reply,
                    text: text.clone(),
                    result_id: None,
                    attachments: vec![],
                });
            }
            view.transcript = Some(chat);
            view.scroll = ListState::new(rows.len(), ListAlignment::Top, px(160.));
            cx.notify();
        })
    }

    async fn wait_link_warning(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait_visible(cx, "notification").await?;
        // Wait for the 400 ms entrance animation and any preceding toast's dismissal.
        smol::Timer::after(Duration::from_millis(450)).await;
        self.assert_visible(cx, "notification", true)
    }

    fn link_gesture(&self, cx: &mut AsyncApp, row: usize, gesture: Gesture) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let bounds = window
                .shot_element_bounds(&format!("conversation-reply-{row}"))
                .or_else(|| window.shot_element_bounds(&format!("conversation-user-{row}")))
                .context("Missing chat row")?;
            let mut position = point(bounds.left() + px(6.), bounds.top() + px(10.));
            match gesture {
                Gesture::Select => {
                    window.dispatch_event(
                        PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                            position,
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.draw(cx).clear(cx);
                    mouse_drag(
                        window,
                        cx,
                        position,
                        position + point(px(72.), px(0.)),
                        |_, _| Ok(()),
                    )?;
                    ensure!(
                        !TextSelection::selected_text(window, cx).is_empty(),
                        "Cannot select link text"
                    );
                }
                Gesture::Tap | Gesture::WrappedTap | Gesture::Pan => {
                    if matches!(gesture, Gesture::WrappedTap) {
                        ensure!(bounds.size.height > px(36.), "URL did not wrap: {bounds:?}");
                        position.y += px(25.);
                    }
                    let phases: &[_] = if matches!(gesture, Gesture::Pan) {
                        &[
                            TouchPhase::Started,
                            TouchPhase::Moved,
                            TouchPhase::Moved,
                            TouchPhase::Cancelled,
                        ]
                    } else {
                        &[TouchPhase::Started, TouchPhase::Ended]
                    };
                    for &phase in phases {
                        if phase == TouchPhase::Moved {
                            position.y -= px(40.);
                        }
                        window.dispatch_event(
                            PlatformInput::Touch(TouchEvent {
                                id: TouchId(1),
                                phase,
                                position,
                                predicted_position: None,
                                force: None,
                            }),
                            cx,
                        );
                    }
                }
                Gesture::ReleaseOnly => {
                    window.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            position,
                            button: MouseButton::Left,
                            click_count: 1,
                            ..Default::default()
                        }),
                        cx,
                    );
                }
                Gesture::Mouse(button) => {
                    window.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            position,
                            button,
                            click_count: 1,
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.draw(cx).clear(cx);
                    window.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            position,
                            button,
                            click_count: 1,
                            ..Default::default()
                        }),
                        cx,
                    );
                }
            }
            Ok(())
        })?
    }
}

enum Gesture {
    Mouse(MouseButton),
    Tap,
    WrappedTap,
    Pan,
    ReleaseOnly,
    Select,
}
