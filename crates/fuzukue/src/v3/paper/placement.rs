//! Only direct decimal coordinates are draggable. The same source resolver
//! as the full editor handles axis order, comments, BOMs and newlines.
#[path = "../../client/rich_document/yumark/placement/target.rs"]
mod target;
pub(crate) use target::Source;

use super::{
    engine::Page,
    ink::{Op, Rect},
};
use gpui_kit::{px, Pixels, Point, RenderImage};
use std::{ops::Range, sync::Arc};

type Position = (u32, u32);

/// A trial coordinates one physical page, one drag and one canonical layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub revision: u64,
    pub page: usize,
    pub panel: usize,
    pub x: u32,
    pub y: u32,
    generation: u64,
}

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
    sent: Option<Placement>,
    pub preview: Option<(Position, Arc<RenderImage>)>,
    pub rejected: Option<Position>,
    /// Keep the last pixels until the committed source gets its canonical view.
    pub committed: Option<String>,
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
            sent: None,
            preview: None,
            rejected: None,
            committed: None,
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

    pub fn take_placement(&mut self, page: &Page, generation: u64) -> Option<Placement> {
        if !self.moving
            || self.point == self.target.origin
            || self.committed.is_some()
            || self.sent.is_some()
            || self.rejected == Some(self.point)
            || self.preview.as_ref().is_some_and(|(p, _)| *p == self.point)
        {
            return None;
        }
        let ticket = Placement {
            revision: page.features.revision,
            page: page.index,
            panel: self.target.panel,
            x: self.point.0,
            y: self.point.1,
            generation,
        };
        self.sent = Some(ticket);
        Some(ticket)
    }

    pub fn accept(
        &mut self,
        ticket: Placement,
        result: anyhow::Result<Arc<RenderImage>>,
    ) -> Option<Arc<RenderImage>> {
        if self.sent != Some(ticket) {
            return None;
        }
        self.sent = None;
        let at = (ticket.x, ticket.y);
        if at != self.point
            && (self.committed.is_some()
                || self.preview.as_ref().is_some_and(|(p, _)| *p == self.point))
        {
            return None;
        }
        match result {
            Ok(image) => {
                self.rejected = None;
                self.preview.replace((at, image)).map(|(_, image)| image)
            }
            Err(_) => {
                self.rejected = Some(at);
                None
            }
        }
    }

    /// Translate the actual pixels on every mouse move. An older response
    /// updates the text flow, but its panel must still follow the pointer.
    pub fn paint(&self, page: &Page) -> (Arc<RenderImage>, Vec<Op>) {
        let origin = self.target.origin;
        if !self.moving || self.point == origin {
            return (page.image.clone(), vec![]);
        }
        let (at, image) = self
            .preview
            .as_ref()
            .map(|(p, img)| (*p, img))
            .unwrap_or((origin, &page.image));
        if at == self.point {
            return (image.clone(), vec![]);
        }
        let (w, h) = self.target.size;
        let from = Rect {
            left: at.0 as f32 / page.width_pt,
            top: at.1 as f32 / page.height_pt,
            right: (at.0 as f32 + w as f32) / page.width_pt,
            bottom: (at.1 as f32 + h as f32) / page.height_pt,
        };
        let ops = vec![
            Op::Clear(from),
            Op::Copy {
                from,
                left: self.point.0 as f32 / page.width_pt,
                top: self.point.1 as f32 / page.height_pt,
            },
        ];
        (image.clone(), ops)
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
