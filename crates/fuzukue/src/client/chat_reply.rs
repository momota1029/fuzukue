mod link;

use std::ops::Range;

use crate::{math_render, rich_document, sizes::touch_button};
use fuzukue_rich_document::chat::{reply_parts, Diagram, ReplyPart};
use gpui_kit::{
    base::text::{MarkdownExtensions, MarkdownNode, SelectionFormat, TextView},
    component::{button::ButtonVariants as _, tooltip::Tooltip},
    prelude::*,
    px, ClipboardItem, Context,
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

fn chat_extensions() -> MarkdownExtensions {
    math_render::chat_extensions(&[])
        .raw_html(false)
        .images_as_links()
        .text_links(link::bare_links)
}

fn user_extensions() -> MarkdownExtensions {
    chat_extensions().preserve_soft_breaks()
}

fn message(
    id: String,
    text: String,
    extensions: MarkdownExtensions,
    copy_code: &'static str,
    cx: &Context<crate::Client>,
) -> TextView {
    let client = cx.weak_entity();
    TextView::markdown(id.clone(), text)
        .markdown_extensions(extensions)
        .selection_format(SelectionFormat::Markdown)
        .min_w_0()
        .code_block_actions(move |block, _, _| {
            let code = block.code();
            let start = block.span.map_or(0, |span| span.start);
            touch_button(format!("copy-code-{id}-{start}"))
                .label(copy_code)
                .ghost()
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        fuzukue_view::markdown_code::normalize_code_text(&code).into_owned(),
                    ));
                })
        })
        .link_color(rich_document::accent(cx))
        .link_tooltip(|url, window, cx| Tooltip::new(url.clone()).max_w(px(360.)).build(window, cx))
        .on_link_click(move |url, event, window, cx| {
            if event.standard_click() || event.is_middle_click() {
                let _ = client.update(cx, |client, cx| {
                    client.open_chat_link(url, window, cx);
                });
            }
        })
}

pub(super) fn user(
    index: usize,
    text: String,
    copy_code: &'static str,
    cx: &Context<crate::Client>,
) -> TextView {
    message(
        format!("user-{index}"),
        text,
        user_extensions(),
        copy_code,
        cx,
    )
}

pub(super) fn render(
    index: usize,
    text: &str,
    copy_code: &'static str,
    cx: &Context<crate::Client>,
) -> TextView {
    // Only desk replies can introduce diagram blocks.
    let extensions =
        chat_extensions()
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
    message(
        format!("reply-{index}"),
        text.to_owned(),
        extensions,
        copy_code,
        cx,
    )
    .w_full()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::base::text::editor_host::{parse_markdown, BlockNode, Paragraph};

    fn prose(p: &Paragraph) -> String {
        p.children().iter().map(|run| run.text()).collect()
    }

    #[test]
    fn user_markdown_keeps_line_breaks_and_does_not_insert_spacing_bytes() {
        for end in ["\n", "\r\n", "\r"] {
            let source = format!("日本語Rust版{end}**強調**と *italic*  {end}次の行");
            for (extensions, separator) in [(user_extensions(), "\n"), (chat_extensions(), " ")] {
                let blocks = parse_markdown(&source, extensions.into()).unwrap();
                let [BlockNode::Paragraph(p)] = blocks.as_slice() else {
                    panic!("expected one paragraph")
                };
                assert_eq!(
                    prose(p),
                    format!("日本語Rust版{separator}強調と italic\n次の行")
                );
                let mut marks = p.children().iter().flat_map(|run| {
                    run.mark_runs()
                        .iter()
                        .map(|(range, mark)| (&run.text()[range.clone()], mark))
                });
                assert!(marks.any(|(text, mark)| text == "強調" && mark.bold));
                assert!(marks.any(|(text, mark)| text == "italic" && mark.italic));
            }
        }
    }

    #[test]
    fn user_markdown_recognizes_headings_lists_and_quotes() {
        let source = "## 観測A\n\n- **北**\n- 南\n\n> 引用";
        let blocks = parse_markdown(source, user_extensions().into()).unwrap();
        let BlockNode::Heading {
            level: 2, children, ..
        } = &blocks[0]
        else {
            panic!("expected heading")
        };
        assert_eq!(prose(children), "観測A");
        assert!(matches!(&blocks[1], BlockNode::List { children, .. } if children.len() == 2));
        assert!(matches!(&blocks[2], BlockNode::Blockquote { .. }));
    }

    #[test]
    fn user_blocks_keep_code_literal_and_render_math_only_outside_code() {
        let source = concat!(
            "式は$x^2$。 `日本語Rust  **$x$**`\n\n",
            "```text\n  [例](file:///tmp/example.png)\nhttps://code.invalid **$x$**\n```\n\n",
            "$$\ny=x^2\n$$",
        );
        let blocks = parse_markdown(source, user_extensions().into()).unwrap();
        let [BlockNode::Paragraph(p), BlockNode::CodeBlock(code), BlockNode::Custom { node: math, .. }] =
            blocks.as_slice()
        else {
            panic!("unexpected user blocks: {blocks:?}")
        };
        let inline = p.children().iter().find_map(|run| run.as_custom()).unwrap();
        assert_eq!(inline.as_markdown(), "$x^2$");
        assert_eq!(&source[inline.source_range().unwrap()], "$x^2$");
        assert!(p.children().iter().any(|run| {
            run.text() == "日本語Rust  **$x$**" && run.mark_runs().iter().any(|(_, m)| m.code)
        }));
        assert_eq!(
            code.code().as_ref(),
            "  [例](file:///tmp/example.png)\nhttps://code.invalid **$x$**"
        );
        assert_eq!(math.as_markdown(), "$$\ny=x^2\n$$");
    }

    #[test]
    fn chat_links_respect_explicit_targets_without_loading_images_or_linking_code() {
        let source = concat!(
            "参照：https://a.invalid/one。 `https://code.invalid` ",
            "![画像](file:///home/u/target/job-1/ja/comment-review.png) ",
            "[![画像](thumb.png)](notes/a.md) ",
            "[別の https://label.invalid](./other.md) [参照][doc] ![図][pic]\n\n",
            "[doc]: /tmp/document.md\n[pic]: https://image.invalid/a.png\n",
        );
        for extensions in [user_extensions(), chat_extensions()] {
            let blocks = parse_markdown(source, extensions.into()).unwrap();
            let BlockNode::Paragraph(p) = &blocks[0] else {
                panic!("expected paragraph")
            };
            let mut links = Vec::new();
            for run in p.children() {
                assert!(run.as_image().is_none());
                for (range, mark) in run.mark_runs() {
                    if let Some(link) = &mark.link {
                        links.push((&run.text()[range.clone()], link.url.as_ref()));
                    }
                }
            }
            assert_eq!(
                links,
                [
                    ("https://a.invalid/one", "https://a.invalid/one"),
                    ("画像", "file:///home/u/target/job-1/ja/comment-review.png"),
                    ("画像", "notes/a.md"),
                    ("別の https://label.invalid", "./other.md"),
                    ("参照", "/tmp/document.md"),
                    ("図", "https://image.invalid/a.png"),
                ]
            );
        }
    }

    #[test]
    fn raw_html_stays_visible_without_creating_an_image() {
        let source = "<img src=\"photo.png\"> <b>plain</b>";
        let blocks = parse_markdown(source, user_extensions().into()).unwrap();
        let [BlockNode::Paragraph(p)] = blocks.as_slice() else {
            panic!("expected literal text")
        };
        assert_eq!(prose(p), source);
        assert!(p.children().iter().all(|run| run.as_image().is_none()));
    }

    #[test]
    fn only_replies_turn_desk_tags_into_diagrams_and_copy_the_original_tags() {
        let graph = "<fuzukue:mechanism>\n<fuzukue:node id=\"a\"/>\n</fuzukue:mechanism>";
        let user = parse_markdown(graph, user_extensions().into()).unwrap();
        assert!(matches!(user.as_slice(), [BlockNode::Paragraph(_)]));
        let reply = format!("**Flow**\n\n{graph}\n\nDone.");
        let parsed = blocks(&reply, &markdown::ParseOptions::gfm());
        assert_eq!(parsed.len(), 1);
        let (range, node) = &parsed[0];
        assert_eq!(node.as_markdown(), &reply[range.clone()]);
        assert_eq!(node.as_markdown().trim(), graph);
        assert!(node.data::<Option<Diagram>>().unwrap().is_some());
    }
}
