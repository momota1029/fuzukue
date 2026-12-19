//! Running documents stay in the same tab session as ordinary documents.
//! The app owns its workspace numbers. Never use their row indices as keys.
use super::*;
use crate::rich_document::Viewer;
use gpui_kit::{base::Selectable as _, EntityId};

pub(super) const ICON: &[u8] = include_bytes!("../../../assets/icons/panels-top-left.svg");
const PLUS: &[u8] = include_bytes!("../../../assets/icons/plus.svg");

pub(super) struct AppTabs {
    owner: EntityId,
    title: String,
    can_add: bool,
    rows: Vec<(u64, bool, bool)>,
    pub(super) chat_pending: bool,
}

pub(super) fn section(rows: Vec<AnyElement>, cx: &Context<Client>) -> impl IntoElement {
    h_flex()
        .id("sidebar-apps")
        .flex_none()
        .w_full()
        .h(TOUCH_TARGET + px(10.))
        .px_1()
        .border_t_1()
        .border_color(cx.theme().border)
        .py_1()
        .gap(px(2.))
        .overflow_x_scroll()
        .children(rows)
}

impl AppTabs {
    pub(super) fn read(client: &Client, tab: &Tab, cx: &Context<Client>) -> Option<Self> {
        Self::for_viewer(client, tab.viewer.as_ref()?, cx)
    }

    pub(super) fn for_viewer(
        client: &Client,
        viewer: &Entity<Viewer>,
        cx: &Context<Client>,
    ) -> Option<Self> {
        let (title, can_add, mut rows) = viewer.read(cx).app_workspaces()?;
        let id = viewer.entity_id();
        let mut chat_pending = false;
        let multiple = rows.len() > 1;
        for (number, _, can_close) in &mut rows {
            let pending = client.app_chat_pending(id, *number, cx);
            chat_pending |= pending;
            *can_close &= multiple && !pending;
        }
        Some(Self {
            owner: viewer.entity_id(),
            title,
            can_add,
            rows,
            chat_pending,
        })
    }

    pub(super) fn switcher(
        &self,
        client: &Client,
        index: usize,
        tab: &Tab,
        cx: &Context<Client>,
    ) -> AnyElement {
        let owner = self.owner;
        let label = tab.document.as_ref().map_or_else(
            || self.title.clone(),
            |doc| doc.locator.relative_path.clone(),
        );
        let selected = client.sidebar_active(index);
        touch_button(format!("switch-app-{index}"))
            .ghost()
            .flex_none()
            .gap_1()
            .px_2()
            .selected(selected)
            .toggled(selected)
            .disabled(!client.tabs_available())
            .accessibility_label(label.clone())
            .tooltip(label)
            .child(desk_ui::icon(ICON, cx))
            .child(
                div()
                    .max_w(px(90.))
                    .truncate()
                    .text_sm()
                    .child(self.title.clone()),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if !window.has_marked_text(cx) && this.tabs_available() {
                    if let Some(i) = this.tabs.iter().position(|t| {
                        t.viewer.as_ref().is_some_and(|v| {
                            v.entity_id() == owner && v.read(cx).app_workspace_number().is_some()
                        })
                    }) {
                        this.activate_tab(i, window, cx);
                    }
                }
            }))
            .into_any_element()
    }

    pub(super) fn workspaces(self, client: &Client, cx: &Context<Client>) -> AnyElement {
        let owner = self.owner;
        let theme = cx.theme();
        let fg = theme.sidebar_foreground;
        let label = client.locale.text("editor-app-add-workspace");
        let available = client.tabs_available() && client.activating.is_none();
        let add = icon_button("add-app-workspace", label, PLUS, fg, theme.ring)
            .disabled(!available || !self.can_add)
            .when(!available || !self.can_add, |button| button.opacity(0.36))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.workspace_action(owner, Action::Add, window, cx);
            }));
        v_flex()
            .id("app-workspaces")
            .flex_none()
            .pb_2()
            .border_b_1()
            .border_color(theme.border)
            .w_full()
            .child(
                sidebar_tab_row()
                    .pl(px(16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(client.locale.text("editor-app-workspaces")),
                    )
                    .child(add),
            )
            .children(self.rows.into_iter().map(|(number, selected, can_close)| {
                let mut args = fuzukue_i18n::FluentArgs::new();
                args.set("number", number.to_string());
                let title = client.locale.format("editor-app-workspace", &args);
                args.set("title", title.clone());
                let close = client.locale.format("fuzukue-client-close-tab", &args);
                let ink = if selected {
                    theme.sidebar_accent_foreground
                } else {
                    fg
                };
                sidebar_tab_row()
                    .id(format!("app-workspace-row-{number}"))
                    .pl(px(14.))
                    .child(sidebar_tab_background(selected, ink, cx))
                    .child(
                        sidebar_tab_button(format!("app-workspace-{number}"), ink, cx)
                            .accessibility_label(title.clone())
                            .tooltip(title.clone())
                            .selected(selected)
                            .toggled(selected)
                            .disabled(!available)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_left()
                                    .child(title),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.workspace_action(owner, Action::Select(number), window, cx);
                            })),
                    )
                    .child(
                        icon_button(
                            format!("close-app-workspace-{number}"),
                            &close,
                            CLOSE,
                            ink,
                            theme.ring,
                        )
                        .disabled(!available || !can_close)
                        .when(!available || !can_close, |button| button.opacity(0.36))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.workspace_action(owner, Action::Close(number), window, cx);
                            },
                        )),
                    )
            }))
            .into_any_element()
    }
}

enum Action {
    Add,
    Select(u64),
    Close(u64),
    Discard(u64),
}

impl Client {
    pub(super) fn book_launcher(&self, cx: &Context<Self>) -> AnyElement {
        let label = self.locale.text("editor-app-book");
        touch_button("launch-book")
            .ghost()
            .flex_none()
            .gap_1()
            .px_2()
            .selected(self.book_active)
            .toggled(self.book_active)
            .disabled(!self.tabs_available())
            .accessibility_label(label)
            .tooltip(label)
            .child(desk_ui::icon(
                include_bytes!("../../../assets/icons/book-open.svg"),
                cx,
            ))
            .child(div().text_sm().child(label))
            .on_click(cx.listener(|this, _, w, cx| this.open_book(w, cx)))
            .into_any_element()
    }

    pub(crate) fn open_book(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs_available()
            || self.activating.is_some()
            || window.has_marked_text(cx)
            || !Viewer::apps_configured()
        {
            return;
        }
        self.flush_desk_position(cx);
        self.local_selection_version += 1;
        self.sidebar.dismiss_overlay(window);
        self.leave_research(window, cx);
        self.files_panes.active = None;
        self.sidebar_search.visible = false;
        self.clear_conversation();
        self.select_right_area(None, cx);
        self.book_active = true;
        self.work_history.visit(crate::navigation::Place::Book);
        if let Some(viewer) = &self.book {
            if let Some(focus) = viewer.read(cx).edit_focus(cx) {
                focus.focus(window, cx);
            }
        } else {
            let viewer =
                cx.new(|cx| Viewer::book(self.locale, self.yumark_drafts.clone(), window, cx));
            cx.observe(&viewer, |_, _, cx| cx.notify()).detach();
            self.book = Some(viewer);
        }
        cx.notify();
    }

    pub(crate) fn discard_book(
        &mut self,
        key: crate::app_chat::AppKey,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace_action(key.0, Action::Discard(key.1), w, cx);
    }

    fn workspace_action(
        &mut self,
        owner: EntityId,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_search.visible
            || !self.tabs_available()
            || self.activating.is_some()
            || window.has_marked_text(cx)
        {
            return;
        }
        // The tab, draft or pending send may have changed after painting.
        let Some((viewer, _)) = self.active_app_host() else {
            return;
        };
        let Some(app) = AppTabs::for_viewer(self, viewer, cx).filter(|app| app.owner == owner)
        else {
            return;
        };
        let allowed = match action {
            Action::Add => app.can_add,
            Action::Select(n) => app.rows.iter().any(|&(id, _, _)| id == n),
            Action::Close(n) | Action::Discard(n) => {
                app.rows.iter().any(|&(id, _, close)| id == n && close)
            }
        };
        if !allowed {
            return;
        }
        let viewer = viewer.clone();
        self.sidebar.dismiss_overlay(window);
        if let Action::Close(n) = &action {
            if viewer.read(cx).edited_book(Some(*n)) {
                self.close_request = Some(crate::tabs::CloseRequest::Book((owner, *n)));
                cx.notify();
                return;
            }
        }
        if let Action::Close(n) | Action::Discard(n) = &action {
            self.app_chats.remove(&(owner, *n));
        }
        viewer.update(cx, |viewer, cx| match action {
            Action::Add => viewer.add_app_workspace(window, cx),
            Action::Select(n) => viewer.select_app_workspace(n, window, cx),
            Action::Close(n) | Action::Discard(n) => viewer.close_app_workspace(n, window, cx),
        });
        cx.notify();
    }
}
