//! Workspace navigation over native Method editions and Literature exports.
mod model;
mod run_action;
#[cfg(test)]
mod tests;

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{ensure, Context as _, Result};
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{
    DocumentLocator, EditorTabTarget, FileEntry, PermissionMode, Request, Response, ENVIRONMENT_DOCUMENT_ROOT,
};
use gpui_kit::{
    base::StyledExt as _,
    component::{button::ButtonVariants as _, h_flex, v_flex, ActiveTheme as _},
    div,
    prelude::*,
    AnyElement, Context, FocusHandle, ScrollHandle, Task, WeakEntity, Window,
};

use self::model::{
    card_id, join, parent, slug, Edition, Index, Links, RecordedRun, Source, DETAIL_LIMIT,
    INDEX_SUFFIX,
};
use super::{
    document_browser::{list_environment_files, list_folder},
    document_content::DocumentFile,
    wire, Client,
};
use crate::sizes::touch_button;

const LOAD_TIMEOUT: Duration = Duration::from_secs(15);
const PAGE: usize = 16;

pub(super) fn is_source(path: &str) -> bool {
    Source::of(path).is_some()
}

struct Routes {
    root: String,
    edition: Edition,
    names: Vec<String>,
    selected: usize,
}

struct Card {
    id: String,
    title: String,
    description: String,
    stage: Option<String>,
    runs: Vec<(String, Result<RecordedRun>)>,
    run_id: Option<String>,
}

enum Content {
    Routes(Routes),
    Card(Card),
}

#[derive(Clone)]
struct Evidence {
    manifest: DocumentFile,
    index: Arc<Index>,
    origin: usize,
}

pub(super) struct Method {
    client: WeakEntity<Client>,
    address: SocketAddr,
    file: DocumentFile,
    locale: Locale,
    focus: FocusHandle,
    scroll: ScrollHandle,
    content: Option<Result<Content>>,
    graph: Option<Result<Option<Evidence>>>,
    selected: Option<(usize, Option<Result<Links>>)>,
    page: usize,
    task: Option<Task<()>>,
    graph_task: Option<Task<()>>,
    links_task: Option<Task<()>>,
    action: Option<Task<()>>,
    notice: Option<String>,
    run_preview: Option<(DocumentFile, String, PathBuf, run_action::Preview)>,
}

impl Client {
    fn method_source(&self) -> Option<DocumentFile> {
        let tab = self.tabs.get(self.active_tab?)?;
        if self.closing_tab.as_ref() == Some(&tab.opening) {
            return None;
        }
        let document = tab.document.as_ref()?;
        Source::of(&document.locator.relative_path)?;
        Some(DocumentFile::from(document))
    }

    pub(super) fn active_method(&self, cx: &gpui_kit::App) -> Option<gpui_kit::Entity<Method>> {
        let view = self.method.as_ref()?;
        (self.method_source()? == view.read(cx).file).then(|| view.clone())
    }

    pub(super) fn method_button(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let file = self.method_source()?;
        let writing = matches!(
            Source::of(&file.locator.relative_path),
            Some(Source::Writing(_))
        );
        let label = if writing {
            self.locale.text("literature-evidence-title")
        } else {
            self.locale.text("fuzukue-client-method-title")
        };
        Some(
            touch_button("open-method")
                .ghost()
                .label(label)
                .on_click(cx.listener(move |client, _, window, cx| {
                    let (address, locale, owner) =
                        (client.address, client.locale, cx.weak_entity());
                    let view = cx.new(|cx| Method::new(owner, address, file.clone(), locale, cx));
                    view.read(cx).focus().focus(window, cx);
                    client.method = Some(view);
                    cx.notify();
                }))
                .into_any_element(),
        )
    }
}

impl Method {
    pub(super) fn focus(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn new(
        client: WeakEntity<Client>,
        address: SocketAddr,
        file: DocumentFile,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            client,
            address,
            file,
            locale,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            content: None,
            graph: None,
            selected: None,
            page: 0,
            task: None,
            graph_task: None,
            links_task: None,
            action: None,
            notice: None,
            run_preview: None,
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.action.is_some() {
            return;
        }
        self.content = None;
        self.graph = None;
        self.selected = None;
        self.graph_task = None;
        self.links_task = None;
        self.notice = None;
        self.run_preview = None;
        let (address, file) = (self.address, self.file.clone());
        self.task = Some(cx.spawn(async move |view, cx| {
            let loaded = timed(load(address, &file)).await;
            let _ = view.update(cx, |this, cx| {
                if let Ok(Content::Card(card)) = &loaded {
                    this.load_evidence(card.id.clone(), cx);
                }
                this.content = Some(loaded);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn load_evidence(&mut self, id: String, cx: &mut Context<Self>) {
        let (address, locator) = (self.address, self.file.locator.clone());
        self.graph_task = Some(cx.spawn(async move |view, cx| {
            let graph = timed(locate_evidence(address, &locator, &id)).await;
            let _ = view.update(cx, |this, cx| {
                let origin = graph
                    .as_ref()
                    .ok()
                    .and_then(Option::as_ref)
                    .map(|graph| graph.origin);
                this.graph = Some(graph);
                if let Some(ordinal) = origin {
                    this.trace(ordinal, cx);
                }
                cx.notify();
            });
        }));
    }

    fn trace(&mut self, ordinal: usize, cx: &mut Context<Self>) {
        let Some(Ok(Some(graph))) = &self.graph else {
            return;
        };
        let graph = graph.clone();
        let address = self.address;
        self.selected = Some((ordinal, None));
        self.page = 0;
        self.links_task = Some(cx.spawn(async move |view, cx| {
            let loaded = timed(load_links(address, &graph, ordinal)).await;
            let _ = view.update(cx, |this, cx| {
                this.selected = Some((ordinal, Some(loaded)));
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_document(
        &mut self,
        locator: DocumentLocator,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.action.is_some() {
            return;
        }
        let address = self.address;
        self.action = Some(cx.spawn_in(window, async move |view, cx| {
            let loaded = timed(DocumentFile::resolve(address, locator)).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.action = None;
                match loaded {
                    Ok(file) => {
                        let _ = this.client.update(cx, |client, cx| {
                            if !client.reading_active
                                && !client.files_panes.main_active
                                && client.method_source().as_ref() == Some(&this.file)
                            {
                                client.open_document_id(file.id, window, cx);
                            }
                        });
                    }
                    Err(error) => this.notice = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        }));
    }

    fn reader(&mut self, page: Option<&'static str>, cx: &mut Context<Self>) {
        if self.action.is_some() || !self.local_reader_available() {
            return;
        }
        let Some(Ok(Content::Routes(routes))) = &self.content else {
            return;
        };
        let Some(route) = routes.names.get(routes.selected).cloned() else {
            return;
        };
        let config = at(&self.file.locator, join(&routes.root, "harness.toml"));
        let (address, locale) = (self.address, self.locale);
        self.notice = Some(locale.text("fuzukue-client-method-opening").into());
        self.action = Some(cx.spawn(async move |view, cx| {
            let result = async {
                let root = timed(local_root(address, config)).await?;
                smol::unblock(move || reader_action(&root, &route, page)).await
            }
            .await;
            let _ = view.update(cx, |this, cx| {
                this.action = None;
                this.notice = match result {
                    Ok(message) if page.is_none() => Some(message.unwrap_or_else(|| {
                        locale.text("fuzukue-client-method-built")
                        .into()
                    })),
                    Ok(_) => None,
                    Err(error) => Some(format!("{error:#}")),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn local_reader_available(&self) -> bool {
        self.file.locator.root_id == ENVIRONMENT_DOCUMENT_ROOT
            && self.address.ip().is_loopback()
            && super::remote_enrollment::configured().is_none()
    }

    // Opening a document clears the live transcript. Prefer its parent and
    // otherwise use only the last selected conversation while its tab is open.
    fn run_thread(&self, cx: &Context<Self>) -> Option<String> {
        let client = self.client.upgrade()?;
        let client = client.read(cx);
        if !self.local_reader_available() || client.method_source().as_ref() != Some(&self.file)
            || client.files_panes.main_active || client.reading_active {
            return None;
        }
        if let Some(parent) = client.tabs.get(client.active_tab?)?.document.as_ref()?.parent.as_ref() {
            return (!parent.archived).then(|| parent.thread_id.clone());
        }
        let opening = client.method_conversation.as_ref()?;
        let EditorTabTarget::Conversation { thread_id } = &opening.target else { return None; };
        (client.closing_tab.as_ref() != Some(opening) && client.tabs.iter().any(|tab| &tab.opening == opening))
            .then(|| thread_id.clone())
    }

    async fn check_permission(address: SocketAddr, thread: &str) -> Result<()> {
        let request = Request::GetThreadPage { thread_id: thread.to_owned(), before: None, pending_request: None };
        let reply = timed(wire::command(address, &request)).await?;
        let page = super::history_pages::validate_page(reply, thread, None)?;
        ensure!(page.thread.permission_mode != PermissionMode::Plan, "Method execution is not permitted in Plan mode.");
        Ok(())
    }

    fn prepare_run(&mut self, id: String, cx: &mut Context<Self>) {
        if self.action.is_some() { return; }
        let Some(thread) = self.run_thread(cx).filter(|_| card_id(&id)) else {
            self.notice = Some(self.locale.text("fuzukue-client-method-conversation-required").into());
            cx.notify();
            return;
        };
        self.run_preview = None;
        let Some(Source::Method(root)) = Source::of(&self.file.locator.relative_path) else { return; };
        let config = at(&self.file.locator, join(root, "harness.toml"));
        let (address, file) = (self.address, self.file.clone());
        self.action = Some(cx.spawn(async move |view, cx| {
            let result = async {
                Self::check_permission(address, &thread).await?;
                let root = timed(local_root(address, config)).await?;
                let plan = smol::unblock({ let root = root.clone(); let id = id.clone(); move || run_action::preview(&root, &id) }).await?;
                Ok::<_, anyhow::Error>((root, plan))
            }.await;
            let _ = view.update(cx, |this, cx| {
                this.action = None;
                this.notice = match result {
                    Ok((root, plan)) if this.file == file && this.run_thread(cx).as_ref() == Some(&thread)
                        && matches!(&this.content, Some(Ok(Content::Card(card))) if card.run_id.as_deref() == Some(id.as_str())) => {
                        this.run_preview = Some((file, thread, root, plan));
                        None
                    }
                    Ok(_) => Some("Method selection or permission changed; prepare again.".into()),
                    Err(error) => Some(format!("{error:#}")),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn confirm_run(&mut self, cx: &mut Context<Self>) {
        if self.action.is_some() { return; }
        let Some((_, thread, _, _)) = &self.run_preview else { return; };
        if self.run_thread(cx).as_ref() != Some(thread) {
            self.run_preview = None;
            self.notice = Some("Method execution permission changed; nothing ran.".into());
            cx.notify();
            return;
        }
        let selected_id = match &self.content { Some(Ok(Content::Card(card))) => card.run_id.as_deref(), _ => None };
        let Some((file, thread, root, plan)) = run_action::consume_if_current(&mut self.run_preview, |(file, _, _, plan)| {
            file == &self.file && selected_id == Some(plan.id.as_str())
        }) else {
            self.notice = Some("Method selection changed; prepare again.".into());
            cx.notify();
            return;
        };
        let address = self.address;
        self.notice = Some(self.locale.text("fuzukue-client-method-running").into());
        self.action = Some(cx.spawn(async move |view, cx| {
            let allowed = Self::check_permission(address, &thread).await.is_ok()
                && view.update(cx, |this, cx| {
                this.file == file && this.run_thread(cx).as_ref() == Some(&thread)
                    && matches!(&this.content, Some(Ok(Content::Card(card))) if card.run_id.as_deref() == Some(plan.id.as_str()))
            }).unwrap_or(false);
            if !allowed {
                let _ = view.update(cx, |this, cx| {
                    this.action = None;
                    this.notice = Some(this.locale.text("fuzukue-client-method-canceled").into());
                    cx.notify();
                });
                return;
            }
            let result = smol::unblock(move || run_action::execute(&root, &plan)).await;
            let _ = view.update(cx, |this, cx| {
                this.action = None;
                this.reload(cx);
                this.notice = Some(match result { Ok(message) => message, Err(error) => format!("{error:#}") });
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl gpui_kit::Render for Method {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = self.locale;
        let writing = matches!(
            Source::of(&self.file.locator.relative_path),
            Some(Source::Writing(_))
        );
        let header = h_flex()
            .w_full()
            .flex_wrap()
            .gap_2()
            .child(div().text_xl().child(if writing {
                l.text("literature-evidence-title")
            } else {
                l.text("fuzukue-client-method-title")
            }))
            .child(
                touch_button("method-source")
                    .ghost()
                    .label(l.text("fuzukue-client-method-back"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let _ = this.client.update(cx, |client, cx| {
                            client.method = None;
                            if let Some(Ok(viewer)) = client.active_document() {
                                if let Some(focus) = viewer.read(cx).tab_focus(cx) {
                                    focus.focus(window, cx);
                                }
                            }
                            cx.notify();
                        });
                    })),
            )
            .child(
                touch_button("method-reload")
                    .ghost()
                    .label(l.text("fuzukue-client-method-reload"))
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            );
        v_flex()
            .size_full()
            .min_h_0()
            .track_focus(&self.focus)
            .child(
                header
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border),
            )
            .child(
                v_flex()
                    .id("method-workspace")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .p_4()
                    .gap_3()
                    .children(
                        self.notice
                            .as_ref()
                            .map(|notice| div().id(if self.action.is_some() { "method-working" } else { "method-notice" }).child(notice.clone())),
                    )
                    .child(match &self.content {
                        None => div().child(l.text("literature-loading")).into_any_element(),
                        Some(Err(error)) => div().child(format!("{error:#}")).into_any_element(),
                        Some(Ok(Content::Routes(routes))) => self.route_panel(routes, cx),
                        Some(Ok(Content::Card(card))) => self.card_panel(card, cx),
                    }),
            )
    }
}

impl Method {
    fn route_panel(&self, routes: &Routes, cx: &Context<Self>) -> AnyElement {
        let l = self.locale;
        let mut panel = v_flex().gap_3().child(div().font_semibold().child(l.text("fuzukue-client-method-routes")));
        let Some(route) = routes.names.get(routes.selected) else {
            return panel
                .child(l.text("fuzukue-client-method-no-routes"))
                .into_any_element();
        };
        let choices = h_flex()
            .flex_wrap()
            .gap_1()
            .children(routes.names.iter().enumerate().map(|(i, name)| {
                touch_button(("method-route", i))
                    .ghost()
                    .label(if i == routes.selected {
                        format!("✓ {name}")
                    } else {
                        name.clone()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.action.is_none() {
                            if let Some(Ok(Content::Routes(routes))) = &mut this.content {
                                routes.selected = i;
                                this.notice = None;
                                cx.notify();
                            }
                        }
                    }))
            }));
        panel = panel
            .child(choices)
            .child(div().child(match routes.edition {
                Edition::Full => l.text("fuzukue-client-method-full-edition"),
                Edition::RouteOnly => l.text("fuzukue-client-method-route-edition"),
            }));
        let locator = at(
            &self.file.locator,
            join(&routes.root, &format!("route/{route}/route.yaml")),
        );
        if locator != self.file.locator {
            panel = panel.child(
                touch_button("method-route-source")
                    .ghost()
                    .label(l.text("fuzukue-client-method-route-source"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_document(locator.clone(), window, cx);
                    })),
            );
        }
        if !self.local_reader_available() {
            return panel
                .child(l.text("fuzukue-client-method-local-required"))
                .into_any_element();
        }
        let mut actions = h_flex().flex_wrap().gap_2().child(
            touch_button("method-build-reader")
                .ghost()
                .label(l.text("fuzukue-client-method-build"))
                .on_click(cx.listener(|this, _, _, cx| this.reader(None, cx))),
        );
        for (file, name) in [
            (
                "index.html",
                l.text("fuzukue-client-method-open-browser"),
            ),
            (
                "code.html",
                l.text("fuzukue-client-method-evidence"),
            ),
            ("faithful.html", l.text("fuzukue-client-method-translation")),
        ] {
            if file != "faithful.html" || routes.edition == Edition::Full {
                actions = actions.child(
                    touch_button(file)
                        .ghost()
                        .label(name)
                        .on_click(cx.listener(move |this, _, _, cx| this.reader(Some(file), cx))),
                );
            }
        }
        panel
            .child(actions)
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(routes.edition.directory(route)),
            )
            .into_any_element()
    }

    fn card_panel(&self, card: &Card, cx: &Context<Self>) -> AnyElement {
        let l = self.locale;
        let mut panel = v_flex()
            .gap_3()
            .child(div().text_lg().child(card.title.clone()))
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(card.id.clone()),
            );
        if !card.description.is_empty() {
            panel = panel.child(div().child(card.description.clone()));
        }
        if let Some(stage) = &card.stage {
            panel = panel.child(div().child(format!(
                "{} · {stage}",
                l.text("fuzukue-client-method-stage")
            )));
            if let Some(Source::Method(root)) = Source::of(&self.file.locator.relative_path) {
                let config = at(&self.file.locator, join(root, "harness.toml"));
                panel = panel.child(
                    touch_button("method-harness")
                        .ghost()
                        .label(l.text("fuzukue-client-method-config"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_document(config.clone(), window, cx);
                        })),
                );
            }
        }
        if let Some(id) = &card.run_id {
            if self.local_reader_available() {
                let id = id.clone();
                panel = panel.child(touch_button("method-prepare-run").ghost()
                    .label(l.text("fuzukue-client-method-prepare"))
                    .on_click(cx.listener(move |this, _, _, cx| this.prepare_run(id.clone(), cx))));
                if let Some((file, thread, _, plan)) = &self.run_preview {
                    if file == &self.file && plan.id == card.id && self.run_thread(cx).as_ref() == Some(thread) {
                        panel = panel.child(v_flex().gap_1()
                            .child(div().child(format!("{} · {thread}", l.text("fuzukue-client-method-conversation"))))
                            .child(div().child(format!("ID: {}", plan.id)))
                            .child(div().child(format!("argv: {}", serde_json::to_string(&plan.argv).unwrap_or_default())))
                            .child(div().child(format!("cwd: {}", plan.cwd))))
                            .child(touch_button("method-confirm-run").primary()
                                .label(l.text("fuzukue-client-method-confirm"))
                                .on_click(cx.listener(|this, _, _, cx| this.confirm_run(cx))));
                    }
                }
            } else {
                panel = panel.child(l.text("fuzukue-client-method-run-requirements"));
            }
        }
        if !card.runs.is_empty() {
            panel = panel.child(div().font_semibold().child(l.text("fuzukue-client-method-records")));
            for (row, (id, record)) in card.runs.iter().enumerate() {
                panel = panel.child(div().id(format!("method-{}-run-{row}", if record.is_ok() { "saved" } else { "missing" })).child(match record {
                    Ok(record) => format!(
                        "{id} · {} · {} {}",
                        record.date,
                        l.text("fuzukue-client-method-exit"),
                        record.exit
                    ),
                    Err(_) => format!(
                        "{id} · {}",
                        l.text("fuzukue-client-method-unreadable")
                    ),
                }));
            }
            panel = panel.child(l.text("fuzukue-client-method-freshness"));
        }
        panel.child(self.evidence_panel(cx)).into_any_element()
    }

    fn evidence_panel(&self, cx: &Context<Self>) -> AnyElement {
        let l = self.locale;
        let panel = v_flex().gap_2().child(
            div()
                .font_semibold()
                .child(l.text("literature-evidence-title")),
        );
        let graph = match &self.graph {
            None => return panel.child(l.text("literature-loading")).into_any_element(),
            Some(Err(error)) => return panel.child(format!("{error:#}")).into_any_element(),
            Some(Ok(None)) => {
                return panel
                    .child(l.text("fuzukue-client-method-missing-evidence"))
                    .into_any_element()
            }
            Some(Ok(Some(graph))) => graph,
        };
        let index = graph.manifest.locator.clone();
        let mut panel = panel.child(
            touch_button("method-literature-index")
                .ghost()
                .label(l.text("fuzukue-client-method-literature"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_document(index.clone(), window, cx)
                })),
        );
        let Some((ordinal, links)) = &self.selected else {
            return panel.into_any_element();
        };
        let node = &graph.index.evidence[*ordinal];
        panel = panel.child(div().font_semibold().child(node.id.clone()));
        if *ordinal != graph.origin {
            let origin = graph.origin;
            panel = panel.child(
                touch_button("method-evidence-origin")
                    .ghost()
                    .label(l.text("fuzukue-client-method-back-to-evidence"))
                    .on_click(cx.listener(move |this, _, _, cx| this.trace(origin, cx))),
            );
        }
        if let Some(path) = node.imported_path(parent(&graph.manifest.locator.relative_path)) {
            let locator = at(&graph.manifest.locator, path);
            if locator != self.file.locator {
                panel = panel.child(
                    touch_button("method-evidence-source")
                        .ghost()
                        .label(l.text("fuzukue-client-method-open-card"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_document(locator.clone(), window, cx)
                        })),
                );
            }
        }
        let links = match links {
            None => return panel.child(l.text("literature-loading")).into_any_element(),
            Some(Err(error)) => return panel.child(format!("{error:#}")).into_any_element(),
            Some(Ok(links)) => links,
        };
        let total = links.links.len() + links.incoming.len();
        if total == 0 {
            return panel
                .child(l.text("literature-evidence-no-links"))
                .into_any_element();
        }
        let mut previous = "";
        for (row, (direction, link)) in links
            .links
            .iter()
            .map(|link| ("literature-evidence-outgoing", link))
            .chain(
                links
                    .incoming
                    .iter()
                    .map(|link| ("literature-evidence-incoming", link)),
            )
            .enumerate()
            .skip(self.page * PAGE)
            .take(PAGE)
        {
            if previous != direction {
                panel = panel.child(div().font_semibold().child(l.text(direction)));
                previous = direction;
            }
            let text = format!("{} · {}", link.id, l.text(link.status.key()));
            panel = if let Some(target) = graph.index.by_id(&link.id) {
                panel.child(
                    touch_button(("method-evidence-edge", row))
                        .ghost()
                        .label(text)
                        .on_click(cx.listener(move |this, _, _, cx| this.trace(target, cx))),
                )
            } else {
                panel.child(div().child(text))
            };
        }
        panel
            .child(
                h_flex()
                    .gap_2()
                    .children((self.page > 0).then(|| {
                        touch_button("method-evidence-prev")
                            .ghost()
                            .label(l.text("literature-prev"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.page -= 1;
                                cx.notify();
                            }))
                    }))
                    .children(((self.page + 1) * PAGE < total).then(|| {
                        touch_button("method-evidence-next")
                            .ghost()
                            .label(l.text("literature-next"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.page += 1;
                                cx.notify();
                            }))
                    })),
            )
            .into_any_element()
    }
}

fn at(locator: &DocumentLocator, path: String) -> DocumentLocator {
    DocumentLocator {
        relative_path: path,
        ..locator.clone()
    }
}

async fn timed<T>(future: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    futures::pin_mut!(future);
    let timeout = async {
        smol::Timer::after(LOAD_TIMEOUT).await;
        anyhow::bail!("Timed out reading workspace files")
    };
    futures::pin_mut!(timeout);
    match futures::future::select(future, timeout).await {
        futures::future::Either::Left((result, _))
        | futures::future::Either::Right((result, _)) => result,
    }
}

async fn list(
    address: SocketAddr,
    locator: &DocumentLocator,
    path: &str,
) -> Result<Vec<FileEntry>> {
    if locator.root_id == ENVIRONMENT_DOCUMENT_ROOT {
        list_environment_files(address, &locator.toryo_id, path).await
    } else {
        list_folder(address, &locator.toryo_id, path).await
    }
}

async fn read(address: SocketAddr, locator: DocumentLocator) -> Result<String> {
    let file = DocumentFile::resolve(address, locator).await?;
    Ok(file.read_bounded_text(address, DETAIL_LIMIT).await?.text)
}

async fn load(address: SocketAddr, file: &DocumentFile) -> Result<Content> {
    let locator = &file.locator;
    let source = Source::of(&locator.relative_path).context("Choose a Method route or card")?;
    let root = source.root();
    if matches!(source, Source::Config(_) | Source::Route(_, _)) {
        let config = read(address, at(locator, join(root, "harness.toml"))).await?;
        let edition = Edition::configured(&config)?;
        let folder = join(root, "route");
        let mut names: Vec<_> = list(address, locator, &folder)
            .await?
            .into_iter()
            .filter(|entry| {
                entry.is_directory
                    && slug(&entry.name)
                    && entry.relative_path == join(&folder, &entry.name)
            })
            .map(|entry| entry.name)
            .collect();
        names.sort();
        names.dedup();
        ensure!(names.len() <= 512, "Too many Method routes");
        let selected = match source {
            Source::Route(_, route) => names
                .iter()
                .position(|name| name == route)
                .context("Method route is unavailable")?,
            _ => 0,
        };
        return Ok(Content::Routes(Routes {
            root: root.into(),
            edition,
            names,
            selected,
        }));
    }
    let text = file.read_bounded_text(address, DETAIL_LIMIT).await?.text;
    let (front, body) =
        fuzukue_cards::split_frontmatter(&text).context("No saved card front matter")?;
    let meta = fuzukue_cards::legacy_harness_yaml(front)?;
    let id = meta["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .context("No saved card ID")?;
    let is_method = matches!(source, Source::Method(_));
    let stage = is_method.then(|| meta["status"].as_str().unwrap_or("stated").to_owned());
    let mut runs = Vec::new();
    if is_method {
        let ids = meta["evidence"]
            .as_sequence()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str())
            .chain((meta["kind"].as_str() == Some("run")).then_some(id));
        for run in ids.filter(|id| card_id(id)).take(PAGE) {
            let record = async {
                let text = read(
                    address,
                    at(locator, join(root, &format!("runs/{run}.json"))),
                )
                .await?;
                RecordedRun::parse(&text, run)
            }
            .await;
            runs.push((run.to_owned(), record));
        }
    }
    Ok(Content::Card(Card {
        id: id.into(),
        title: meta["title"]
            .as_str()
            .or_else(|| meta["label"].as_str())
            .unwrap_or(id)
            .into(),
        description: body.trim().chars().take(800).collect(),
        stage,
        runs,
        run_id: (is_method && meta["kind"].as_str() == Some("run") && card_id(id)).then(|| id.to_owned()),
    }))
}

async fn locate_evidence(
    address: SocketAddr,
    locator: &DocumentLocator,
    id: &str,
) -> Result<Option<Evidence>> {
    let source = Source::of(&locator.relative_path).context("Unsupported evidence source")?;
    for base in source.evidence_bases(locator.root_id == ENVIRONMENT_DOCUMENT_ROOT) {
        let mut entries = list(address, locator, base).await?;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        for entry in entries
            .into_iter()
            .filter(|entry| {
                !entry.is_directory
                    && slug(&entry.name)
                    && entry.name.ends_with(INDEX_SUFFIX)
                    && entry.relative_path == join(base, &entry.name)
            })
            .take(PAGE)
        {
            let Some(document_id) = entry.document_id else {
                continue;
            };
            let manifest = DocumentFile {
                id: document_id,
                locator: at(locator, entry.relative_path),
            };
            let text = manifest
                .read_bounded_text(address, fuzukue_server_protocol::MAX_DOCUMENT_VIEW_BYTES)
                .await?
                .text;
            let index = Index::parse(&text)?;
            if let Some(origin) = index.by_path(base, &locator.relative_path, id) {
                return Ok(Some(Evidence {
                    manifest,
                    index: Arc::new(index),
                    origin,
                }));
            }
        }
    }
    Ok(None)
}

async fn load_links(address: SocketAddr, graph: &Evidence, ordinal: usize) -> Result<Links> {
    let manifest = &graph.manifest.locator;
    let path = graph
        .index
        .sidecar(&manifest.relative_path, ordinal)
        .context("Invalid evidence export path")?;
    let text = read(address, at(manifest, path)).await?;
    Links::parse(&text, &graph.index, ordinal)
}

async fn local_root(address: SocketAddr, config: DocumentLocator) -> Result<PathBuf> {
    let file = DocumentFile::resolve(address, config).await?;
    let response = wire::command(
        address,
        &Request::ResolveEnvironmentPath {
            toryo_id: file.locator.toryo_id,
            path: file.locator.relative_path,
        },
    )
    .await?;
    let Response::EnvironmentPath {
        local_path: Some(path),
    } = response
    else {
        anyhow::bail!("This Method harness is on another host");
    };
    let path = Path::new(&path);
    ensure!(
        path.is_absolute() && path.file_name().is_some_and(|name| name == "harness.toml"),
        "The host returned an invalid Method config path"
    );
    Ok(path.parent().context("No Method directory")?.to_owned())
}

fn reader_action(root: &Path, route: &str, page: Option<&str>) -> Result<Option<String>> {
    let root = root.canonicalize()?;
    ensure!(slug(route), "Invalid Method route name");
    ensure!(
        !root
            .join("harness.toml")
            .symlink_metadata()?
            .file_type()
            .is_symlink(),
        "Method config is a symlink"
    );
    if let Some(page) = page {
        ensure!(
            matches!(page, "index.html" | "code.html" | "faithful.html"),
            "Unknown Method reader page"
        );
        let config = std::fs::read_to_string(root.join("harness.toml"))?;
        let edition = Edition::configured(&config)?;
        let path = root.join(edition.directory(route)).join(page);
        ensure!(
            path.canonicalize().ok().as_ref() == Some(&path) && path.is_file(),
            "Saved reader page is unavailable. Build the native reader first."
        );
        super::external::open(path.as_os_str())?;
        return Ok(None);
    }

    let binary = std::env::current_exe()?.with_file_name(if cfg!(windows) {
        "fuzukue-server.exe"
    } else {
        "fuzukue-server"
    });
    ensure!(
        binary.is_file(),
        "The native fuzukue-server binary was not found alongside fuzukue-client."
    );
    // The fixed reader command renders local files. It never invokes run cards.
    let output = std::process::Command::new(binary)
        .args(["research-harness", "method", "--root"])
        .arg(&root)
        .args(["reader", "--route", route])
        .stdin(std::process::Stdio::null())
        .output()?;
    let diagnostics: String = String::from_utf8_lossy(&output.stderr)
        .chars()
        .take(8000)
        .collect();
    ensure!(
        output.status.success(),
        "Native reader exited with {}\n{diagnostics}",
        output.status
    );
    let message = (!diagnostics.trim().is_empty()).then(|| format!("Reader built.\n{diagnostics}"));
    Ok(message)
}
