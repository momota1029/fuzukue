use std::{cell::Cell, rc::Rc};

use fuzukue_proto::ThreadView;
use gpui_kit::{
    base::{Disableable as _, ElementExt as _}, component::h_flex, prelude::*, Bounds, Context,
};

use crate::{icons::Symbol, sidebar::tree_row_button, Workbench};

impl Workbench {
    pub(super) fn thread_materials_button(&self, thread: &ThreadView, workspace: Option<String>, cx: &Context<Self>) -> impl IntoElement {
        let session = thread.id.clone();
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let record = bounds.clone();
        h_flex().flex_none().self_stretch().on_prepaint(move |anchor, _, _| record.set(anchor))
            .child(tree_row_button(format!("thread-materials-{session}"), Symbol::Plus, tr!("thread-documents"), cx)
                .disabled(workspace.is_some() && self.protocol < fuzukue_proto::STOP_THREAD_PROTOCOL)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_file_flyout(workspace.clone(), crate::file_browser::FileOperation::Materials(session.clone()), bounds.get(), window, cx);
                })))
    }
}
