use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{DocumentSummary, EditorTabTarget, Memo, Request, Response};
use gpui_kit::{
    base::{Disableable as _, Selectable as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex, ActiveTheme as _, Icon, Sizable as _,
    },
    div,
    prelude::*,
    px, AnyElement, Context, Entity, Focusable as _, Window,
};

use super::{
    composing, memo,
    tabs::{Tab, SIDEBAR_WIDTH},
    unexpected, wire, Client,
};

const CHAT: &[u8] = include_bytes!("../../assets/icons/message-square.svg");
const PAPER: &[u8] = include_bytes!("../../assets/icons/sidebar-paper.svg");
const FILE: &[u8] = include_bytes!("../../assets/icons/file-text.svg");
const NEW_CHAT: &[u8] = include_bytes!("../../assets/icons/sidebar-chat-plus.svg");
const NEW_MEMO: &[u8] = include_bytes!("../../assets/icons/sidebar-paper-plus.svg");
const SEARCH: &[u8] = include_bytes!("../../assets/icons/search.svg");
const PIN: &[u8] = include_bytes!("../../assets/icons/pin.svg");
const CLOSE: &[u8] = include_bytes!("../../assets/icons/x.svg");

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

fn icon_button(id: &'static str, name: &str, data: &'static [u8]) -> Button {
    Button::new(id)
        .ghost()
        .with_size(px(28.))
        .size(px(44.))
        .icon(icon(data))
        .accessibility_label(name.to_owned())
        .tooltip(name.to_owned())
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
        let selected = theme.secondary;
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
                        )
                        .disabled(!available)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.create_thread(window, cx)),
                        ),
                    )
                    .child(
                        icon_button("new-memo", locale.text("fuzukue-client-new-memo"), NEW_MEMO)
                            .disabled(!available)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.create_memo(window, cx)),
                            ),
                    )
                    .child(
                        icon_button("search-tabs", locale.text("fuzukue-client-search"), SEARCH)
                            .selected(self.sidebar_search.visible)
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
                    .children(self.tabs.iter().enumerate().map(|(index, tab)| {
                        let opening = tab.opening.clone();
                        let target = opening.target.clone();
                        let label = self.tab_label(tab, cx);
                        let tooltip = tab.document.as_ref().map_or_else(
                            || label.clone(),
                            |document| document.locator.relative_path.clone(),
                        );
                        let active = !self.sidebar_search.visible && self.active_tab == Some(index);
                        let mut args = fuzukue_i18n::FluentArgs::new();
                        args.set("title", label.clone());
                        let close = locale.format("fuzukue-client-close-tab", &args);
                        let pinned = tab.pinned;
                        let pin = locale.format(
                            if pinned { "fuzukue-client-unpin-tab" } else { "fuzukue-client-pin-tab" },
                            &args,
                        );
                        let pin_opening = opening.clone();
                        h_flex()
                            .flex_none()
                            .rounded_md()
                            .when(active, |row| row.bg(selected))
                            .child(
                                Button::new(format!("tab-{index}"))
                                    .ghost()
                                    .small()
                                    .h(px(44.))
                                    .selected(active)
                                    .min_w_0()
                                    .flex_1()
                                    .icon(icon(icon_for(&target)))
                                    .accessibility_label(label.clone())
                                    .tooltip(tooltip)
                                    .child(div().w_full().truncate().text_left().child(label))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(index) = this.tab_index(&target) {
                                            this.activate_tab(index, window, cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new(format!("pin-tab-{index}"))
                                    .ghost()
                                    .small()
                                    .size(px(44.))
                                    .icon(icon(PIN))
                                    .selected(pinned)
                                    .accessibility_label(pin.clone())
                                    .tooltip(pin)
                                    .disabled(!available)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.set_tab_pinned(pin_opening.clone(), !pinned, window, cx);
                                    })),
                            )
                            .child(
                                Button::new(format!("close-tab-{index}"))
                                    .ghost()
                                    .small()
                                    .size(px(44.))
                                    .icon(icon(CLOSE))
                                    .accessibility_label(close.clone())
                                    .tooltip(close)
                                    .disabled(
                                        !available
                                            || tab.memo.as_ref().is_some_and(|memo| memo.saving),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_tab(&opening, window, cx);
                                    })),
                            )
                    })),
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
