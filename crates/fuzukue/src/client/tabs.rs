use std::path::{Path, PathBuf};

use anyhow::Context as _;
use gpui_kit::{
    base::{Selectable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex, v_flex, ActiveTheme as _, Sizable as _, WindowExt as _,
    },
    div,
    prelude::*,
    px, relative, Context, Entity, Focusable as _, PathPromptOptions, Window,
};

use super::{rich_document::Viewer, Client};

pub(super) const SIDEBAR_WIDTH: f32 = 245.;

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
pub(super) type FileSelection =
    futures::channel::oneshot::Receiver<anyhow::Result<Option<Vec<PathBuf>>>>;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum TabKey {
    Conversation(String),
    LocalDocument(PathBuf),
}

pub(super) struct Tab {
    key: TabKey,
    pub(super) viewer: Option<Entity<Viewer>>,
}

struct ClosedTab {
    key: TabKey,
    index: usize,
}

#[derive(Default)]
pub(super) struct ClosedTabs {
    entries: Vec<ClosedTab>,
}

impl ClosedTabs {
    fn record_close(&mut self, key: TabKey, index: usize) {
        self.entries.push(ClosedTab { key, index });
    }

    fn last_closed(&self) -> Option<&ClosedTab> {
        self.entries.last()
    }

    fn record_open(&mut self, key: &TabKey) {
        self.entries.retain(|tab| &tab.key != key);
    }
}

pub(super) enum CloseRequest {
    Document(PathBuf),
    Window,
}

impl Client {
    pub(super) fn install_tab_handlers(window: &Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            view.update(cx, |this, cx| this.window_can_close(cx))
                .unwrap_or(true)
        });

        let view = cx.weak_entity();
        let window_id = window.window_handle().window_id();
        cx.intercept_keystrokes(move |event, window, cx| {
            let key = &event.keystroke;
            let mods = key.modifiers;
            if window.window_handle().window_id() == window_id
                && key.key.eq_ignore_ascii_case("t")
                && mods.control
                && mods.shift
                && !mods.alt
                && !mods.platform
                && !window.has_active_dialog(cx)
                && view
                    .update(cx, |this, cx| this.restore_tab(window, cx))
                    .unwrap_or(false)
            {
                cx.stop_propagation();
            }
        })
        .detach();
    }

    pub(super) fn pick_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = |cx: &mut Context<Self>| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Open local file".into()),
            })
        };
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        let selection = self
            .shot_document_selection
            .take()
            .unwrap_or_else(|| prompt(cx));
        #[cfg(not(all(target_os = "linux", feature = "headless-shot")))]
        let selection = prompt(cx);
        cx.spawn_in(window, async move |view, cx| {
            let Ok(selection) = selection.await else {
                return;
            };
            let _ = view.update_in(cx, |this, window, cx| match selection {
                Ok(Some(paths)) => {
                    if let Some(path) = paths.into_iter().next() {
                        this.open_document(path, this.tabs.len(), window, cx);
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    this.document_error = Some(format!("Opening local file: {error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn open_document(
        &mut self,
        path: PathBuf,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let result = (|| {
            let path = path
                .canonicalize()
                .with_context(|| format!("Opening {}", path.display()))?;
            let key = TabKey::LocalDocument(path.clone());
            if let Some(index) = self.tab_index(&key) {
                return Ok(index);
            }
            let mut viewer = Viewer::open_canonical(path, px(SIDEBAR_WIDTH))?;
            let viewer = cx.new(|cx| {
                viewer.start_workspace(window, cx);
                viewer
            });
            let index = index.min(self.tabs.len());
            self.tabs.insert(
                index,
                Tab {
                    key,
                    viewer: Some(viewer),
                },
            );
            Ok::<_, anyhow::Error>(index)
        })();

        match result {
            Ok(index) => {
                self.document_error = None;
                self.finish_opening_tab(index, window, cx);
                true
            }
            Err(error) => {
                self.document_error = Some(format!("{error:#}"));
                cx.notify();
                false
            }
        }
    }

    pub(super) fn open_conversation(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_conversation_at(id, self.tabs.len(), window, cx);
    }

    fn open_conversation_at(
        &mut self,
        id: String,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = TabKey::Conversation(id);
        let index = match self.tab_index(&key) {
            Some(index) => index,
            None => {
                let index = index.min(self.tabs.len());
                self.tabs.insert(index, Tab { key, viewer: None });
                index
            }
        };
        self.finish_opening_tab(index, window, cx);
    }

    fn tab_index(&self, key: &TabKey) -> Option<usize> {
        self.tabs.iter().position(|tab| &tab.key == key)
    }

    fn finish_opening_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let key = &self.tabs[index].key;
        self.closed_tabs.record_open(key);
        self.activate_tab(index, window, cx);
    }

    fn activate_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_first_thread = false;
        self.active_tab = Some(index);
        match &self.tabs[index].key {
            TabKey::Conversation(id) if self.selected.as_ref() != Some(id) => {
                self.select(id.clone(), window, cx);
            }
            TabKey::Conversation(id) => self.drafts[id]
                .input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx),
            TabKey::LocalDocument(_) => {
                self.clear_conversation();
                let focus = self.tabs[index]
                    .viewer
                    .as_ref()
                    .and_then(|viewer| viewer.read(cx).edit_focus(cx))
                    .unwrap_or_else(|| self.tab_focus.clone());
                focus.focus(window, cx);
            }
        }
        cx.notify();
    }

    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let tab = &self.tabs[index];
        if let TabKey::LocalDocument(path) = &tab.key {
            if tab
                .viewer
                .as_ref()
                .is_some_and(|viewer| viewer.read(cx).has_unsaved_changes(cx))
            {
                self.close_request = Some(CloseRequest::Document(path.clone()));
                self.activate_tab(index, window, cx);
                return;
            }
        }
        self.remove_tab(index, window, cx);
    }

    fn remove_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tabs.remove(index);
        if let Some(viewer) = tab.viewer {
            viewer.update(cx, |viewer, cx| viewer.release_reference(window, cx));
        }
        self.closed_tabs.record_close(tab.key, index);
        if let Some(active) = self.active_tab {
            if active == index && self.tabs.is_empty() {
                self.active_tab = None;
                self.clear_conversation();
                self.tab_focus.focus(window, cx);
            } else if active == index {
                self.activate_tab(index.min(self.tabs.len() - 1), window, cx);
            } else if active > index {
                self.active_tab = Some(active - 1);
            }
        }
        cx.notify();
    }

    fn restore_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.close_request.is_some() {
            return false;
        }
        let Some(ClosedTab { key, index }) = self.closed_tabs.last_closed() else {
            return false;
        };
        let index = *index;
        match key.clone() {
            TabKey::Conversation(id) => self.open_conversation_at(id, index, window, cx),
            TabKey::LocalDocument(path) => {
                self.open_document(path, index, window, cx);
            }
        }
        true
    }

    pub(super) fn window_can_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .tabs
            .iter()
            .filter_map(|tab| tab.viewer.as_ref())
            .any(|viewer| viewer.read(cx).has_unsaved_changes(cx))
        {
            self.close_request = Some(CloseRequest::Window);
            cx.notify();
            return false;
        }
        true
    }

    fn confirm_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.close_request.take() {
            Some(CloseRequest::Document(path)) => {
                if let Some(index) = self.tab_index(&TabKey::LocalDocument(path)) {
                    self.remove_tab(index, window, cx);
                }
            }
            Some(CloseRequest::Window) => window.remove_window(),
            None => {}
        }
        cx.notify();
    }

    pub(super) fn tab_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let border = theme.border;
        v_flex()
            .flex_shrink_0()
            .max_h(relative(0.5))
            .border_b_1()
            .border_color(border)
            .child(
                h_flex()
                    .h(px(48.))
                    .flex_shrink_0()
                    .px_4()
                    .justify_between()
                    .child(div().font_semibold().child("Tabs"))
                    .child(
                        Button::new("open-document")
                            .label("Open file…")
                            .ghost()
                            .small()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_document(window, cx)),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .id("open-tabs")
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_2()
                    .children(self.tabs.iter().enumerate().map(|(index, tab)| {
                        let (label, tooltip) = match &tab.key {
                            TabKey::Conversation(id) => {
                                let title = self
                                    .threads
                                    .iter()
                                    .find(|thread| &thread.id == id)
                                    .map_or("Conversation", |thread| thread.title.as_str());
                                (title.to_owned(), title.to_owned())
                            }
                            TabKey::LocalDocument(path) => (file_name(path), path.display().to_string()),
                        };
                        h_flex()
                            .rounded_md()
                            .when(self.active_tab == Some(index), |row| {
                                row.bg(cx.theme().secondary)
                            })
                            .child(
                                Button::new(format!("tab-{index}"))
                                    .ghost()
                                    .small()
                                    .selected(self.active_tab == Some(index))
                                    .min_w_0()
                                    .flex_1()
                                    .tooltip(tooltip)
                                    .child(
                                        div().w_full().truncate().text_left().child(label.clone()),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.activate_tab(index, window, cx)
                                    })),
                            )
                            .child(
                                Button::new(format!("close-tab-{index}"))
                                    .ghost()
                                    .small()
                                    .label("×")
                                    .accessibility_label(format!("Close {label}"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_tab(index, window, cx)
                                    })),
                            )
                    })),
            )
    }

    pub(super) fn tab_notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let border = cx.theme().border;
        let notice = if let Some(request) = &self.close_request {
            let message = match request {
                CloseRequest::Document(path) => {
                    format!("Discard unsaved changes to {}?", file_name(path))
                }
                CloseRequest::Window => "Discard unsaved changes and close the window?".into(),
            };
            h_flex()
                .gap_2()
                .child(div().flex_1().min_w_0().child(message))
                .child(
                    Button::new("keep-editing")
                        .label("Keep editing")
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_request = None;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("discard-and-close")
                        .label("Discard and close")
                        .danger()
                        .small()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.confirm_close(window, cx)),
                        ),
                )
        } else {
            h_flex()
                .gap_2()
                .child(div().flex_1().min_w_0().child(self.document_error.clone()?))
                .child(
                    Button::new("dismiss-document-error")
                        .label("Dismiss")
                        .ghost()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.document_error = None;
                            cx.notify();
                        })),
                )
        };
        Some(
            notice
                .px_4()
                .py_2()
                .text_sm()
                .border_b_1()
                .border_color(border),
        )
    }
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
