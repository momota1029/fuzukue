//! Desk drafts and queued follow-ups share the same raw Markdown input.
use std::rc::Rc;

use gpui_kit::{
    component::{input::TextareaState, ActiveTheme as _},
    font, Context, Window,
};

use crate::markdown_editor::{markdown_projection, Markdown};

pub(super) fn new(
    rows: usize,
    window: &mut Window,
    cx: &mut Context<TextareaState>,
) -> TextareaState {
    let mut input = TextareaState::new(window, cx).auto_grow(1, rows);
    input.set_source_span_provider(
        Rc::new(|text, _, window, cx| {
            // The input caches the projection by document revision. Caret
            // changes only update which markers participate in layout.
            let markdown = Markdown::parse(&text.to_string());
            markdown_projection(
                markdown,
                font(cx.theme().mono_font_family.clone()),
                window,
                cx,
            )
        }),
        cx,
    );
    input
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use super::*;
    use gpui_kit::{
        prelude::*, App, Entity, EntityInputHandler as _, Focusable as _, Keystroke, WindowOptions,
    };

    struct Draft(Entity<TextareaState>);

    impl Render for Draft {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            crate::sizes::touch_textarea(&self.0, "Draft")
        }
    }

    fn with_draft(
        raw: &'static str,
        test: impl FnOnce(Entity<TextareaState>, &mut Window, &mut App) + 'static,
    ) {
        crate::test_app::headless()
            .with_assets(gpui_kit::assets::Assets)
            .run(move |cx| {
                gpui_kit::init(cx);
                let (window, view) =
                    gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                        let input = cx.new(|cx| new(7, window, cx));
                        cx.new(|_| Draft(input))
                    })
                    .unwrap();
                window
                    .update(cx, |_, window, cx| {
                        let input = view.read(cx).0.clone();
                        input.read(cx).focus_handle(cx).focus(window, cx);
                        input.update(cx, |state, cx| state.set_value(raw, window, cx));
                        window.draw(cx).clear(cx);
                        test(input, window, cx);
                    })
                    .unwrap();
                cx.spawn(async move |cx| {
                    let _ = cx.update(|cx| cx.quit());
                })
                .detach();
            });
    }

    #[test]
    fn markers_follow_caret_and_selection_without_rewriting_raw_markdown() {
        const RAW: &str = "**bold** [text](url)";
        with_draft(RAW, |input, window, cx| {
            for (selection, hidden) in [
                (0..0, vec![0..2, 6..8, 9..10, 14..20]),
                (4..4, vec![9..10, 14..20]),
                (11..11, vec![0..2, 6..8]),
                (1..19, vec![]),
                (20..20, vec![0..2, 6..8, 9..10, 14..20]),
            ] {
                input.update(cx, |state, cx| state.set_selected_range(selection, cx));
                window.draw(cx).clear(cx);
                assert_eq!(input.read(cx).concealed_source_markers(window), hidden);
                assert_eq!(input.read(cx).value().as_ref(), RAW);
            }
        });
    }

    #[test]
    fn arrows_skip_closed_markers_and_step_through_open_ones() {
        with_draft("**bold**", |input, window, cx| {
            for (from, key, to) in [
                (0, "right", 2),
                (2, "left", 1),
                (8, "left", 6),
                (0, "shift-right", 2),
            ] {
                input.update(cx, |state, cx| state.set_selected_range(from..from, cx));
                window.draw(cx).clear(cx);
                window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                assert_eq!(input.read(cx).cursor(), to, "{key} from {from}");
            }
        });
    }

    #[test]
    fn fences_only_open_on_their_own_line() {
        const RAW: &str = "```rs\nlet a = 1;\n```";
        with_draft(RAW, |input, window, cx| {
            let end = RAW.len();
            for (caret, hidden) in [
                (3, vec![end - 3..end]),
                (8, vec![0..5, end - 3..end]),
                (end, vec![0..5]),
            ] {
                input.update(cx, |state, cx| state.set_selected_range(caret..caret, cx));
                window.draw(cx).clear(cx);
                assert_eq!(input.read(cx).concealed_source_markers(window), hidden);
            }
        });
    }

    #[test]
    fn ime_preedit_and_commit_in_bold_use_original_offsets() {
        with_draft("**ab**", |input, window, cx| {
            input.update(cx, |state, cx| {
                state.set_selected_range(3..3, cx);
                state.replace_and_mark_text_in_range(None, "にほん", Some(3..3), window, cx);
            });
            window.draw(cx).clear(cx);
            assert_eq!(input.read(cx).value().as_ref(), "**aにほんb**");
            assert!(input.read(cx).concealed_source_markers(window).is_empty());
            input.update(cx, |state, cx| {
                state.replace_text_in_range(None, "日本", window, cx)
            });
            window.draw(cx).clear(cx);
            assert_eq!(input.read(cx).value().as_ref(), "**a日本b**");
            assert_eq!(input.read(cx).cursor(), "**a日本".len());
        });
    }
}
