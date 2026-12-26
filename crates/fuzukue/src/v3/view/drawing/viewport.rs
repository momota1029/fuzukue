//! Pan and zoom are local display state, measured as fractions of the full
//! drawing. Mouse picking and the painting pass use the same transform.
use super::*;
use gpui_kit::{point, PinchEvent, ScrollEvent};

pub(super) const MAX_ZOOM: f32 = 16.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Viewport {
    pub zoom: f32,
    x: f32,
    y: f32,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            zoom: 1.,
            x: 0.,
            y: 0.,
        }
    }
}

impl Viewport {
    fn shifted(mut self, dx: f32, dy: f32) -> Self {
        let limit = 1. - 1. / self.zoom;
        self.x = (self.x + dx).clamp(0., limit);
        self.y = (self.y + dy).clamp(0., limit);
        self
    }

    fn scale(&mut self, zoom: f32, x: f32, y: f32) {
        let zoom = zoom.clamp(1., MAX_ZOOM);
        let delta = 1. / self.zoom - 1. / zoom;
        self.zoom = zoom;
        *self = self.shifted(x * delta, y * delta);
    }

    pub fn origin(self, bounds: Bounds<Pixels>) -> Point<Pixels> {
        bounds.origin
            - point(
                bounds.size.width * (self.x * self.zoom),
                bounds.size.height * (self.y * self.zoom),
            )
    }

    pub fn pan(self, bounds: Bounds<Pixels>, delta: Point<Pixels>) -> Self {
        self.shifted(
            -(delta.x / bounds.size.width) / self.zoom,
            -(delta.y / bounds.size.height) / self.zoom,
        )
    }

    pub fn units(self, bounds: Bounds<Pixels>, size: Pt, pos: Point<Pixels>) -> Pt {
        let pt = pos - self.origin(bounds);
        Pt(
            ((pt.x / bounds.size.width) * size.0 as f32 / self.zoom).round() as i32,
            ((pt.y / bounds.size.height) * size.1 as f32 / self.zoom).round() as i32,
        )
    }

    // Keep keyboard navigation useful when the next knot is off screen.
    fn reveal(&mut self, pt: Pt, size: Pt) {
        let x = pt.0 as f32 / size.0 as f32 - self.x;
        let y = pt.1 as f32 / size.1 as f32 - self.y;
        let visible = 0.07..=0.93;
        if !visible.contains(&(x * self.zoom)) || !visible.contains(&(y * self.zoom)) {
            *self = self.shifted(x - 0.5 / self.zoom, y - 0.5 / self.zoom);
        }
    }
}

impl Board {
    pub(super) fn point(&self, pos: Point<Pixels>, snap: bool) -> Option<Pt> {
        let bounds = self.bounds.get().filter(|b| !b.is_empty())?;
        let Pt(w, h) = self.drawing.size;
        let p = self.view.units(bounds, self.drawing.size, pos);
        if !snap {
            return Some(Pt(p.0.clamp(0, w), p.1.clamp(0, h)));
        }
        let p = if self.grid { p.snap(GRID) } else { p };
        Some(Pt(p.0.clamp(100, w - 100), p.1.clamp(100, h - 100)))
    }

    pub(super) fn tolerance(&self) -> f32 {
        self.bounds.get().map_or(0., |bounds| {
            8. * self.drawing.size.0 as f32
                / (f32::from(bounds.size.width).max(1.) * self.view.zoom)
        })
    }

    pub(super) fn reveal(&mut self) {
        if let Some(pt) = self.active_point() {
            self.view.reveal(pt, self.drawing.size);
        }
    }

    pub(super) fn zoom(&mut self, zoom: f32) {
        let (x, y) = self.active_point().map_or((0.5, 0.5), |pt| {
            (
                (pt.0 as f32 / self.drawing.size.0 as f32 - self.view.x) * self.view.zoom,
                (pt.1 as f32 / self.drawing.size.1 as f32 - self.view.y) * self.view.zoom,
            )
        });
        self.view.scale(zoom, x.clamp(0., 1.), y.clamp(0., 1.));
        self.reveal();
        self.hover = None;
    }

    fn zoom_at(&mut self, pos: Point<Pixels>, factor: f32, cx: &mut Context<Self>) {
        let Some(bounds) = self.bounds.get().filter(|b| !b.is_empty()) else {
            return;
        };
        cx.stop_propagation();
        if self.drag.is_some() || !factor.is_finite() {
            return;
        }
        let before = self.view;
        let offset = pos - bounds.origin;
        self.view.scale(
            self.view.zoom * factor,
            offset.x / bounds.size.width,
            offset.y / bounds.size.height,
        );
        if self.view != before {
            self.hover = None;
            cx.notify();
        }
    }

    pub(super) fn scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let dy = f32::from(e.delta.pixel_delta(px(16.)).y);
        self.zoom_at(e.position, 2f32.powf((dy / 96.).clamp(-1., 1.)), cx);
    }

    pub(super) fn pinch(&mut self, e: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom_at(e.position, 1. + e.delta, cx);
    }

    pub(super) fn pan(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_none() && self.view.zoom > 1. {
            cx.stop_propagation();
            w.prevent_default();
            self.drag = Some(Gesture::Pan(e.position, self.view));
            self.hover = None;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_anchor_and_pan_are_invariant_under_resize() {
        let size = Pt(16000, 8000);
        let bounds = Bounds::from_corners(point(px(76.), px(235.)), point(px(876.), px(635.)));
        let mut view = Viewport::default();
        let cursor = point(px(276.), px(535.));
        let knot = view.units(bounds, size, cursor);
        assert_eq!(knot, Pt(4000, 6000));
        view.scale(8., 0.25, 0.75);
        assert_eq!(view.units(bounds, size, cursor), knot);
        let delta = point(px(100.), px(-50.));
        view = view.pan(bounds, delta);
        assert_eq!(view.units(bounds, size, cursor + delta), knot);
        let bigger = Bounds::from_corners(
            bounds.origin,
            bounds.origin + (bounds.bottom_right() - bounds.origin) * 2.,
        );
        assert_eq!(
            view.units(
                bigger,
                size,
                bounds.origin + (cursor + delta - bounds.origin) * 2.
            ),
            knot
        );
        view.reveal(Pt(15999, 7999), size);
        assert_eq!(view.units(bounds, size, bounds.bottom_right()), size);
        view.scale(0.2, 0.5, 0.5);
        assert_eq!(view, Viewport::default());
    }
}
