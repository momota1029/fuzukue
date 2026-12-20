//! A paper surface for the v3 editor. The outer window owns one text input,
//! the scroll container and a worker with one Canvas per engine session.
#[path = "../client/rich_document/yumark"]
mod layout {
    // Keep the original module layout for the compositor and its tests.
    mod canvas;
    mod ink;
    #[allow(dead_code)]
    mod mapping;
    #[allow(dead_code)]
    mod reflow;

    #[path = "../../../v3/paper/engine.rs"]
    mod engine;
    #[path = "../../../v3/paper/formula.rs"]
    mod formula;
    #[path = "../../../v3/paper/headings.rs"]
    mod headings;
    #[path = "../../../v3/paper/navigation.rs"]
    mod navigation;
    #[path = "../../../v3/paper/placement.rs"]
    mod placement;
    #[path = "../../../v3/paper/raster.rs"]
    mod raster;
    #[path = "../../../v3/paper/sheet.rs"]
    mod sheet;

    use engine as slides;
    pub use engine::{image_names, Canvas, Page};
    pub use placement::Placement;
    pub use sheet::{Action, Paper};
}

pub use layout::{image_names, Action, Canvas, Page, Paper, Placement};
