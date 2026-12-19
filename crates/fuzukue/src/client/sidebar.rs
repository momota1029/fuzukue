mod apps;

use std::{cell::Cell, rc::Rc};

use crate::desk_ui;
use crate::sizes::{TOUCH_TARGET, touch_button};

use gpui_kit::component::scroll::ScrollableElement as _;
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{DocumentSummary, EditorTab, EditorTabTarget, Memo, Request, Response};
use gpui_kit::{
    base::{Button as BaseButton, Disableable as _, ElementExt as _},
    component::{
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        popover::Popover,
        v_flex, ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
    },
    canvas, div, fill,
    prelude::*,
    px, Anchor, AnyElement, Context, CursorStyle, Div, ElementId, Entity, Focusable as _, HitboxBehavior,
    Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Stateful,
    StyleRefinement, TouchDragEvent, TouchPhase, Window,
};

use super::{
    composing, document_browser::FolderAction, memo,
    tabs::{tab_command, Tab, SIDEBAR_WIDTH},
    unexpected, wire, Client,
};

use desk_ui::CHAT;
const PAPER: &[u8] = include_bytes!("../../assets/icons/file-text.svg");
const FILE: &[u8] = include_bytes!("../../assets/icons/file-pen-line.svg");
const PIN: &[u8] = include_bytes!("../../assets/icons/pin.svg");
const CLOSE: &[u8] = include_bytes!("../../assets/icons/x.svg");
const MORE: &[u8] = include_bytes!("../../assets/icons/ellipsis.svg");

const MIN_WIDTH: f32 = 180.;
const MAX_WIDTH: f32 = 480.;
const NARROW_WINDOW: Pixels = px(700.);
const TAB_INSET: Pixels = px(6.);
const TAB_ROW_GROUP: &str = "sidebar-tab-row";

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct Preferences {
    width: f32,
    hidden: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self { width: SIDEBAR_WIDTH, hidden: false }
    }
}

pub(super) struct Sidebar {
    preferences: Preferences,
    narrow: bool,
    // A manual reopen lasts until the window crosses the breakpoint again.
    opened_on_narrow: bool,
    drag: Option<ResizeDrag>,
}

struct ResizeDrag {
    start: Point<Pixels>,
    width: Pixels,
    touch: bool,
}

impl Sidebar {
    pub(super) fn load() -> Self {
        let mut preferences: Preferences = std::fs::read(Self::path()).ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        preferences.width = preferences.width.clamp(MIN_WIDTH, MAX_WIDTH);
        Self { preferences, narrow: false, opened_on_narrow: false, drag: None }
    }

    fn path() -> std::path::PathBuf {
        super::client_state_dir().join("sidebar.json")
    }

    fn save(&self) {
        use std::io::Write as _;

        let result = (|| -> anyhow::Result<()> {
            let path = Self::path();
            let parent = path.parent().expect("sidebar state directory");
            std::fs::create_dir_all(parent)?;
            let mut file = tempfile::NamedTempFile::new_in(parent)?;
            file.write_all(&serde_json::to_vec(&self.preferences)?)?;
            file.persist(path)?;
            Ok(())
        })();
        if let Err(error) = result {
            eprintln!("Could not save sidebar settings: {error:#}");
        }
    }

    pub(super) fn update_viewport(&mut self, window: &Window) {
        let narrow = window.viewport_size().width < NARROW_WINDOW;
        if narrow != self.narrow {
            self.narrow = narrow;
            self.opened_on_narrow = false;
            self.finish_drag();
        }
    }

    pub(super) fn visible(&self) -> bool {
        !self.preferences.hidden && (!self.narrow || self.opened_on_narrow)
    }

    // With less room than a sidebar and a composer, a manually opened
    // sidebar floats over the work. Keep the user's saved width unchanged.
    pub(super) fn overlays_work(&self, window: &Window) -> bool {
        self.visible() && window.viewport_size().width < px(MIN_WIDTH + 340.)
    }

    pub(super) fn inset(&self, window: &Window) -> Pixels {
        if self.overlays_work(window) {
            px(0.)
        } else {
            self.width(window)
        }
    }

    pub(super) fn dismiss_overlay(&mut self, window: &Window) {
        if self.overlays_work(window) {
            self.opened_on_narrow = false;
            self.drag = None;
        }
    }

    pub(super) fn width(&self, window: &Window) -> Pixels {
        if self.visible() {
            px(self.preferences.width).min((window.viewport_size().width - px(160.)).max(px(MIN_WIDTH)))
        } else {
            px(0.)
        }
    }

    fn move_divider(&mut self, x: Pixels) {
        if let Some(drag) = &self.drag {
            self.preferences.width = f32::from(drag.width + x - drag.start.x).round().clamp(MIN_WIDTH, MAX_WIDTH);
        }
    }

    fn finish_drag(&mut self) {
        if self.drag.take().is_some() {
            self.save();
        }
    }
}

impl Client {
    pub(super) fn toggle_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.sidebar.update_viewport(window);
        self.sidebar.preferences.hidden = self.sidebar.visible();
        self.sidebar.opened_on_narrow = !self.sidebar.preferences.hidden;
        self.sidebar.drag = None;
        self.sidebar.save();
        cx.notify();
    }

    pub(super) fn sidebar_divider(
        &self,
        width: Pixels,
        protect_content_edge: bool,
        cx: &Context<Self>,
    ) -> (impl IntoElement, impl IntoElement) {
        let view = cx.weak_entity();
        // The grip receives input behind the panes. The line paints above their backgrounds.
        let grip_hitbox = Rc::new(Cell::new(None));
        let line_hitbox = grip_hitbox.clone();
        let capture = canvas(
            move |mut bounds, window, _| {
                // Chat reserves a gutter. Editors and Files can place controls at the boundary.
                if protect_content_edge {
                    bounds.size.width = TOUCH_TARGET / 2.;
                }
                let grip = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                grip_hitbox.set(Some(grip.clone()));
                grip
            },
            move |_, hitbox, window, _| {
                window.set_cursor_style(CursorStyle::ResizeColumn, &hitbox);
                let press = view.clone();
                let mouse_hitbox = hitbox.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase.bubble() && event.button == MouseButton::Left && mouse_hitbox.is_hovered(window) {
                        let _ = press.update(cx, |this, cx| {
                            if this.sidebar.drag.is_none() {
                                this.sidebar.drag = Some(ResizeDrag { start: event.position, width, touch: false });
                                cx.notify();
                            }
                            cx.stop_propagation();
                        });
                    }
                });
                let moving = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        let _ = moving.update(cx, |this, cx| {
                            if this.sidebar.drag.as_ref().is_some_and(|drag| !drag.touch) {
                                if event.pressed_button == Some(MouseButton::Left) {
                                    this.sidebar.move_divider(event.position.x);
                                } else {
                                    this.sidebar.finish_drag();
                                }
                                cx.notify();
                                cx.stop_propagation();
                            }
                        });
                    }
                });
                let release = view.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() && event.button == MouseButton::Left {
                        let _ = release.update(cx, |this, cx| {
                            if this.sidebar.drag.as_ref().is_some_and(|drag| !drag.touch) {
                                this.sidebar.move_divider(event.position.x);
                                this.sidebar.finish_drag();
                                cx.notify();
                                cx.stop_propagation();
                            }
                        });
                    }
                });
                let touch = view.clone();
                window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                    if !phase.bubble() {
                        return;
                    }
                    let _ = touch.update(cx, |this, cx| {
                        let sidebar = &mut this.sidebar;
                        if event.phase == TouchPhase::Started {
                            if window.default_prevented()
                                || !hitbox.is_hovered_at(event.start_position, window)
                                || sidebar.drag.is_some()
                            {
                                return;
                            }
                            sidebar.drag = Some(ResizeDrag { start: event.start_position, width, touch: true });
                            window.prevent_default();
                        } else if sidebar.drag.as_ref().is_some_and(|drag| drag.touch && drag.start == event.start_position) {
                            if event.phase != TouchPhase::Cancelled {
                                sidebar.move_divider(event.position.x);
                            }
                            if matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                                sidebar.finish_drag();
                            }
                        } else {
                            return;
                        }
                        cx.notify();
                        cx.stop_propagation();
                    });
                });
            },
        ).absolute().inset_0();

        let grip = div()
            .id("sidebar-divider")
            .absolute()
            .left(width - TOUCH_TARGET / 2.)
            .top_0()
            .w(TOUCH_TARGET)
            .h_full()
            .child(capture);

        let accent = cx.theme().ring;
        let border = cx.theme().border;
        let dragging = self.sidebar.drag.is_some();
        let line = div()
            .id("sidebar-divider-line")
            .absolute()
            .left(width - px(1.))
            .top_0()
            .w(px(1.))
            .h_full()
            .child(canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let hitbox = line_hitbox.take().expect("sidebar grip prepaint");
                    let hovered = !window.last_input_was_touch() && hitbox.is_hovered(window);
                    window.paint_quad(fill(bounds, if hovered || dragging { accent } else { border }));
                    window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, _| {
                        let hover = !window.last_input_was_touch() && hitbox.is_hovered(window);
                        if phase.capture() && hovered != hover {
                            window.refresh();
                        }
                    });
                },
            ).size_full());
        (grip, line)
    }
}

pub(super) struct Search {
    pub(super) visible: bool,
    pub(super) input: Entity<InputState>,
    previous_focus: Option<gpui_kit::FocusHandle>,
    selected: usize,
    scroll: gpui_kit::ScrollHandle,
    pub(super) loading: bool,
    pub(super) documents: Vec<DocumentSummary>,
    memos: Vec<Memo>,
    pub(super) error: Option<String>,
}

impl Search {
    pub(super) fn new(locale: Locale, window: &mut Window, cx: &mut Context<Client>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(locale.text("fuzukue-client-search-placeholder"))
        });
        cx.subscribe_in(
            &input,
            window,
            |client, input, event, window, cx| match event {
                InputEvent::Change => {
                    client.sidebar_search.reset_selection();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } if !composing(&input, window, cx) => {
                    if let Some(result) = client.search_results(cx).into_iter().nth(client.sidebar_search.selected) {
                        client.open_search_result(result.target, window, cx);
                    }
                }
                _ => {}
            },
        )
        .detach();
        Self {
            visible: false,
            input,
            previous_focus: None,
            selected: 0,
            scroll: gpui_kit::ScrollHandle::new(),
            loading: false,
            documents: Vec::new(),
            memos: Vec::new(),
            error: None,
        }
    }

    fn reset_selection(&mut self) {
        self.selected = 0;
        self.scroll.set_offset(Point::default());
    }
}

struct SearchResult {
    target: EditorTabTarget,
    title: String,
    path: Option<String>,
}

pub(super) fn icon_for(target: &EditorTabTarget) -> &'static [u8] {
    match target {
        EditorTabTarget::Conversation { .. } => CHAT,
        EditorTabTarget::Memo { .. } => PAPER,
        EditorTabTarget::Document { .. } => FILE,
    }
}

fn icon(data: &'static [u8]) -> Icon {
    Icon::default().data(data)
}

fn icon_button(
    id: impl Into<ElementId>,
    name: &str,
    data: &'static [u8],
    foreground: gpui_kit::Hsla,
    ring: gpui_kit::Hsla,
) -> BaseButton {
    BaseButton::new(id)
        .size(crate::sizes::TOUCH_TARGET)
        .flex_none()
        .text_color(foreground.opacity(0.8))
        .hover(move |style| style.text_color(foreground))
        .rounded(px(4.))
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .focus_visible(move |style| style.opacity(1.).text_color(foreground).border_color(ring))
        .child(icon(data).with_size(crate::sizes::ICON_SIZE))
        .accessibility_label(name.to_owned())
}

// Reserve the icon and the touch targets. Only the title may shrink. A dot
// beside the icon stays visible even if the entire title is ellipsized.
fn tab_content(
    index: impl std::fmt::Display,
    label: String,
    data: &'static [u8],
    foreground: Hsla,
    marked: bool,
) -> impl IntoElement {
    h_flex()
        .id(format!("tab-content-{index}"))
        .w_full()
        .min_w_0()
        .gap(px(6.))
        .text_left()
        .child(
            div()
                .id(format!("tab-icon-{index}"))
                .relative()
                .flex_none()
                .text_color(foreground.opacity(0.8))
                .child(icon(data).with_size(crate::sizes::ICON_SIZE))
                .when(marked, |icon| {
                    icon.child(
                        div()
                            .id(format!("tab-mark-{index}"))
                            .absolute()
                            .top(-px(3.))
                            .right(-px(3.))
                            .size(crate::sizes::STATUS_DOT_SIZE)
                            .rounded_full()
                            .bg(foreground),
                    )
                }),
        )
        .child(
            div()
                .id(format!("tab-title-{index}"))
                .flex_1()
                .min_w_0()
                .text_sm()
                .line_height(px(19.))
                .truncate()
                .child(label),
        )
}

fn tab_hint(title: &str, kind: &str, mark: Option<&str>, detail: &str) -> String {
    let mut parts = vec![title];
    if title != kind {
        parts.push(kind);
    }
    parts.extend(mark);
    if !detail.is_empty() && !title.contains(detail) {
        parts.push(detail);
    }
    parts.join(" · ")
}

fn sidebar_tab_button(id: impl Into<ElementId>, foreground: gpui_kit::Hsla, cx: &Context<Client>) -> Button {
    let transparent = gpui_kit::transparent_black();
    touch_button(id)
        .custom(ButtonCustomVariant::new(cx)
            .color(transparent)
            .foreground(foreground)
            .hover(transparent)
            .active(transparent))
        .h(crate::sizes::ROW_HEIGHT)
        .px(px(6.))
        .min_w_0()
        .flex_1()
}

fn sidebar_tab_row() -> Div {
    h_flex()
        .relative()
        .group(TAB_ROW_GROUP)
        .w_full()
        .flex_none()
        .gap(px(4.))
        .pl(TAB_INSET)
        // Keep the full divider grip clear of the controls.
        .pr(TOUCH_TARGET / 2.)
}

fn sidebar_tab_background(selected: bool, foreground: Hsla, cx: &Context<Client>) -> Stateful<Div> {
    // Inset the paint while keeping the row's hover and drop region full width.
    div()
        .id("tab-background")
        .rounded(px(4.))
        .when(selected, |background| desk_ui::selected(background, cx))
        .when(!selected, |background| {
            background.group_hover(TAB_ROW_GROUP, move |style| style.bg(foreground.opacity(0.06)))
        })
        .absolute()
        .top_0()
        .bottom_0()
        .left(TAB_INSET)
        .right(TAB_INSET)
}

impl Client {
    pub(super) fn tabs_available(&self) -> bool {
        !self.tab_busy && !self.fetching && self.close_request.is_none()
    }

    pub(super) fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_marked_text(cx) {
            return;
        }
        self.sidebar.dismiss_overlay(window);
        self.sidebar_search.visible = !self.sidebar_search.visible;
        cx.notify();
        if !self.sidebar_search.visible {
            let previous = self.sidebar_search.previous_focus.take();
            previous.as_ref().unwrap_or(&self.tab_focus).focus(window, cx);
            return;
        }
        self.sidebar_search.previous_focus = window.focused(cx);
        self.sidebar_search.reset_selection();
        self.sidebar_search
            .input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        self.reload_search(window, cx);
    }

    fn reload_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_threads(None, window, cx);
        self.load_sidebar_items(cx);
    }

    pub(super) fn load_sidebar_items(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_search.loading {
            return;
        }
        self.sidebar_search.loading = true;
        self.sidebar_search.error = None;
        let address = self.address;
        cx.spawn(async move |view, cx| {
            let response = wire::command(address, &Request::ListSidebarItems).await;
            let _ = view.update(cx, |client, cx| {
                let search = &mut client.sidebar_search;
                search.loading = false;
                match response {
                    Ok(Response::SidebarItems { documents, memos }) => {
                        search.documents = documents;
                        search.memos = memos;
                    }
                    Ok(response) => search.error = Some(unexpected(response).to_string()),
                    Err(error) => search.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn open_search_result(
        &mut self,
        target: EditorTabTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs_available() {
            self.open_tab(target, window, cx);
        }
    }

    fn search_results(&self, cx: &Context<Self>) -> Vec<SearchResult> {
        let search = &self.sidebar_search;
        let query = search.input.read(cx).value().trim().to_lowercase();
        let matches = |value: &str| value.to_lowercase().contains(&query);
        let mut labels = self.desk_chats();
        let threads = self.threads.iter().filter_map(|thread| {
            let title = labels.remove(&thread.id)?;
            matches(&title).then(|| SearchResult {
                target: EditorTabTarget::Conversation {
                    thread_id: thread.id.clone(),
                },
                title,
                path: thread.active.then(|| self.locale.text("research-working").to_owned()),
            })
        });
        let documents = search
            .documents
            .iter()
            .filter(|doc| !doc.locator.toryo_id.starts_with("local-client-"))
            .filter(|doc| matches(&doc.display_name) || matches(&doc.locator.relative_path))
            .map(|doc| SearchResult {
                target: EditorTabTarget::Document {
                    document_id: doc.id.clone(),
                },
                title: doc.display_name.clone(),
                path: (doc.locator.relative_path != doc.display_name)
                    .then(|| doc.locator.relative_path.clone()),
            });
        let memos = search.memos.iter().filter_map(|item| {
            let title = memo::title(&item.text, self.locale);
            (matches(title) || matches(&item.text)).then(|| SearchResult {
                target: EditorTabTarget::Memo {
                    memo_id: item.id.clone(),
                },
                title: title.to_owned(),
                path: None,
            })
        });
        threads.chain(documents).chain(memos).collect()
    }

    fn search_key(&mut self, event: &gpui_kit::KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.number_of_modifiers() != 0
            || w.has_marked_text(cx) || self.main_menu_open || self.folder_picker.is_some()
        {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => self.toggle_search(w, cx),
            key @ ("up" | "down") if self.sidebar_search.input.read(cx).focus_handle(cx).is_focused(w) => {
                let count = self.search_results(cx).len();
                if count == 0 { return; }
                let search = &mut self.sidebar_search;
                search.selected = if key == "up" {
                    (search.selected + count - 1) % count
                } else {
                    (search.selected + 1) % count
                };
                search.scroll.scroll_to_item(search.selected);
                cx.notify();
            }
            _ => return,
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    pub(super) fn search_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let search = &self.sidebar_search;
        if !search.visible {
            return None;
        }
        let locale = self.locale;
        let name = locale.text("fuzukue-client-search");
        let results = self.search_results(cx);
        let anchor = super::title_bar::FolderAnchor::default();
        let record = anchor.clone();
        let failed = search.error.is_some() || self.list_error.is_some();
        let busy = search.loading || self.fetching;
        let status = if failed {
            Some("desktop-search-failed")
        } else if busy {
            Some("fuzukue-client-search-loading")
        } else if results.is_empty() {
            Some("fuzukue-client-search-empty")
        } else {
            None
        };
        Some(v_flex()
            .size_full().max_w(px(700.)).mx_auto().gap_2().p_3()
            .capture_key_down(cx.listener(Self::search_key))
            .child(h_flex().w_full().flex_none().flex_wrap().justify_between()
                .child(desk_ui::back("search-back", locale, cx)
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_search(w, cx))))
                .child(div().flex_none().on_prepaint(move |bounds, _, _| record.set(bounds))
                    .child(desk_ui::action("open-document", FILE, locale.text("fuzukue-client-open-file"), cx)
                        .disabled(!self.tabs_available())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_folder(FolderAction::OpenFile, anchor.get(), window, cx)
                        })))))
            .child(Input::new(&search.input).id("search-query")
                .h(crate::sizes::CONTROL_HEIGHT).aria_label(name))
            .when_some(status, |panel, key| panel.child(
                desk_ui::group(cx).flex_none().p_2()
                    .child(desk_ui::status(locale.text(key), failed, cx))
                    .when(failed, |notice| notice.child(desk_ui::actions().child(
                        touch_button("search-retry").outline().label(locale.text("fuzukue-client-refresh"))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, w, cx| this.reload_search(w, cx))))))
                    .when(!failed && !busy && !search.input.read(cx).value().is_empty(), |notice| {
                        notice.child(desk_ui::actions().child(touch_button("search-clear").ghost()
                            .label(locale.text("desktop-clear-query"))
                            .on_click(cx.listener(|this, _, w, cx| {
                                let input = &this.sidebar_search.input;
                                input.update(cx, |field, cx| field.set_value("", w, cx));
                                input.read(cx).focus_handle(cx).focus(w, cx);
                            }))))
                    })))
            .when(!results.is_empty(), |panel| panel.child(
                desk_ui::group(cx).id("sidebar-search-results").min_h_0()
                    .overflow_y_scroll().track_scroll(&search.scroll)
                    .children(results.into_iter().enumerate().map(|(index, result)| {
                        let target = result.target;
                        let (id, kind) = match &target {
                            EditorTabTarget::Conversation { thread_id } => (format!("thread-{thread_id}"), "research-chat"),
                            EditorTabTarget::Document { document_id } => (format!("document-{document_id}"), "desk-file"),
                            EditorTabTarget::Memo { memo_id } => (format!("memo-result-{memo_id}"), "desk-memo"),
                        };
                        let open = self.tab_index(&target);
                        let status = open.map(|i| locale.text(if self.active_tab == Some(i) && !self.local_tab_active() {
                            "workspace-current"
                        } else {
                            "desk-opened"
                        }));
                        let mut detail = vec![locale.text(kind)];
                        if let Some(i) = open {
                            if let Some(state) = self.tab_mark(&self.tabs[i], cx) {
                                detail.push(state);
                            }
                        }
                        if let Some(path) = result.path.as_deref() {
                            detail.push(path);
                        }
                        let detail = detail.join(" · ");
                        let label = [result.title.as_str(), status.unwrap_or_default(), &detail]
                            .into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                        desk_ui::choice(id, index == search.selected, label)
                            .disabled(!self.tabs_available())
                            .child(desk_ui::context(icon_for(&target), result.title, status, detail, cx))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_search_result(target.clone(), window, cx);
                            }))
                    }))))
            .into_any_element())
    }

    pub(super) fn tab_mark(&self, tab: &Tab, cx: &Context<Self>) -> Option<&'static str> {
        if let EditorTabTarget::Conversation { thread_id } = &tab.opening.target {
            self.drafts.get(thread_id).filter(|draft| {
                !draft.input.read(cx).value().is_empty() || !draft.attachments.pending.is_empty()
            }).map(|_| self.locale.text("desktop-unsent"))
        } else {
            tab.has_unsaved_changes(cx).then(|| self.locale.text("editor-unsaved"))
        }
    }

    pub(super) fn sidebar(&self, width: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        // Keep the desk's distinguishing numbers on clipped chat tabs. Rename
        // still starts with the original title, and activation uses the target.
        let chats = self.tabs.iter().any(|tab| {
            matches!(tab.opening.target, EditorTabTarget::Conversation { .. })
        }).then(|| self.desk_chats());
        // Resolve ambiguous filenames once without changing row heights or order.
        let mut names = std::collections::HashSet::new();
        let duplicates: std::collections::HashSet<_> = self.tabs.iter()
            .filter_map(|t| t.document.as_ref().map(|d| d.display_name.as_str()))
            .filter(|&name| !names.insert(name))
            .collect();
        let mut documents = Vec::new();
        let mut applications = Vec::new();
        let mut workspaces = Vec::new();
        if self.book.is_some() || crate::rich_document::Viewer::apps_configured() {
            applications.push(self.book_launcher(cx));
        }
        if let Some(book) = self.book.as_ref().filter(|_| self.book_active && !self.sidebar_search.visible) {
            if let Some(app) = apps::AppTabs::for_viewer(self, book, cx) {
                workspaces.push(app.workspaces(self, cx));
            }
        }
        for (index, tab) in [true, false].into_iter().flat_map(|pinned| {
            self.tabs.iter().enumerate().filter(move |(_, tab)| tab.pinned == pinned)
        }) {
            let label = match &tab.opening.target {
                EditorTabTarget::Conversation { thread_id } => {
                    chats.as_ref().and_then(|labels| labels.get(thread_id)).cloned()
                }
                EditorTabTarget::Document { .. } if tab.document.as_ref()
                    .is_some_and(|d| duplicates.contains(d.display_name.as_str())) => {
                    Some(self.contextual_tab_label(tab, cx))
                }
                _ => None,
            };
            let app = apps::AppTabs::read(self, tab, cx);
            let row = self.sidebar_tab(index, tab, label, app.as_ref(), cx).into_any_element();
            if let Some(app) = app {
                applications.push(app.switcher(self, index, tab, cx));
                if self.sidebar_active(index) {
                    if !tab.viewer.as_ref().is_some_and(|v| v.read(cx).app_in_foreground()) {
                        workspaces.push(row);
                    }
                    workspaces.push(app.workspaces(self, cx));
                }
            } else if !self.book_active {
                documents.push(row);
            }
        }
        let tabs = v_flex()
            .id("open-tabs")
            .w(width)
            .flex_none()
            .h_full()
            .bg(cx.theme().sidebar)
            .overflow_y_scrollbar().id("open-tabs")
            .pt(px(8.))
            .gap(px(10.))
            .children(workspaces)
            .children(documents)
            .children(self.files_panes.tabs.iter().zip(self.files_panes.labels(cx))
                .filter(|_| !self.book_active)
                .map(|(tab, label)| self.files_sidebar_tab(tab, label, cx)));
        if applications.is_empty() {
            return tabs.into_any_element();
        }
        v_flex()
            .w(width)
            .flex_none()
            .h_full()
            .bg(cx.theme().sidebar)
            .child(div().flex_1().min_h_0().w_full().child(tabs))
            .child(apps::section(applications, cx))
            .into_any_element()
    }

    fn sidebar_active(&self, index: usize) -> bool {
        !self.sidebar_search.visible && !self.local_tab_active() && self.active_tab == Some(index)
    }

    fn files_sidebar_tab(
        &self, tab: &Entity<super::files_tab::FilesTab>, label: super::files_tab::TabLabel, cx: &Context<Self>,
    ) -> impl IntoElement {
        let id = tab.entity_id();
        let mut args = fuzukue_i18n::FluentArgs::new();
        args.set("title", label.tooltip.clone());
        let close = self.locale.format("fuzukue-client-close-tab", &args);
        let kind = if tab.read(cx).folder_location().is_none() {
            "fuzukue-client-files-environment"
        } else {
            "desk-folder"
        };
        let tooltip = tab_hint(&label.tooltip, self.locale.text(kind), None, &label.detail);
        let selected = self.files_panes.active == Some(id) && !self.sidebar_search.visible;
        let theme = cx.theme();
        let foreground = if selected { theme.sidebar_accent_foreground } else { theme.sidebar_foreground };
        sidebar_tab_row()
            .id(format!("files-sidebar-row-{id}"))
            .child(sidebar_tab_background(selected, foreground, cx))
            .child(sidebar_tab_button(format!("files-sidebar-tab-{id}"), foreground, cx)
                .accessibility_label(tooltip.clone())
                .tooltip(tooltip)
                .child(tab_content(format!("files-{id}"), label.title, desk_ui::FOLDER, foreground, false))
                .on_click(cx.listener(move |this, _, window, cx| this.activate_files(id, window, cx))))
            .child(icon_button(format!("files-sidebar-close-{id}"), &close, CLOSE, foreground, theme.ring)
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(move |this, _, window, cx| this.close_files(id, window, cx))))
    }

    fn sidebar_tab(
        &self, index: usize, tab: &Tab, title: Option<String>,
        app: Option<&apps::AppTabs>, cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let opening = tab.opening.clone();
        let target = opening.target.clone();
        let label = title.unwrap_or_else(|| self.tab_label(tab, cx));
        let mark = self.tab_mark(tab, cx);
        let kind = self.locale.text(match &target {
            EditorTabTarget::Conversation { .. } => "research-chat",
            EditorTabTarget::Memo { .. } => "desk-memo",
            EditorTabTarget::Document { .. } => "desk-file",
        });
        let path = tab.document.as_ref().map_or("", |d| d.locator.relative_path.as_str());
        let tooltip = tab_hint(&label, kind, mark, path);
        let active = self.sidebar_active(index);
        let theme = cx.theme();
        let foreground = if active { theme.sidebar_accent_foreground } else { theme.sidebar_foreground };
        let ring = theme.ring;
        let pinned = tab.pinned;
        let available = self.tabs_available();
        let can_close = available && !tab.memo.as_ref().is_some_and(|memo| memo.saving)
            && app.is_none_or(|app| !app.chat_pending);
        let glyph = if app.is_some() { apps::ICON } else { icon_for(&target) };
        let mut args = fuzukue_i18n::FluentArgs::new();
        args.set("title", label.clone());
        let locale = self.locale;
        let close_name = locale.format("fuzukue-client-close-tab", &args);
        let pin_name = locale.format(
            if pinned { "fuzukue-client-unpin-tab" } else { "fuzukue-client-pin-tab" },
            &args,
        );
        let control = if pinned {
            icon_button(format!("unpin-tab-{index}"), &pin_name, PIN, foreground, ring)
                .disabled(!available)
                .on_click(cx.listener({
                    let opening = opening.clone();
                    move |this, _, window, cx| this.set_tab_pinned(opening.clone(), false, window, cx)
                }))
        } else {
            icon_button(format!("close-tab-{index}"), &close_name, CLOSE, foreground, ring)
                .disabled(!can_close)
                .on_click(cx.listener({
                    let opening = opening.clone();
                    move |this, _, window, cx| this.close_tab(&opening, window, cx)
                }))
        };
        let view = cx.weak_entity();
        let rename_name = locale.format("fuzukue-client-rename-tab", &args);
        let resource = crate::research::Resource::from_tab(tab);
        let menu = Popover::new(format!("tab-actions-{opening:?}"))
            .anchor(Anchor::TopRight)
            .trigger_style(StyleRefinement::default().size(TOUCH_TARGET).flex_none())
            .trigger(icon_button(
                format!("tab-menu-{index}"),
                &locale.format("fuzukue-client-tab-menu", &args),
                MORE,
                foreground,
                ring,
            ))
            .content(move |_, _, cx| {
                let rename = opening.clone();
                let pin = opening.clone();
                let close = opening.clone();
                let rename_view = view.clone();
                let pin_view = view.clone();
                let close_view = view.clone();
                let desk = view.clone();
                desk_ui::group(cx)
                    .min_w(px(186.))
                    .gap(crate::sizes::TARGET_GAP)
                    .child(
                        desk_ui::action("tab-menu-rename", FILE, locale.text("fuzukue-client-rename"), cx)
                            .w_full().accessibility_label(rename_name.clone())
                            .disabled(!available)
                            .on_click(cx.listener(move |menu, _, window, cx| {
                                menu.dismiss(window, cx);
                                let _ = rename_view.update(cx, |this, cx| {
                                    this.open_tab_rename(&rename, window, cx);
                                });
                            })),
                    )
                    .child(
                        desk_ui::action("tab-menu-pin", PIN,
                            locale.text(if pinned { "fuzukue-client-unpin" } else { "fuzukue-client-pin" }), cx)
                            .w_full().accessibility_label(pin_name.clone())
                            .disabled(!available)
                            .on_click(cx.listener(move |menu, _, window, cx| {
                                menu.dismiss(window, cx);
                                let _ = pin_view.update(cx, |this, cx| {
                                    this.set_tab_pinned(pin.clone(), !pinned, window, cx);
                                });
                            })),
                    )
                    .children(resource.clone().map(|resource| {
                        let add = locale.text("desk-add");
                        desk_ui::action("tab-menu-desk", desk_ui::BOOK, add, cx).w_full()
                            .on_click(cx.listener(move |menu, _, window, cx| {
                                menu.dismiss(window, cx);
                                let _ = desk.update(cx, |this, cx| {
                                    this.set_desk_pin(resource.clone(), true, window, cx);
                                });
                            }))
                    }))
                    .child(
                        desk_ui::action("tab-menu-close", CLOSE, locale.text("fuzukue-client-close"), cx)
                            .w_full().accessibility_label(close_name.clone())
                            .disabled(!can_close)
                            .on_click(cx.listener(move |menu, _, window, cx| {
                                menu.dismiss(window, cx);
                                let _ = close_view.update(cx, |this, cx| {
                                    this.close_tab(&close, window, cx);
                                });
                            })),
                    )
            });
        sidebar_tab_row()
            .id(format!("tab-row-{index}"))
            .child(sidebar_tab_background(active, foreground, cx))
            .child(
                sidebar_tab_button(format!("tab-{index}"), foreground, cx)
                    .accessibility_label(tooltip.clone())
                    .tooltip(tooltip)
                    .child(tab_content(index, label, glyph, foreground, mark.is_some()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(index) = this.tab_index(&target) {
                            this.activate_tab(index, window, cx);
                        }
                    })),
            )
            .child(menu)
            .child(control)
    }

    pub(super) fn open_tab_rename(&mut self, opening: &EditorTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs_available() {
            return;
        }
        let Some(tab) = self.tabs.iter().find(|tab| &tab.opening == opening) else { return };
        let locale = self.locale;
        let (heading, name) = match &opening.target {
            EditorTabTarget::Conversation { .. } => (
                locale.text("fuzukue-client-rename-conversation"),
                self.tab_label(tab, cx),
            ),
            EditorTabTarget::Memo { .. } => {
                let Some(editor) = tab.memo.as_ref() else { return };
                (
                    locale.text("fuzukue-client-rename-memo"),
                    editor.input.read(cx).value().lines().next().unwrap_or_default().trim().to_owned(),
                )
            }
            EditorTabTarget::Document { document_id } => {
                let document_id = document_id.clone();
                self.open_document_rename(&document_id, window, cx);
                return;
            }
        };

        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(name, window, cx);
            input
        });
        let opening = opening.clone();
        cx.subscribe_in(&input, window, {
            let opening = opening.clone();
            move |this, input, event, window, cx| match event {
                InputEvent::Change => window.refresh(),
                InputEvent::PressEnter { .. } if !composing(input, window, cx) => {
                    this.submit_tab_rename(&opening, input, window, cx);
                }
                _ => {}
            }
        }).detach();
        let view = cx.weak_entity();
        let dialog_input = input.clone();
        window.open_dialog(cx, move |dialog, w, cx| {
            let input = dialog_input.clone();
            let opening = opening.clone();
            let view = view.clone();
            dialog.title(desk_ui::dialog_title(icon_for(&opening.target), heading, locale, cx))
                .w(desk_ui::dialog_width(w, 460.)).close_button(false)
                .on_ok(|_, _, _| false)
                .child(
                    Input::new(&input).h(crate::sizes::CONTROL_HEIGHT)
                        .id("tab-rename-name")
                        .h(crate::sizes::CONTROL_HEIGHT)
                        .aria_label(locale.text("fuzukue-client-tab-name")),
                )
                .footer(
                    desk_ui::actions()
                        .child(
                            touch_button("tab-rename-cancel").ghost().h(crate::sizes::CONTROL_HEIGHT)
                                .label(locale.text("fuzukue-client-cancel"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            touch_button("tab-rename-submit").primary().h(crate::sizes::CONTROL_HEIGHT)
                                .label(locale.text("fuzukue-client-rename-confirm"))
                                .disabled(input.read(cx).value().trim().is_empty())
                                .on_click(move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.submit_tab_rename(&opening, &input, window, cx);
                                    });
                                }),
                        ),
                )
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        input.update(cx, |input, cx| input.select_all(window, cx));
    }

    fn submit_tab_rename(
        &mut self,
        opening: &EditorTab,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = input.read(cx).value().trim().to_owned();
        if title.is_empty() || title.contains(['\n', '\r', '\0'])
            || !self.tabs_available() || !self.tabs.iter().any(|tab| &tab.opening == opening)
        {
            return;
        }
        window.close_dialog(cx);
        match &opening.target {
            EditorTabTarget::Memo { .. } => self.rename_memo(opening, &title, window, cx),
            EditorTabTarget::Conversation { thread_id } => {
                self.fetching = true;
                self.list_error = None;
                let address = self.address;
                let request = Request::RenameThread { thread_id: thread_id.clone(), title };
                cx.spawn_in(window, async move |view, cx| {
                    let response = tab_command(address, &request).await;
                    let _ = view.update_in(cx, |this, _, cx| {
                        this.fetching = false;
                        match response {
                            Response::ThreadRenamed { thread_id, title } => {
                                if let Some(thread) = this.threads.iter_mut().find(|thread| thread.id == thread_id) {
                                    thread.title = title;
                                }
                            }
                            response => this.list_error = Some(unexpected(response).to_string()),
                        }
                        cx.notify();
                    });
                }).detach();
                cx.notify();
            }
            EditorTabTarget::Document { .. } => {}
        }
    }

    pub(super) fn tab_label(&self, tab: &Tab, cx: &Context<Self>) -> String {
        let label = match &tab.opening.target {
            EditorTabTarget::Conversation { thread_id } => self
                .threads
                .iter()
                .find(|thread| &thread.id == thread_id)
                .map_or_else(
                    || self.locale.text("fuzukue-client-conversation").to_owned(),
                    |thread| thread.title.clone(),
                ),
            EditorTabTarget::Document { .. } => tab.document.as_ref().map_or_else(
                || self.locale.text("fuzukue-client-document").to_owned(),
                |document| document.display_name.clone(),
            ),
            EditorTabTarget::Memo { .. } => tab.memo.as_ref().map_or_else(
                || self.locale.text("fuzukue-client-untitled-memo").to_owned(),
                |editor| memo::title(&editor.input.read(cx).value(), self.locale).to_owned(),
            ),
        };
        if label.trim().is_empty() {
            let fallback = match &tab.opening.target {
                EditorTabTarget::Conversation { .. } => "fuzukue-client-conversation",
                EditorTabTarget::Document { .. } => "fuzukue-client-document",
                EditorTabTarget::Memo { .. } => "fuzukue-client-untitled-memo",
            };
            self.locale.text(fallback).to_owned()
        } else {
            label
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{tab_hint, FILE, PAPER};

    #[test]
    fn tab_hints_keep_context_off_the_title_line() {
        assert_eq!(
            tab_hint("調査", "会話", Some("未送信"), ""),
            "調査 · 会話 · 未送信"
        );
        assert_eq!(
            tab_hint("章.md", "文書", Some("未保存"), "本/章.md"),
            "章.md · 文書 · 未保存 · 本/章.md"
        );
        assert_eq!(
            tab_hint("Notes / Drafts", "Folder", None, "Notes"),
            "Notes / Drafts · Folder"
        );
        assert_eq!(tab_hint("Notes", "Folder", None, "#2"), "Notes · Folder · #2");
    }

    #[test]
    fn memo_and_document_icons_are_distinct() {
        assert_ne!(PAPER, FILE);
    }
}

impl Client {
    pub(super) fn desk_search_result(
        &mut self,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> fuzukue_server_protocol::ui::Status {
        use fuzukue_server_protocol::ui::Status::*;
        if !self.sidebar_search.visible || self.sidebar_search.loading {
            return Busy;
        }
        let Some(result) = self.search_results(cx).into_iter().nth(index) else {
            return OutOfRange;
        };
        self.toggle_search(w, cx);
        self.open_search_result(result.target, w, cx);
        if self.activating.is_some() || self.tab_busy {
            Queued
        } else {
            Applied
        }
    }
}

impl Sidebar {
    pub(super) fn desk_width(&mut self, width: f32) -> fuzukue_server_protocol::ui::Status {
        use fuzukue_server_protocol::ui::Status::*;
        if self.drag.is_some() {
            return Busy;
        }
        if !(MIN_WIDTH..=MAX_WIDTH).contains(&width) {
            return OutOfRange;
        }
        self.preferences.width = width;
        if crate::preferences::save(&Self::path(), &self.preferences).is_ok() {
            Applied
        } else {
            Failed
        }
    }
}
