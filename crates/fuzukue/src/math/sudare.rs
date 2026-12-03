//! Source-backed selection for rendered formulas.
use super::{glyphs::HostTextMeasure, Formula, FormulaCache, Macros, MathNode};
use gpui_kit::base::text::TextViewState;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    canvas, div, fill, point, prelude::*, px, size, App, Bounds, ClipboardItem, FocusHandle, Hsla,
    KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, Rgba, SharedString, Window,
};
use std::{cell::Cell, rc::Rc};
use sudare_math::{BoxNode, Kind, Selection, SourceRange, source_selection_rects};

pub(super) struct NativeFormula {
    root: BoxNode,
    pub(super) paint: Formula,
    font_size: f32,
}

pub(super) fn native(
    math: &MathNode,
    macros: &Macros,
    font_size: f32,
    color: Hsla,
    display: bool,
    window: &Window,
    cx: &mut App,
) -> Option<Rc<NativeFormula>> {
    if math.literal_body.is_none() || !font_size.is_finite() || font_size <= 0. {
        return None;
    }
    super::init(cx);
    let rgba: Rgba = color.into();
    let font = crate::appearance::ui_font(cx);
    let key = (
        (
            math.latex.clone(),
            macros.clone(),
            font_size.to_bits(),
            [rgba.r, rgba.g, rgba.b, rgba.a].map(f32::to_bits),
            display,
        ),
        font.clone(),
    );
    let cache = cx.global::<FormulaCache>();
    let mut native = cache.native.borrow_mut();
    // Transcript rows can stream new formulas indefinitely.
    if native.len() >= 512 && !native.contains_key(&key) {
        native.clear();
    }
    native
        .entry(key)
        .or_insert_with(|| {
            if !macros.is_empty()
                && fuzukue_view::MathMacros::new(macros).expand_math(&math.latex)
                    != math.latex.as_ref()
            {
                return None;
            }
            let syntax = sudare_math::parse(&math.latex).ok()?;
            let measure = HostTextMeasure::new(window, font, font_size, color);
            let root = sudare_math::layout_with(&syntax, display, &measure).ok()?;
            let paint = Formula::from_sudare(&root, &measure, &mut cache.fonts.borrow_mut())?;
            Some(Rc::new(NativeFormula {
                root,
                paint,
                font_size,
            }))
        })
        .clone()
}

fn range_between(root: &BoxNode, start: Selection, end: Selection) -> Option<SourceRange> {
    let (start, end) = (start.path(), end.path());
    let same = start.iter().zip(end).take_while(|(a, b)| a == b).count();
    let parent = root.at_path(&start[..same])?;
    // Crossing arguments of a fraction, script, or similar construct selects
    // that construct. A row can select any contiguous run of its children.
    if let (Kind::Row | Kind::Text, Some(&a), Some(&b)) =
        (&parent.kind, start.get(same), end.get(same))
    {
        let a = parent.children.get(a)?.span;
        let b = parent.children.get(b)?.span;
        return Some(SourceRange::new(a.start.min(b.start), a.end.max(b.end)));
    }
    Some(parent.span)
}

struct MathSelection {
    focus: FocusHandle,
    origin: Cell<Point<Pixels>>,
    selected: Option<(SharedString, Selection)>,
}

impl NativeFormula {
    pub(super) fn manuscript_element(self: Rc<Self>, math: &MathNode, cx: &App) -> impl IntoElement {
        let source_start = math.literal_body.expect("native formula has a literal Markdown body");
        let selection_color = cx.theme().selection;
        let baseline = point(px((self.font_size / 16.).max(1.)), self.paint.baseline);
        let dimensions = self.paint.size;
        let hit = self.clone();
        let formula = canvas(
            move |bounds, window, cx| {
                let origin = bounds.origin + baseline;
                let hit = hit.clone();
                TextViewState::register_selection_region(
                    bounds,
                    move |start, end| {
                        let atom = |point: Point<Pixels>| {
                            let relative = point - origin;
                            let em = |value: Pixels| f64::from(f32::from(value) / hit.font_size);
                            Selection::hit(&hit.root, em(relative.x), em(relative.y))
                        };
                        let range = range_between(&hit.root, atom(start)?, atom(end)?)?;
                        Some(source_start + range.start..source_start + range.end)
                    },
                    window,
                    cx,
                );
                origin
            },
            move |bounds, origin, window, cx| {
                if let Some(range) = TextViewState::painted_region_range(bounds, cx) {
                    let range = SourceRange::new(range.start - source_start, range.end - source_start);
                    let em = |value: f64| px(value as f32 * self.font_size);
                    for rect in source_selection_rects(&self.root, range) {
                        window.paint_quad(fill(
                            Bounds::new(origin + point(em(rect.x), em(rect.y)), size(em(rect.width), em(rect.height))),
                            selection_color,
                        ));
                    }
                }
                self.paint.paint(bounds.origin, window, cx);
            },
        )
        .w(dimensions.width)
        .h(dimensions.height)
        .flex_shrink_0();
        let element = div().child(formula);
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        let element = element.id(format!("formula:{}", math.latex.trim()));
        element
    }

    pub(super) fn element(
        self: Rc<Self>,
        math: &MathNode,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        let state = window.use_keyed_state(("sudare-math-selection", math.offset), cx, |_, cx| {
            MathSelection {
                focus: cx.focus_handle(),
                origin: Cell::new(Point::default()),
                selected: None,
            }
        });
        let focus = state.read(cx).focus.clone();
        let selection_color = cx.theme().selection;
        let baseline_offset = point(px((self.font_size / 16.).max(1.)), self.paint.baseline);
        let dimensions = self.paint.size;
        let measure_state = state.clone();
        let paint_state = state.clone();
        let click_state = state.clone();
        let copy_state = state.clone();
        let drawing = self.clone();
        let hit = self.clone();
        let copy = self.clone();
        let (body, click_body, paint_body) =
            (math.latex.clone(), math.latex.clone(), math.latex.clone());
        let copy_body = body.clone();

        let canvas = canvas(
            move |bounds, _, cx| {
                let origin = bounds.origin + baseline_offset;
                measure_state.read(cx).origin.set(origin);
                (bounds.origin, origin)
            },
            move |_, (top, origin), window, cx| {
                let state = paint_state.read(cx);
                if state.focus.is_focused(window) {
                    if let Some((source, selection)) = &state.selected {
                        if source == &paint_body {
                            let em = |value: f64| px(value as f32 * drawing.font_size);
                            for rect in selection.rectangles(&drawing.root) {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        origin + point(em(rect.x), em(rect.y)),
                                        size(em(rect.width), em(rect.height)),
                                    ),
                                    selection_color,
                                ));
                            }
                        }
                    }
                }
                drawing.paint.paint(top, window, cx);
            },
        )
        .w(dimensions.width)
        .h(dimensions.height)
        .flex_shrink_0();

        let element = div()
            .id(("sudare-math", math.offset))
            .track_focus(&focus)
            .child(canvas)
            .on_mouse_down(
                MouseButton::Left,
                move |event: &MouseDownEvent, window, cx| {
                    if event.modifiers.modified() {
                        return;
                    }
                    let relative = event.position - click_state.read(cx).origin.get();
                    let em = |value: Pixels| f64::from(f32::from(value) / hit.font_size);
                    let Some(selection) = Selection::hit(&hit.root, em(relative.x), em(relative.y))
                    else {
                        return;
                    };
                    click_state.update(cx, |state, cx| {
                        state.focus.focus(window, cx);
                        state.selected = Some((click_body.clone(), selection));
                        cx.notify();
                    });
                    cx.stop_propagation();
                    window.prevent_default();
                },
            )
            .on_action(move |_: &gpui_kit::base::input::Copy, _, cx| {
                let text = copy_state
                    .read(cx)
                    .selected
                    .as_ref()
                    .filter(|(source, _)| source == &copy_body)
                    .and_then(|(_, selection)| selection.range(&copy.root))
                    .and_then(|range| range.slice(&copy_body));
                if let Some(text) = text {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                } else {
                    cx.propagate();
                }
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if !focus.is_focused(window)
                    || event.keystroke.key != "space"
                    || event.keystroke.modifiers.modified()
                {
                    return;
                }
                let handled = state.update(cx, |state, cx| {
                    let Some((source, selection)) = &mut state.selected else {
                        return false;
                    };
                    if source != &body {
                        return false;
                    }
                    if selection.grow(&self.root) {
                        cx.notify();
                    }
                    true
                });
                if handled {
                    cx.stop_propagation();
                    window.prevent_default();
                }
            });
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        let element = element.id(format!("sudare-formula:{}", math.latex.trim()));
        element
    }
}
