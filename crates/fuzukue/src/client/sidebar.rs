use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{DocumentSummary, EditorTab, EditorTabTarget, Memo, Request, Response};
use gpui_kit::{
    base::{Button as BaseButton, Disableable as _},
    component::{
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        popover::Popover,
        v_flex, ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
    },
    div,
    prelude::*,
    px, Anchor, AnyElement, Context, ElementId, Entity, Focusable as _, Window,
};

use super::{
    composing, memo,
    tabs::{tab_command, Tab, SIDEBAR_WIDTH},
    unexpected, wire, Client,
};

const CHAT: &[u8] = include_bytes!("../../assets/icons/message-square.svg");
const PAPER: &[u8] = include_bytes!("../../assets/icons/file-text.svg");
const FILE: &[u8] = include_bytes!("../../assets/icons/file-pen-line.svg");
const NEW_CHAT: &[u8] = include_bytes!("../../assets/icons/sidebar-chat-plus.svg");
const NEW_MEMO: &[u8] = include_bytes!("../../assets/icons/sidebar-paper-plus.svg");
const SEARCH: &[u8] = include_bytes!("../../assets/icons/search.svg");
const PIN: &[u8] = include_bytes!("../../assets/icons/pin.svg");
const CLOSE: &[u8] = include_bytes!("../../assets/icons/x.svg");
const MORE: &[u8] = include_bytes!("../../assets/icons/ellipsis.svg");
const TOUCH_SIZE: f32 = 44.;

pub(super) struct Search {
    pub(super) visible: bool,
    pub(super) input: Entity<InputState>,
    pub(super) loading: bool,
    documents: Vec<DocumentSummary>,
    memos: Vec<Memo>,
    error: Option<String>,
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
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } if !composing(&input, window, cx) => {
                    if let Some(result) = client.search_results(cx).into_iter().next() {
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
            loading: false,
            documents: Vec::new(),
            memos: Vec::new(),
            error: None,
        }
    }
}

struct SearchResult {
    target: EditorTabTarget,
    title: String,
    path: Option<String>,
}

fn icon_for(target: &EditorTabTarget) -> &'static [u8] {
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
    cx: &Context<Client>,
) -> BaseButton {
    let foreground = cx.theme().sidebar_foreground;
    BaseButton::new(id)
        .size(px(TOUCH_SIZE))
        .flex_none()
        .text_color(foreground.opacity(0.8))
        .hover(move |style| style.text_color(foreground))
        .focus_visible(move |style| style.text_color(foreground))
        .child(icon(data).with_size(px(20.)))
        .accessibility_label(name.to_owned())
}

fn tab_menu_item(id: &'static str, label: &'static str, name: &str) -> Button {
    Button::new(id)
        .ghost()
        .h(px(TOUCH_SIZE))
        .w_full()
        .justify_start()
        .label(label)
        .accessibility_label(name.to_owned())
}

impl Client {
    fn tabs_available(&self) -> bool {
        !self.tab_busy && !self.fetching && self.close_request.is_none()
    }

    fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_search.visible = !self.sidebar_search.visible;
        cx.notify();
        if !self.sidebar_search.visible {
            self.tab_focus.focus(window, cx);
            return;
        }
        self.sidebar_search
            .input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        self.load_threads(None, window, cx);
        if self.sidebar_search.loading {
            return;
        }
        self.sidebar_search.loading = true;
        self.sidebar_search.error = None;
        let address = self.address;
        cx.spawn_in(window, async move |view, cx| {
            let response = wire::command(address, &Request::ListSidebarItems).await;
            let _ = view.update_in(cx, |client, _, cx| {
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

    fn open_search_result(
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
        let threads = self
            .threads
            .iter()
            .filter(|thread| matches(&thread.title))
            .map(|thread| SearchResult {
                target: EditorTabTarget::Conversation {
                    thread_id: thread.id.clone(),
                },
                title: thread.title.clone(),
                path: None,
            });
        let documents = search
            .documents
            .iter()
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

    pub(super) fn search_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let search = &self.sidebar_search;
        if !search.visible {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let name = self.locale.text("fuzukue-client-search");
        let results = self.search_results(cx);
        let status = if let Some(error) = &search.error {
            Some(error.as_str())
        } else if search.loading || self.fetching {
            Some(self.locale.text("fuzukue-client-search-loading"))
        } else if results.is_empty() {
            Some(self.locale.text("fuzukue-client-search-empty"))
        } else {
            None
        };
        Some(
            v_flex()
                .size_full()
                .max_w(px(700.))
                .mx_auto()
                .gap_3()
                .p_4()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&search.input).aria_label(name)),
                        )
                        .child(
                            Button::new("open-document")
                                .label(self.locale.text("fuzukue-client-open-file"))
                                .small()
                                .disabled(!self.tabs_available())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pick_document(window, cx)
                                })),
                        ),
                )
                .children(
                    status.map(|status| div().text_sm().text_color(muted).child(status.to_owned())),
                )
                .child(
                    v_flex()
                        .id("sidebar-search-results")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .gap_1()
                        .children(results.into_iter().map(|result| {
                            let target = result.target;
                            let id = match &target {
                                EditorTabTarget::Conversation { thread_id } => {
                                    format!("thread-{thread_id}")
                                }
                                EditorTabTarget::Document { document_id } => {
                                    format!("document-{document_id}")
                                }
                                EditorTabTarget::Memo { memo_id } => {
                                    format!("memo-result-{memo_id}")
                                }
                            };
                            let label = result.path.as_ref().map_or_else(
                                || result.title.clone(),
                                |path| format!("{}, {path}", result.title),
                            );
                            Button::new(id)
                                .ghost()
                                .w_full()
                                .flex_none()
                                .icon(icon(icon_for(&target)))
                                .accessibility_label(label.clone())
                                .tooltip(label)
                                .disabled(!self.tabs_available())
                                .child(
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .gap_2()
                                        .child(div().truncate().child(result.title))
                                        .children(result.path.map(|path| {
                                            div().truncate().text_sm().text_color(muted).child(path)
                                        })),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_search_result(target.clone(), window, cx);
                                }))
                        })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let sidebar = theme.sidebar;
        let border = theme.border;
        let muted = theme.muted_foreground;
        let available = self.tabs_available();
        let locale = self.locale;
        v_flex()
            .w(px(SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .bg(sidebar)
            .border_r_1()
            .border_color(border)
            .child(
                h_flex()
                    .h(px(48.))
                    .flex_none()
                    .px_2()
                    .gap_1()
                    .child(
                        icon_button(
                            "new-thread",
                            locale.text("fuzukue-client-new-thread"),
                            NEW_CHAT,
                            cx,
                        )
                        .disabled(!available)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.create_thread(window, cx)),
                        ),
                    )
                    .child(
                        icon_button(
                            "new-memo",
                            locale.text("fuzukue-client-new-memo"),
                            NEW_MEMO,
                            cx,
                        )
                        .disabled(!available)
                        .on_click(cx.listener(|this, _, window, cx| this.create_memo(window, cx))),
                    )
                    .child(
                        icon_button("search-tabs", locale.text("fuzukue-client-search"), SEARCH, cx)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_search(window, cx)),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .id("open-tabs")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_2()
                    .children(
                        [true, false].into_iter().flat_map(|pinned| {
                            self.tabs.iter().enumerate().filter(move |(_, tab)| tab.pinned == pinned)
                        }).map(|(index, tab)| self.sidebar_tab(index, tab, cx)),
                    ),
            )
            .children(self.list_error.as_ref().map(|error| {
                div()
                    .px_4()
                    .py_2()
                    .text_sm()
                    .text_color(muted)
                    .child(error.clone())
            }))
    }

    fn sidebar_tab(&self, index: usize, tab: &Tab, cx: &mut Context<Self>) -> impl IntoElement {
        let opening = tab.opening.clone();
        let target = opening.target.clone();
        let label = self.tab_label(tab, cx);
        let tooltip = tab.document.as_ref().map_or_else(
            || label.clone(),
            |document| document.locator.relative_path.clone(),
        );
        let active = !self.sidebar_search.visible && self.active_tab == Some(index);
        let pinned = tab.pinned;
        let available = self.tabs_available();
        let can_close = available && !tab.memo.as_ref().is_some_and(|memo| memo.saving);
        let mut args = fuzukue_i18n::FluentArgs::new();
        args.set("title", label.clone());
        let locale = self.locale;
        let close_name = locale.format("fuzukue-client-close-tab", &args);
        let pin_name = locale.format(
            if pinned { "fuzukue-client-unpin-tab" } else { "fuzukue-client-pin-tab" },
            &args,
        );
        let control = if pinned {
            icon_button(format!("unpin-tab-{index}"), &pin_name, PIN, cx)
                .disabled(!available)
                .on_click(cx.listener({
                    let opening = opening.clone();
                    move |this, _, window, cx| this.set_tab_pinned(opening.clone(), false, window, cx)
                }))
        } else {
            icon_button(format!("close-tab-{index}"), &close_name, CLOSE, cx)
                .disabled(!can_close)
                .on_click(cx.listener({
                    let opening = opening.clone();
                    move |this, _, window, cx| this.close_tab(&opening, window, cx)
                }))
        };
        let view = cx.weak_entity();
        let rename_name = locale.format("fuzukue-client-rename-tab", &args);
        let menu = Popover::new(format!("tab-actions-{opening:?}"))
            .anchor(Anchor::TopRight)
            .trigger(icon_button(
                format!("tab-menu-{index}"),
                &locale.format("fuzukue-client-tab-menu", &args),
                MORE,
                cx,
            ))
            .content(move |_, _, cx| {
                let rename = opening.clone();
                let pin = opening.clone();
                let close = opening.clone();
                let rename_view = view.clone();
                let pin_view = view.clone();
                let close_view = view.clone();
                v_flex()
                    .min_w(px(168.))
                    .child(
                        tab_menu_item("tab-menu-rename", locale.text("fuzukue-client-rename"), &rename_name)
                            .disabled(!available)
                            .on_click(cx.listener(move |menu, _, window, cx| {
                                menu.dismiss(window, cx);
                                let _ = rename_view.update(cx, |this, cx| {
                                    this.open_tab_rename(&rename, window, cx);
                                });
                            })),
                    )
                    .child(
                        tab_menu_item(
                            "tab-menu-pin",
                            locale.text(if pinned { "fuzukue-client-unpin" } else { "fuzukue-client-pin" }),
                            &pin_name,
                        )
                        .disabled(!available)
                        .on_click(cx.listener(move |menu, _, window, cx| {
                            menu.dismiss(window, cx);
                            let _ = pin_view.update(cx, |this, cx| {
                                this.set_tab_pinned(pin.clone(), !pinned, window, cx);
                            });
                        })),
                    )
                    .child(
                        tab_menu_item("tab-menu-close", locale.text("fuzukue-client-close"), &close_name)
                            .disabled(!can_close)
                            .on_click(cx.listener(move |menu, _, window, cx| {
                                menu.dismiss(window, cx);
                                let _ = close_view.update(cx, |this, cx| {
                                    this.close_tab(&close, window, cx);
                                });
                            })),
                    )
            });
        let foreground = cx.theme().sidebar_foreground;
        h_flex()
            .flex_none()
            .when(active, |row| row.rounded_md().bg(cx.theme().muted))
            .child(
                Button::new(format!("tab-{index}"))
                    .custom(ButtonCustomVariant::new(cx).foreground(foreground))
                    .small()
                    .h(px(TOUCH_SIZE))
                    .min_w_0()
                    .flex_1()
                    .accessibility_label(label.clone())
                    .tooltip(tooltip)
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_2()
                            .child(
                                icon(icon_for(&target))
                                    .with_size(px(20.))
                                    .flex_none()
                                    .text_color(foreground.opacity(0.7)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_left()
                                    .child(label),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(index) = this.tab_index(&target) {
                            this.activate_tab(index, window, cx);
                        }
                    })),
            )
            .when(active, |row| row.child(menu))
            .when(active || pinned, |row| row.child(control))
    }

    fn open_tab_rename(&mut self, opening: &EditorTab, window: &mut Window, cx: &mut Context<Self>) {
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
            EditorTabTarget::Document { .. } => {
                window.open_dialog(cx, move |dialog, _, _| {
                    dialog.title(locale.text("fuzukue-client-rename-file"))
                        .close_button(false)
                        .child(locale.text("fuzukue-client-rename-file-unavailable"))
                        .footer(h_flex().justify_end().child(
                            Button::new("tab-rename-file-close").h(px(TOUCH_SIZE))
                                .label(locale.text("fuzukue-client-close"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        ))
                });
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
        window.open_dialog(cx, move |dialog, _, cx| {
            let input = dialog_input.clone();
            let opening = opening.clone();
            let view = view.clone();
            dialog.title(heading)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .child(
                    Input::new(&input)
                        .id("tab-rename-name")
                        .with_size(px(TOUCH_SIZE))
                        .aria_label(locale.text("fuzukue-client-tab-name")),
                )
                .footer(
                    h_flex().justify_end().gap_2()
                        .child(
                            Button::new("tab-rename-cancel").ghost().h(px(TOUCH_SIZE))
                                .label(locale.text("fuzukue-client-cancel"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("tab-rename-submit").h(px(TOUCH_SIZE))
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
        match &tab.opening.target {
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
        }
    }
}

#[cfg(test)]
mod icon_tests {
    use super::{FILE, NEW_CHAT, NEW_MEMO, PAPER};

    #[test]
    fn new_chat_and_memo_icons_share_the_same_plus_path() {
        const PLUS_PATH: &[u8] = b"M12 8.5v8M8 12.5h8";
        assert!(NEW_CHAT.windows(PLUS_PATH.len()).any(|window| window == PLUS_PATH));
        assert!(NEW_MEMO.windows(PLUS_PATH.len()).any(|window| window == PLUS_PATH));
    }

    #[test]
    fn memo_and_document_icons_are_distinct() {
        assert_ne!(PAPER, FILE);
    }
}
