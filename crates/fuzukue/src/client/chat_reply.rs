mod link;

use std::ops::Range;

use crate::{rich_document, sizes::touch_button};
use fuzukue_rich_document::chat::{reply_parts, Diagram, ReplyPart};
use gpui_kit::{
    base::text::{MarkdownExtensions, MarkdownNode, SelectionFormat, TextView},
    component::button::ButtonVariants as _,
    prelude::*,
    ClipboardItem, Context,
};

const BLOCK: &str = "desk-reply";

/// Keep the entire reply in one selection participant. The diagram renderer
/// and the clipboard both refer to the exact range parsed by rich-document.
fn blocks(source: &str, _: &markdown::ParseOptions) -> Vec<(Range<usize>, MarkdownNode)> {
    let mut offset = 0;
    let mut blocks = Vec::new();
    for part in reply_parts(source) {
        let (range, diagram) = match part {
            ReplyPart::Markdown(text) => {
                offset += text.len();
                continue;
            }
            ReplyPart::Raw(text) => (offset..offset + text.len(), None),
            ReplyPart::Diagram(diagram) => (diagram.range.clone(), Some(diagram)),
        };
        offset = range.end;
        let literal = source[range.clone()].to_owned();
        let node = MarkdownNode::new(BLOCK, diagram)
            .text(literal.clone())
            .markdown(literal)
            .with_atomic_selection();
        blocks.push((range, node));
    }
    blocks
}

pub(super) fn render(
    index: usize,
    text: &str,
    copy_code: &'static str,
    cx: &mut Context<crate::Client>,
) -> TextView {
    let client = cx.weak_entity();
    let extensions = MarkdownExtensions::default()
        .source_blocks(blocks)
        .block_renderer(BLOCK, move |node, window, cx| {
            // Incremental reparsing receives only the tail. Use the global byte
            // position so the same graph keeps its identity across chunks.
            let start = node.source_range().unwrap().start;
            let key = format!("reply-{index}-{start}");
            match node.data::<Option<Diagram>>().unwrap() {
                Some(diagram) => {
                    rich_document::diagram::chat_diagram(diagram.clone(), key, window, cx)
                        .into_any_element()
                }
                None => rich_document::raw(node.as_text(), cx)
                    .id(format!("{key}-raw"))
                    .into_any_element(),
            }
        });
    TextView::markdown(format!("reply-{index}"), text.to_owned())
        .markdown_extensions(extensions)
        .selection_format(SelectionFormat::Markdown)
        .w_full()
        .min_w_0()
        .on_link_click(move |url, event, window, cx| {
            // Match TextView's default activation rules. It handles selection
            // and gesture recognition before dispatching a link click.
            if event.standard_click() || event.is_middle_click() {
                let _ = client.update(cx, |client, cx| {
                    client.open_chat_link(url, window, cx);
                });
            }
        })
        .code_block_actions(move |block, _, _| {
            let code = block.code();
            touch_button("copy-code")
                .label(copy_code)
                .ghost()
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        fuzukue_view::markdown_code::normalize_code_text(&code).into_owned(),
                    ));
                })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagram_selection_uses_its_original_tags() {
        let graph = "<fuzukue:mechanism>\n<fuzukue:node id=\"a\"/>\n</fuzukue:mechanism>";
        let reply = format!("**Flow**\n\n{graph}\n\nDone.");
        let parsed = blocks(&reply, &markdown::ParseOptions::gfm());
        assert_eq!(parsed.len(), 1);
        let (range, node) = &parsed[0];
        assert_eq!(node.as_markdown(), &reply[range.clone()]);
        assert_eq!(node.as_markdown().trim(), graph);
        assert!(node.data::<Option<Diagram>>().unwrap().is_some());
    }
}
