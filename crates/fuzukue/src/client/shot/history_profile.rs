use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{EditorTabTarget, Request, Response};
use gpui_kit::{
    point, px, AppContext as _, AsyncApp, ListOffset, PlatformInput, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase,
};

use super::{wire, Runner};

pub(in super::super) fn profile_legacy_history() -> bool {
    std::env::var("FUZUKUE_SHOT_HISTORY_PROFILE").as_deref() == Ok("legacy")
}

impl Runner {
    pub(super) async fn profile_history(
        &self,
        address: SocketAddr,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.wait(cx, "initial thread list", |view| {
            !view.fetching && !view.tab_busy
        })
        .await?;
        let legacy = profile_legacy_history();
        let repeats: u32 = std::env::var("FUZUKUE_HISTORY_REPEATS")
            .unwrap_or_else(|_| "6".into())
            .parse()?;
        for trial in 0..repeats {
            for count in [300u32, 1000, 3000, 10000] {
                let id = format!("{count:08x}{trial:024x}");
                let Response::EditorTabChanged { tab: Some(tab) } = wire::command(
                    address,
                    &Request::OpenEditorTab {
                        target: EditorTabTarget::Conversation {
                            thread_id: id.clone(),
                        },
                        client_request_id: format!("open-{id}"),
                    },
                )
                .await?
                else {
                    anyhow::bail!("Missing fixture tab {id}")
                };
                let (ready, draw) = smol::channel::bounded(1);
                let expected_cursor = u64::from(count) * 3 / 2;
                let expected_id = id.clone();
                let observe = cx.update(|cx| {
                    cx.observe(&self.view, move |view, cx| {
                        let view = view.read(cx);
                        if view.selected.as_deref() == Some(expected_id.as_str())
                            && view
                                .transcript
                                .as_ref()
                                .is_some_and(|t| t.cursor == expected_cursor)
                        {
                            let _ = ready.try_send(Instant::now());
                        }
                    })
                });
                let start = self.update(cx, |view, window, cx| {
                    view.clear_conversation();
                    view.tabs = vec![super::super::tabs::Tab {
                        opening: tab.clone(),
                        pinned: false,
                        viewer: None,
                        activity: Default::default(),
                        last_activity: None,
                        document: None,
                        memo: None,
                        error: None,
                    }];
                    view.active_tab = Some(0);
                    let start = Instant::now();
                    view.select(id, tab, None, window, cx);
                    start
                })?;
                let ready = smol::future::race(async { Ok(draw.recv().await?) }, async {
                    smol::Timer::after(Duration::from_secs(12)).await;
                    anyhow::bail!("Timed out opening fixture {count}/{trial}");
                })
                .await?;
                drop(observe);
                let (rows, last) = self.update(cx, |view, _, _| -> Result<_> {
                    let t = view.transcript.as_ref().context("Missing transcript")?;
                    ensure!(view.paged_history.is_some() != legacy);
                    ensure!(t
                        .lines
                        .last()
                        .unwrap()
                        .text
                        .starts_with(&format!("Reply {}", count / 2)));
                    Ok((t.lines.len(), t.lines.last().unwrap().cursor))
                })??;
                let drawn = cx.update_window(self.handle, |_, window, cx| {
                    window.draw(cx).clear(cx);
                    Instant::now()
                })?;
                eprintln!("history_profile mode={} n={count} trial={trial} rows={rows} ready_us={} draw_us={} last={last}",
                    if legacy { "legacy" } else { "paged" }, (ready - start).as_micros(), (drawn - start).as_micros());
                if count == 10000 && trial == 0 {
                    self.capture(
                        cx,
                        if legacy {
                            "long-chat-full.png"
                        } else {
                            "long-chat-tail.png"
                        },
                    )?;
                    if !legacy {
                        self.verify_prepend(rows, count as usize, cx).await?;
                    }
                }
                // Let the checkpoint and follow-up requests finish before the next cold open.
                smol::Timer::after(Duration::from_millis(700)).await;
            }
        }
        Ok(())
    }

    async fn verify_prepend(&self, rows: usize, total: usize, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |view, _, _| {
            view.scroll.scroll_to(ListOffset {
                item_ix: 1,
                offset_in_item: px(0.),
            });
        })?;
        cx.update_window(self.handle, |_, window, cx| -> Result<()> {
            window.draw(cx).clear(cx);
            let position = window
                .shot_element_bounds("history")
                .context("Missing chat viewport")?
                .center();
            window.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position,
                    delta: ScrollDelta::Pixels(point(px(0.), px(1000.))),
                    source: ScrollSource::Touch,
                    touch_phase: TouchPhase::Moved,
                    ..Default::default()
                }),
                cx,
            );
            Ok(())
        })??;
        let (cursor, inset) = self.update(cx, |view, _, _| {
            let top = view.scroll.logical_scroll_top();
            (
                view.transcript.as_ref().unwrap().lines[top.item_ix].cursor,
                top.offset_in_item,
            )
        })?;
        self.wait(cx, "older conversation page after scrolling", |view| {
            view.transcript
                .as_ref()
                .is_some_and(|t| t.lines.len() > rows)
                && view.history_page_task.is_none()
        })
        .await?;
        self.update(cx, |view, _, _| -> Result<()> {
            let top = view.scroll.logical_scroll_top();
            let t = view.transcript.as_ref().unwrap();
            ensure!(
                t.lines[top.item_ix].cursor == cursor,
                "Older page moved the viewport anchor"
            );
            ensure!(
                top.offset_in_item == inset,
                "Older page moved the viewport within the row"
            );
            ensure!(
                t.lines.len() > rows && t.lines.len() < total,
                "Expected a partial history after one swipe"
            );
            Ok(())
        })??;
        self.update(cx, |view, _, _| {
            view.scroll.scroll_to(ListOffset {
                item_ix: 6,
                offset_in_item: px(0.),
            });
        })?;
        self.capture(cx, "long-chat-older-page.png")?;
        self.update(cx, |view, _, cx| {
            view.select_right_area(Some(super::super::RightArea::History), cx)
        })?;
        self.wait(cx, "full history requested by the history panel", |view| {
            view.paged_history.is_none()
                && view
                    .transcript
                    .as_ref()
                    .is_some_and(|t| t.lines.len() == total)
        })
        .await?;
        self.update(cx, |view, _, cx| view.select_right_area(None, cx))?;
        Ok(())
    }
}

impl Runner {
    pub(super) async fn profile_tab_switches(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "seeded tabs", |view| {
            !view.tab_busy && !view.fetching && view.tabs.len() == 3
                && view.transcript.as_ref().is_some_and(|t| t.cursor == 43200)
        }).await?;
        for (turn, index) in [1, 0, 2, 1, 2, 0, 1, 2, 0].into_iter().enumerate() {
            // Timestamp GPUI notifications instead of rounding completion
            // up to the next screenshot polling interval.
            let (send, receive) = smol::channel::bounded(1);
            let expected = format!("Reply {index}/14400");
            let mut active = None;
            let observe = cx.update(|cx| {
                cx.observe(&self.view, move |view, cx| {
                    let view = view.read(cx);
                    if view.active_tab != Some(index) { return; }
                    let first = *active.get_or_insert_with(Instant::now);
                    let ready = if index == 2 {
                        view.tabs[index].memo.as_ref().is_some_and(|m| m.saved_text() == "Notes")
                    } else {
                        view.paged_history.is_some() && view.transcript.as_ref().is_some_and(|t| {
                            t.cursor == 43200 && t.lines.last().is_some_and(|line| line.text == expected)
                        })
                    };
                    if ready {
                        let _ = send.try_send((first, Instant::now()));
                    }
                })
            });
            let start = Instant::now();
            self.click(cx, &format!("tab-{index}"))?;
            let (active, ready) = smol::future::race(async { Ok(receive.recv().await?) }, async {
                smol::Timer::after(Duration::from_secs(12)).await;
                anyhow::bail!("Timed out waiting for tab {index} and its content");
            }).await?;
            drop(observe);
            cx.update_window(self.handle, |_, window, cx| window.draw(cx).clear(cx))?;
            eprintln!("tab_switch trial={turn} index={index} active_ms={} content_ms={} draw_ms={}",
                (active - start).as_millis(), (ready - start).as_millis(), start.elapsed().as_millis());
            if turn == 0 {
                self.capture(cx, "remote-chat.png")?;
            }
            if turn == 2 {
                self.capture(cx, "remote-memo.png")?;
            }
            smol::Timer::after(Duration::from_millis(150)).await;
        }
        if std::env::var("FUZUKUE_SHOT_TAB_STRESS").as_deref() == Ok("1") {
            self.verify_tab_races(cx).await?;
        }
        if std::env::var("FUZUKUE_SHOT_IO_PROFILE").as_deref() == Ok("1") {
            let (address, thread) = self.update(cx, |view, _, _| {
                (view.address, view.selected.clone().unwrap())
            })?;
            let start = Instant::now();
            for trial in 0..10 {
                let read = Instant::now();
                let response = wire::command(address, &Request::GetMemo {
                    memo_id: "memo-local".into(),
                }).await?;
                ensure!(matches!(response, Response::Memo { memo } if memo.id == "memo-local"));
                eprintln!("memo_read trial={trial} elapsed_ms={}", read.elapsed().as_millis());
            }
            eprintln!("memo_total elapsed_ms={}", start.elapsed().as_millis());
            crate::attachments::profile_transfer(address, &thread).await?;
        }
        if std::env::var("FUZUKUE_SHOT_MODEL_PROFILE").as_deref() == Ok("1") {
            self.profile_models(cx).await?;
        }
        Ok(())
    }

    async fn profile_models(&self, cx: &mut AsyncApp) -> Result<()> {
        for run in ["cold", "warm"] {
            let start = Instant::now();
            self.click(cx, "chat-settings")?;
            self.wait_visible(cx, "chat-model-front-model").await?;
            let current = start.elapsed();
            let mut first = None;
            loop {
                let (count, discovering) = self.update(cx, |view, _, cx| {
                    let panel = view.chat_role_models.as_ref().unwrap().read(cx);
                    (panel.settings.as_ref().unwrap().catalog.len(), panel.discovering)
                })?;
                if count > 0 && first.is_none() {
                    first = Some(start.elapsed());
                    if run == "cold" {
                        ensure!(count == 2 && discovering, "First provider blocked on the other CLI");
                        self.capture(cx, "model-settings-partial.png")?;
                    }
                }
                if !discovering {
                    ensure!(count == 4, "Incomplete model list");
                    break;
                }
                ensure!(start.elapsed().as_secs() < 12, "Model discovery timed out");
                smol::Timer::after(Duration::from_millis(5)).await;
            }
            eprintln!("model_settings run={run} current_ms={} first_ms={} all_ms={}",
                current.as_millis(), first.unwrap().as_millis(), start.elapsed().as_millis());
            self.click(cx, "chat-model-front-model")?;
            self.wait_visible(cx, "chat-model-front-model-option-4").await?;
            if run == "cold" {
                self.capture(cx, "model-settings-ready.png")?;
            }
            self.key(cx, "escape")?;
            self.key(cx, "escape")?;
            self.wait(cx, "model settings closed", |view| view.chat_role_models.is_none()).await?;
        }
        Ok(())
    }

    async fn verify_tab_races(&self, cx: &mut AsyncApp) -> Result<()> {
        let (address, opening) = self.update(cx, |view, _, _| {
            (view.address, view.tabs[1].opening.clone())
        })?;
        let mut other = wire::Connection::connect(address).await?;
        let draft = self.update(cx, |view, window, cx| {
            let id = view.selected.clone().unwrap();
            view.drafts[&id].input.update(cx, |input, cx| {
                input.set_value("Unsent", window, cx);
            });
            id
        })?;
        self.click(cx, "tab-1")?;
        self.click(cx, "tab-2")?;
        self.wait(cx, "last click wins", |view| {
            !view.tab_busy && view.active_tab == Some(2)
        }).await?;

        let start = Instant::now();
        self.click(cx, "tab-0")?;
        self.wait(cx, "history behind unsent draft", |view| {
            view.selected.as_ref() == Some(&draft)
                && view.transcript.as_ref().is_some_and(|t| t.cursor == 43200)
        }).await?;
        eprintln!("tab_draft content_ms={}", start.elapsed().as_millis());
        ensure!(self.update(cx, |view, _, cx| {
            view.drafts[&draft].input.read(cx).value().as_ref() == "Unsent"
        })?, "Lost unsent draft");

        // Commit an event after the page arrived, while the new subscription
        // is still connecting over the delayed link.
        self.click(cx, "tab-1")?;
        self.wait(cx, "page before live update", |view| {
            view.selected_opening.as_ref() == Some(&opening)
                && view.transcript.as_ref().is_some_and(|t| t.cursor == 43200)
        }).await?;
        let EditorTabTarget::Conversation { thread_id } = &opening.target else {
            anyhow::bail!("Expected conversation");
        };
        let result = other.exchange(&Request::SetPermissionMode {
            thread_id: thread_id.clone(),
            mode: fuzukue_server_protocol::PermissionMode::Plan,
        }).await?;
        ensure!(matches!(result, Response::Accepted { cursor: 43201, .. }));
        self.wait(cx, "live update after page", |view| {
            view.transcript.as_ref().is_some_and(|t| t.cursor == 43201)
        }).await?;

        self.click(cx, "tab-2")?;
        self.wait(cx, "memo before remote close", |view| view.active_tab == Some(2)).await?;
        let result = other.exchange(&Request::CloseEditorTab {
            tab: opening.clone(),
            client_request_id: "latency-other-close".into(),
        }).await?;
        ensure!(matches!(result, Response::EditorTabChanged { tab: Some(_) }));
        let start = Instant::now();
        self.click(cx, "tab-1")?;
        self.wait(cx, "recovered expired generation", |view| {
            !view.tab_busy && view.selected_opening.as_ref().is_some_and(|tab| {
                tab.target == opening.target && tab.generation > opening.generation
            }) && view.transcript.as_ref().is_some_and(|t| t.cursor == 43201)
        }).await?;
        eprintln!("tab_reopen content_ms={}", start.elapsed().as_millis());
        eprintln!("tab_stress latest_click=ok replay=ok reopen=ok");
        Ok(())
    }
}
