//! RaTeX と SudaRe の数式を GPUI で表示する Markdown 拡張。

#[path = "glyphs.rs"]
pub(crate) mod glyphs;
#[path = "parse.rs"]
mod parse;
#[path = "spacing.rs"]
mod spacing;
pub(crate) use spacing::between as inline_spacing;
#[path = "sudare.rs"]
mod sudare;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin,
};
use gpui_kit::base::InteractiveElementExt as _;
use gpui_kit::component::{scroll::ScrollableElement as _, ActiveTheme as _};
use gpui_kit::{
    div, prelude::*, px, AnyElement, App, Global, Hsla, Rgba, ScrollHandle, SharedString, Window,
};
use fuzukue_proto::MathMacro;
use markdown::mdast::Node;

use glyphs::{Formula, GlyphFonts};
use parse::parse_formula;

pub(crate) struct MathScale(pub f32);
impl Global for MathScale {}

/// Lets the host supply its own typography and diagnostics.
pub(crate) struct MathHost {
    pub ui_font: fn(&App) -> gpui_kit::Font,
    pub code_font: fn(&App) -> gpui_kit::Font,
    pub unknown_macros: fn(&[String]) -> String,
}

impl Global for MathHost {}

fn ui_font(window: &Window, cx: &App) -> gpui_kit::Font {
    cx.try_global::<MathHost>().map_or_else(
        || window.text_style().font(),
        |host| (host.ui_font)(cx),
    )
}

pub(crate) fn init(cx: &mut App) {
    if !cx.has_global::<FormulaCache>() {
        glyphs::register_fonts(cx);
        cx.set_global(FormulaCache::default());
    }
}

fn scaled_size(size: f32, cx: &App) -> f32 {
    size * cx.try_global::<MathScale>().map_or(1.0, |scale| scale.0)
}

pub(crate) fn text_size(window: &Window) -> f32 {
    window
        .text_style()
        .font_size
        .to_pixels(window.rem_size())
        .into()
}

type Macros = Arc<[MathMacro]>;
type Key = (SharedString, Macros, u32, [u32; 4], bool);

#[derive(Default)]
pub(crate) struct FormulaCache {
    formulas: RefCell<HashMap<Key, FormulaRender>>,
    native: RefCell<HashMap<(Key, gpui_kit::Font), Option<Rc<sudare::NativeFormula>>>>,
    pub(crate) fonts: RefCell<GlyphFonts>,
}
impl Global for FormulaCache {}

#[derive(Clone)]
struct FormulaRender {
    formula: Option<Rc<Formula>>,
    unknown_macros: Vec<String>,
}

fn rendered(
    latex: &SharedString,
    macros: &Macros,
    font_size: f32,
    color: Hsla,
    display: bool,
    window: &Window,
    cx: &mut App,
) -> FormulaRender {
    init(cx);
    let rgba: Rgba = color.into();
    let key = (
        latex.clone(),
        macros.clone(),
        font_size.to_bits(),
        [rgba.r, rgba.g, rgba.b, rgba.a].map(f32::to_bits),
        display,
    );
    let cache = cx.global::<FormulaCache>();
    cache
        .formulas
        .borrow_mut()
        .entry(key)
        .or_insert_with(|| {
            let (nodes, unknown_macros) = parse_formula(latex, macros);
            let formula = nodes.and_then(|nodes| {
                Formula::new(&nodes, font_size, rgba, display, window, &mut cache.fonts.borrow_mut())
                    .map(Rc::new)
            });
            FormulaRender { formula, unknown_macros }
        })
        .clone()
}

#[derive(Clone)]
struct MathNode {
    latex: SharedString,
    source: SharedString,
    offset: usize,
    literal_body: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MathSelection {
    Atomic,
    Chat,
    Manuscript,
}

impl MathNode {
    fn parse(node: &Node, latex: &str, display: bool, cx: &MarkdownParseContext<'_>) -> Self {
        Self {
            latex: latex.to_owned().into(),
            source: fuzukue_view::math_markdown(latex, display).into(),
            offset: cx.offset() + node.position().map_or(0, |pos| pos.start.offset),
            literal_body: cx.node_source(node).and_then(|source| {
                let body = source.trim_start_matches('$');
                let body = if display { body.split_once('\n')?.1 } else { body };
                let value = body.trim_end().trim_end_matches('$');
                if latex.is_empty() || value.trim() != latex.trim() {
                    return None;
                }
                let start = node.position()?.start.offset + source.len() - body.len();
                Some(cx.offset() + start + value.find(latex)?)
            }),
        }
    }

    fn element(&self, formula: Rc<Formula>) -> impl IntoElement {
        let element = div().child(formula.element());
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        let element = element.id(format!("formula:{}", self.latex.trim()));
        element
    }

    fn fallback(&self, cx: &App) -> AnyElement {
        // 描けなかった式は TeX のまま出す。長い 1 行で周りを押し広げないよう、折り返す。
        div()
            .min_w_0()
            .max_w_full()
            .whitespace_normal()
            .font(cx.try_global::<MathHost>().map_or_else(
                || gpui_kit::font("monospace"),
                |host| (host.code_font)(cx),
            ))
            .text_color(cx.theme().muted_foreground)
            .children(self.latex.lines().map(|line| div().child(line.to_owned())))
            .into_any_element()
    }
}

fn macro_error(names: &[String], cx: &App) -> Option<AnyElement> {
    (!names.is_empty()).then(|| {
        let error = div().min_w_0().max_w_full().whitespace_normal().text_xs().text_color(cx.theme().danger)
            .child(cx.try_global::<MathHost>().map_or_else(
                || format!("Unknown math commands: {}", names.join(", ")),
                |host| (host.unknown_macros)(names),
            ));
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        let error = error.id(format!("math-unknown:{}", names.join(",")));
        error.into_any_element()
    })
}

pub(crate) const INLINE_MATH: &str = "fuzukue-inline-math";

struct InlineMath {
    macros: Macros,
    show_unknown: bool,
    selection: MathSelection,
}

impl MarkdownPlugin for InlineMath {
    fn name(&self) -> &str {
        INLINE_MATH
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::InlineMath(math) = node else {
            return None;
        };
        let math = MathNode::parse(node, &math.value, false, cx);
        let source = math.source.clone();
        Some(
            MarkdownNode::new(self.name(), math)
                .text(source.clone())
                .markdown(source)
                .with_atomic_selection(),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let math = node.data::<MathNode>()?;
        let size = scaled_size(context.font_size().into(), cx);
        if self.selection != MathSelection::Atomic {
            if let Some(formula) = sudare::native(math, &self.macros, size, context.text_style().color, false, window, cx) {
                let baseline = formula.paint.baseline;
                let element = match self.selection {
                    MathSelection::Manuscript => formula.manuscript_element(math, cx).into_any_element(),
                    _ => formula.element(math, window, cx).into_any_element(),
                };
                return Some(InlineElement::new(element).with_baseline(baseline));
            }
        }
        let result = rendered(
                &math.latex,
                &self.macros,
                size,
                context.text_style().color,
                false,
                window,
                cx,
            );
        let error = if self.show_unknown { macro_error(&result.unknown_macros, cx) } else { None };
        Some(
            match result.formula {
                Some(formula) => {
                    let baseline = formula.baseline;
                    let element = math.element(formula);
                    if let Some(error) = error {
                        InlineElement::new(div().flex().items_center().gap_1()
                            .child(element).child(error)).with_baseline(baseline)
                    } else {
                        InlineElement::new(element).with_baseline(baseline)
                    }
                }
                None => InlineElement::new(div().child(math.fallback(cx)).children(error)),
            },
        )
    }
}

struct BlockMath {
    macros: Macros,
    show_unknown: bool,
    selection: MathSelection,
}

impl MarkdownPlugin for BlockMath {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "fuzukue-block-math"
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Math(math) = node else { return None };
        let math = MathNode::parse(node, &math.value, true, cx);
        let source = math.source.clone();
        let node = MarkdownNode::new(self.name(), math)
            .text(source.clone())
            .markdown(source)
            .with_atomic_selection();
        Some(if self.selection == MathSelection::Manuscript {
            node.with_selection_background()
        } else {
            node
        })
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let math = node.data::<MathNode>().expect("block math plugin node");
        let size = scaled_size(text_size(window) * (17.0 / 16.0), cx);
        let color = cx.theme().foreground;
        let native = (self.selection != MathSelection::Atomic)
            .then(|| sudare::native(math, &self.macros, size, color, true, window, cx)).flatten();
        let (dimensions, element, error) = if let Some(formula) = native {
            let dimensions = formula.paint.size;
            let element = match self.selection {
                MathSelection::Manuscript => formula.manuscript_element(math, cx).into_any_element(),
                _ => formula.element(math, window, cx).into_any_element(),
            };
            (dimensions, element, None)
        } else {
            let result = rendered(&math.latex, &self.macros, size, color, true, window, cx);
            let error = if self.show_unknown { macro_error(&result.unknown_macros, cx) } else { None };
            let Some(formula) = result.formula else {
                return div().w_full().min_w_0().py_1().child(math.fallback(cx)).children(error);
            };
            (formula.size, math.element(formula).into_any_element(), error)
        };
        let scroll = window
            .use_keyed_state(("display-math-scroll", math.offset), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        // A chat bubble containing only display math needs an intrinsic width.
        // Cap it at the column so wide equations can still scroll.
        div().w_full().min_w_0().pt_1().child(
            div()
                .relative()
                .w_full()
                .min_w_0()
                .when(self.selection == MathSelection::Chat, |frame| {
                    frame.w(dimensions.width).max_w_full().mx_auto()
                })
                .h(dimensions.height + px(8.))
                .child(
                    div()
                        .id(("display-math", math.offset))
                        .absolute()
                        .inset_0()
                        .flex()
                        .min_w_0()
                        .focusable()
                        .overflow_x_scroll()
                        .lock_scroll_axis()
                        .track_scroll(&scroll)
                        .child(div().flex_none().mx_auto().child(element))
                        .horizontal_scrollbar(&scroll)
                        .on_key_down(move |event, window, cx| {
                            if event.keystroke.modifiers.modified()
                                || scroll.max_offset().x <= px(0.)
                            {
                                return;
                            }
                            let direction = match event.keystroke.key.as_str() {
                                "left" => 1.,
                                "right" => -1.,
                                _ => return,
                            };
                            let mut offset = scroll.offset();
                            offset.x = (offset.x + window.line_height() * direction)
                                .clamp(-scroll.max_offset().x, px(0.));
                            scroll.set_offset(offset);
                            window.refresh();
                            cx.stop_propagation();
                        }),
                ),
        ).children(error)
    }
}

/// 数式を描く Markdown の拡張。TextView に `.markdown_extensions(math::extensions())` で渡す。
pub fn extensions() -> MarkdownExtensions {
    extensions_with_macros(&[])
}

pub(crate) fn extensions_with_macros(macros: &[MathMacro]) -> MarkdownExtensions {
    configured_extensions(macros, true, MathSelection::Atomic)
}

pub(crate) fn chat_extensions(macros: &[MathMacro]) -> MarkdownExtensions {
    configured_extensions(macros, true, MathSelection::Chat)
}

pub(crate) fn manuscript_extensions() -> MarkdownExtensions {
    configured_extensions(&[], false, MathSelection::Manuscript)
}

fn configured_extensions(macros: &[MathMacro], show_unknown: bool, selection: MathSelection) -> MarkdownExtensions {
    let macros: Macros = Arc::from(macros);
    MarkdownExtensions::default()
        .escape_selection_dollars()
        .inline_spacing(inline_spacing)
        .plugin(InlineMath { macros: macros.clone(), show_unknown, selection })
        .plugin(BlockMath { macros, show_unknown, selection })
}

#[cfg(test)]
mod tests {
    use super::parse_formula;

    #[test]
    fn unknown_command_recovers_locally() {
        let (nodes, unknown) = parse_formula(r"\frac{\unavailable{x}+1}{y}", &[]);
        assert!(nodes.is_some());
        assert_eq!(unknown, [r"\unavailable"]);
        assert!(parse_formula(r"\frac{x}{", &[]).0.is_none());
    }

    #[test]
    fn validates_display_tags_and_nested_arrays() {
        for tex in [
            r"a=b\tag{A}",
            r"\begin{aligned} a&=b \nonumber\\ c&=d\tag*{B}\end{aligned}",
            r"\begin{gathered} a=b \\ c=\begin{cases}1&x>0\\0&x=0\end{cases} \end{gathered}",
            r"\begin{pmatrix} 1&2\\3&4\end{pmatrix}",
        ] {
            let (nodes, unknown) = parse_formula(tex, &[]);
            assert!(unknown.is_empty(), "{tex} {unknown:?}");
            let layout = ratex_layout::layout(&nodes.unwrap(), &ratex_layout::LayoutOptions::default());
            assert!(ratex_layout::validate_layout(&layout).is_ok(), "{tex}");
        }
    }

    #[test]
    fn package_commands_and_unbraced_arguments() {
        let macros = [fuzukue_proto::MathMacro {
            name: "bounded".into(),
            body: r"\operatorname{Bound}_{#1}".into(),
            arguments: 1,
            parameters: vec![],
        }];
        let (nodes, unknown) = parse_formula(
            r"Y^{\bounded2}\coloneqq\bm{z}+\Box+\llbracket a \rrbracket",
            &macros,
        );
        assert!(nodes.is_some(), "{unknown:?}");
        assert!(unknown.is_empty(), "{unknown:?}");
    }
}
