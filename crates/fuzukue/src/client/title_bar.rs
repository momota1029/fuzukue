use std::{cell::Cell, rc::Rc};

use crate::desk_ui;
use crate::sizes::{CONTROL_HEIGHT, TARGET_GAP, touch_button};

use gpui_kit::{
    assets::IconName,
    base::{Disableable as _, ElementExt as _, InteractiveElementExt as _, Popup, Scrollbar, ScrollbarMode, Selectable as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        popover::{Popover, PopoverState},
        v_flex, ActiveTheme as _, Icon, WindowExt as _,
    },
    div,
    prelude::*,
    px, App, Bounds, Context, Decorations, Entity, Focusable as _, MouseButton, MouseDownEvent, Pixels, Role, ScrollHandle, WeakEntity, Window, WindowControlArea,
};

use super::{
    appearance::{self, Appearance},
    connections::ConnectionForm,
    document_browser::{document_roots, FolderAction},
    fonts,
    navigation::Controls,
    Client, RightArea,
};

pub(super) type FolderAnchor = Rc<Cell<Bounds<Pixels>>>;

// The initiating menu closes before the picker is drawn. Keep its visible
// trigger as the anchor below the title bar.
fn title_anchor(anchor: FolderAnchor) -> impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) {
    move |mut bounds, _, _| {
        bounds.origin.y = bounds.bottom();
        anchor.set(bounds);
    }
}

mod resident_setting;
use resident_setting::ResidentSetting;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuGroup {
    File,
    Connection,
    View,
    Developer,
}

impl MenuGroup {
    fn label(self) -> &'static str {
        match self {
            Self::File => "menu-file",
            Self::Connection => "fuzukue-client-menu-connection",
            Self::View => "menu-view",
            Self::Developer => "dev-title",
        }
    }
}

impl Client {
    pub(super) fn title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let anchor = self.main_menu_anchor.clone();
        // Keep the add button clear of Search even with client-side window
        // controls. The sidebar and settings are also available under View.
        let limits = self.rate_limit_indicator(window, cx);
        let viewport = window.viewport_size().width;
        let available = viewport - px(if limits.is_some() { 100. } else { 0. });
        // Keep the window controls, account and add menu reachable at 420 px.
        // Only split off a row when three more touch targets won't fit.
        let below = available < px(770.);
        let tab_label_max = px(224.);
        let layout = if below {
            if viewport >= px(420.) {
                // Allow for the window frame around the centered row at 420 px.
                Controls::Full((px(104.) + viewport - px(420.)).min(tab_label_max))
            } else {
                Controls::Icons
            }
        } else if available >= px(1160.) {
            Controls::Full(tab_label_max)
        } else if available >= px(880.) {
            // Grow the label with the window while keeping room for dragging.
            Controls::Text((px(80.) + available - px(880.)).min(tab_label_max))
        } else {
            Controls::Icons
        };
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        let navigation = !self.shot_before_navigation;
        #[cfg(not(all(target_os = "linux", feature = "headless-shot")))]
        let navigation = true;
        let content = h_flex()
            .id("client-title-bar")
            .h_full()
            .min_w_0()
            .flex_1()
            .justify_between()
            .gap(title_gap(window))
            .child(h_flex().id("title-menu-controls").h_full().min_w_0().gap(title_gap(window)).occlude()
                .child(div().relative().flex_none().on_prepaint(title_anchor(anchor.clone()))
                    .child(title_icon(
                        "title-main-menu",
                        self.locale.text("menu-button"),
                        Icon::new(IconName::Menu).data(include_bytes!("../../assets/icons/menu.svg")),
                    )
                    .selected(self.main_menu_open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.main_menu_open {
                            this.close_main_menu(cx);
                        } else {
                            this.main_menu_open = true;
                            cx.notify();
                        }
                    }))))
                .when(self.main_menu_open, |controls| {
                    let dropdown_bounds = Rc::new(Cell::new(None));
                    controls
                        .child(self.main_menu_bar(dropdown_bounds.clone(), anchor, window, cx))
                        .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if !dropdown_bounds.get().is_some_and(|bounds| bounds.contains(&event.position)) {
                                this.close_main_menu(cx);
                            }
                        }))
                })
                .when(!self.main_menu_open, |controls| {
                    controls.flex_none()
                        .when(available >= px(460.), |controls| controls.child(title_icon(
                            "title-toggle-sidebar",
                            self.locale.text("fuzukue-client-toggle-sidebar"),
                            Icon::new(IconName::Menu).data(include_bytes!("../../assets/icons/panels-top-left.svg")),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx)))))
                        .child(self.title_add(available < px(412.), cx))
                        .when(navigation && !below, |controls| controls.child(self.workspace_controls(layout, cx)))
                }))
            .child(title_drag_region(window, cx))
            .child(h_flex().id("title-tools").h_full().gap(title_gap(window)).occlude()
                .when(available < px(370.), |tools| tools.min_w_0().overflow_x_scroll())
                .child(title_icon(
                    "search-tabs",
                    self.locale.text("fuzukue-client-search"),
                    Icon::new(IconName::Search).data(include_bytes!("../../assets/icons/search.svg")),
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_search(window, cx))))
                .children(limits)
                .child(self.github_account(cx))
                .when(available >= px(412.), |buttons| buttons.child(title_icon(
                    "title-settings",
                    self.locale.text("fuzukue-client-global-settings"),
                    Icon::new(IconName::Menu).data(include_bytes!("../../assets/icons/settings.svg")),
                )
                .on_click(cx.listener(|this, _, window, cx| this.global_settings(window, cx))))));
        let title = touch_title_bar(content, window, cx, move |window, cx| {
            if view.update(cx, |this, cx| this.window_can_close(cx)).unwrap_or(false) {
                window.remove_window();
            }
        });
        v_flex().w_full().flex_none().child(title)
            .when(navigation && below, |stack| stack.child(h_flex().id("workspace-navigation-row").w_full().h(CONTROL_HEIGHT)
                .bg(cx.theme().sidebar).justify_center().occlude()
                .child(self.workspace_controls(layout, cx))))
    }

    fn main_menu_bar(
        &self,
        dropdown_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        anchor: FolderAnchor,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let groups = [MenuGroup::File, MenuGroup::Connection, MenuGroup::View]
            .into_iter()
            .chain(self.developer.as_ref().map(|_| MenuGroup::Developer));
        let viewport = window.viewport_size();
        h_flex()
            .id("main-menu-bar")
            .role(Role::MenuBar)
            .h_full()
            .min_w_0()
            .overflow_x_scroll()
            .children(groups.map(|group| {
                let active = self.main_menu_group == Some(group);
                let trigger = div()
                    .id(("main-menu-trigger", group as usize))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.main_menu_open && this.main_menu_group != Some(group) {
                            this.main_menu_group = Some(group);
                            cx.notify();
                        }
                    }))
                    .child(touch_button(group.label())
                        .ghost()
                        .role(Role::MenuItem)
                        .label(self.locale.text(group.label()))
                        .selected(active)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // Use the displayed state if pointer entry and activation share a frame.
                            this.main_menu_group = if active {
                                None
                            } else {
                                Some(group)
                            };
                            cx.notify();
                        })));
                Popup::new(("main-menu-popup", group as usize), trigger)
                    .flex_none()
                    .when(active, |popup| {
                        let bounds = dropdown_bounds.clone();
                        popup.content(v_flex()
                            .id("main-menu-dropdown")
                            .w(if group == MenuGroup::Developer { px(340.) } else { px(280.) })
                            .max_w(viewport.width - px(16.))
                            .max_h(viewport.height - px(60.))
                            .overflow_y_scroll()
                            .p_1()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().popover)
                            .shadow_md()
                            .occlude()
                            .on_prepaint(move |area, _, _| bounds.set(Some(area)))
                            .child(self.main_menu_contents(group, anchor.clone(), cx)))
                    })
            }))
    }

    fn main_menu_contents(&self, group: MenuGroup, anchor: FolderAnchor, cx: &Context<Self>) -> gpui_kit::AnyElement {
        let item = |id, key| touch_button(id).ghost().label(self.locale.text(key));
        let items = match group {
            MenuGroup::Developer => return self.developer_menu(cx),
            MenuGroup::File => {
                let mut items = Vec::from(self.file_actions(None, anchor, cx));
                items.push(item("open-path", "fuzukue-client-open-path")
                    .on_click(self.menu_action(None, cx, Client::pick_document_path)));
                items.push(self.files_pane_action(None, "fuzukue-client-files-open-main", cx));
                items.push(item("open-files-right", "fuzukue-client-files-open-right")
                    .on_click(self.menu_action(None, cx, |this, window, cx| {
                        this.open_files(super::files_tab::Pane::Right, window, cx);
                    })));
                items.push(item("add-folder", "fuzukue-client-add-folder")
                    .on_click(self.menu_action(None, cx, Client::pick_reference_folder)));
                items
            }
            MenuGroup::Connection => {
                let items = vec![item("add-server-connection", "fuzukue-client-add-server-connection")
                    .on_click(self.menu_action(None, cx, |this, window, cx| {
                        this.connection_dialog(window, cx);
                    }))];
                #[cfg(any(windows, all(target_os = "linux", feature = "headless-shot")))]
                let items = {
                    let mut items = items;
                    #[cfg(windows)]
                    let native = cx.try_global::<super::enrollment_commands::NativeEnrollment>().is_some();
                    #[cfg(not(windows))]
                    let native = false;
                    if self.launcher.is_some()
                        && !native
                        && super::remote_enrollment::configured().is_none()
                    {
                        items.push(item("choose-client-connection", "fuzukue-client-choose-connection")
                            .disabled(self.tabs.iter().any(|tab| tab.is_saving(cx) || tab.has_unsaved_changes(cx)))
                            .on_click(self.menu_action(None, cx, |this, window, cx| {
                                if let Some(launcher) = &this.launcher {
                                    let _ = launcher.update(cx, |launcher, cx| launcher.choose_connection(window, cx));
                                }
                            })));
                    }
                    #[cfg(windows)]
                    if native {
                        items.push(item("send-client-key", "fuzukue-client-send-key")
                            .on_click(self.menu_action(None, cx, |this, window, cx| { this.send_key_dialog(window, cx); })));
                    }
                    items
                };
                items
            }
            MenuGroup::View => vec![
                item("toggle-sidebar", "fuzukue-client-toggle-sidebar")
                    .on_click(self.menu_action(None, cx, |this, window, cx| { this.toggle_sidebar(window, cx); })),
                item("reference-toggle", "fuzukue-client-references")
                    .on_click(self.menu_action(None, cx, |this, _, cx| {
                        this.toggle_right_area(RightArea::References, cx);
                    })),
                item("history-toggle", "fuzukue-client-git-history")
                    .on_click(self.menu_action(None, cx, |this, _, cx| {
                        this.toggle_right_area(RightArea::History, cx);
                    })),
                item("inbox", "fuzukue-client-inbox")
                    .disabled(self.selected.is_none())
                    .on_click(self.menu_action(None, cx, |this, _, cx| {
                        this.toggle_right_area(RightArea::Inbox, cx);
                    })),
                desk_ui::action("global-settings", desk_ui::SETTINGS, self.locale.text("fuzukue-client-global-settings"), cx)
                    .on_click(self.menu_action(None, cx, Client::global_settings)),
            ],
        };
        v_flex().flex_none().children(items.into_iter().map(|item| {
            item.w_full().justify_start().role(Role::MenuItem)
        })).into_any_element()
    }

    pub(super) fn close_main_menu(&mut self, cx: &mut Context<Self>) {
        self.main_menu_open = false;
        self.main_menu_group = None;
        cx.notify();
    }

    fn title_add(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let anchor = FolderAnchor::default();
        div().relative().flex_none().on_prepaint(title_anchor(anchor.clone()))
            .child(Popover::new("title-add-popover")
                .open(self.add_menu_open)
                .on_open_change({
                    let view = cx.weak_entity();
                    move |open, _, cx| {
                        let _ = view.update(cx, |client, cx| {
                            client.add_menu_open = *open;
                            cx.notify();
                        });
                    }
                })
                .trigger(title_icon(
                    "title-add",
                    self.locale.text("fuzukue-client-add"),
                    Icon::new(IconName::Plus).data(include_bytes!("../../assets/icons/plus.svg")),
                ))
                .content(move |_, window, cx| {
                    let popup = cx.weak_entity();
                    view.update(cx, |this, cx| this.title_add_menu(&popup, anchor.clone(), compact, window, cx).into_any_element())
                        .unwrap_or_else(|_| div().into_any_element())
                }))
    }

    fn title_add_menu(
        &self, popup: &WeakEntity<PopoverState>, anchor: FolderAnchor, compact: bool,
        window: &Window, cx: &Context<Self>,
    ) -> impl IntoElement {
        let [chat, memo, file, folder, create] = self.file_actions(Some(popup), anchor, cx);
        let desk = desk_ui::action("open-research", desk_ui::BOOK, self.locale.text("research-open"), cx)
            .on_click(self.menu_action(Some(popup), cx, Client::workspace_home));
        let folders = self.locale.text("workspace-folders");
        let hint = self.locale.text("workspace-folders-hint");
        let workspace = touch_button("workspace-folders").ghost().h(px(58.)).w_full()
            .accessibility_label(format!("{folders} · {hint}"))
            .child(desk_ui::context(desk_ui::FOLDER, folders.into(), None, hint.into(), cx))
            .on_click(self.menu_action(Some(popup), cx, Client::pick_reference_folder));
        let bounds = FolderAnchor::default();
        let record = bounds.clone();
        let hover = bounds.clone();
        let parent = popup.clone();
        let tap_parent = popup.clone();
        let browse = self.locale.text("workspace-browse");
        let files = self.files_pane_action(Some(popup), "menu-files-tab", cx);
        let browse_row = h_flex().id("browse-workspace-row").w_full()
            .on_prepaint(move |area, _, _| record.set(area))
            .on_hover(cx.listener(move |this, over: &bool, window, cx| {
                if *over && !window.last_input_was_touch() && !window.last_input_was_keyboard() {
                    this.browse_workspace(hover.get(), parent.clone(), window, cx);
                }
            }))
            .child(create.flex_1().min_w_0())
            .child(touch_button("browse-workspace").ghost().flex_none()
                .icon(Icon::default().data(include_bytes!("../../assets/icons/chevron-right.svg")))
                .accessibility_label(browse).tooltip(browse)
                .disabled(!self.tabs_available())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.browse_workspace(bounds.get(), tap_parent.clone(), window, cx);
                })));
        v_flex().id("title-add-menu").w(px(276.)).gap(TARGET_GAP)
            .max_h((window.viewport_size().height - px(120.)).max(CONTROL_HEIGHT))
            .overflow_y_scroll()
            .child(desk_ui::group(cx).flex_none()
                .children([chat, memo, desk].map(|action| action.w_full())))
            .child(desk_ui::group(cx).flex_none()
                .child(workspace)
                .children([file, folder, files].map(|action| action.w_full()))
                .child(browse_row))
            .when(compact, |menu| menu.child(
                desk_ui::action("add-settings", desk_ui::SETTINGS,
                    self.locale.text("fuzukue-client-global-settings"), cx)
                    .flex_none().w_full()
                    .on_click(self.menu_action(Some(popup), cx, Client::global_settings))))
    }

    fn file_actions(&self, popup: Option<&WeakEntity<PopoverState>>, anchor: FolderAnchor, cx: &Context<Self>) -> [Button; 5] {
        let locale = self.locale;
        let [file, folder, create] = self.folder_actions(popup, anchor, cx);
        [
            desk_ui::action("new-thread", desk_ui::CHAT, locale.text("fuzukue-client-new-thread"), cx)
                .disabled(!self.tabs_available())
                .on_click(self.menu_action(popup, cx, |this, window, cx| { this.create_thread(window, cx); })),
            desk_ui::action("new-memo", include_bytes!("../../assets/icons/file-text.svg"),
                locale.text("fuzukue-client-new-memo"), cx)
                .disabled(!self.tabs_available())
                .on_click(self.menu_action(popup, cx, |this, window, cx| { this.create_memo(window, cx); })),
            file, folder, create,
        ]
    }

    fn files_pane_action(&self, popup: Option<&WeakEntity<PopoverState>>, key: &'static str, cx: &Context<Self>) -> Button {
        desk_ui::action("open-files-main", include_bytes!("../../assets/icons/layout-list.svg"), self.locale.text(key), cx)
            .on_click(self.menu_action(popup, cx, |this, window, cx| {
                this.open_files(super::files_tab::Pane::Main, window, cx);
            }))
    }

    fn folder_actions(&self, popup: Option<&WeakEntity<PopoverState>>, anchor: FolderAnchor, cx: &Context<Self>) -> [Button; 3] {
        let supported = self.tab_session.as_ref().is_some_and(|session| session.can_create_file(self.address));
        let label = self.locale.text("menu-new-file");
        let open_anchor = anchor.clone();
        let file_anchor = anchor.clone();
        [
            desk_ui::action("open-file", include_bytes!("../../assets/icons/file-pen-line.svg"),
                self.locale.text("fuzukue-client-open-file"), cx)
                .on_click(self.menu_action(popup, cx, move |this, window, cx| {
                    this.pick_folder(FolderAction::OpenFile, file_anchor.get(), window, cx);
                })),
            desk_ui::action("open-folder", desk_ui::FOLDER, self.locale.text("menu-open-folder"), cx)
                .on_click(self.menu_action(popup, cx, move |this, window, cx| {
                    this.pick_folder(FolderAction::Open, open_anchor.get(), window, cx);
                })),
            touch_button("new-workspace-file").ghost().justify_start()
                .accessibility_label(if supported { label.to_owned() } else {
                    format!("{label} · {}", self.locale.text("file-create-update"))
                })
                .when_else(supported, |button| button.child(h_flex().w_full().gap_3()
                    .child(desk_ui::icon(include_bytes!("../../assets/icons/plus.svg"), cx))
                    .child(label)), |button| button.h(px(52.)).child(desk_ui::context(
                        include_bytes!("../../assets/icons/plus.svg"), label.into(), None,
                        self.locale.text("file-create-update").into(), cx)))
                .disabled(!supported || !self.tabs_available())
                .on_click(self.menu_action(popup, cx, move |this, window, cx| {
                    this.pick_folder(FolderAction::Create, anchor.get(), window, cx);
                })),
        ]
    }

    fn menu_action(
        &self,
        popup: Option<&WeakEntity<PopoverState>>,
        cx: &Context<Self>,
        action: impl Fn(&mut Client, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        let popup = popup.cloned();
        let view = cx.weak_entity();
        move |_, window, cx| {
            if let Some(popup) = &popup {
                let _ = popup.update(cx, |menu, cx| menu.dismiss(window, cx));
            }
            let _ = view.update(cx, |this, cx| {
                this.close_main_menu(cx);
                action(this, window, cx);
            });
        }
    }

    pub(super) fn connection_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.locale;
        let path = self.connection_file.clone();
        let form = ConnectionForm::new(window, cx);
        let focus = form.name.read(cx).focus_handle(cx);
        let current = self.address.to_string();
        let error: Entity<Option<String>> = cx.new(|_| None);
        window.open_dialog(cx, move |dialog, w, cx| {
            let current_error = error.read(cx).clone();
            let error = error.clone();
            let save = form.clone();
            let path = path.clone();
            dialog.close_button(false)
                .title(desk_ui::dialog_title(desk_ui::SERVER,
                    locale.text("fuzukue-client-add-server-connection"), locale, cx))
                .w(desk_ui::dialog_width(w, 500.))
                .on_ok(|_, _, _| false)
                .child(v_flex().gap_3()
                    .child(desk_ui::group(cx).p_2().child(desk_ui::context(
                        desk_ui::SERVER, current.clone(), None, locale.text("workspace-current-server").into(), cx)))
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).whitespace_normal()
                        .child(locale.text("workspace-save-server")))
                    .child(form.name_field(locale))
                    .child(form.address_field(locale))
                    .children(current_error.map(|message| div().id("connection-save-error")
                        .text_sm().text_color(cx.theme().danger).child(message)))
                    .child(desk_ui::actions()
                        .child(touch_button("cancel-server-connection").ghost()
                            .label(locale.text("fuzukue-client-folder-cancel"))
                            .on_click(|_, w, cx| w.close_dialog(cx)))
                        .child(touch_button("save-server-connection")
                            .primary()
                            .label(locale.text("fuzukue-client-connection-save"))
                            .on_click(move |_, w, cx| match save.save(&path, locale, cx) {
                                Ok(address) => {
                                    w.close_dialog(cx);
                                    let mut args = fuzukue_i18n::FluentArgs::new();
                                    args.set("address", address.to_string());
                                    desk_ui::feedback::<ConnectionForm>(
                                        locale.format("workspace-server-saved", &args), true, w, cx);
                                }
                                Err(message) => error.update(cx, |error, cx| {
                                    *error = Some(message);
                                    cx.notify();
                                }),
                            }))))
        });
        focus.focus(window, cx);
    }

    pub(super) fn global_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.address;
        let locale = self.locale;
        let sounds = self.sound_setting.clone();
        let resident = ResidentSetting::open(self.locale, cx);
        let models = super::chat_settings::RoleModels::open(self, None, cx);
        let defaults = super::chat_settings::ChatDefaultsPanel::open(self, cx);
        let environments = SettingsEnvironments::open(address, locale, cx);
        let scroll = ScrollHandle::new();
        window.open_dialog(cx, move |dialog, window, cx| {
            let settings = sounds.read(cx);
            let enabled = settings.enabled;
            let sound_error = settings.error.clone();
            let watch_status = settings.watch_status;
            let event_count = settings.event_count;
            let playback = settings.playback.clone();
            let test_sounds = sounds.clone();
            let sounds = sounds.clone();
            dialog
                .close_button(false).title(desk_ui::dialog_title(
                    desk_ui::SETTINGS, locale.text("fuzukue-client-global-settings"), locale, cx,
                ))
                .w(desk_ui::dialog_width(window, 500.))
                .on_ok(|_, _, _| false)
                .child(
                    v_flex()
                        .relative()
                        .min_h_0()
                        .overflow_hidden()
                        .child(
                            v_flex()
                                .id("global-settings-content")
                                .min_h_0()
                                .max_h(window.viewport_size().height * 0.72)
                                .overflow_y_scroll()
                                .track_scroll(&scroll)
                                .gap_3()
                                .pr(Scrollbar::width() + TARGET_GAP)
                                .children(resident.clone())
                                .child(desk_ui::section(locale.text("desktop-chat-defaults"), cx)
                                    .child(defaults.clone()))
                                .child(desk_ui::section(locale.text("fuzukue-client-model-defaults"), cx)
                                    .child(models.clone()))
                                .child(desk_ui::section(locale.text("fuzukue-client-theme"), cx)
                                    .child(h_flex().flex_wrap().gap_2()
                                        .child(
                                            touch_button("theme-light")
                                                .ghost().selected(!cx.theme().is_dark())
                                                .label(locale.text("fuzukue-client-theme-light"))
                                                .on_click(|_, window, cx| {
                                                    appearance::select(Appearance::Light, window, cx)
                                                }),
                                        )
                                        .child(
                                            touch_button("theme-dark")
                                                .ghost().selected(cx.theme().is_dark())
                                                .label(locale.text("fuzukue-client-theme-dark"))
                                                .on_click(|_, window, cx| {
                                                    appearance::select(Appearance::Dark, window, cx)
                                                }),
                                        ))
                                    .child(fonts::controls(fonts::Target::Ui, locale, cx))
                                    .child(fonts::controls(fonts::Target::Editing, locale, cx)))
                                .child(desk_ui::section(locale.text("desktop-notifications"), cx)
                                    .child(h_flex().gap_2().flex_wrap()
                                        .child(locale.text("fuzukue-client-notification-sounds"))
                                        .child(touch_button("notification-sounds")
                                            .label(locale.text(if enabled {
                                                "fuzukue-client-notification-sounds-on"
                                            } else {
                                                "fuzukue-client-notification-sounds-off"
                                            }))
                                            .ghost().selected(enabled)
                                            .on_click(move |_, _, cx| {
                                                sounds.update(cx, |setting, cx| {
                                                    setting.toggle();
                                                    cx.notify();
                                                });
                                            })))
                                    .child(touch_button("test-notification-sound")
                                        .label(locale.text("fuzukue-client-sound-test"))
                                        .on_click(move |_, window, cx| {
                                            test_sounds.update(cx, |setting, cx| setting.play(window, cx));
                                        }))
                                    .child(div().text_sm().child(format!("{}: {} · {}: {}",
                                        locale.text("fuzukue-client-sound-watch"),
                                        locale.text(match watch_status {
                                            super::alerts::WatchStatus::Ready => "fuzukue-client-sound-watch-ready",
                                            super::alerts::WatchStatus::Unsupported => "fuzukue-client-sound-watch-unsupported",
                                            super::alerts::WatchStatus::Reconnecting => "fuzukue-client-sound-watch-reconnecting",
                                            super::alerts::WatchStatus::Connecting => "fuzukue-client-sound-watch-connecting",
                                        }),
                                        locale.text("fuzukue-client-sound-events"), event_count)))
                                    .children(playback.map(|status| {
                                        use super::alerts::Playback;
                                        let feedback = div().id("notification-sound-feedback").text_sm();
                                        match status {
                                            #[cfg(any(target_os = "linux", target_os = "windows"))]
                                            Playback::Playing => feedback.child(locale.text("fuzukue-client-sound-playing")),
                                            Playback::Requested => feedback.child(locale.text("fuzukue-client-sound-requested")),
                                            Playback::Failed(error) => feedback.text_color(cx.theme().danger).child(format!(
                                                "{}: {error}",
                                                locale.text("fuzukue-client-sound-failed"),
                                            )),
                                        }
                                    }))
                                    .children(sound_error.map(|error| desk_ui::status(error, true, cx))))
                                .child(environments.clone()),
                        )
                        .child(
                            Scrollbar::vertical(&scroll).mode(ScrollbarMode::Always),
                        ),
                )
        });
    }
}

struct SettingsEnvironments {
    address: std::net::SocketAddr,
    locale: fuzukue_i18n::Locale,
    roots: Option<Result<Vec<String>, ()>>,
}

impl SettingsEnvironments {
    fn open(address: std::net::SocketAddr, locale: fuzukue_i18n::Locale, cx: &mut Context<Client>) -> Entity<Self> {
        cx.new(|cx| {
            let mut view = Self { address, locale, roots: None };
            view.refresh(cx);
            view
        })
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let address = self.address;
        self.roots = None;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = document_roots(address).await
                .map(|roots| roots.into_iter().map(|root| root.name).collect())
                .map_err(|_| ());
            let _ = view.update(cx, |this, cx| {
                this.roots = Some(result);
                cx.notify();
            });
        }).detach();
    }
}

impl Render for SettingsEnvironments {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = self.locale;
        let panel = desk_ui::section(locale.text("desktop-connection"), cx)
            .child(desk_ui::context(desk_ui::SERVER, self.address.to_string(), None,
                locale.text("workspace-current-server").into(), cx));
        match &self.roots {
            None => panel.child(desk_ui::status(locale.text("fuzukue-client-search-loading"), false, cx)),
            Some(Ok(names)) if !names.is_empty() => panel.children(names.iter().map(|name| {
                h_flex().gap_2().text_sm().child(desk_ui::icon(desk_ui::FOLDER, cx))
                    .child(div().flex_1().min_w_0().child(name.clone()))
            })),
            Some(result) => {
                let key = if result.is_err() { "desktop-environments-error" } else { "fuzukue-client-no-toryos" };
                panel.child(desk_ui::status(locale.text(key), result.is_err(), cx))
                    .child(desk_ui::actions().child(touch_button("settings-retry").outline()
                        .label(locale.text("fuzukue-client-refresh"))
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))))
            }
        }
    }
}

fn title_icon(id: &'static str, label: &'static str, icon: Icon) -> Button {
    touch_button(id)
        .ghost()
        .icon(icon)
        .tooltip(label)
        .accessibility_label(label)
}

pub(super) fn title_drag_region(window: &mut Window, cx: &mut App) -> impl IntoElement {
    let drag = window.use_keyed_state("title-drag", cx, |_, _| std::cell::Cell::new(false));
    div()
        .id("title-drag")
        .h_full()
        .flex_1()
        .window_control_area(WindowControlArea::Drag)
        .on_double_click(|_, window, _| {
            if cfg!(target_os = "macos") {
                window.titlebar_double_click();
            } else if !cfg!(target_os = "windows") {
                window.zoom_window();
            }
        })
        .on_mouse_down(MouseButton::Left, {
            let drag = drag.clone();
            move |_, _, cx| drag.read(cx).set(true)
        })
        .on_mouse_move(move |event, window, cx| {
            let dragging = drag.read(cx).replace(false);
            if !cfg!(target_os = "windows") && dragging && event.pressed_button == Some(MouseButton::Left) {
                window.start_window_move();
            }
        })
        .on_mouse_down(MouseButton::Right, |event, window, _| {
            if cfg!(target_os = "linux") {
                window.show_window_menu(event.position);
            }
        })
}

fn title_gap(window: &Window) -> Pixels {
    // Keep all 44 px controls separate when rate limits stack vertically.
    if window.viewport_size().width < px(620.) { px(2.) } else { TARGET_GAP }
}

pub(super) fn touch_title_bar(
    content: impl IntoElement,
    window: &Window,
    cx: &App,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui_kit::Div {
    let bar = h_flex()
        .h(CONTROL_HEIGHT)
        .flex_none()
        .gap(title_gap(window))
        .pl(if cfg!(target_os = "macos") { px(80.) } else { title_gap(window) })
        .pr(title_gap(window))
        .bg(cx.theme().sidebar)
        .child(content);

    if cfg!(target_os = "macos") || cfg!(target_family = "wasm")
        || (cfg!(target_os = "linux") && !matches!(window.window_decorations(), Decorations::Client { .. }))
    {
        return bar;
    }

    let supported = window.window_controls();
    let (zoom_id, zoom_label, zoom_icon) = if window.is_maximized() {
        ("restore", "Restore", IconName::WindowRestore)
    } else {
        ("maximize", "Maximize", IconName::WindowMaximize)
    };
    let control = |button: Button, area| {
        div()
            .when(cfg!(target_os = "windows"), |control| control.window_control_area(area))
            .child(button)
    };
    bar.child(h_flex()
        .gap(title_gap(window))
        .flex_none()
        .when(supported.minimize, |row| {
            row.child(control(
                title_icon("minimize", "Minimize", Icon::new(IconName::WindowMinimize))
                    .on_click(|_, window, _| window.minimize_window()),
                WindowControlArea::Min,
            ))
        })
        .when(supported.maximize, |row| {
            row.child(control(
                title_icon(zoom_id, zoom_label, Icon::new(zoom_icon))
                    .on_click(|_, window, _| window.zoom_window()),
                WindowControlArea::Max,
            ))
        })
        .child(control(
            title_icon("close", "Close", Icon::new(IconName::WindowClose))
                .on_click(move |_, window, cx| close(window, cx)),
            WindowControlArea::Close,
        )))
}
