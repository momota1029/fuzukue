use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context as _, Result};
use fuzukue_server_protocol::{Document, EditorTab, EditorTabTarget, Request, Response};
use gpui_kit::{
    base::{Disableable as _, Selectable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex, v_flex, ActiveTheme as _, Sizable as _, WindowExt as _,
    },
    div,
    prelude::*,
    px, relative, Context, Entity, PathPromptOptions, Window,
};

use super::{rich_document::Viewer, unexpected, wire, Client};

pub(super) const SIDEBAR_WIDTH: f32 = 245.;

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
pub(super) type FileSelection =
    futures::channel::oneshot::Receiver<anyhow::Result<Option<Vec<PathBuf>>>>;

pub(super) struct Tab {
    pub(super) opening: EditorTab,
    pub(super) viewer: Option<Entity<Viewer>>,
    pub(super) last_activity: Option<std::time::Instant>,
    document: Option<Document>,
    error: Option<String>,
}

impl Tab {
    pub(super) fn has_unsaved_changes(&self, cx: &Context<Client>) -> bool {
        self.viewer.as_ref().is_some_and(|viewer| viewer.read(cx).has_unsaved_changes(cx))
    }
}

pub(super) enum CloseRequest {
    Document(EditorTab),
    Window,
}

enum TabAction {
    Startup(Option<PathBuf>),
    Refresh,
    OpenDocument(Request),
    Open(EditorTabTarget),
    Close(EditorTab),
    Restore,
}

async fn tab_command(address: SocketAddr, request: &Request) -> Response {
    // A reply can be lost after commit. Reuse the same request and wait for its receipt.
    loop {
        match wire::command(address, request).await {
            Ok(response) => return response,
            Err(_) => smol::Timer::after(Duration::from_millis(600)).await,
        };
    }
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
            } else if window.window_handle().window_id() == window_id {
                let _ = view.update(cx, |this, cx| {
                    this.record_active_tab_use(cx);
                    if this.checking_active_tab() {
                        cx.stop_propagation();
                    }
                });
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
                        this.open_document(path, window, cx);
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

    pub(super) fn load_tabs(
        &mut self,
        document: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_tabs(TabAction::Startup(document), window, cx);
    }

    pub(super) fn refresh_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change_tabs(TabAction::Refresh, window, cx);
    }

    pub(super) fn open_document(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let request = (|| {
            let path = path
                .canonicalize()
                .with_context(|| format!("Opening {}", path.display()))?;
            anyhow::ensure!(path.is_file(), "{} is not a file", path.display());
            let paths = self
                .document_paths
                .as_ref()
                .map_err(|err| anyhow::anyhow!("{err}"))?;
            Ok::<_, anyhow::Error>(Request::RegisterDocument {
                locator: paths.register_path(&path)?,
                display_name: file_name(&path),
                origin_thread_id: None,
            })
        })();
        match request {
            Ok(request) => self.change_tabs(TabAction::OpenDocument(request), window, cx),
            Err(error) => {
                self.document_error = Some(format!("{error:#}"));
                cx.notify();
            }
        }
    }

    pub(super) fn open_conversation(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_tab(EditorTabTarget::Conversation { thread_id: id }, window, cx);
    }

    pub(super) fn open_tab(
        &mut self,
        target: EditorTabTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_tabs(TabAction::Open(target), window, cx);
    }

    fn change_tabs(&mut self, action: TabAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_busy || self.close_request.is_some() {
            return;
        }
        self.tab_busy = true;
        self.document_error = None;
        if let TabAction::Close(tab) = &action {
            self.closing_tab = Some(tab.clone());
            if self
                .active_tab
                .is_some_and(|index| self.tabs[index].opening == *tab)
            {
                self.tab_focus.focus(window, cx);
            }
        }
        cx.notify();

        let address = self.address;
        let mut loaded = self
            .tabs
            .iter()
            .filter(|tab| tab.viewer.is_some())
            .map(|tab| tab.opening.target.clone())
            .collect::<Vec<_>>();
        cx.spawn_in(window, async move |view, cx| {
            let client_request_id = format!("{:032x}", rand::random::<u128>());
            let changed = async {
                let request = match &action {
                    TabAction::Startup(_) | TabAction::Refresh => return Ok(None),
                    TabAction::OpenDocument(request) => {
                        let document = match tab_command(address, request).await {
                            Response::Document { document } => document,
                            response => return Err(unexpected(response)),
                        };
                        Request::OpenEditorTab {
                            target: EditorTabTarget::Document {
                                document_id: document.id,
                            },
                            client_request_id,
                        }
                    }
                    TabAction::Open(target) => Request::OpenEditorTab {
                        target: target.clone(),
                        client_request_id,
                    },
                    TabAction::Close(tab) => Request::CloseEditorTab {
                        tab: tab.clone(),
                        client_request_id,
                    },
                    TabAction::Restore => Request::RestoreEditorTab { client_request_id },
                };
                match tab_command(address, &request).await {
                    Response::EditorTabChanged { tab } => Ok(tab),
                    response => Err(unexpected(response)),
                }
            }
            .await;

            let mut focus = None;
            let error = match (&action, changed) {
                (TabAction::Close(expected), Ok(Some(tab))) if *expected == tab => {
                    loaded.retain(|target| target != &tab.target);
                    let _ = view.update_in(cx, |this, window, cx| {
                        this.closing_tab = None;
                        if let Some(index) = this.tabs.iter().position(|entry| entry.opening == tab)
                        {
                            this.remove_tab(index, window, cx);
                        }
                    });
                    None
                }
                (TabAction::Close(_), Ok(_)) => {
                    Some("Unexpected close receipt from fuzukue-server".into())
                }
                (_, Ok(tab)) => {
                    focus = tab.map(|tab| tab.target);
                    None
                }
                (_, Err(error)) => Some(error.to_string()),
            };

            let snapshot = match tab_command(address, &Request::ListEditorTabs).await {
                Response::EditorTabs { tabs } => {
                    let mut snapshot = Vec::with_capacity(tabs.len());
                    for opening in tabs {
                        let document = match &opening.target {
                            EditorTabTarget::Document { document_id }
                                if !loaded.contains(&opening.target) =>
                            {
                                let request = Request::GetDocument {
                                    document_id: document_id.clone(),
                                };
                                Some(match tab_command(address, &request).await {
                                    Response::Document { document }
                                        if document.id == *document_id =>
                                    {
                                        Ok(document)
                                    }
                                    response => Err(unexpected(response)),
                                })
                            }
                            _ => None,
                        };
                        snapshot.push((opening, document));
                    }
                    Ok(snapshot)
                }
                response => Err(unexpected(response)),
            };

            let _ = view.update_in(cx, |this, window, cx| {
                this.tab_busy = false;
                this.closing_tab = None;
                this.document_error = error;
                match snapshot {
                    Ok(snapshot) => this.apply_tab_snapshot(snapshot, focus, window, cx),
                    Err(err) => this.document_error = Some(err.to_string()),
                }
                if let TabAction::Startup(document) = action {
                    this.load_threads(None, window, cx);
                    if let Some(path) = document {
                        this.open_document(path, window, cx);
                    }
                }
                this.refresh_after_inactivity(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_tab_snapshot(
        &mut self,
        snapshot: Vec<(EditorTab, Option<Result<Document>>)>,
        focus: Option<EditorTabTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = self
            .active_tab
            .map(|index| self.tabs[index].opening.clone());
        let mut old = std::mem::take(&mut self.tabs);
        for (opening, document) in snapshot {
            let mut tab = if let Some(index) = old
                .iter()
                .position(|tab| tab.opening.target == opening.target)
            {
                let mut tab = old.remove(index);
                tab.opening = opening;
                tab
            } else {
                Tab {
                    opening,
                    viewer: None,
                    last_activity: None,
                    document: None,
                    error: None,
                }
            };
            if let Some(document) = document {
                match document {
                    Ok(document) => {
                        let viewer = self
                            .document_paths
                            .as_ref()
                            .map_err(|err| anyhow::anyhow!("{err}"))
                            .and_then(|paths| paths.resolve(&document.locator))
                            .and_then(|path| Viewer::open_canonical(path, px(SIDEBAR_WIDTH)));
                        match viewer {
                            Ok(mut viewer) => {
                                tab.viewer = Some(cx.new(|cx| {
                                    viewer.start_workspace(window, self.locale, cx);
                                    viewer
                                }));
                                tab.error = None;
                            }
                            Err(err) => tab.error = Some(format!("{err:#}")),
                        }
                        tab.document = Some(document);
                    }
                    Err(err) => tab.error = Some(err.to_string()),
                }
            }
            self.tabs.push(tab);
        }

        for tab in old {
            // Another client may have closed an opening. Keep any local edits
            // until this client has resolved its own discard confirmation.
            if self.tab_has_draft(&tab, cx) {
                self.tabs.push(tab);
            } else if let Some(viewer) = tab.viewer {
                viewer.update(cx, |viewer, cx| viewer.release_tab(window, cx));
            }
        }

        let focused = focus.as_ref().and_then(|target| self.tab_index(target));
        let index = focused
            .or_else(|| {
                previous
                    .as_ref()
                    .and_then(|tab| self.tab_index(&tab.target))
            })
            .or_else(|| (!self.tabs.is_empty()).then_some(0));
        self.active_tab = index;
        if let Some(index) = index {
            if focused.is_some() || previous.as_ref() != Some(&self.tabs[index].opening) {
                self.focus_tab(index, window, cx);
            }
        } else {
            self.clear_conversation();
        }
    }

    fn tab_index(&self, target: &EditorTabTarget) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| &tab.opening.target == target)
    }

    pub(super) fn activate_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let opening = &self.tabs[index].opening;
        if self.checking_tab(opening) {
            self.open_tab(opening.target.clone(), window, cx);
        } else {
            self.focus_tab(index, window, cx);
            self.record_active_tab_use(cx);
        }
    }

    fn focus_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Some(index);
        let opening = self.tabs[index].opening.clone();
        match &opening.target {
            EditorTabTarget::Conversation { thread_id } => {
                self.select(thread_id.clone(), opening, window, cx);
            }
            EditorTabTarget::Document { .. } => {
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

    fn close_tab(&mut self, opening: &EditorTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_busy || self.fetching || self.close_request.is_some() {
            return;
        }
        let Some(index) = self.tabs.iter().position(|tab| &tab.opening == opening) else {
            return;
        };
        if self.tabs[index].has_unsaved_changes(cx) {
            self.close_request = Some(CloseRequest::Document(opening.clone()));
            self.focus_tab(index, window, cx);
        } else {
            self.change_tabs(TabAction::Close(opening.clone()), window, cx);
        }
    }

    fn remove_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tabs.remove(index);
        if let Some(viewer) = tab.viewer {
            viewer.update(cx, |viewer, cx| viewer.release_tab(window, cx));
        }
        if let Some(active) = self.active_tab {
            if active == index && self.tabs.is_empty() {
                self.active_tab = None;
                self.clear_conversation();
                self.tab_focus.focus(window, cx);
            } else if active == index {
                self.focus_tab(index.min(self.tabs.len() - 1), window, cx);
            } else if active > index {
                self.active_tab = Some(active - 1);
            }
        }
        cx.notify();
    }

    fn restore_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.fetching {
            self.change_tabs(TabAction::Restore, window, cx);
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
            Some(CloseRequest::Document(tab)) => {
                self.change_tabs(TabAction::Close(tab), window, cx)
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
                    .child(
                        div()
                            .font_semibold()
                            .child(self.locale.text("fuzukue-client-tabs")),
                    )
                    .child(
                        Button::new("open-document")
                            .label(self.locale.text("fuzukue-client-open-file"))
                            .ghost()
                            .small()
                            .disabled(self.tab_busy || self.close_request.is_some())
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
                        let opening = tab.opening.clone();
                        let target = opening.target.clone();
                        let label = self.tab_label(tab);
                        let tooltip = tab.document.as_ref().map_or_else(
                            || label.clone(),
                            |document| document.locator.relative_path.clone(),
                        );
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
                                        if let Some(index) = this.tab_index(&target) {
                                            this.activate_tab(index, window, cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new(format!("close-tab-{index}"))
                                    .ghost()
                                    .small()
                                    .label("×")
                                    .accessibility_label(format!("Close {label}"))
                                    .disabled(
                                        self.tab_busy
                                            || self.fetching
                                            || self.close_request.is_some(),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_tab(&opening, window, cx)
                                    })),
                            )
                    })),
            )
    }

    fn tab_label(&self, tab: &Tab) -> String {
        match &tab.opening.target {
            EditorTabTarget::Conversation { thread_id } => self
                .threads
                .iter()
                .find(|thread| &thread.id == thread_id)
                .map_or_else(|| "Conversation".into(), |thread| thread.title.clone()),
            EditorTabTarget::Document { .. } => tab.document.as_ref().map_or_else(
                || "Document".into(),
                |document| document.display_name.clone(),
            ),
        }
    }

    pub(super) fn active_document(&self) -> Option<Result<Entity<Viewer>, String>> {
        let tab = self.tabs.get(self.active_tab?)?;
        if self.closing_tab.as_ref() == Some(&tab.opening) {
            return Some(Err(self.locale.text("fuzukue-client-updating-tabs").into()));
        }
        match tab.opening.target {
            EditorTabTarget::Document { .. } => Some(tab.viewer.clone().ok_or_else(|| {
                tab.error.clone().unwrap_or_else(|| {
                    self.locale
                        .text("fuzukue-client-document-unavailable")
                        .into()
                })
            })),
            EditorTabTarget::Conversation { .. } => None,
        }
    }

    pub(super) fn tab_notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let border = cx.theme().border;
        let notice = if let Some(request) = &self.close_request {
            let message = match request {
                CloseRequest::Document(opening) => {
                    let name = self
                        .tab_index(&opening.target)
                        .map(|index| self.tab_label(&self.tabs[index]))
                        .unwrap_or_default();
                    format!("Discard unsaved changes to {name}?")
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
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_request = None;
                            this.refresh_after_inactivity(window, cx);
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
        } else if self.tab_busy {
            if self
                .active_tab
                .is_some_and(|index| self.closing_tab.as_ref() == Some(&self.tabs[index].opening))
            {
                return None;
            }
            h_flex().child(self.locale.text("fuzukue-client-updating-tabs"))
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
