//! A paper surface for the v3 editor. The outer window owns one text input,
//! the scroll container and a worker with one Canvas per engine session.
#[path = "paper"]
mod layout {
    mod blocks;
    pub(crate) mod board;
    mod canvas;
    mod ink;
    #[allow(dead_code)]
    mod mapping;
    #[allow(dead_code)]
    mod reflow;

    mod engine;
    mod headings;
    mod links;
    mod navigation;
    mod placement;
    mod raster;
    mod relations;
    mod sheet;
    mod spelling;
    mod tone;

    use engine as slides;
    pub use engine::{image_names, Canvas, Page};
    pub(crate) use mapping::{original_offset, preview_offset};
    pub use placement::Placement;
    pub(crate) use reflow::difference;
    pub(crate) use sheet::{inline_notation, Trail};
    pub use sheet::{Action, Paper};
    pub use tone::{Raster, Tone};
}

pub(crate) use layout::{
    board, difference, inline_notation, original_offset, preview_offset, Trail,
};
pub use layout::{image_names, Action, Canvas, Page, Paper, Placement, Raster, Tone};
