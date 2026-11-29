use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui_kit::{
    base::ElementExt as _, component::ActiveTheme as _, div, img, point, prelude::*, px, size,
    Bounds, Context, Pixels, Point, RenderImage, Size,
};

use crate::{RightPane, Workbench};

pub(super) struct WorkspaceImage {
    pub(super) render: Arc<RenderImage>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    view: ImageViewport,
}

impl WorkspaceImage {
    pub(super) fn new(render: Arc<RenderImage>) -> Self {
        Self { render, bounds: Rc::default(), view: ImageViewport::default() }
    }

    fn dimensions(&self) -> Size<Pixels> {
        let image = self.render.size(0);
        size(px(image.width.0 as f32), px(image.height.0 as f32))
    }
}

#[derive(Default)]
struct ImageViewport {
    zoom: Option<f32>,
    offset: Point<Pixels>,
}

impl ImageViewport {
    fn fit(image: Size<Pixels>, viewport: Size<Pixels>) -> f32 {
        f32::from(viewport.width / image.width).min(viewport.height / image.height)
    }

    fn placement(&self, image: Size<Pixels>, viewport: Size<Pixels>) -> (Size<Pixels>, Point<Pixels>) {
        let scale = self.zoom.unwrap_or_else(|| Self::fit(image, viewport));
        let extent = size(image.width * scale, image.height * scale);
        let axis = |image: Pixels, viewport: Pixels, offset: Pixels| {
            if image <= viewport { (viewport - image) / 2. }
            else { offset.clamp(viewport - image, px(0.)) }
        };
        (extent, point(
            axis(extent.width, viewport.width, self.offset.x),
            axis(extent.height, viewport.height, self.offset.y),
        ))
    }

    fn zoom(&mut self, by: f32, anchor: Point<Pixels>, image: Size<Pixels>, viewport: Size<Pixels>) {
        let fit = Self::fit(image, viewport);
        if fit <= 0. || !by.is_finite() || by <= 0. {
            return;
        }
        let (_, origin) = self.placement(image, viewport);
        let scale = self.zoom.unwrap_or(fit);
        let next = (scale * by).clamp(fit * 0.125, fit * 24.);
        self.zoom = Some(next);
        self.offset = anchor - (anchor - origin) * (next / scale);
        self.offset = self.placement(image, viewport).1;
    }

    fn pan(&mut self, delta: Point<Pixels>, shift: bool, image: Size<Pixels>, viewport: Size<Pixels>) {
        let delta = if shift {
            point(if delta.x == px(0.) { delta.y } else { delta.x }, px(0.))
        } else {
            delta
        };
        self.offset = self.placement(image, viewport).1 + delta;
        self.offset = self.placement(image, viewport).1;
    }
}

impl Workbench {
    pub(crate) fn render_workspace_image(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        if self.right != RightPane::Source || self.settings_open {
            return None;
        }
        let tab = self.source.active_tab()?;
        let id = tab.id;
        let image = tab.image.as_ref()?;
        let bounds = image.bounds.clone();
        let dimensions = image.dimensions();
        let (extent, origin) = image.view.placement(dimensions, bounds.get().size);
        Some(div().id("source-image-viewer").relative().size_full().overflow_hidden()
            .bg(cx.theme().muted)
            .on_prepaint(move |new_bounds, window, _| {
                if bounds.replace(new_bounds).size != new_bounds.size {
                    window.refresh();
                }
            })
            .on_scroll(cx.listener(move |this, event: &gpui_kit::ScrollEvent, _, cx| {
                let Some(image) = this.source.tab_mut(id).and_then(|tab| tab.image.as_mut()) else { return };
                let bounds = image.bounds.get();
                let delta = event.delta.pixel_delta_in(px(38.), bounds.size);
                if event.modifiers.secondary(cx) {
                    let axis = if delta.y == px(0.) { delta.x } else { delta.y };
                    image.view.zoom((f32::from(axis) / 180.).exp(), event.position - bounds.origin, dimensions, bounds.size);
                } else {
                    image.view.pan(delta, event.modifiers.shift, dimensions, bounds.size);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_pinch(cx.listener(move |this, event: &gpui_kit::PinchEvent, _, cx| {
                let Some(image) = this.source.tab_mut(id).and_then(|tab| tab.image.as_mut()) else { return };
                let bounds = image.bounds.get();
                image.view.zoom(1. + event.delta, event.position - bounds.origin, dimensions, bounds.size);
                cx.stop_propagation();
                cx.notify();
            }))
            .when(extent.width > px(0.) && extent.height > px(0.), |viewer| viewer.child(
                img(image.render.clone()).id("source-image").absolute()
                    .left(origin.x).top(origin.y).w(extent.width).h(extent.height),
            )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fitted_image_zooms_about_the_pointer_and_pans_in_both_directions() {
        let raster = size(px(640.), px(800.));
        let viewport = size(px(960.), px(750.));
        let mut view = ImageViewport::default();
        let (fitted, initial) = view.placement(raster, viewport);
        assert_eq!(fitted, size(px(600.), px(750.)));
        assert_eq!(initial, point(px(180.), px(0.)));

        let anchor = point(px(480.), px(375.));
        view.zoom(3., anchor, raster, viewport);
        let (zoomed, zoomed_offset) = view.placement(raster, viewport);
        assert_eq!(zoomed, size(px(1800.), px(2250.)));
        assert_eq!(zoomed_offset, anchor - (anchor - initial) * 3.);
        view.pan(point(px(0.), px(-120.)), false, raster, viewport);
        let after_vertical = view.placement(raster, viewport).1;
        assert_eq!(after_vertical, zoomed_offset + point(px(0.), px(-120.)));
        view.pan(point(px(0.), px(-80.)), true, raster, viewport);
        assert_eq!(view.placement(raster, viewport).1, after_vertical + point(px(-80.), px(0.)));
        view.pan(point(px(-10_000.), px(-10_000.)), false, raster, viewport);
        assert_eq!(view.placement(raster, viewport).1, point(px(-840.), px(-1500.)));
    }
}
