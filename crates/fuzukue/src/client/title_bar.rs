use std::{cell::Cell, rc::Rc};

use crate::sizes::{CONTROL_HEIGHT, TARGET_GAP, touch_button};

use fuzukue_server_protocol::{ReferenceFolder, Request, Response};
use gpui_kit::{
    assets::IconName,
    base::{Disableable as _, ElementExt as _, InteractiveElementExt as _, Popup, Scrollbar, ScrollbarMode, Selectable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        popover::{Popover, PopoverState},
        v_flex, ActiveTheme as _, Icon, WindowExt as _,
    },
    div,
    prelude::*,
    px, App, Bounds, Context, Decorations, Entity, MouseButton, MouseDownEvent, Pixels, Role, ScrollHandle, WeakEntity, Window, WindowControlArea,
};

use super::{
    appearance::{self, Appearance},
    connections::ConnectionForm,
    document_browser::{document_roots, DocumentBrowser, FolderAction},
    fonts,
    navigation::Controls,
    unexpected, wire, Client, RightArea,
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
        let available = window.viewport_size().width - px(if limits.is_some() { 100. } else { 0. });
        // Keep the window controls, account and add menu reachable at 420 px.
        // Only split off a row when three more touch targets won't fit.
        let below = available < px(770.);
        let layout = if below {
            if window.viewport_size().width >= px(420.) { Controls::Full } else { Controls::Icons }
        } else if available >= px(980.) {
            Controls::Full
        } else if available >= px(880.) {
            Controls::Text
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
                        .child(self.title_add(cx))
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
            .when(navigation && below, |stack| stack.child(h_flex().w_full().h(CONTROL_HEIGHT)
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
                let (mut items, create) = self.file_actions(None, anchor, cx);
                items.push(create);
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
                item("global-settings", "fuzukue-client-global-settings")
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

    fn title_add(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let anchor = FolderAnchor::default();
        div().relative().flex_none().on_prepaint(title_anchor(anchor.clone()))
            .child(Popover::new("title-add-popover")
                .trigger(title_icon(
                    "title-add",
                    self.locale.text("fuzukue-client-add"),
                    Icon::new(IconName::Plus).data(include_bytes!("../../assets/icons/plus.svg")),
                ))
                .content(move |_, _, cx| {
                    let popup = cx.weak_entity();
                    view.update(cx, |this, cx| this.title_add_menu(&popup, anchor.clone(), cx).into_any_element())
                        .unwrap_or_else(|_| div().into_any_element())
                }))
    }

    fn title_add_menu(
        &self, popup: &WeakEntity<PopoverState>, anchor: FolderAnchor, cx: &Context<Self>,
    ) -> impl IntoElement {
        let (mut actions, create) = self.file_actions(Some(popup), anchor, cx);
        actions.insert(1, touch_button("open-research").ghost()
            .label(self.locale.text("research-open"))
            .on_click(self.menu_action(Some(popup), cx, |this, window, cx| this.open_research(true, window, cx))));
        actions.push(self.files_pane_action(Some(popup), "menu-files-tab", cx));
        let bounds = FolderAnchor::default();
        let record = bounds.clone();
        let hover = bounds.clone();
        let parent = popup.clone();
        let tap_parent = popup.clone();
        let browse = self.locale.text("workspace-browse");
        v_flex().id("title-add-menu").w(px(252.)).gap(TARGET_GAP)
            .children(actions)
            .child(h_flex().id("browse-workspace-row").w_full()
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
                    }))))
    }

    fn file_actions(&self, popup: Option<&WeakEntity<PopoverState>>, anchor: FolderAnchor, cx: &Context<Self>) -> (Vec<Button>, Button) {
        let locale = self.locale;
        let mut actions = vec![
            touch_button("new-thread")
                .ghost()
                .label(locale.text("fuzukue-client-new-thread"))
                .disabled(!self.tabs_available())
                .on_click(self.menu_action(popup, cx, |this, window, cx| { this.create_thread(window, cx); })),
            touch_button("new-memo")
                .ghost()
                .label(locale.text("fuzukue-client-new-memo"))
                .disabled(!self.tabs_available())
                .on_click(self.menu_action(popup, cx, |this, window, cx| { this.create_memo(window, cx); })),
        ];
        let [open_file, open_folder, create] = self.folder_actions(popup, anchor, cx);
        actions.extend([open_file, open_folder]);
        (actions, create)
    }

    fn files_pane_action(&self, popup: Option<&WeakEntity<PopoverState>>, key: &'static str, cx: &Context<Self>) -> Button {
        touch_button("open-files-main").ghost().label(self.locale.text(key))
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
            touch_button("open-file").ghost().label(self.locale.text("fuzukue-client-open-file"))
                .on_click(self.menu_action(popup, cx, move |this, window, cx| {
                    this.pick_folder(FolderAction::OpenFile, file_anchor.get(), window, cx);
                })),
            touch_button("open-folder").ghost().label(self.locale.text("menu-open-folder"))
                .on_click(self.menu_action(popup, cx, move |this, window, cx| {
                    this.pick_folder(FolderAction::Open, open_anchor.get(), window, cx);
                })),
            touch_button("new-workspace-file").ghost()
                .label(if supported { label.to_owned() } else {
                    format!("{label} ({})", self.locale.text("file-create-update"))
                })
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

    fn connection_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.locale;
        let path = self.connection_file.clone();
        let form = ConnectionForm::new(window, cx);
        let error: Entity<Option<String>> = cx.new(|_| None);
        window.open_dialog(cx, move |dialog, _, cx| {
            let current_error = error.read(cx).clone();
            let error = error.clone();
            let save = form.clone();
            let path = path.clone();
            dialog.close_button(false).title(crate::sizes::dialog_title(
                    locale.text("fuzukue-client-add-server-connection"), locale.text("fuzukue-client-close"),
                ))
                .on_ok(|_, _, _| false)
                .child(v_flex().gap_2()
                    .child(form.name_field(locale))
                    .child(form.address_field(locale))
                    .children(current_error.map(|message| div().text_sm().text_color(cx.theme().danger).child(message)))
                    .child(h_flex().justify_end().child(touch_button("save-server-connection")
                        .primary()
                        .label(locale.text("fuzukue-client-connection-save"))
                        .on_click(move |_, window, cx| match save.save(&path, locale, cx) {
                            Ok(()) => window.close_dialog(cx),
                            Err(message) => error.update(cx, |error, cx| {
                                *error = Some(message);
                                cx.notify();
                            }),
                        }))))
        });
    }

    fn global_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.address;
        let locale = self.locale;
        let sounds = self.sound_setting.clone();
        let resident = ResidentSetting::open(self.locale, cx);
        let models = super::chat_settings::RoleModels::open(self, None, cx);
        let defaults = super::chat_settings::ChatDefaultsPanel::open(self, cx);
        let roots: Entity<Vec<String>> = cx.new(|_| Vec::new());
        let list = roots.clone();
        cx.spawn(async move |_, cx| {
            if let Ok(documents) = document_roots(address).await {
                let _ = roots.update(cx, |roots, cx| {
                    *roots = documents.into_iter().map(|root| root.name).collect();
                    cx.notify();
                });
            }
        })
        .detach();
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
                .close_button(false).title(crate::sizes::dialog_title(
                    locale.text("fuzukue-client-global-settings"), locale.text("fuzukue-client-close"),
                ))
                .w(px(480.))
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
                                .child(defaults.clone())
                                .child(div().font_semibold().child(locale.text("fuzukue-client-model-defaults")))
                                .child(models.clone())
                                .child(div().child(format!(
                                    "{} · {address}",
                                    locale.text("fuzukue-client-server-address")
                                )))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .child(locale.text("fuzukue-client-theme"))
                                        .child(
                                            touch_button("theme-light")
                                                .ghost()
                                                .label(locale.text("fuzukue-client-theme-light"))
                                                .on_click(|_, window, cx| {
                                                    appearance::select(Appearance::Light, window, cx)
                                                }),
                                        )
                                        .child(
                                            touch_button("theme-dark")
                                                .ghost()
                                                .label(locale.text("fuzukue-client-theme-dark"))
                                                .on_click(|_, window, cx| {
                                                    appearance::select(Appearance::Dark, window, cx)
                                                }),
                                        ),
                                )
                                .child(fonts::controls(fonts::Target::Ui, locale, cx))
                                .child(fonts::controls(fonts::Target::Editing, locale, cx))
                                .child(h_flex().gap_2()
                                    .child(locale.text("fuzukue-client-notification-sounds"))
                                    .child(touch_button("notification-sounds")
                                        .label(locale.text(if enabled {
                                            "fuzukue-client-notification-sounds-on"
                                        } else {
                                            "fuzukue-client-notification-sounds-off"
                                        }))
                                        .ghost()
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
                                .children(sound_error.map(|error| div().text_sm().text_color(cx.theme().danger).child(error)))
                                .child(div().child(locale.text("fuzukue-client-environments")))
                                .children(
                                    list.read(cx)
                                        .iter()
                                        .cloned()
                                        .map(|root| div().text_sm().child(root)),
                                ),
                        )
                        .child(
                            Scrollbar::vertical(&scroll).mode(ScrollbarMode::Always),
                        ),
                )
        });
    }

    pub(super) fn pick_reference_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        DocumentBrowser::open_folder_picker(self.address, self.locale, window, cx, move |folder, window, cx| {
            let _ = view.update(cx, |this, cx| {
                this.select_right_area(Some(RightArea::References), cx);
                this.save_reference_folder(folder, None, window, cx);
            });
        });
    }

    pub(super) fn save_reference_folder(&mut self, folder: ReferenceFolder, overview: Option<fuzukue_server_protocol::DocumentRoot>,
        window: &mut Window, cx: &mut Context<Self>) {
        let address = self.address;
        // Open once at the time of the choice. A late save receipt must not
        // reopen a closed folder or take focus back from a newer selection.
        if let Some(root) = overview {
            self.open_folder_overview(root, folder.path.clone(), window, cx);
        }
        cx.spawn(async move |view, cx| {
            let response = wire::command(address, &Request::AddReferenceFolder { folder }).await;
            let _ = view.update(cx, |this, cx| {
                match response {
                    Ok(Response::ReferenceFolders { folders }) => {
                        for folder in folders {
                            if !this.reference_folders.contains(&folder) {
                                this.reference_folders.push(folder);
                            }
                        }
                    }
                    Ok(response) => this.document_error = Some(unexpected(response).to_string()),
                    Err(error) => this.document_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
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
