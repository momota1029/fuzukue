//! A single Markdown selection surface per message. Keep formulas, diagrams
//! and the copy action tied to the original source, including literal code.
use super::diagram;

use crate::appearance::rgb;
use crate::{math_render, sizes::touch_button};
use fuzukue_rich_document::chat::{reply_parts, Diagram, ReplyPart};
use gpui_kit::{
    base::text::{
        Link, MarkdownExtensions, MarkdownNode, SelectionFormat, TextView, TextViewState,
    },
    component::{button::ButtonVariants as _, tooltip::Tooltip},
    div,
    prelude::*,
    px, App, ClipboardItem, Entity, Window,
};
use std::ops::Range;
use url::Url;

const BLOCK: &str = "v3-diagram";

pub(super) fn message(id: String, text: impl Into<gpui_kit::SharedString>, user: bool) -> TextView {
    style(TextView::markdown(id.clone(), text), id, user)
}

// Keep the parser for a long answer alive just outside the layout range.
// A newly mounted TextView would otherwise have a provisional height until
// background parsing finished, moving the text under the reader's pointer.
pub(super) struct Answer {
    id: String,
    state: Entity<TextViewState>,
}

impl Answer {
    pub fn new(
        key: &str,
        turn: &fuzukue_v3::Turn,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Self> {
        if turn.reply.is_empty() {
            return None;
        }
        let id = format!("v3-reply-{}", turn.id);
        let state = window.use_keyed_state(format!("v3-markdown-{key}-{id}"), cx, |_, cx| {
            TextViewState::markdown_for_immediate_layout("", extensions(&id, false), cx)
        });
        // set_text compares with the requested source, which may be ahead
        // of the displayed one when an append is still being parsed.
        state.update(cx, |view, cx| view.set_text(&turn.reply, cx));
        Some(Self { id, state })
    }

    pub fn view(self) -> TextView {
        style(TextView::new(&self.state), self.id, false)
    }
}

fn style(view: TextView, id: String, user: bool) -> TextView {
    view.w_full()
        .min_w_0()
        .markdown_extensions(extensions(&id, user))
        .selection_format(SelectionFormat::Markdown)
        .code_block_actions(move |block, _, _| {
            let code = block.code();
            let start = block.span.map_or(0, |span| span.start);
            touch_button(format!("copy-code-{id}-{start}"))
                .label(tr!("v3-copy"))
                .accessibility_label(tr!("v3-copy-code"))
                .ghost()
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        fuzukue_view::markdown_code::normalize_code_text(&code).into_owned(),
                    ));
                })
        })
        .link_color(rgb(super::GREEN).into())
        .link_tooltip(|url, window, cx| Tooltip::new(url.clone()).max_w(px(360.)).build(window, cx))
        .link(|link, _| web_url(&link.url).map(|_| link.clone()))
        .on_link_click(|url, event, _, cx| {
            if event.standard_click() || event.is_middle_click() {
                if let Some(target) = web_url(url) {
                    cx.open_url(target.as_str());
                }
            }
        })
}

fn extensions(id: &str, user: bool) -> MarkdownExtensions {
    let markdown = math_render::chat_extensions(&[])
        .raw_html(false)
        .images_as_links()
        .text_links(bare_links);
    if user {
        // Keep deliberate newlines and show literal diagram markup in requests.
        return markdown.preserve_soft_breaks();
    }
    let id = id.to_owned();
    markdown
        .source_blocks(blocks)
        .block_renderer(BLOCK, move |node, window, cx| {
            let start = node.source_range().unwrap().start;
            let key = format!("{id}-diagram-{start}");
            match node.data::<Option<Diagram>>().unwrap() {
                Some(graph) => diagram::draw(graph, &key, window, cx).into_any_element(),
                None => div()
                    .min_w_0()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(super::SOFT))
                    .font_family("monospace")
                    .whitespace_normal()
                    .child(node.as_text().to_owned())
                    .into_any_element(),
            }
        })
}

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

// There is no implicit filesystem shared by a remote workspace and this
// client. Never send its relative paths, opaque URIs or file: links to the OS.
fn web_url(raw: &str) -> Option<Url> {
    let (scheme, rest) = raw.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || rest.starts_with('/')
        || raw.contains('\\')
        || raw.trim() != raw
        || raw.chars().any(char::is_control)
    {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    url.has_host().then_some(url)
}

// GFM literal autolinks can absorb the Japanese prose after a URL. Only
// recognize supported schemes, keeping balanced delimiters in the path.
fn bare_links(text: &str) -> Vec<(Range<usize>, Link)> {
    let mut links = Vec::new();
    let mut skip = 0;
    for (start, _) in text.match_indices(['h', 'H']) {
        if start < skip
            || text[..start].ends_with(|c: char| c.is_ascii_alphanumeric() || "_:/@".contains(c))
        {
            continue;
        }
        let rest = &text[start..];
        if !["https://", "http://"].iter().any(|prefix| {
            rest.get(..prefix.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
        }) {
            continue;
        }
        let mut parens = 0;
        let mut brackets = 0;
        let end = rest
            .find(|c: char| {
                match c {
                    '(' => parens += 1,
                    '[' => brackets += 1,
                    ')' if parens > 0 => parens -= 1,
                    ']' if brackets > 0 => brackets -= 1,
                    ')' | ']' => return true,
                    _ => {
                        return c.is_whitespace()
                            || c.is_control()
                            || "<>\"`{}|、。，．！？：；（）［］【】「」『』〈〉《》“”‘’"
                                .contains(c)
                    }
                }
                false
            })
            .unwrap_or(rest.len());
        skip = start + end;
        let url = rest[..end].trim_end_matches(['.', ',', ':', ';', '!', '?', '\'']);
        if web_url(url).is_some() {
            links.push((start..start + url.len(), Link::new(url.to_owned())));
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::base::text::editor_host::{parse_markdown, BlockNode};

    #[test]
    fn markdown_and_math_preserve_source_in_both_directions() {
        let source = concat!(
            "## 調査\n\n- 一\n- 二\n\n",
            "**強調**\n次の行\n\n",
            "$x^2$ と `$y$`\n\n",
            "```yu\n    say \"$z$\"\n```\n\n",
            "$$\n\\frac{1}{2}\n$$",
        );
        for user in [true, false] {
            let parsed = parse_markdown(source, extensions("test", user).into()).unwrap();
            let [BlockNode::Heading { level: 2, .. }, BlockNode::List { children, .. }, BlockNode::Paragraph(text), BlockNode::Paragraph(inline), BlockNode::CodeBlock(code), BlockNode::Custom { node: display, .. }] =
                parsed.as_slice()
            else {
                panic!("unexpected blocks {parsed:?}")
            };
            assert_eq!(children.len(), 2);
            let content: String = text.children().iter().map(|r| r.text()).collect();
            assert_eq!(
                content,
                if user {
                    "強調\n次の行"
                } else {
                    "強調 次の行"
                }
            );
            assert!(text
                .children()
                .iter()
                .any(|r| r.mark_runs().iter().any(|(_, m)| m.bold)));
            let math = inline
                .children()
                .iter()
                .find_map(|run| run.as_custom())
                .unwrap();
            assert_eq!(&source[math.source_range().unwrap()], "$x^2$");
            assert_eq!(math.as_markdown(), "$x^2$");
            assert!(inline
                .children()
                .iter()
                .any(|r| r.text() == "$y$" && r.mark_runs().iter().any(|(_, m)| m.code)));
            assert_eq!(code.code().as_ref(), "    say \"$z$\"");
            assert_eq!(display.as_markdown(), "$$\n\\frac{1}{2}\n$$");
        }
    }

    #[test]
    fn only_responses_render_diagrams_and_copy_their_source() {
        let graph = r#"<fuzukue:mechanism title="図">
<fuzukue:node id="in"/>
<fuzukue:node id="out"/>
<fuzukue:edge from="in" to="out"/>
</fuzukue:mechanism>"#;
        let text = format!("**入力例**\n\n{graph}\n\n終わり");
        let user = parse_markdown(&text, extensions("user", true).into()).unwrap();
        assert!(user
            .iter()
            .all(|item| matches!(item, BlockNode::Paragraph(_))));
        let reply = parse_markdown(&text, extensions("reply", false).into()).unwrap();
        let BlockNode::Custom { node, .. } = &reply[1] else {
            panic!("expected diagram")
        };
        assert_eq!(node.as_markdown().trim(), graph);
        assert_eq!(&text[node.source_range().unwrap()], node.as_markdown());
        let data = node.data::<Option<Diagram>>().unwrap().as_ref().unwrap();
        assert_eq!(data.edges, [(0, 1)]);
        let incomplete = graph.replace("id=\"out\"", "id=\"unknown\"");
        let source = blocks(&incomplete, &markdown::ParseOptions::gfm());
        assert!(source[0].1.data::<Option<Diagram>>().unwrap().is_none());
        assert_eq!(source[0].1.as_markdown(), incomplete);
    }

    #[test]
    fn no_implicit_images_or_local_file_links() {
        let line="参照：https://example.org/図(1)。続き [サイト](https://example.org) ![図](http://img.test/a) `https://code.test`";
        for user in [true, false] {
            let parsed = parse_markdown(line, extensions("test", user).into()).unwrap();
            let [BlockNode::Paragraph(p)] = parsed.as_slice() else {
                panic!("expected paragraph")
            };
            let mut urls = Vec::new();
            for run in p.children() {
                assert!(run.as_image().is_none());
                for (_, mark) in run.mark_runs() {
                    if let Some(link) = &mark.link {
                        urls.push(link.url.as_ref());
                    }
                }
            }
            assert_eq!(
                urls,
                [
                    "https://example.org/図(1)",
                    "https://example.org",
                    "http://img.test/a"
                ]
            );
        }
        for unsupported in [
            "file:///tmp/doc",
            "relative.yu",
            "https:///foo.test",
            "http:x#https://test",
        ] {
            assert!(web_url(unsupported).is_none());
        }
    }
}
