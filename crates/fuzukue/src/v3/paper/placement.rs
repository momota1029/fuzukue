//! Only direct decimal coordinates are draggable. The same source resolver
//! as the full editor handles axis order, comments, BOMs and newlines.
#[path = "../../client/rich_document/yumark/placement/target.rs"]
mod target;
pub(crate) use target::Source;

use super::engine::Page;
use gpui_kit::{px, Pixels, Point};
use std::ops::Range;

type Position = (u32, u32);

pub(super) enum Hit {
    Open(Range<usize>),
    Grab(Drag),
}

pub(super) struct Drag {
    target: target::Target,
    down: Point<Pixels>,
    pub grab: (f32, f32),
    pub moving: bool,
    pub point: Position,
}

pub(super) fn press(page: &Page, down: Point<Pixels>, (x, y): (f32, f32)) -> Option<Hit> {
    match target::hit(page, x, y)? {
        target::Hit::Open(command) => Some(Hit::Open(command)),
        target::Hit::Move(target) => Some(Hit::Grab(Drag {
            point: target.origin,
            target,
            down,
            grab: (x, y),
            moving: false,
        })),
    }
}

impl Drag {
    pub fn track(&mut self, page: &Page, pos: Point<Pixels>, (x, y): (f32, f32)) {
        self.moving |=
            (pos.x - self.down.x).abs() >= px(3.) || (pos.y - self.down.y).abs() >= px(3.);
        let axis = |start: u32, delta: f32, paper: f32, size: u32| {
            ((start as f32 + delta * paper).round() as u32).min((paper as u32).saturating_sub(size))
        };
        self.point = (
            axis(
                self.target.origin.0,
                x - self.grab.0,
                page.width_pt,
                self.target.size.0,
            ),
            axis(
                self.target.origin.1,
                y - self.grab.1,
                page.height_pt,
                self.target.size.1,
            ),
        );
    }

    pub fn size(&self) -> Position {
        self.target.size
    }

    pub fn edit(&self, page: &Page) -> Option<(Range<usize>, String)> {
        let panel = page.area.as_ref()?.panels.get(self.target.panel)?;
        if panel.page != page.index || self.target.origin != (panel.x, panel.y) {
            return None;
        }
        self.target.edit(&page.source, self.point)
    }
}
