//! Opt-in formula component. The existing SudaRe document editor remains unchanged.
use crate::math::{self, Formula, GlyphFonts};
use gpui_kit::{
    App, Bounds, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, MouseButton, Pixels,
    Point, Render, Window, canvas, div, fill, point, prelude::*, px, rgb, size,
};
use std::{cell::RefCell, rc::Rc};
use sudare_core::{Snapshot, SourceEdit, SourceRange};
use sudare_math::{BoxNode, Selection};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathBackend {
    InHouse,
    RaTeX,
}

/// Experimental typeset structural selection; click selects, Space grows, Ctrl-C copies.
/// Unsupported input uses the unchanged RaTeX adapter, then literal source.
/// The host may apply emitted SourceEdits; set_document invalidates all old paths.
pub struct SelectableMath {
    source: String,
    range: SourceRange,
    formula_range: SourceRange,
    formula_display: bool,
    root: Option<Rc<BoxNode>>,
    selection: Option<Selection>,
    backend: MathBackend,
    display: bool,
    font_size: f32,
    focus: FocusHandle,
    geometry: Rc<RefCell<Option<Point<Pixels>>>>,
}
impl SelectableMath {
    pub fn new(
        source: String,
        display: bool,
        backend: MathBackend,
        font_size: f32,
        cx: &mut Context<Self>,
    ) -> Self {
        let range = SourceRange::new(0, source.len());
        math::register_fonts(cx);
        let mut this = Self {
            source: String::new(),
            range,
            formula_range: range,
            formula_display: display,
            root: None,
            selection: None,
            backend,
            display,
            font_size,
            focus: cx.focus_handle(),
            geometry: Rc::new(RefCell::new(None)),
        };
        this.set_document(source, range, cx);
        this
    }
    /// range identifies an unexpanded math body or a complete core display block.
    /// Both use absolute UTF-8 offsets; a full block keeps its opening/closing syntax.
    pub fn set_document(&mut self, source: String, range: SourceRange, cx: &mut Context<Self>) {
        let snapshot = Snapshot::parse(source.clone());
        let block = sudare_math::document_node(&snapshot, range);
        let display_block = block.filter(|n| {
            matches!(
                n.kind,
                sudare_core::NodeKind::Math(
                    sudare_core::MathKind::Brackets | sudare_core::MathKind::DisplayDollar
                    | sudare_core::MathKind::Environment { .. }
                ) | sudare_core::NodeKind::Opaque(sudare_core::OpaqueReason::UnknownEnvironment)
            )
        });
        self.formula_display = self.display || display_block.is_some();
        self.formula_range = display_block
            .filter(|n| !matches!(n.kind, sudare_core::NodeKind::Math(sudare_core::MathKind::Environment { .. })))
            .and_then(|n| n.math_spans())
            .map_or(range, |s| s.body);
        self.root = if self.backend == MathBackend::InHouse {
            display_block
                .map_or_else(
                    || sudare_math::parse_range(&snapshot, range),
                    |node| sudare_math::parse_document_node(&snapshot, node),
                )
                .and_then(|n| sudare_math::layout(&n, self.display))
                .ok()
                .map(Rc::new)
        } else {
            None
        };
        self.source = source;
        self.range = range;
        self.selection = None;
        *self.geometry.borrow_mut() = None;
        cx.notify();
    }
    fn select_point(&mut self, position: Point<Pixels>) {
        self.selection =
            self.root
                .as_ref()
                .zip(*self.geometry.borrow())
                .and_then(|(root, origin)| {
                    let p = position - origin;
                    Selection::hit(
                        root,
                        f32::from(p.x) as f64 / self.font_size as f64,
                        f32::from(p.y) as f64 / self.font_size as f64,
                    )
                });
    }
    pub fn selected_range(&self) -> Option<SourceRange> {
        self.selection.as_ref()?.range(self.root.as_ref()?)
    }
    pub fn select_path(&mut self, path: Vec<usize>, cx: &mut Context<Self>) -> bool {
        self.selection = self
            .root
            .as_ref()
            .and_then(|r| Selection::from_path(r, path));
        cx.notify();
        self.selection.is_some()
    }
    pub fn grow_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = match (&mut self.selection, &self.root) {
            (Some(s), Some(r)) => s.grow(r),
            _ => false,
        };
        cx.notify();
        changed
    }
    /// Emit an edit in the current source's coordinates. The host owns applying it.
    /// Clear the old selection immediately to prevent repeated stale edit events.
    pub fn request_replacement(
        &mut self,
        text: String,
        cx: &mut Context<Self>,
    ) -> Option<SourceEdit> {
        let edit = self
            .selection
            .as_ref()?
            .replacement(self.root.as_ref()?, text)?;
        self.selection = None;
        cx.emit(edit.clone());
        cx.notify();
        Some(edit)
    }
}
fn canvas_height(formula_height: Option<Pixels>) -> Pixels {
    formula_height.map_or(px(84.), |height| (height + px(24.)).max(px(84.)))
}

impl EventEmitter<SourceEdit> for SelectableMath {}
impl Focusable for SelectableMath {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for SelectableMath {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut fonts = GlyphFonts::default();
        let body = self.formula_range.slice(&self.source).unwrap_or("");
        let formula = if let Some(root) = &self.root {
            Some(Formula::from_boxes(
                root,
                self.font_size,
                rgb(0x20252b).into(),
                window,
                &mut fonts,
            ))
        } else {
            Formula::new(
                body,
                self.font_size,
                rgb(0x20252b).into(),
                self.formula_display,
                window,
                &mut fonts,
            )
        };
        let content_height = canvas_height(formula.as_ref().map(|f| f.size.height));
        let fallback = self.backend == MathBackend::InHouse && self.root.is_none();
        let label = if let Some(range) = self.selected_range() {
            format!(
                "bytes {}..{}  {}",
                range.start,
                range.end,
                range.slice(&self.source).unwrap_or("")
            )
        } else if fallback {
            if formula.is_some() {
                "fallback: RaTeX".into()
            } else {
                "fallback: source".into()
            }
        } else {
            String::new()
        };
        let selection = self
            .root
            .as_ref()
            .zip(self.selection.as_ref())
            .map(|(r, s)| s.rectangles(r))
            .unwrap_or_default();
        let font_size = self.font_size;
        let geometry = self.geometry.clone();
        let content = if let Some(formula) = formula {
            canvas(
                move |bounds, _, _| {
                    let origin = point(
                        bounds.origin.x + px(12.),
                        bounds.origin.y + (bounds.size.height - formula.size.height) / 2.,
                    );
                    *geometry.borrow_mut() = Some(origin + point(px(2.), formula.baseline));
                    (formula, origin)
                },
                move |_, (formula, origin), window, cx| {
                    for r in selection {
                        window.paint_quad(fill(
                            Bounds::new(
                                origin
                                    + point(
                                        px(2. + (r.x * font_size as f64) as f32),
                                        formula.baseline + px((r.y * font_size as f64) as f32),
                                    ),
                                size(
                                    px((r.width * font_size as f64) as f32),
                                    px((r.height * font_size as f64) as f32),
                                ),
                            ),
                            rgb(0xb9dff5),
                        ));
                    }
                    formula.paint(origin, window, cx);
                },
            )
            .w_full()
            .h(content_height)
            .flex_shrink_0()
            .into_any_element()
        } else {
            *self.geometry.borrow_mut() = None;
            div()
                .h(content_height)
                .p_3()
                .text_sm()
                .child(self.range.slice(&self.source).unwrap_or("").to_owned())
                .into_any_element()
        };
        div()
            .w_full()
            .h(content_height + px(24.))
            .flex_shrink_0()
            .track_focus(&self.focus)
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui_kit::MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.select_point(event.position);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, _, cx| {
                if event.keystroke.key == "space" {
                    this.grow_selection(cx);
                }
                if event.keystroke.key == "c"
                    && (event.keystroke.modifiers.control || event.keystroke.modifiers.platform)
                {
                    if let Some(s) = this.selected_range().and_then(|r| r.slice(&this.source)) {
                        cx.write_to_clipboard(ClipboardItem::new_string(s.into()));
                    }
                }
            }))
            .child(content)
            .child(
                div()
                    .h(px(24.))
                    .px_3()
                    .text_size(px(12.))
                    .text_color(rgb(0x276386))
                    .child(label),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    #[gpui::test]
    fn structural_edit_uses_document_bytes_and_invalidates_selection(cx: &mut TestAppContext) {
        let view =
            cx.new(|cx| SelectableMath::new("x".into(), true, MathBackend::InHouse, 24., cx));
        let events = Rc::new(RefCell::new(Vec::new()));
        let received = events.clone();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&view, move |_, edit: &SourceEdit, _| {
                received.borrow_mut().push(edit.clone())
            })
        });
        let source = "日本 $α^{β+1}$";
        let start = source.find('α').unwrap();
        let end = source.rfind('$').unwrap();
        view.update(cx, |view, cx| {
            view.set_document(source.into(), SourceRange::new(start, end), cx);
            let root = view.root.as_ref().unwrap();
            let target = source.find('β').unwrap();
            fn locate(b: &BoxNode, target: usize) -> Option<Vec<usize>> {
                for (i, c) in b.children.iter().enumerate() {
                    if let Some(mut p) = locate(c, target) {
                        p.insert(0, i);
                        return Some(p);
                    }
                }
                (b.span == SourceRange::new(target, target + "β".len())
                    && b.kind != sudare_math::Kind::Syntax)
                    .then(Vec::new)
            }
            let path = locate(root, target).unwrap();
            assert!(view.select_path(path, cx));
            assert!(view.grow_selection(cx));
            let edit = view.request_replacement("γ".into(), cx).unwrap();
            assert_eq!(edit.range.slice(source), Some("β+1"));
            assert!(view.selected_range().is_none());
            assert!(view.request_replacement("z".into(), cx).is_none());
            let mut mirror = source.to_owned();
            edit.apply_to(&mut mirror).unwrap();
            assert_eq!(mirror, "日本 $α^{γ}$");
            view.set_document(
                mirror.clone(),
                SourceRange::new(start, mirror.rfind('$').unwrap()),
                cx,
            );
            assert!(view.selected_range().is_none());
        });
        assert_eq!(events.borrow().len(), 1);
    }
    #[gpui::test]
    fn document_display_blocks_keep_wrappers_and_fallback_body(cx: &mut TestAppContext) {
        let view =
            cx.new(|cx| SelectableMath::new("x".into(), false, MathBackend::InHouse, 28., cx));
        view.update(cx, |view, cx| {
            let formula = r"\[\sum_{i=1}^n i\]";
            let source = format!("日本語\n{formula}\n結び");
            let start = source.find(formula).unwrap();
            let range = SourceRange::new(start, start + formula.len());
            view.set_document(source.clone(), range, cx);
            assert!(view.formula_display);
            assert!(view.root.is_some());
            view.select_path(vec![], cx);
            assert_eq!(view.selected_range(), Some(range));
            assert_eq!(view.formula_range.slice(&source), Some(r"\sum_{i=1}^n i"));
            let edit = view.request_replacement(r"$$x$$".into(), cx).unwrap();
            assert_eq!(edit.range, range);
            let mut changed = source;
            edit.apply_to(&mut changed).unwrap();
            assert_eq!(changed, "日本語\n$$x$$\n結び");
            let unsupported = r"\[\sqrt[3]{x}\]";
            view.set_document(
                unsupported.into(),
                SourceRange::new(0, unsupported.len()),
                cx,
            );
            assert!(view.root.is_none());
            assert_eq!(view.formula_range.slice(unsupported), Some(r"\sqrt[3]{x}"));
            assert!(view.selected_range().is_none());
        });
    }

    #[gpui::test]
    fn tall_formula_canvas_and_absolute_clicks(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(480.), px(800.)), |_, cx| {
            SelectableMath::new(
                r"\begin{bmatrix}a&b\\c&d\\e&f\\g&h\end{bmatrix}".into(),
                true,
                MathBackend::InHouse,
                28.,
                cx,
            )
        });
        window
            .update(cx, |view, window, _| {
                let root = view.root.as_ref().unwrap().clone();
                let formula = Formula::from_boxes(
                    &root,
                    28.,
                    rgb(0).into(),
                    window,
                    &mut GlyphFonts::default(),
                );
                let height = canvas_height(Some(formula.size.height));
                assert!(height > px(84.));
                let canvas_top = px(200.);
                let origin = point(px(112.), canvas_top + (height - formula.size.height) / 2.);
                assert!(origin.y >= canvas_top);
                assert!(origin.y + formula.size.height <= canvas_top + height);
                let baseline = origin + point(px(2.), formula.baseline);
                *view.geometry.borrow_mut() = Some(baseline);
                fn leaves<'a>(b: &'a BoxNode, out: &mut Vec<&'a BoxNode>) {
                    if matches!(b.kind, sudare_math::Kind::Symbol(..)) {
                        out.push(b);
                    }
                    for c in &b.children {
                        leaves(c, out);
                    }
                }
                let mut targets = vec![];
                leaves(&root, &mut targets);
                assert_eq!(targets.len(), 8);
                for b in targets {
                    let p = baseline
                        + point(
                            px((b.rect.x + b.rect.width / 2.) as f32 * 28.),
                            px((b.rect.y + b.rect.height / 2.) as f32 * 28.),
                        );
                    view.select_point(p);
                    assert_eq!(view.selected_range(), Some(b.span));
                }
                view.select_point(point(px(20.), px(20.)));
                assert!(view.selected_range().is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn unsupported_formula_retains_ratex_then_source(cx: &mut TestAppContext) {
        let window = cx.open_window(size(px(480.), px(280.)), |_, cx| {
            SelectableMath::new(r"\sqrt[3]{x}".into(), true, MathBackend::InHouse, 24., cx)
        });
        window
            .update(cx, |view, window, _| {
                assert!(view.root.is_none());
                assert!(
                    Formula::new(
                        r"\sqrt[3]{x}",
                        24.,
                        rgb(0).into(),
                        true,
                        window,
                        &mut GlyphFonts::default()
                    )
                    .is_some()
                );
                assert!(
                    Formula::new(
                        r"\unknown{x}",
                        24.,
                        rgb(0).into(),
                        true,
                        window,
                        &mut GlyphFonts::default()
                    )
                    .is_none()
                );
            })
            .unwrap();
    }
}
