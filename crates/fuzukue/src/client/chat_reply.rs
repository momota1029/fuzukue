use crate::sizes::touch_button;

use fuzukue_rich_document::chat::{reply_parts, ReplyPart};
use gpui_kit::{
    component::{
        button::ButtonVariants as _,
        text::TextView,
    },
    prelude::*,
    AnyElement, App, ClipboardItem, Window,
};

use crate::rich_document;

pub(super) fn render(
    index: usize,
    text: &str,
    copy_code: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    reply_parts(text)
        .into_iter()
        .enumerate()
        .filter_map(|(part, content)| {
            let key = if part == 0 {
                format!("reply-{index}")
            } else {
                format!("reply-{index}-{part}")
            };
            match content {
                ReplyPart::Markdown(text) if text.trim().is_empty() => None,
                ReplyPart::Markdown(text) => {
                    let view = TextView::markdown(key, text.to_owned())
                        .w_full()
                        .min_w_0()
                        .code_block_actions(move |block, _, _| {
                            let code = block.code();
                            touch_button("copy-code")
                                .label(copy_code)
                                .ghost()
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        fuzukue_view::markdown_code::normalize_code_text(&code)
                                            .into_owned(),
                                    ));
                                })
                        });
                    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
                    let view = view.when_some(cx.try_global::<crate::shot::SidebarResizeLinks>().cloned(),
                        |view, links| view.on_link_click(move |url, _, _, _| links.record(url)));
                    Some(view.into_any_element())
                }
                ReplyPart::Raw(text) => Some(
                    rich_document::raw(text, cx)
                        .id(format!("{key}-raw"))
                        .into_any_element(),
                ),
                ReplyPart::Diagram(diagram) => Some(
                    rich_document::diagram::chat_diagram(diagram, key, window, cx)
                        .into_any_element(),
                ),
            }
        })
        .collect()
}
