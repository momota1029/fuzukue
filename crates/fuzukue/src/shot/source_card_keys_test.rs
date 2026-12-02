use fuzukue_proto::{SourceCardAnchorStatus, SourceCardDraft, SourceCardDraftOp, TexDocument};
use gpui_kit::{EntityInputHandler as _, Focusable as _};

use super::*;

#[test]
fn manuscript_card_editors_keep_text_keys_and_ime() {
    let (done, result) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench(cx).unwrap();
        let (out, messages) = std::sync::mpsc::channel();
        cx.spawn(async move |cx| {
            let runner = Runner { handle, view, target: None, output: PathBuf::new(),
                read_only: false, seen: HashMap::new() };
            let outcome = (|| -> Result<()> {
                let path = "keyboard.tex";
                runner.update(cx, |view, window, cx| {
                    view.protocol = fuzukue_proto::PROTOCOL_VERSION;
                    view.out = out.into();
                    view.switch_session("card-keys".into(), cx);
                    view.open_workspace_source(path.into(), None, window, cx);
                    view.complete_source_load_for_shot(view.source.active_id().unwrap(), "A synthetic source.", window, cx);
                })?;
                let request = messages.try_iter().find_map(|message| match message {
                    ClientMsg::ResolveTex { request, .. } => Some(request),
                    _ => None,
                }).context("resolving the source")?;
                let list = runner.update(cx, |view, window, cx| {
                    view.on_tex_resolved(request, vec![TexDocument {
                        root: path.into(), pdf: "keyboard.pdf".into(), existing_pdf: None, deck: None,
                    }], None, vec![], cx);
                    view.prepare_source_card_key_test(path, window, cx)
                })?;
                runner.frame(cx)?;
                runner.update(cx, |_, window, _| {
                    assert!(window.shot_element_bounds("source-card-draft-editor").is_some());
                })?;

                let draft = runner.update(cx, |view, _, _| view.source_card_input().unwrap().clone())?;
                let composer = runner.update(cx, |view, _, _| view.input.clone())?;
                let press = |cx: &mut AsyncApp, key: &str| -> Result<()> {
                    runner.key(cx, key)?;
                    runner.frame(cx)
                };
                let assert_value = |cx: &mut AsyncApp, input: &Entity<gpui_kit::component::input::TextareaState>, expected: &str| {
                    runner.update(cx, |_, window, cx| {
                        let input = input.read(cx);
                        assert!(input.focus_handle(cx).is_focused(window));
                        assert_eq!(input.value().as_str(), expected);
                    })
                };

                let original = list.logical_scroll_top();
                runner.type_text(cx, "alpha")?;
                press(cx, "space")?;
                runner.type_text(cx, "beta")?;
                press(cx, "shift-space")?;
                runner.type_text(cx, "gamma")?;
                assert_value(cx, &draft, "alpha beta gamma")?;
                press(cx, "home")?;
                press(cx, "right")?;
                press(cx, "left")?;
                runner.type_text(cx, ">")?;
                press(cx, "end")?;
                press(cx, "enter")?;
                runner.type_text(cx, "second")?;
                assert_value(cx, &draft, ">alpha beta gamma\nsecond")?;
                for key in ["up", "down", "pageup", "pagedown"] {
                    press(cx, key)?;
                    assert_eq!(list.logical_scroll_top(), original, "{key} scrolled the manuscript");
                }
                press(cx, "ctrl-enter")?;
                let (saved, anchor, text) = messages.try_iter().find_map(|message| match message {
                    ClientMsg::SourceCardDrafts { request, op: SourceCardDraftOp::Add { anchor, text, .. }, .. } => {
                        Some((request, anchor, text))
                    }
                    _ => None,
                }).context("Ctrl+Enter saves the draft")?;
                assert_eq!(text, ">alpha beta gamma\nsecond");
                runner.update(cx, |view, window, cx| view.on_source_card_drafts(saved, path, Ok(vec![
                    SourceCardDraft { id: "pending".into(), anchor, text, status: SourceCardAnchorStatus::Current },
                ]), window, cx))?;
                runner.frame(cx)?;
                runner.click(cx, ClickTarget::Element { id: "source-card-edit-pending".into() })?;
                press(cx, "ctrl-a")?;
                runner.type_text(cx, "edit")?;
                press(cx, "space")?;
                runner.type_text(cx, "draft")?;
                assert_value(cx, &draft, "edit draft")?;

                runner.update(cx, |_, window, cx| draft.update(cx, |input, cx| {
                    input.replace_and_mark_text_in_range(None, "é", Some(1..1), window, cx);
                }))?;
                runner.frame(cx)?;
                for key in ["enter", "ctrl-enter"] {
                    press(cx, key)?;
                    assert!(runner.update(cx, |_, window, cx| crate::composing(&draft, window, cx))?);
                }
                assert!(!messages.try_iter().any(|message| matches!(message, ClientMsg::SourceCardDrafts {
                    op: SourceCardDraftOp::Edit { .. }, ..
                })));
                runner.update(cx, |_, window, cx| draft.update(cx, |input, cx| input.unmark_text(window, cx)))?;
                assert_value(cx, &draft, "edit drafté")?;

                runner.click(cx, ClickTarget::Element { id: "chat-input".into() })?;
                runner.type_text(cx, "compose")?;
                let position = list.logical_scroll_top();
                press(cx, "space")?;
                runner.type_text(cx, "below")?;
                press(cx, "shift-space")?;
                press(cx, "shift-enter")?;
                assert_value(cx, &composer, "compose below \n")?;
                for key in ["up", "down", "home", "end", "pageup", "pagedown"] {
                    press(cx, key)?;
                    assert_eq!(list.logical_scroll_top(), position, "{key} scrolled from the composer");
                }
                runner.update(cx, |view, window, cx| view.paper_focus.focus(window, cx))?;
                runner.frame(cx)?;
                press(cx, "space")?;
                assert_ne!(list.logical_scroll_top(), position);

                // Editing and batch submission must never occupy the same controls.
                let original_size = runner.update(cx, |_, window, _| window.visual_viewport_bounds().size)?;
                for (width, height) in [(1440., 900.), (900., 600.), (400., 320.)] {
                    cx.update_window(runner.handle, |_, window, _| window.resize(size(px(width), px(height))))?;
                    runner.frame(cx)?;
                    runner.update(cx, |_, window, _| {
                        let editor = window.shot_element_bounds("source-card-draft-editor").unwrap();
                        let cancel = window.shot_element_bounds("source-card-cancel").unwrap();
                        let save = window.shot_element_bounds("source-card-save-draft").unwrap();
                        let panel = window.shot_element_bounds("source-card-drafts").unwrap();
                        assert!(editor.bottom() <= cancel.top());
                        assert!(cancel.right() <= save.left());
                        assert!(cancel.bottom() <= panel.bottom());
                        assert!(window.shot_element_bounds("source-card-send").is_none());
                    })?;
                }
                cx.update_window(runner.handle, |_, window, _| window.resize(original_size))?;
                runner.frame(cx)?;
                runner.click(cx, ClickTarget::Element { id: "source-card-cancel".into() })?;
                runner.frame(cx)?;
                runner.update(cx, |view, window, cx| {
                    assert!(window.shot_element_bounds("source-card-draft-editor").is_none());
                    assert!(window.shot_element_bounds("source-card-send").is_some());
                    assert_eq!(view.source_card_shot_drafts().unwrap().len(), 1);
                    assert!(draft.read(cx).value().is_empty());
                })?;
                assert!(!messages.try_iter().any(|message| matches!(message, ClientMsg::SourceCardDrafts {
                    op: SourceCardDraftOp::Send { .. }, ..
                })));
                Ok(())
            })();
            done.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    result.recv().unwrap().unwrap();
}
