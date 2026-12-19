//! One document supplies the program. Each workspace owns its VM, session,
//! widget state and in-flight messages. The selected index is only for display.
use super::*;

pub(in super::super) struct Instances {
    panels: Vec<Panel>,
    selected: usize,
}

impl Instances {
    pub(super) fn new(first: Panel) -> Self {
        Self {
            panels: vec![first],
            selected: 0,
        }
    }
    pub(super) fn push(&mut self, next: Panel) {
        self.selected = self.panels.len();
        self.panels.push(next);
    }
    pub(in super::super) fn active(&self) -> &Panel {
        &self.panels[self.selected]
    }
    pub(super) fn active_mut(&mut self) -> &mut Panel {
        &mut self.panels[self.selected]
    }
    pub(super) fn get_mut(&mut self, number: u64) -> Option<&mut Panel> {
        self.panels.iter_mut().find(|p| p.number == number)
    }
    pub(in super::super) fn edited(&mut self) {
        for panel in &mut self.panels {
            panel.edited();
        }
    }
    pub(in super::super) fn has_draft(&self) -> bool {
        self.panels
            .iter()
            .any(|p| p.chat_pending || p.draft.is_some())
    }

    fn can_close(&self, panel: &Panel) -> bool {
        self.panels.len() > 1 && !panel.chat_pending && !panel.loading && panel.draft.is_none()
    }
}

impl Panel {
    fn can_start(&self) -> bool {
        !self.busy()
            && self.source_error.is_none()
            && self
                .frame
                .as_ref()
                .is_some_and(|f| f.screen.iter().any(|n| matches!(n, Node::Workspace { .. })))
    }

    pub(super) fn update_inbox(&mut self, screen: &[Node]) {
        let mut previous = std::mem::take(&mut self.inbox_scroll);
        let mut first = None;
        for node in screen {
            if let Node::Inbox { id, .. } = node {
                first.get_or_insert(id);
                self.inbox_scroll.insert(
                    id.clone(),
                    previous.remove(id).unwrap_or_else(ScrollHandle::new),
                );
            }
        }
        if self
            .selected_inbox
            .as_ref()
            .is_none_or(|k| !self.inbox_scroll.contains_key(k))
        {
            self.selected_inbox = first.cloned();
            self.compact_inbox = false;
        }
    }
}

impl Viewer {
    // The built-in app has no save target. Only a new, untouched book can
    // be dropped without asking. Reloading source is a developer-only action.
    pub(crate) fn edited_book(&self, number: Option<u64>) -> bool {
        self.bundled_app
            && self
                .workspace
                .as_ref()
                .and_then(|w| w.yumark_app.as_ref())
                .is_some_and(|all| {
                    all.panels.iter().any(|p| {
                        number.is_none_or(|n| n == p.number)
                            && p.frame
                                .as_ref()
                                .is_some_and(|frame| frame.revision > 1 || p.loading)
                    })
                })
    }

    pub(crate) fn app_has_draft(&self) -> bool {
        self.workspace
            .as_ref()
            .and_then(|w| w.yumark_app.as_ref())
            .is_some_and(Instances::has_draft)
    }

    pub(crate) fn app_chat_changed(&mut self, number: u64, pending: bool, cx: &mut Context<Self>) {
        if let Some(app) = self
            .instance_mut(number)
            .filter(|a| a.chat_pending != pending)
        {
            app.chat_pending = pending;
            cx.notify();
        }
    }

    pub(in super::super) fn app_focus(&self) -> Option<gpui_kit::FocusHandle> {
        self.app()
            .filter(|a| !a.source_open)
            .map(|a| a.focus.clone())
    }

    pub(crate) fn app_in_foreground(&self) -> bool {
        self.app().is_some_and(|a| !a.source_open)
    }

    pub(crate) fn app_workspace_number(&self) -> Option<u64> {
        self.app().map(|a| a.number)
    }

    pub(crate) fn app_workspaces(&self) -> Option<(String, bool, Vec<(u64, bool, bool)>)> {
        let all = self.workspace.as_ref()?.yumark_app.as_ref()?;
        let name = if self.bundled_app {
            self.locale().text("editor-app-book").to_owned()
        } else {
            self.path.file_stem()?.to_string_lossy().to_string()
        };
        Some((
            name,
            all.active().can_start(),
            all.panels
                .iter()
                .enumerate()
                .map(|(i, p)| (p.number, i == all.selected, all.can_close(p)))
                .collect(),
        ))
    }

    pub(crate) fn add_app_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.has_marked_text(cx) && self.app().is_some_and(Panel::can_start) {
            self.start_workspace_app(window, cx);
        }
    }

    pub(crate) fn select_app_workspace(
        &mut self,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_marked_text(cx) {
            return;
        }
        let Some(all) = self.workspace.as_mut().and_then(|w| w.yumark_app.as_mut()) else {
            return;
        };
        if let Some(index) = all.panels.iter().position(|p| p.number == number) {
            all.selected = index;
            if let Some(focus) = self.edit_focus(cx) {
                focus.focus(window, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn close_app_workspace(
        &mut self,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_marked_text(cx) {
            return;
        }
        let Some(all) = self.workspace.as_mut().and_then(|w| w.yumark_app.as_mut()) else {
            return;
        };
        let Some(i) = all
            .panels
            .iter()
            .position(|p| p.number == number && all.can_close(p))
        else {
            return;
        };
        all.panels.remove(i);
        if i == all.selected {
            all.selected = i.min(all.panels.len() - 1);
            if let Some(focus) = self.edit_focus(cx) {
                focus.focus(window, cx);
            }
        } else if i < all.selected {
            all.selected -= 1;
        }
        cx.notify();
    }
}
