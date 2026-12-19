use super::*;
use crate::appearance::{select, Appearance};
use crate::{
    shot::{posted_messages, seed},
    wire,
};
use fuzukue_server_protocol::{research_desk::ResearchAction, Request, Response};
use gpui_kit::Focusable as _;

const INLINE: &str = r"\(a+b\)";
const DISPLAY: &str = r"\[c^2=a^2+b^2\]";
const MIXED: &str = "\\(a+b\\) を使う。\n\n次に、直角三角形の辺の長さを比べる。\n\\[c^2=a^2+b^2\\]";

impl Runner {
    pub(super) async fn verify_manuscript_comments(
        &self,
        dir: &Path,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let name = "comments.tex";
        let original = format!(
            "\\documentclass{{article}}\n\\begin{{document}}\n\\section{{長さの比較}}\nまず {MIXED}\n\n最後に単位を確認する。\n\\end{{document}}\n"
        );
        let original = original.replace(
            r"\end{document}",
            &format!("{}\\end{{document}}", "測定方法を記録する。\n\n".repeat(35)),
        );
        fs::write(dir.join(name), &original)?;
        self.resize_scenario(cx, 1200., 860.).await?;
        self.focus_editor_window(cx).await?;
        let address = self.update(cx, |v, _, _| v.address)?;
        let busy = seed(address, "Geometry", "[question] first").await?;
        let other = seed(address, "Other paper", "Unrelated").await?;
        self.open_editor_file(cx, name).await?;
        self.wait(cx, "comments tab", |v| {
            v.active_tab == Some(1) && !v.tab_busy
        })
        .await?;
        let inline = self.wait_tex_fragment(cx, INLINE).await?;
        let display = self.wait_tex_fragment(cx, DISPLAY).await?;
        let start = point(inline.left() + inline.size.width * 0.2, inline.center().y);
        let end = point(
            display.right() - display.size.width * 0.2,
            display.center().y,
        );
        for event in [
            PlatformInput::MouseDown(MouseDownEvent {
                position: end,
                click_count: 1,
                ..Default::default()
            }),
            PlatformInput::MouseMove(MouseMoveEvent {
                position: start,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                position: start,
                click_count: 1,
                ..Default::default()
            }),
        ] {
            cx.update_window(self.handle, |_, window, cx| {
                window.dispatch_event(event, cx);
                window.draw(cx).clear(cx);
            })?;
        }
        self.wait_document_button(cx, "manuscript-comment").await?;
        self.capture(cx, "comment-selection.png")?;
        self.key(cx, "ctrl-c")?;
        ensure!(
            self.update(cx, |_, _, cx| cx
                .read_from_clipboard()
                .and_then(|item| item.text()))?
                .as_deref()
                == Some(MIXED),
            "Mixed TeX clipboard differs"
        );
        self.click(cx, "manuscript-comment")?;
        if !self.editor_element(cx, "comment-input")? {
            self.capture(cx, "comment-input-error.png")?;
            anyhow::bail!("Comment click lost selection or draft editor");
        }
        self.paste_editor(cx, "Discard this note")?;
        self.click(cx, "comment-cancel")?;
        ensure!(!self.editor_element(cx, "comment-input")?);
        self.wait_editor(cx, "cancel retained selection", |v, cx| {
            v.shot_tex_state(cx) == Some((None, MIXED))
        })
        .await?;
        self.click(cx, "manuscript-comment")?;
        self.paste_editor(cx, "辺の長さの定義を補いたい。")?;
        self.capture(cx, "comment-draft.png")?;
        self.click(cx, "comment-save")?;
        self.wait_document_button(cx, "comment-choose").await?;
        self.click(cx, "comment-choose")?;
        self.wait_document_button(cx, "comment-target-0").await?;
        self.click(cx, "comment-stop-choosing")?;
        ensure!(!self.editor_element(cx, "comment-send-0")?);
        self.click(cx, "comment-choose")?;
        self.wait_document_button(cx, "comment-target-0").await?;
        self.click(cx, "comment-target-0")?;
        self.click(cx, "comment-edit-0")?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, "図を加えて説明したい。")?;
        self.click(cx, "comment-save")?;
        self.click(cx, "comment-jump-0")?;
        self.key(cx, "left")?;
        self.key(cx, "shift-right")?;
        self.wait_editor(cx, "inline math selected", |v, cx| {
            v.shot_tex_state(cx) == Some((None, INLINE))
        })
        .await?;
        self.wait_document_button(cx, "manuscript-comment").await?;
        self.click(cx, "manuscript-comment")?;
        self.paste_editor(cx, "符号を確認する。")?;
        self.click(cx, "comment-save")?;
        self.capture(cx, "comment-review.png")?;
        ensure!(
            self.editor_element(cx, "comment-edit-1")?,
            "Second note not visible"
        );
        self.capture_narrow_editor(cx, "comment-narrow.png").await?;
        self.click(cx, "comment-jump-0")?;
        self.key(cx, "ctrl-home")?;
        self.paste_editor(cx, "Draft ")?;
        self.wait_document_button(cx, "comment-reattach-0").await?;
        self.capture(cx, "comment-stale.png")?;
        ensure!(self.update(cx, |v, _, cx| {
            v.tabs[1]
                .viewer
                .as_ref()
                .unwrap()
                .read(cx)
                .has_unsaved_changes(cx)
        })?);
        self.click(cx, "comment-jump-0")?;
        self.wait_editor(cx, "moved quote selected", |v, cx| {
            v.shot_tex_state(cx) == Some((None, MIXED))
        })
        .await?;
        self.click(cx, "comment-reattach-0")?;
        ensure!(!self.editor_element(cx, "comment-reattach-0")?);
        self.click(cx, "comment-close")?;
        let expected = original.replace("長さの比較", "Draft 長さの比較");
        let actual = self.update(cx, |v, _, cx| {
            v.tabs[1]
                .viewer
                .as_ref()
                .unwrap()
                .read(cx)
                .shot_working_source(cx)
        })?;
        ensure!(actual == expected, "Unexpected heading source: {actual:?}");
        self.save_and_reopen(dir, name, &original, &expected, cx)
            .await?;
        self.click(cx, "manuscript-comments")?;
        self.wait_document_button(cx, "comment-send-0").await?;
        ensure!(
            self.editor_element(cx, "comment-reattach-1")?
                && !self.editor_element(cx, "comment-reattach-0")?
        );
        ensure!(
            posted_messages(address, &busy).await?.len() == 1,
            "Saving a draft posted a message"
        );
        self.click(cx, "comment-send-0")?;
        self.wait(cx, "busy rejection", |v| {
            v.manuscript_comments
                .values()
                .any(|s| s.shot_notice() == Some("editor-comment-failed"))
        })
        .await?;
        ensure!(self.editor_element(cx, "comment-edit-1")?);
        ensure!(matches!(
            wire::command(
                address,
                &Request::Cancel {
                    thread_id: busy.clone()
                }
            )
            .await?,
            Response::Accepted { .. }
        ));
        self.click(cx, "comment-send-0")?;
        self.wait(cx, "accepted comments", |v| {
            v.manuscript_comments
                .values()
                .any(|s| s.shot_notice() == Some("editor-comment-sent"))
        })
        .await?;
        let messages = posted_messages(address, &busy).await?;
        ensure!(
            messages.len() == 2
                && messages[1].contains(MIXED)
                && messages[1].contains("図を加えて説明したい。")
                && messages[1].contains("符号を確認する。")
                && !messages[1].contains("Discard this note"),
            "Batch did not match reviewed notes"
        );
        ensure!(posted_messages(address, &other).await? == ["Unrelated"]);
        ensure!(
            !self.editor_element(cx, "comment-edit-0")?
                && fs::read_to_string(dir.join(name))? == expected
        );
        self.click(cx, "comment-close")?;
        // Opening a previously unbound file from a chat carries the exact
        // conversation through the asynchronous tab update, even with a draft.
        self.update(cx, |v, window, cx| {
            v.open_conversation(other.clone(), window, cx)
        })?;
        self.wait(cx, "origin chat", |v| {
            v.selected.as_ref() == Some(&other) && !v.tab_busy
        })
        .await?;
        self.update(cx, |v, window, cx| {
            v.drafts[&other]
                .input
                .update(cx, |input, cx| input.set_value("Keep my draft", window, cx));
            let id = v.tabs[1].document.as_ref().unwrap().id.clone();
            v.open_chat_document(id, window, cx);
        })?;
        self.wait(cx, "opened from conversation", |v| {
            !v.tab_busy && v.active_tab == Some(1)
        })
        .await?;
        self.key(cx, "ctrl-home")?;
        for _ in 0..5 {
            self.key(cx, "shift-right")?;
        }
        self.wait_document_button(cx, "manuscript-comment").await?;
        self.click(cx, "manuscript-comment")?;
        self.paste_editor(cx, "Prose only")?;
        self.click(cx, "comment-save")?;
        self.wait_document_button(cx, "comment-send-0").await?;
        self.click(cx, "comment-delete-0")?;
        ensure!(!self.editor_element(cx, "comment-send-0")?);
        self.click(cx, "comment-close")?;
        self.wait_document_button(cx, "manuscript-comment").await?;
        self.click(cx, "manuscript-comment")?;
        self.paste_editor(cx, "Prose only")?;
        self.click(cx, "comment-save")?;
        self.click(cx, "comment-jump-0")?;
        self.paste_editor(cx, "Updated")?;
        self.wait_document_button(cx, "comment-missing-0").await?;
        self.capture(cx, "comment-missing.png")?;
        self.click(cx, "comment-send-0")?;
        self.wait(cx, "chat origin receipt", |v| {
            v.manuscript_comments
                .values()
                .any(|s| s.shot_notice() == Some("editor-comment-sent"))
        })
        .await?;
        let sent = posted_messages(address, &other).await?;
        ensure!(sent.len() == 2 && sent[1].contains("Prose only") && sent[1].contains("Draft"));
        ensure!(posted_messages(address, &busy).await? == messages);
        ensure!(self.update(cx, |v, _, cx| {
            v.drafts[&other].input.read(cx).value().as_ref() == "Keep my draft"
                && v.tabs[1]
                    .viewer
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .has_unsaved_changes(cx)
        })?);
        ensure!(fs::read_to_string(dir.join(name))? == expected);
        self.click(cx, "comment-close")?;
        let ja = self.update(cx, |v, _, _| v.locale.tag() == "ja")?;
        self.update(cx, |v, w, cx| {
            v.load_threads(
                Some(if ja { "観測記録" } else { "Survey records" }.into()),
                w,
                cx,
            )
        })?;
        self.wait(cx, "new destination", |v| {
            v.selected.is_some() && v.transcript.is_some() && v.tabs_available()
        })
        .await?;
        self.update(cx, |v, w, cx| v.open_research(true, w, cx))?;
        self.click(cx, "desk-questions")?;
        self.wait(cx, "desk before handoff", |v| {
            v.research.ready() && v.tabs_available()
        })
        .await?;
        self.click(cx, "research-new")?;
        self.update(cx, |v, w, cx| {
            v.research.inputs().unwrap()[0].update(cx, |e, cx| {
                e.replace_all("Keep this independent desk draft", w, cx);
            })
        })?;
        self.click(cx, "workspace-previous")?;
        self.wait(cx, "return from desk", |v| {
            v.selected.is_some() && v.tabs_available()
        })
        .await?;
        let thread = self.update(cx, |v, w, cx| {
            let thread = v.selected.clone().unwrap();
            v.open_chat_document(v.tabs[1].document.as_ref().unwrap().id.clone(), w, cx);
            thread
        })?;
        self.wait(cx, "draft manuscript", |v| {
            !v.tab_busy && v.active_tab == Some(1)
        })
        .await?;
        self.key(cx, "ctrl-home")?;
        for _ in 0..7 {
            self.key(cx, "shift-right")?;
        }
        self.wait_document_button(cx, "manuscript-comment").await?;
        self.click(cx, "manuscript-comment")?;
        self.paste_editor(cx, "Keep this batch draft")?;
        self.click(cx, "comment-save")?;
        self.click(cx, "comment-close")?;
        self.wait_document_button(cx, "manuscript-comment").await?;
        self.click(cx, "manuscript-comment")?;
        let question = if ja {
            "観測年によって結果は変わる？"
        } else {
            "Does the result depend on the survey year?"
        };
        let editor = self.update(cx, |v, _, _| {
            v.manuscript_comments
                .values()
                .find_map(|s| s.shot_input())
                .unwrap()
        })?;
        self.update(cx, |_, w, cx| {
            editor.update(cx, |e, cx| {
                e.replace_and_mark_text_in_range(None, "かんそく", Some(4..4), w, cx);
            })
        })?;
        self.click(cx, "question-ask")?;
        self.click(cx, "question-pin")?;
        ensure!(
            self.update(cx, |v, w, cx| {
                crate::composing(&editor, w, cx)
                    && v.manuscript_comments
                        .values()
                        .all(|s| s.shot_link().is_none() && s.shot_preview().is_none())
            })?,
            "A composing question was consumed"
        );
        self.update(cx, |_, w, cx| {
            editor.update(cx, |e, cx| {
                e.unmark_text(w, cx);
                e.replace_all(question, w, cx);
            })
        })?;
        self.question_captures(cx, "pin").await?;
        self.click(cx, "question-ask")?;
        self.wait_document_button(cx, "question-consent").await?;
        self.click(cx, "question-send")?;
        let message = format!("{question}\n\n```tex\nUpdated\n```");
        ensure!(self.update(cx, |v, _, _| v.manuscript_comments.values().any(|s|
            !s.sending && s.shot_link().is_none() && s.shot_preview() == Some((message.as_str(), false))
        ))?);
        self.question_captures(cx, "unsaved").await?;
        self.click(cx, "question-consent")?;
        // The manuscript stays editable. A change after review cancels the
        // confirmation without consuming the comment or reverting the edit.
        self.paste_editor(cx, "Different")?;
        self.click(cx, "question-send")?;
        ensure!(self.update(cx, |v, _, cx| {
            v.manuscript_comments.values().any(|s| s.shot_notice() == Some("research-manuscript-changed")
                && s.shot_link().is_none() && s.shot_preview() == Some((message.as_str(), false)))
                && v.active_document().unwrap().unwrap().read(cx).shot_working_source(cx).contains("Different")
        })?);
        self.key(cx, "ctrl-z")?;
        self.key(cx, "ctrl-home")?;
        for _ in 0..7 {
            self.key(cx, "shift-right")?;
        }
        self.click(cx, "question-review-back")?;
        ensure!(self.update(cx, |_, w, cx| editor.read(cx).focus_handle(cx).is_focused(w)
            && editor.read(cx).value().as_ref() == question)?);
        ensure!(posted_messages(address, &thread).await?.is_empty());
        let manuscript = self.update(cx, |v, _, cx| {
            v.tabs[1]
                .viewer
                .as_ref()
                .unwrap()
                .read(cx)
                .shot_manuscript()
                .unwrap()
        })?;
        let (selection, offset, text) = self.update(cx, |_, _, cx| {
            let m = manuscript.read(cx);
            m.scroll_handle()
                .set_offset(point(gpui_kit::px(0.), gpui_kit::px(-8.)));
            (
                m.selection(),
                m.scroll_handle().offset(),
                m.source().to_owned(),
            )
        })?;
        ensure!(selection.range().slice(&text) == Some("Updated") && offset.y < gpui_kit::px(0.));
        self.click(cx, "question-pin")?;
        self.wait(cx, "lost save receipt", |v| {
            v.manuscript_comments
                .values()
                .any(|s| !s.sending && s.shot_notice() == Some("research-save-unknown"))
        })
        .await?;
        let (dest, key, confirmed, quote) = self.update(cx, |v, _, _| {
            v.manuscript_comments
                .values()
                .find_map(|s| s.shot_link())
                .unwrap()
        })?;
        ensure!(dest == thread && !confirmed && quote == "Updated");
        self.click(cx, "comment-close")?;
        let mark = format!("question-mark-{}", selection.range().start);
        self.wait_document_button(cx, &mark).await?;
        self.click(cx, &mark)?;
        self.wait_document_button(cx, "question-retry").await?;
        self.capture(cx, "comment-unconfirmed.png")?;
        ensure!(
            self.update(cx, |v, w, cx| {
                let m = manuscript.read(cx);
                !v.research.active
                    && v.active_tab == Some(1)
                    && m.selection() == selection
                    && m.scroll_handle().offset() == offset
                    && m.source() == text
                    && m.focus_handle(cx).is_focused(w)
                    && v.drafts[&other].input.read(cx).value().as_ref() == "Keep my draft"
            })?,
            "Lost manuscript state or chat draft"
        );
        self.click(cx, "question-back")?;
        ensure!(
            self.editor_element(cx, "comment-edit-0")?
                && !self.editor_element(cx, "comment-edit-1")?
        );
        ensure!(posted_messages(address, &thread).await?.is_empty());
        let q = only_question(address, &thread).await?;
        ensure!(q.question_id == key && q.content.text == question && q.content.sources.is_empty());
        ensure!(fs::read_to_string(dir.join(name))? == expected);
        Ok(())
    }

    async fn question_captures(&self, cx: &mut AsyncApp, stage: &str) -> Result<()> {
        for (width, suffix) in [(1200., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 880.).await?;
            for (theme, name) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
                self.update(cx, |_, w, cx| select(theme, w, cx))?;
                self.capture(cx, &format!("comment-{stage}{suffix}-{name}.png"))?;
            }
        }
        self.resize_scenario(cx, 1200., 880.).await
    }

    pub(super) async fn verify_question_restart(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "restart tabs", |v| {
            v.active_tab.is_some() && v.tabs_available()
        })
        .await?;
        self.resize_scenario(cx, 1200., 900.).await?;
        self.focus_editor_window(cx).await?;
        self.open_editor_file(cx, "comments.tex").await?;
        self.wait_document_button(cx, "manuscript-questions")
            .await?;
        self.click(cx, "manuscript-questions")?;
        self.wait_document_button(cx, "question-stale").await?;
        self.wait_document_button(cx, "question-retry").await?;
        self.capture(cx, "comment-restart.png")?;
        let address = self.update(cx, |v, _, _| v.address)?;
        let (thread, id, confirmed, quote) = self.update(cx, |v, _, _| {
            v.manuscript_comments
                .values()
                .find_map(|s| s.shot_link())
                .unwrap()
        })?;
        ensure!(!confirmed && quote == "Updated");
        self.click(cx, "question-retry")?;
        self.wait(cx, "save retry", |v| {
            v.manuscript_comments
                .values()
                .any(|s| s.shot_link().is_some_and(|(_, _, ok, _)| ok))
        })
        .await?;
        let q = only_question(address, &thread).await?;
        ensure!(q.question_id == id && q.revision == 1 && q.content.sources.is_empty());
        ensure!(posted_messages(address, &thread).await?.is_empty());
        self.update(cx, |v, w, cx| {
            v.active_document()
                .unwrap()
                .unwrap()
                .read(cx)
                .tab_focus(cx)
                .unwrap()
                .focus(w, cx)
        })?;
        self.key(cx, "ctrl-home")?;
        for _ in 0..5 {
            self.key(cx, "shift-right")?;
        }
        // Restore the exact working bytes, then consent again. Neither
        // retrying Save nor the previous review is authority to send.
        self.paste_editor(cx, "Updated")?;
        self.wait_document_button(cx, "question-ask").await?;
        self.click(cx, "question-ask")?;
        self.wait_document_button(cx, "question-consent").await?;
        let message = format!("{}\n\n```tex\nUpdated\n```", q.content.text);
        ensure!(self.update(cx, |v, _, _| v.manuscript_comments.values()
            .any(|s| s.shot_preview() == Some((message.as_str(), false))))?);
        self.click(cx, "question-consent")?;
        self.question_captures(cx, "consent").await?;
        self.click(cx, "question-send")?;
        self.wait(cx, "interrupted before admission", |v| {
            let linked = v.research.linked(&thread, &id);
            linked.status == "research-uncertain" && linked.pending.is_some()
                && v.manuscript_comments.values().all(|s| !s.sending)
        }).await?;
        let frozen = self.update(cx, |v, _, _| v.research.linked(&thread, &id).pending.unwrap().clone())?;
        ensure!(frozen.text == message && frozen.accepted.is_none());
        self.click(cx, "question-refresh")?;
        self.wait_document_button(cx, "question-ask").await?;
        self.click(cx, "question-ask")?;
        self.wait_document_button(cx, "question-consent").await?;
        ensure!(self.update(cx, |v, _, _| v.manuscript_comments.values()
            .any(|s| s.shot_preview() == Some((message.as_str(), false))))?);
        ensure!(posted_messages(address, &thread).await?.is_empty());
        self.click(cx, "question-consent")?;
        let manuscript = self.update(cx, |v, _, cx| {
            v.active_document().unwrap().unwrap().read(cx).shot_manuscript().unwrap()
        })?;
        let before = self.update(cx, |_, _, cx| {
            let m = manuscript.read(cx);
            m.scroll_handle().set_offset(point(gpui_kit::px(0.), gpui_kit::px(-8.)));
            (m.source().to_owned(), m.selection(), m.scroll_handle().offset())
        })?;
        self.click(cx, "question-send")?;
        self.wait(cx, "one linked manuscript post", |v| {
            !v.research.active && v.research.linked(&thread, &id).status == "research-working"
        }).await?;
        ensure!(posted_messages(address, &thread).await? == [message.clone()]);
        let get = Request::ResearchDesk {
            thread_id: thread.clone(),
            action: ResearchAction::Get { question_id: id.clone(), after: 0 },
        };
        let Response::ResearchQuestion { events, .. } = wire::command(address, &get).await?
            else { anyhow::bail!("No posted question") };
        ensure!(events.first().is_some_and(|event| event.revision == frozen.revision
            && matches!(&event.event.body, fuzukue_server_protocol::EventBody::UserMessage {
                client_request_id, text, attachments, ..
            } if client_request_id == &frozen.id && text == &message && attachments.is_empty())));
        let sent = only_question(address, &thread).await?;
        ensure!(sent.question_id == id && sent.content == q.content && sent.revision == 1);
        ensure!(self.update(cx, |_, w, cx| {
            let m = manuscript.read(cx);
            m.source() == before.0 && m.selection() == before.1 && m.scroll_handle().offset() == before.2
                && m.focus_handle(cx).is_focused(w)
        })?, "Handoff changed the working editor");
        self.key(cx, "ctrl-z")?;
        self.key(cx, "ctrl-home")?;
        for _ in 0..5 {
            self.key(cx, "shift-right")?;
        }
        self.wait_document_button(cx, "question-attach").await?;
        self.click(cx, "question-attach")?;
        self.wait_document_button(cx, "question-jump").await?;
        self.click(cx, "question-open")?;
        self.wait(cx, "linked desk", |v| {
            v.research.active && v.research.ready()
        })
        .await?;
        self.wait_document_button(cx, &format!("research-passage-{id}"))
            .await?;
        ensure!(
            self.update(cx, |v, _, cx| v
                .research
                .inputs()
                .is_some_and(|fields| fields[0].read(cx).value().as_ref()
                    == "Keep this independent desk draft"))?,
            "Lost desktop draft"
        );
        self.capture(cx, "comment-desk.png")?;
        self.click(cx, &format!("research-passage-{id}"))?;
        self.wait_editor(cx, "reattached range", |v, cx| {
            v.shot_tex_state(cx) == Some((None, "Draft"))
        })
        .await?;
        // The other draft still belongs to this thread. Reattach it to
        // the saved text before moving this one note out of its batch.
        self.click(cx, "question-back")?;
        self.click(cx, "comment-edit-0")?;
        self.wait_document_button(cx, "question-attach").await?;
        self.click(cx, "question-attach")?;
        self.click(cx, "question-ask")?;
        self.wait_document_button(cx, "question-send").await?;
        ensure!(!self.editor_element(cx, "question-consent")?);
        self.question_captures(cx, "send").await?;
        ensure!(posted_messages(address, &thread).await? == [message.clone()]);
        self.click(cx, "question-send")?;
        self.wait(cx, "saved edition", |v| {
            v.manuscript_comments
                .values()
                .any(|s| !s.sending && s.shot_link().is_some_and(|(_, key, ok, _)| ok && key != id
                    && v.research.linked(&thread, &key).status == "research-failed"))
        })
        .await?;
        let Response::ResearchQuestions { questions, .. } = wire::command(
            address,
            &Request::ResearchDesk {
                thread_id: thread.clone(),
                action: ResearchAction::List { after: None },
            },
        )
        .await?
        else {
            anyhow::bail!("Missing questions")
        };
        ensure!(questions.len() == 2);
        let second = questions
            .iter()
            .find(|other| other.question_id != id)
            .unwrap();
        let saved = self.update(cx, |v, _, cx| {
            v.active_document()
                .unwrap()
                .unwrap()
                .read(cx)
                .shot_working_source(cx)
        })?;
        ensure!(
            second.content.sources.len() == 1
                && second.content.sources[0].scope() == thread
                && second.content.sources[0].utf8_selection(saved.as_bytes()) == Some("Draft"),
            "Missing saved source reference"
        );
        ensure!(posted_messages(address, &thread).await? ==
            [message, "Keep this batch draft\n\n```tex\nDraft\n```".to_string()]);
        ensure!(!self.editor_element(cx, "question-result")? && !self.editor_element(cx, "question-ask")?);
        self.click(cx, "question-next")?;
        self.wait_document_button(cx, "question-result").await?;
        self.question_captures(cx, "linked").await?;
        // Typing elsewhere removes both overlapping marks without removing
        // either question. Undo brings back the exact original projection.
        self.click(cx, "comment-close")?;
        self.key(cx, "ctrl-home")?;
        self.paste_editor(cx, "Draft ")?;
        self.wait_editor(cx, "ambiguous anchors hidden", |v, cx| {
            v.shot_manuscript()
                .is_some_and(|m| m.read(cx).margin_rows().0.is_empty())
        })
        .await?;
        self.click(cx, "manuscript-questions")?;
        self.wait_document_button(cx, "question-stale").await?;
        // The saved link can be inspected while the manuscript has diverged.
        // Back must leave the working editor, its selection and undo intact.
        let source_button = format!("source-manuscript-{}-0", second.question_id);
        self.wait_document_button(cx, &source_button).await?;
        let manuscript = self.update(cx, |v, _, cx| {
            v.active_document().unwrap().unwrap().read(cx).shot_manuscript().unwrap()
        })?;
        let state = self.update(cx, |_, w, cx| {
            let m = manuscript.read(cx);
            (m.source().to_owned(), m.selection(), m.scroll_handle().offset(), m.focus_handle(cx).is_focused(w))
        })?;
        self.click(cx, &source_button)?;
        self.wait_visible(cx, "source-text-reader").await?;
        ensure!(self.update(cx, |v, _, cx| {
            let sheet = v.research.sheet.as_ref().unwrap().upgrade().unwrap();
            let text = sheet.read(cx).text().unwrap();
            text.read(cx).selected_value().as_ref() == "Draft" && text.read(cx).value().as_ref() == saved
        })?);
        self.capture(cx, "comment-saved-passage.png")?;
        self.click(cx, "source-back")?;
        ensure!(self.update(cx, |_, w, cx| {
            let m = manuscript.read(cx);
            m.source() == state.0 && m.selection() == state.1 && m.scroll_handle().offset() == state.2
                && m.focus_handle(cx).is_focused(w) == state.3
        })?, "Source visit changed the manuscript");
        self.click(cx, "comment-close")?;
        self.key(cx, "ctrl-z")?;
        self.wait_editor(cx, "exact edition after undo", |v, cx| {
            v.shot_manuscript()
                .is_some_and(|m| !m.read(cx).margin_rows().0.is_empty())
        })
        .await?;
        self.click(cx, "manuscript-questions")?;
        self.click(cx, "question-next")?;
        self.wait_document_button(cx, "question-result").await?;
        self.click(cx, "question-result")?;
        self.wait(cx, "linked result", |v| {
            v.selected.as_ref() == Some(&thread)
                && v.results
                    .iter()
                    .any(|((t, _), value)| t == &thread && value.contains("Fixture result content"))
        })
        .await?;
        // Close the manuscript, then explicitly return through Resume to the
        // reattached local mark. No saved SourceReference exists on this question.
        self.click(cx, "workspace-home")?;
        self.wait(cx, "desk after result", |v| v.research.active && v.research.ready() && v.tabs_available()).await?;
        let opening = self.update(cx, |v, _, _| {
            v.tabs.iter().find(|t| t.document.as_ref().is_some_and(|d|
                d.locator.relative_path.ends_with("comments.tex"))).unwrap().opening.clone()
        })?;
        self.update(cx, |v, w, cx| v.close_tab(&opening, w, cx))?;
        self.wait(cx, "manuscript tab closed", |v| v.tabs_available() && v.tabs.iter().all(|t| t.opening != opening)).await?;
        self.click(cx, "research-resume")?;
        let button = format!("resume-manuscript-{id}");
        self.wait_visible(cx, &button).await?;
        // The saved passage and the independent draft can push the local
        // mark below the viewport even when it already has layout bounds.
        self.scroll_area_to(cx, &format!("research-{thread}-resume-false-"), &[&button])?;
        self.click(cx, &button)?;
        self.wait_document_button(cx, "question-jump").await?;
        self.wait_editor(cx, "resumed reattached range", |v, cx| {
            v.shot_tex_state(cx) == Some((None, "Draft"))
        }).await?;
        self.capture(cx, "resume-manuscript.png")?;
        Ok(())
    }
}

async fn only_question(
    address: std::net::SocketAddr,
    thread: &str,
) -> Result<fuzukue_server_protocol::research_desk::ResearchQuestion> {
    let response = wire::command(
        address,
        &Request::ResearchDesk {
            thread_id: thread.into(),
            action: ResearchAction::List { after: None },
        },
    )
    .await?;
    let Response::ResearchQuestions {
        thread_id,
        mut questions,
        has_more,
    } = response
    else {
        anyhow::bail!("No desk")
    };
    ensure!(thread_id == thread && questions.len() == 1 && !has_more);
    Ok(questions.pop().unwrap())
}
