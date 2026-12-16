use super::*;
use fuzukue_server_protocol::{EditorTabTarget, Event, Thread, ThreadPage};
use gpui_kit::{component::WindowExt as _, KeyDownEvent, ListAlignment, ListOffset, ListState};

impl Runner {
    fn arrow(&self, cx: &mut AsyncApp, key: &str, held: bool) -> Result<()> {
        let keystroke = Keystroke::parse_with_os(key, OperatingSystem::Linux)
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.dispatch_event(PlatformInput::KeyDown(KeyDownEvent {
                keystroke, is_held: held, prefer_character_input: false,
            }), cx);
            window.draw(cx).clear(cx);
        })
    }

    pub(super) async fn verify_arrows(&self, cx: &mut AsyncApp) -> Result<()> {
        let (saved, previous, input, line) = self.update(cx, |view, window, cx| {
            // Place a local suffix after the real fixture conversation. Its earlier
            // messages must be fetched from the fixture server by pressing Up.
            let id = view.selected.clone().unwrap();
            let opening = view.selected_opening.clone().unwrap();
            let saved = view.transcript.take();
            let first = saved.as_ref().unwrap().cursor + 1;
            let events = (1..=40).map(|index| Event {
                cursor: first + index - 1,
                body: EventBody::UserMessage {
                    client_request_id: format!("line-{index}"),
                    text: format!("Observation {index} — compare the latest reading."),
                    attachments: Vec::new(),
                    regenerates: None,
                    steering: None,
                },
            }).collect();
            // Measure all rows so changing estimates cannot shift the pixel origin.
            let list = ListState::new(0, ListAlignment::Top, px(160.)).measure_all();
            let previous = std::mem::replace(&mut view.scroll, list);
            view.install_history_page(&opening, ThreadPage {
                thread: Thread {
                    id, title: "Field notes".into(), active: false, pending: None,
                    permission_mode: Default::default(), events,
                },
                older: Some(first),
                worker_context: Vec::new(),
                unopened_documents: Vec::new(),
                confirmed_post: None,
            }, window, cx);
            let input = view.drafts[view.selected.as_ref().unwrap()].input.clone();
            input.read(cx).focus_handle(cx).focus(window, cx);
            cx.notify();
            (saved, previous, input, window.line_height())
        })?;
        let position = |cx: &mut AsyncApp| self.update(cx, |view, window, cx| {
            let state = input.read(cx);
            ensure!(state.focus_handle(cx).is_focused(window), "Lost composer focus");
            Ok::<_, anyhow::Error>((-view.scroll.scroll_px_offset_for_scrollbar().y,
                view.scroll.is_following_tail(), state.cursor()))
        })?;
        self.capture(cx, "arrows-chat-before.png")?;
        let (bottom, following, caret) = position(cx)?;
        ensure!(following && caret == 0 && bottom > line * 3.);
        for (key, held, distance) in [
            ("up", false, 1.), ("up", true, 2.), ("up", true, 3.),
            ("down", false, 2.), ("down", true, 1.), ("down", true, 0.),
        ] {
            self.arrow(cx, key, held)?;
            let (offset, following, caret) = position(cx)?;
            eprintln!("chat {key} held={held} offset={offset:?} bottom={bottom:?} line={line:?} following={following}");
            ensure!((offset - (bottom - line * distance)).abs() < px(1.)
                && following == (distance == 0.) && caret == 0, "Unexpected chat arrow result");
            if distance == 3. {
                self.capture(cx, "arrows-chat-after.png")?;
            }
        }
        let draft = |cx: &mut AsyncApp, text: &str, range| self.update(cx, |_, window, cx| {
            input.update(cx, |input, cx| {
                input.set_value(text.to_owned(), window, cx);
                input.set_selected_range(range, cx);
            });
        });
        for text in ["Line one\nLine two".to_owned(), "wrap ".repeat(150)] {
            draft(cx, &text, 2..2)?;
            self.arrow(cx, "down", false)?;
            let (before, _, caret) = position(cx)?;
            ensure!(caret > 2, "Down did not move in draft");
            self.arrow(cx, "up", false)?;
            let (offset, following, first) = position(cx)?;
            ensure!(following && offset == before && first > 0 && first < caret,
                "Up should return to first row, got {first} from {caret}, offset {offset:?} vs {before:?}");
            self.arrow(cx, "up", false)?;
            ensure!(position(cx)? == (before, true, 0));
            self.arrow(cx, "up", false)?;
            let (after, following, caret) = position(cx)?;
            ensure!(!following && caret == 0 && (before - after - line).abs() < px(1.));
            self.update(cx, |_, _, cx| input.update(cx, |input, cx| {
                let last = text.len() - 1;
                input.set_selected_range(last..last, cx);
            }))?;
            self.arrow(cx, "down", false)?;
            let actual = position(cx)?;
            ensure!(actual == (after, false, text.len()), "Expected last caret at {after:?}, got {actual:?}");
            self.arrow(cx, "down", false)?;
            let actual = position(cx)?;
            ensure!(actual == (before, true, text.len()), "Expected tail at {before:?}, got {actual:?}");
        }
        for key in ["shift-up", "ctrl-up", "alt-up", "up"] {
            draft(cx, "draft", if key == "up" { 0..5 } else { 0..0 })?;
            self.arrow(cx, key, false)?;
            ensure!(position(cx)?.1, "{key} scrolled history");
        }
        draft(cx, "", 0..0)?;
        self.update(cx, |_, window, cx| input.update(cx, |state, cx| {
            state.replace_and_mark_text_in_range(None, "あ", Some(1..1), window, cx);
        }))?;
        self.arrow(cx, "up", false)?;
        self.arrow(cx, "down", false)?;
        ensure!(position(cx)?.1 && self.update(cx, |_, window, cx| composing(&input, window, cx))?);
        self.update(cx, |_, window, cx| input.update(cx, |state, cx| state.unmark_text(window, cx)))?;
        draft(cx, "", 0..0)?;
        self.click(cx, "title-main-menu")?;
        self.arrow(cx, "up", false)?;
        ensure!(self.update(cx, |view, _, _| view.scroll.is_following_tail() && view.main_menu_open)?);
        self.key(cx, "escape")?;
        self.click(cx, "title-settings")?;
        self.arrow(cx, "up", false)?;
        ensure!(self.update(cx, |view, window, cx| {
            view.scroll.is_following_tail() && window.has_active_dialog(cx)
        })?);
        self.key(cx, "escape")?;
        self.click(cx, "history")?;
        self.arrow(cx, "up", false)?;
        ensure!(self.update(cx, |view, _, _| !view.scroll.is_following_tail())?);

        // The clicked history row leaves the viewport when we jump to the top.
        // Keep the repeated key on a focus target that survives virtualization.
        let anchor = self.update(cx, |view, window, cx| {
            input.read(cx).focus_handle(cx).focus(window, cx);
            view.scroll.scroll_to(ListOffset { item_ix: 0, offset_in_item: line });
            cx.notify();
            view.transcript.as_ref().unwrap().lines[0].cursor
        })?;
        self.arrow(cx, "up", true)?;
        self.wait(cx, "older history via Up", |view| {
            view.history_page_task.is_none() && view.paged_history.is_none()
        }).await?;
        self.update(cx, |view, _, _| -> Result<()> {
            let top = view.scroll.logical_scroll_top();
            let lines = &view.transcript.as_ref().unwrap().lines;
            ensure!(lines.len() > 40 && top.item_ix > 0 && lines[top.item_ix].cursor == anchor);
            ensure!(top.offset_in_item == px(0.) && !view.scroll.is_following_tail());
            eprintln!("Up prepended {} rows, anchor={top:?}", lines.len() - 40);
            Ok(())
        })??;

        let (target, body) = self.update(cx, |view, _, cx| {
            view.transcript = saved;
            view.scroll = previous;
            let tab = &mut view.tabs[view.active_tab.unwrap()];
            let (fixture, body) = crate::rich_document::shot::arrow_fixture();
            tab.viewer = Some(cx.new(|_| fixture));
            let target = std::mem::replace(&mut tab.opening.target,
                EditorTabTarget::Document { document_id: "notes".into() });
            cx.notify();
            (target, body)
        })?;
        self.click(cx, "rich-body")?;
        self.capture(cx, "arrows-document-before.png")?;
        for (key, held, distance) in [
            ("up", false, 0.), ("down", false, 1.), ("down", true, 2.),
            ("shift-down", false, 2.), ("up", false, 1.), ("up", true, 0.),
        ] {
            self.arrow(cx, key, held)?;
            let offset = -body.offset().y;
            eprintln!("document {key} held={held} offset={offset:?} line={line:?}");
            ensure!((offset - line * distance).abs() < px(1.), "Unexpected document arrow result");
            if held && distance == 2. {
                self.capture(cx, "arrows-document-after.png")?;
            }
        }
        self.click(cx, "title-main-menu")?;
        self.arrow(cx, "down", false)?;
        ensure!(body.offset().y == px(0.));
        self.key(cx, "escape")?;
        self.update(cx, |view, window, cx| {
            let tab = &mut view.tabs[view.active_tab.unwrap()];
            tab.opening.target = target;
            tab.viewer = None;
            input.read(cx).focus_handle(cx).focus(window, cx);
            cx.notify();
        })
    }
}
