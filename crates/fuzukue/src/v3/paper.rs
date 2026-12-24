//! A paper surface for the v3 editor. The outer window owns one text input,
//! the scroll container and a worker with one Canvas per engine session.
#[path = "paper"]
mod layout {
    mod canvas;
    mod ink;
    #[allow(dead_code)]
    mod mapping;
    #[allow(dead_code)]
    mod reflow;

    mod engine;
    mod formula;
    mod headings;
    mod navigation;
    mod placement;
    mod raster;
    mod sheet;

    use engine as slides;
    pub use engine::{image_names, Canvas, Page};
    pub(crate) use mapping::preview_offset;
    pub use placement::Placement;
    pub use sheet::{Action, Paper};
}

pub(crate) use layout::preview_offset;
pub use layout::{image_names, Action, Canvas, Page, Paper, Placement};
