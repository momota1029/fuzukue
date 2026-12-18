use super::*;
use crate::{
    sidebar_flyout::{next_row, Cascade, FlyoutHover, FlyoutScroll, Placement, COLUMN_WIDTH},
    sizes::ROW_HEIGHT,
};
use fuzukue_server_protocol::{DocumentSummary, ReferenceFolder};
use gpui_kit::{
    component::{popover::PopoverState, scroll::ScrollableElement as _, Icon, Sizable as _},
    point, size, uniform_list, Bounds, ClickEvent, FocusHandle, KeyDownEvent, Pixels, Role, Task, UniformListScrollHandle,
};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FolderAction {
    Open,
    OpenFile,
    Create,
    Browse { create: bool },
}

#[derive(Clone)]
pub(super) struct Destination {
    pub(super) root: DocumentRoot,
    pub(super) reference: Option<ReferenceFolder>,
    // Listing uses the host's path. Creation always uses a relative directory
    // beneath the original workspace or saved reference, even on Windows.
    path: String,
    pub(super) dir: String,
}

impl Destination {
    fn new(root: DocumentRoot, reference: Option<ReferenceFolder>) -> Self {
        let path = reference.as_ref().map_or_else(String::new, |folder| folder.path.clone());
        Self { root, reference, path, dir: String::new() }
    }

    fn child(&self, entry: FileEntry) -> Self {
        let dir = if self.dir.is_empty() { entry.name } else { format!("{}/{}", self.dir, entry.name) };
        Self { path: entry.relative_path, dir, ..self.clone() }
    }

    fn name(&self) -> &str {
        if self.path.is_empty() {
            return &self.root.name;
        }
        let windows = self.path.starts_with("\\\\") || self.path.as_bytes().get(1) == Some(&b':');
        let separator = |c| c == '/' || windows && c == '\\';
        let path = self.path.trim_end_matches(separator);
        if path.is_empty() || path.ends_with(':') {
            return &self.path;
        }
        path.rsplit(separator).next().unwrap_or(path)
    }

    pub(super) fn display_path(&self) -> String {
        if self.path.is_empty() {
            self.root.name.clone()
        } else if is_environment_path(&self.path) {
            format!("{} · {}", self.root.name, self.path)
        } else {
            format!("{} / {}", self.root.name, self.path)
        }
    }

    fn hint(&self, roots: &[Self], locale: Locale) -> Option<String> {
        let mut matches = roots.iter().filter(|other| other.name() == self.name());
        if matches.clone().nth(1).is_none() {
            return None;
        }
        let path = if !self.path.is_empty() {
            &self.path
        } else if self.root.root_id == ENVIRONMENT_DOCUMENT_ROOT {
            "~"
        } else {
            locale.text("file-browser-root")
        };
        Some(if matches.any(|other| other.root.toryo_id != self.root.toryo_id) {
            format!("{} · {path}", self.root.toryo_id)
        } else {
            path.to_owned()
        })
    }

    fn can_select(&self) -> bool {
        self.root.root_id != ENVIRONMENT_DOCUMENT_ROOT || is_environment_path(&self.path)
    }
}

fn destinations(projects: Vec<DocumentRoot>, folders: Vec<ReferenceFolder>) -> Vec<Destination> {
    let mut seen = HashSet::new();
    let mut roots = Vec::new();
    for folder in folders {
        if !seen.insert((folder.toryo_id.clone(), folder.path.clone())) {
            continue;
        }
        let root = if is_environment_path(&folder.path) {
            DocumentRoot {
                toryo_id: folder.toryo_id.clone(),
                root_id: ENVIRONMENT_DOCUMENT_ROOT.into(),
                name: folder.toryo_id.clone(),
            }
        } else if let Some(project) = projects.iter().find(|p| p.toryo_id == folder.toryo_id && !p.root_id.is_empty()) {
            project.clone()
        } else {
            continue;
        };
        roots.push(Destination::new(root, Some(folder)));
    }
    for project in projects {
        if !project.root_id.is_empty()
            && project.root_id != ENVIRONMENT_DOCUMENT_ROOT
            && seen.insert((project.toryo_id.clone(), String::new()))
        {
            roots.push(Destination::new(project, None));
        }
    }
    roots
}

async fn roots(address: SocketAddr, action: FolderAction) -> Result<Vec<Destination>> {
    if action == FolderAction::Open {
        return Ok(document_roots_with_legacy(address).await?.into_iter()
            .filter(|root| !root.root_id.is_empty())
            .map(|root| Destination::new(root, None)).collect());
    }
    if matches!(action, FolderAction::Browse { .. }) {
        let (projects, references) = smol::future::zip(
            legacy_document_roots(address), wire::command(address, &Request::ListReferenceFolders),
        ).await;
        let folders = match references {
            Ok(Response::ReferenceFolders { folders }) => folders,
            _ => Vec::new(),
        };
        // A host without a project still has its Files environment root.
        let (projects, environments): (Vec<_>, Vec<_>) = projects?.into_iter()
            .partition(|root| !root.root_id.is_empty() && root.root_id != ENVIRONMENT_DOCUMENT_ROOT);
        let mut roots = destinations(projects, folders);
        roots.extend(environments.into_iter().map(|mut root| {
            root.root_id = ENVIRONMENT_DOCUMENT_ROOT.into();
            Destination::new(root, None)
        }));
        roots.sort_by_key(|root| !root.path.is_empty());
        return Ok(roots);
    }
    let projects = legacy_document_roots(address).await?;
    match wire::command(address, &Request::ListReferenceFolders).await? {
        Response::ReferenceFolders { folders } => Ok(destinations(projects, folders)),
        other => Err(unexpected(other)),
    }
}

#[derive(Clone)]
enum Row {
    Folder(Destination, Option<String>),
    File(FileEntry),
    Recent { document: DocumentSummary, context: String },
    OpenHere(Destination),
    CreateHere(Destination),
    Status { message: String, error: bool },
}

impl Row {
    fn enabled(&self) -> bool {
        match self {
            Self::Folder(..) | Self::Recent { .. } => true,
            Self::File(file) => file.document_id.is_some(),
            Self::OpenHere(folder) | Self::CreateHere(folder) => folder.can_select(),
            Self::Status { .. } => false,
        }
    }
}

fn directory_rows(mut folder: Destination, mut entries: Vec<FileEntry>, action: FolderAction) -> Vec<Row> {
    if !folder.can_select() {
        // An empty environment path lists the host's home. An empty saved
        // path would instead identify the project. Only save an absolute path.
        if let Some(home) = entries.iter().find_map(|entry| environment_parent(&entry.relative_path)) {
            folder.path = home;
        }
    }
    entries.retain(|entry| {
        if entry.is_directory {
            !entry.name.starts_with('.') && !matches!(entry.name.as_str(), "target" | "node_modules" | "output")
        } else {
            matches!(action, FolderAction::OpenFile | FolderAction::Browse { .. })
        }
    });
    let mut rows = Vec::with_capacity(entries.len() + 1);
    match action {
        FolderAction::Open => rows.push(Row::OpenHere(folder.clone())),
        FolderAction::Create | FolderAction::Browse { create: true } => rows.push(Row::CreateHere(folder.clone())),
        FolderAction::OpenFile | FolderAction::Browse { create: false } => {}
    }
    rows.extend(tree::ordered_entries(entries).into_iter().map(|entry| {
        if entry.is_directory {
            Row::Folder(folder.child(entry), None)
        } else {
            Row::File(entry)
        }
    }));
    rows
}

async fn list_rows(
    address: SocketAddr, folder: Option<Destination>, action: FolderAction, locale: Locale,
) -> Result<Vec<Row>> {
    if let Some(folder) = folder {
        let host = &folder.root.toryo_id;
        let entries = if folder.root.root_id == ENVIRONMENT_DOCUMENT_ROOT {
            list_environment_files(address, host, &folder.path).await?
        } else {
            list_folder(address, host, &folder.path).await?
        };
        return Ok(directory_rows(folder, entries, action));
    }
    let (mut roots, recent) = if matches!(action, FolderAction::Browse { .. }) {
        let (roots, recent) = smol::future::zip(
            roots(address, action), wire::command(address, &Request::ListRecentDocuments),
        ).await;
        (roots?, recent.ok())
    } else {
        (roots(address, action).await?, None)
    };
    if action == FolderAction::OpenFile {
        roots.sort_by(|a, b| tree::name_order(a.name(), b.name()));
    }
    let mut rows: Vec<_> = roots.iter().map(|root| Row::Folder(root.clone(), root.hint(&roots, locale))).collect();
    if let Some(Response::Documents { documents }) = recent {
        append_recent(&mut rows, &roots, documents, locale);
    }
    Ok(rows)
}

fn append_recent(rows: &mut Vec<Row>, roots: &[Destination], documents: Vec<DocumentSummary>, locale: Locale) {
    if documents.is_empty() { return; }
    rows.push(Row::Status { message: locale.text("file-browser-recent").into(), error: false });
    rows.extend(documents.into_iter().map(|document| {
        let locator = &document.locator;
        let workspace = roots.iter().find(|folder| folder.root.toryo_id == locator.toryo_id
            && folder.root.root_id == locator.root_id)
            .map_or(&locator.toryo_id, |folder| &folder.root.name);
        let context = format!("{workspace} · {}", locator.relative_path);
        Row::Recent { document, context }
    }));
}

struct Column {
    parent_row: usize,
    rows: Vec<Row>,
    scroll: FlyoutScroll,
    list_scroll: UniformListScrollHandle,
    // Dropping a column cancels its pending request when the pointer switches branches.
    _request: Task<()>,
}

impl Column {
    fn reveal(&self, row: usize) {
        // The edge buttons cover part of the list. Keep keyboard selection clear of them.
        let handle = &self.scroll.handle;
        let height = handle.bounds().size.height;
        let max = handle.max_offset().y;
        let (top, bottom) = self.scroll.edge_insets(height, height + max);
        let y = ROW_HEIGHT * row as f32;
        let offset = handle.offset().y;
        if y + offset < top || y + offset + ROW_HEIGHT > height - bottom {
            let centered = (height - ROW_HEIGHT) / 2. - y;
            handle.set_offset(point(px(0.), centered.clamp(-max, px(0.))));
        }
    }
}

pub(crate) struct FolderPicker {
    owner: WeakEntity<Client>,
    address: SocketAddr,
    locale: Locale,
    action: FolderAction,
    anchor: Bounds<Pixels>,
    focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    columns: Vec<Column>,
    keyboard: Option<usize>,
    hover: FlyoutHover,
    parent: Option<WeakEntity<PopoverState>>,
    resolving: Option<usize>,
    unavailable: HashSet<usize>,
}

impl Client {
    pub(crate) fn browse_workspace(&mut self, anchor: Bounds<Pixels>, parent: WeakEntity<PopoverState>,
        window: &mut Window, cx: &mut Context<Self>) {
        if self.folder_picker.is_some() || !self.tabs_available() { return; }
        let create = self.tab_session.as_ref().is_some_and(|s| s.can_create_file(self.address));
        self.show_folder_picker(FolderAction::Browse { create }, anchor, Some(parent), window, cx);
    }

    pub(crate) fn pick_folder(&mut self, action: FolderAction, anchor: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.show_folder_picker(action, anchor, None, window, cx);
    }

    fn show_folder_picker(&mut self, action: FolderAction, anchor: Bounds<Pixels>, parent: Option<WeakEntity<PopoverState>>,
        window: &mut Window, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        let previous_focus = window.focused(cx);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.folder_picker = Some(cx.new(|cx| {
            let mut picker = FolderPicker {
                owner, address: self.address, locale: self.locale, action, anchor, focus, previous_focus,
                columns: Vec::new(), keyboard: None, hover: FlyoutHover::default(),
                parent, resolving: None, unavailable: HashSet::new(),
            };
            picker.push(None, 0, cx);
            picker
        }));
        cx.notify();
    }
}

impl FolderPicker {
    fn push(&mut self, folder: Option<Destination>, parent_row: usize, cx: &mut Context<Self>) {
        let depth = self.columns.len();
        let (address, action, locale) = (self.address, self.action, self.locale);
        // Directory listings can contain thousands of documents. Decode and sort off the UI thread.
        let listing = cx.background_spawn(list_rows(address, folder, action, locale));
        let request = cx.spawn(async move |view, cx| {
            let result = listing.await;
            let _ = view.update(cx, |this, cx| {
                let column = &mut this.columns[depth];
                column.rows = match result {
                    Ok(rows) => rows,
                    Err(error) => vec![Row::Status { message: error.to_string(), error: true }],
                };
                if column.rows.is_empty() || matches!(&column.rows[..], [Row::OpenHere(folder)] if !folder.can_select()) {
                    let key = if depth > 0 {
                        "fuzukue-client-folder-empty"
                    } else {
                        match action {
                            FolderAction::Open => "fuzukue-client-no-toryos",
                            FolderAction::OpenFile | FolderAction::Browse { .. } => "file-open-no-roots",
                            FolderAction::Create => "file-create-no-roots",
                        }
                    };
                    column.rows.push(Row::Status { message: locale.text(key).into(), error: false });
                }
                if this.keyboard.is_some() {
                    this.keyboard = column.rows.iter().position(Row::enabled);
                }
                cx.notify();
            });
        });
        let list_scroll = UniformListScrollHandle::new();
        // The cascade, edge buttons and virtual list must share one scroll offset.
        let mut scroll = FlyoutScroll::default();
        scroll.handle = list_scroll.0.borrow().base_handle.clone();
        self.columns.push(Column {
            parent_row, scroll, list_scroll, _request: request,
            rows: vec![Row::Status { message: locale.text("fuzukue-client-folder-loading").into(), error: false }],
        });
        cx.notify();
    }

    fn expand(&mut self, depth: usize, row: usize, cx: &mut Context<Self>) {
        if self.columns.get(depth + 1).is_some_and(|column| {
            column.parent_row == row && !matches!(&column.rows[..], [Row::Status { error: true, .. }])
        }) {
            return;
        }
        self.columns.truncate(depth + 1);
        if let Some(Row::Folder(folder, _)) = self.columns[depth].rows.get(row) {
            self.push(Some(folder.clone()), row, cx);
        }
        cx.notify();
    }

    fn hover_row(&mut self, depth: usize, row: usize, hovered: bool, window: &Window, cx: &mut Context<Self>) {
        if !hovered {
            self.hover.leave(depth, row);
            return;
        }
        if window.last_input_was_touch() || window.last_input_was_keyboard() { return; }
        self.hover.cancel();
        if self.keyboard.take().is_some() { cx.notify(); }
        if let Some(child) = self.columns.get(depth + 1) {
            if child.parent_row != row {
                self.hover.delay(depth, row, cx, move |this, cx| this.expand(depth, row, cx));
            }
        } else if matches!(self.columns[depth].rows.get(row), Some(Row::Folder(..))) {
            self.expand(depth, row, cx);
        }
    }

    fn close(&mut self, selection: Option<Row>, window: &mut Window, cx: &mut Context<Self>) {
        self.hover.cancel();
        if let Some(previous) = self.previous_focus.take() {
            previous.focus(window, cx);
        }
        if let Some(parent) = self.parent.take() {
            let _ = parent.update(cx, |menu, cx| menu.dismiss(window, cx));
        }
        let _ = self.owner.update(cx, |client, cx| {
            client.folder_picker = None;
            cx.notify();
            match selection {
                Some(Row::Folder(folder, _)) => client.open_folder_overview(folder.root, folder.path, window, cx),
                Some(Row::CreateHere(folder)) => client.name_file(folder, window, cx),
                Some(Row::OpenHere(folder)) => {
                    let reference = ReferenceFolder { toryo_id: folder.root.toryo_id.clone(), path: folder.path };
                    client.save_reference_folder(reference, Some(folder.root), false, window, cx);
                }
                Some(Row::File(FileEntry { document_id: Some(id), .. })) => client.open_document(id, window, cx),
                Some(Row::Recent { document, .. }) => client.open_document(document.id, window, cx),
                _ => {}
            }
        });
    }

    fn back(&mut self, depth: usize, cx: &mut Context<Self>) {
        self.hover.cancel();
        self.keyboard = Some(self.columns[depth].parent_row);
        self.columns.truncate(depth);
        cx.notify();
    }

    fn activate(&mut self, depth: usize, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.hover.cancel();
        if self.resolving.is_some() { return; }
        match self.columns[depth].rows.get(row) {
            Some(Row::Folder(..)) => {
                self.expand(depth, row, cx);
                self.keyboard = window.last_input_was_keyboard().then_some(0);
            }
            Some(item @ Row::Recent { document, .. }) => {
                let item = item.clone();
                let expected = document.clone();
                let address = self.address;
                self.resolving = Some(row);
                self.columns.truncate(1);
                cx.notify();
                cx.spawn_in(window, async move |view, cx| {
                    let resolved = DocumentFile::resolve(address, expected.locator).await;
                    let _ = view.update_in(cx, |this, window, cx| {
                        this.resolving = None;
                        if resolved.is_ok_and(|file| file.id == expected.id) {
                            this.close(Some(item), window, cx);
                        } else {
                            this.unavailable.insert(row);
                            cx.notify();
                        }
                    });
                }).detach();
            }
            Some(item) if item.enabled() => self.close(Some(item.clone()), window, cx),
            _ => {}
        }
    }

    fn open_folder_tab(&mut self, depth: usize, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.resolving.is_some() { return; }
        if let Some(item @ Row::Folder(..)) = self.columns.get(depth).and_then(|column| column.rows.get(index)) {
            self.close(Some(item.clone()), window, cx);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.hover.cancel();
        let depth = self.columns.len() - 1;
        let column = &self.columns[depth];
        match event.keystroke.key.as_str() {
            "escape" => self.close(None, window, cx),
            "left" if depth > 0 => self.back(depth, cx),
            key @ ("up" | "down" | "tab") => {
                let backwards = key == "up" || key == "tab" && event.keystroke.modifiers.shift;
                self.keyboard = next_row(self.keyboard, column.rows.len(), backwards, |index| column.rows[index].enabled());
                if let Some(row) = self.keyboard {
                    column.reveal(row);
                }
                cx.notify();
            }
            "enter" if event.keystroke.modifiers.control && matches!(column.rows.get(self.keyboard.unwrap_or(0)), Some(Row::Folder(..))) => {
                self.open_folder_tab(depth, self.keyboard.unwrap_or(0), window, cx);
            }
            key @ ("right" | "enter" | "space") => {
                let row = self.keyboard.unwrap_or(0);
                if key != "right" || matches!(column.rows.get(row), Some(Row::Folder(..))) {
                    self.activate(depth, row, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn render_row(&self, depth: usize, index: usize, cx: &Context<Self>) -> gpui_kit::AnyElement {
        let theme = cx.theme();
        let Some(item) = self.columns[depth].rows.get(index) else {
            return touch_button(("folder-back", depth)).ghost().w_full().h(ROW_HEIGHT)
                .icon(icon(include_bytes!("../../../assets/icons/arrow-left.svg"), cx))
                .accessibility_label(self.locale.text("file-browser-back"))
                .on_click(cx.listener(move |this, _, _, cx| this.back(depth, cx)))
                .into_any_element();
        };
        let child = self.columns.get(depth + 1);
        let expanded = child.is_some_and(|next| next.parent_row == index);
        let selected = expanded || child.is_none() && self.keyboard == Some(index);
        let enabled = item.enabled();
        let row = |id: String| {
            h_flex().id(id).role(Role::MenuItem).h(ROW_HEIGHT).w_full().flex_none()
                .px_2().gap_2().text_sm()
                .when(selected, |item| item.bg(theme.muted))
                .when(!enabled, |item| item.text_color(theme.muted_foreground))
                .when(enabled, |item| item.cursor_pointer().hover(|style| style.bg(theme.accent)))
                .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                    this.hover_row(depth, index, *hovered, window, cx);
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.activate(depth, index, window, cx);
                }))
        };
        match item {
            Row::OpenHere(folder) | Row::CreateHere(folder) => {
                let (key, glyph) = if matches!(item, Row::OpenHere(_)) {
                    ("workspace-open-this-folder", desk_ui::FOLDER)
                } else {
                    ("file-create-here", include_bytes!("../../../assets/icons/plus.svg").as_slice())
                };
                let label = self.locale.text(key);
                row(format!("folder-here-{depth}"))
                    .aria_label(format!("{label} · {}", folder.display_path()))
                    .border_b_1().border_color(theme.border)
                    .child(desk_ui::context(glyph, label.into(), None,
                        format!("{} · {}", folder.root.toryo_id, folder.name()), cx))
                    .into_any_element()
            }
            Row::Folder(folder, hint) => {
                let id = if depth == 0 { format!("folder-root-{index}") } else { format!("folder-row-{depth}-{}", folder.path) };
                let open = self.locale.text("fuzukue-client-files-new-tab");
                let action = touch_button(format!("new-tab-{id}"))
                    .ghost().flex_none()
                    .icon(icon(include_bytes!("../../../assets/icons/plus.svg"), cx))
                    .tooltip(open)
                    .accessibility_label(format!("{open} · {}", folder.display_path()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_folder_tab(depth, index, window, cx);
                    }));
                row(id)
                    .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.is_middle_click() {
                            cx.stop_propagation();
                            this.open_folder_tab(depth, index, window, cx);
                        }
                    }))
                    .aria_label(folder.display_path())
                    .aria_expanded(expanded)
                    .when(depth == 0, |row| {
                        let kind = self.locale.text(if folder.reference.is_some() {
                            "workspace-already"
                        } else if folder.root.root_id == ENVIRONMENT_DOCUMENT_ROOT {
                            "fuzukue-client-files-environment"
                        } else { "file-browser-root" });
                        let detail = hint.as_ref().filter(|_| folder.reference.is_some())
                            .cloned().unwrap_or_else(|| format!("{kind} · {}", folder.root.toryo_id));
                        row.child(desk_ui::context(desk_ui::FOLDER, folder.name().into(), None, detail, cx).flex_1())
                    })
                    .when(depth != 0, |row| row.child(desk_ui::icon(desk_ui::FOLDER, cx))
                        .child(div().flex_1().min_w_0().truncate().child(folder.name().to_owned())))
                    .child(action)
                    .child(icon(include_bytes!("../../../assets/icons/chevron-right.svg"), cx))
                    .into_any_element()
            }
            Row::File(file) => row(format!("folder-row-{depth}-{}", file.relative_path))
                .aria_label(file.relative_path.clone())
                .child(icon(include_bytes!("../../../assets/icons/file-text.svg"), cx))
                .child(div().flex_1().min_w_0().truncate().child(file.name.clone()))
                .into_any_element(),
            Row::Recent { document, context } => {
                let missing = self.unavailable.contains(&index);
                let detail = if self.resolving == Some(index) {
                    self.locale.text("fuzukue-client-folder-loading")
                } else if missing {
                    self.locale.text("file-browser-unavailable")
                } else { context.as_str() };
                row(if missing { format!("recent-unavailable-{index}") } else { format!("recent-file-{index}") })
                    .aria_label(context.clone())
                    .child(icon(include_bytes!("../../../assets/icons/file-text.svg"), cx))
                    .child(v_flex().flex_1().min_w_0().line_height(px(19.))
                        .child(div().truncate().child(document.display_name.clone()))
                        .child(div().truncate().text_xs()
                            .text_color(if missing { theme.danger } else { theme.muted_foreground })
                            .child(detail.to_owned())))
                    .into_any_element()
            }
            Row::Status { message, error } => h_flex().h(ROW_HEIGHT).w_full().px_2().text_xs()
                .text_color(if *error { theme.danger } else { theme.muted_foreground })
                .child(div().min_w_0().truncate().child(message.clone()))
                .into_any_element(),
        }
    }
}

fn icon(data: &'static [u8], cx: &Context<FolderPicker>) -> Icon {
    Icon::default().data(data).with_size(px(16.)).text_color(cx.theme().muted_foreground)
}

impl gpui_kit::Render for FolderPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        // Client-side decorations include the window shadow in the viewport.
        // Lay out in frame-local coordinates and translate back for paint and hit testing.
        let padding = gpui_kit::component::window_paddings(window);
        let origin = point(padding.left, padding.top);
        let viewport = window.viewport_size() - size(padding.left + padding.right, padding.top + padding.bottom);
        let mut anchor = self.anchor;
        anchor.origin -= origin;
        // Don't stack half-visible ancestors and multiple back buttons on
        // top of one another. Keep the current directory's back button fixed.
        let compact = self.parent.is_some() && anchor.right() + COLUMN_WIDTH > viewport.width;
        let start = if compact { self.columns.len() - 1 } else { 0 };
        let mut viewport = viewport;
        let mut offset = px(0.);
        if compact {
            anchor.origin.y = anchor.bottom() + px(12.);
            anchor.origin.x = (anchor.left() - px(12.)).max(px(0.));
            anchor.size.width = px(0.);
            // Leave the creation action reachable even with a full history.
            if viewport.height - anchor.top() >= ROW_HEIGHT * 4. {
                offset = anchor.top();
                viewport.height -= offset;
                anchor.origin.y = px(0.);
            }
        }
        let origin = origin + point(px(0.), offset);
        let mut layout = Cascade::new(anchor, viewport, ROW_HEIGHT);
        let mut overlay = div().id("folder-picker-overlay").absolute().inset_0()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down));
        for (depth, column) in self.columns.iter().enumerate().skip(start) {
            let rows = column.rows.len();
            let header = compact && depth > 0;
            let Some(Placement { bounds, content_height, back }) = layout.push(column.parent_row, rows + usize::from(header), &column.scroll, true) else { break };
            let inset = if header { ROW_HEIGHT } else { px(0.) };
            let height = bounds.size.height - inset;
            let content_height = content_height - inset;
            let id = format!("folder-picker-{depth}");
            let view = cx.weak_entity();
            let list = uniform_list(("folder-picker-list", depth), rows + usize::from(back), move |range, _, cx| {
                view.update(cx, |this, cx| {
                    range.map(|index| this.render_row(depth, index, cx)).collect()
                }).unwrap_or_default()
            })
            .track_scroll(&column.list_scroll)
            .size_full().min_h_0()
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .when(content_height > height, |list| list.pr_4());
            let panel = v_flex().id(id.clone()).role(Role::Menu).relative().occlude()
                .w(bounds.size.width).rounded_lg().shadow_lg()
                .border_1().border_color(theme.border).bg(theme.background)
                .child(div().relative().flex_1().min_h_0().overflow_hidden()
                    .child(list).vertical_scrollbar(&column.scroll.handle));
            let panel = column.scroll.edges(panel, &id, height, content_height, self.locale, cx);
            let panel = v_flex().when(header, |stack| {
                let name = match &self.columns[depth - 1].rows[column.parent_row] {
                    Row::Folder(folder, _) => folder.name().to_owned(),
                    _ => unreachable!(),
                };
                stack.child(touch_button(("folder-back", depth)).w(bounds.size.width).h(ROW_HEIGHT)
                    .bg(theme.background).justify_start()
                    .icon(icon(include_bytes!("../../../assets/icons/arrow-left.svg"), cx))
                    .accessibility_label(self.locale.text("file-browser-back"))
                    .child(div().min_w_0().truncate().child(name))
                    .on_click(cx.listener(move |this, _, _, cx| this.back(depth, cx))))
            }).child(panel);
            overlay = overlay.child(gpui_kit::anchored().position(bounds.origin + origin).child(panel));
        }
        let overlay = overlay.capture_any_mouse_down(cx.listener(move |this, event: &gpui_kit::MouseDownEvent, window, cx| {
            if !layout.panels.iter().any(|bounds| bounds.contains(&(event.position - origin))) {
                // Let the menu handle a press on the label (create) or on another action.
                this.parent = None;
                this.close(None, window, cx);
            }
        }));
        gpui_kit::deferred(overlay).with_priority(if self.parent.is_some() { 101 } else { 3 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(host: &str, id: &str) -> DocumentRoot {
        DocumentRoot { toryo_id: host.into(), root_id: id.into(), name: host.into() }
    }

    fn folder(host: &str, path: &str) -> ReferenceFolder {
        ReferenceFolder { toryo_id: host.into(), path: path.into() }
    }

    fn entry(name: &str, is_directory: bool) -> FileEntry {
        FileEntry {
            name: name.into(), relative_path: format!("/lab/{name}"), is_directory,
            document_id: (!is_directory).then(|| format!("doc-{name}")), size: None, modified: None,
        }
    }

    #[test]
    fn workspace_browser_keeps_files_available_without_creation_support() {
        for create in [false, true] {
            let root = Destination::new(project("host", "project"), None);
            let entries = vec![entry("article.pdf", false), entry("papers", true)];
            let rows = directory_rows(root, entries, FolderAction::Browse { create });
            assert_eq!(matches!(rows.first(), Some(Row::CreateHere(_))), create);
            assert!(matches!(&rows[usize::from(create)..], [Row::Folder(..), Row::File(file)]
                if file.document_id.as_deref() == Some("doc-article.pdf")));
        }
    }

    #[test]
    fn open_file_sorts_folders_before_files_and_only_filters_directories() {
        let root = destinations(Vec::new(), vec![folder("host", "/lab")]).remove(0);
        let mut entries = vec![
            entry("a10.tex", false), entry("research", true), entry("a2.tex", false),
            entry("papers", true), entry(".gitignore", false), entry("output", false),
        ];
        for name in [".git", ".fuzukue", ".kyogo", ".lake", ".temp", ".other", "node_modules", "target", "output"] {
            entries.push(entry(name, true));
        }
        let rows = directory_rows(root, entries, FolderAction::OpenFile);
        let names = rows.iter().map(|row| match row {
            Row::Folder(folder, _) => folder.name(),
            Row::File(file) => file.name.as_str(),
            _ => panic!("Unexpected action in a file listing"),
        }).collect::<Vec<_>>();
        assert_eq!(names, ["papers", "research", ".gitignore", "a2.tex", "a10.tex", "output"]);
        assert!(matches!(&rows[0], Row::Folder(folder, _) if folder.path == "/lab/papers"
            && folder.root.root_id == ENVIRONMENT_DOCUMENT_ROOT));
    }

    #[test]
    fn files_keep_server_ids_and_size_limits_are_left_to_the_editor() {
        let root = Destination::new(project("host", "project"), None);
        let mut pending = entry("pending.md", false);
        pending.document_id = None;
        let mut binary = entry("video.bin", false);
        binary.size = Some(u64::MAX);
        binary.document_id = Some("opaque-id".into());
        let rows = directory_rows(root, vec![binary, pending], FolderAction::OpenFile);
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].enabled());
        assert!(rows[1].enabled());
        assert!(matches!(&rows[1], Row::File(file) if file.document_id.as_deref() == Some("opaque-id")));
        assert_eq!(next_row(None, rows.len(), false, |index| rows[index].enabled()), Some(1));
    }

    #[test]
    fn large_directories_keep_every_file_reachable_without_changing_folder_actions() {
        let root = Destination::new(project("host", "project"), None);
        let files = (0..4096).rev().map(|i| entry(&format!("note{i}.md"), false)).collect();
        let rows = directory_rows(root.clone(), files, FolderAction::OpenFile);
        assert_eq!(rows.len(), 4096);
        assert!(matches!(rows.last(), Some(Row::File(file)) if file.name == "note4095.md"));
        let entries = vec![entry("notes", true), entry("notes.md", false)];
        assert!(matches!(&directory_rows(root.clone(), entries.clone(), FolderAction::Open)[..],
            [Row::OpenHere(_), Row::Folder(..)]));
        assert!(matches!(&directory_rows(root, entries, FolderAction::Create)[..],
            [Row::CreateHere(_), Row::Folder(..)]));
    }

    #[test]
    fn creation_roots_deduplicate_per_host_and_skip_unconfigured_projects() {
        let roots = destinations(
            vec![project("a", "root"), project("b", ""), project("c", "other")],
            vec![folder("a", ""), folder("a", "/notes"), folder("a", "/notes"), folder("b", "/notes")],
        );
        assert_eq!(roots.len(), 4);
        assert_eq!(roots[1].root.root_id, ENVIRONMENT_DOCUMENT_ROOT);
        assert_eq!(roots[2].root.toryo_id, "b");
        assert!(roots[3].reference.is_none());
        assert_eq!(roots[1].hint(&roots, Locale::JAPANESE).as_deref(), Some("a · /notes"));
        assert_eq!(roots[2].hint(&roots, Locale::JAPANESE).as_deref(), Some("b · /notes"));
    }

    #[test]
    fn collisions_show_a_path_and_unique_names_stand_alone() {
        let roots = destinations(
            vec![project("workspace", "root")],
            vec![folder("workspace", "a/notes"), folder("workspace", "b/notes")],
        );
        assert_eq!(roots.iter().map(Destination::name).collect::<Vec<_>>(), ["notes", "notes", "workspace"]);
        assert_eq!(roots[0].hint(&roots, Locale::JAPANESE).as_deref(), Some("a/notes"));
        assert_eq!(roots[1].hint(&roots, Locale::JAPANESE).as_deref(), Some("b/notes"));
        assert!(roots[2].hint(&roots, Locale::JAPANESE).is_none());
    }

    #[test]
    fn nested_creation_keeps_the_reference_and_relative_directory_separate() {
        let base = folder("host", r"C:\book\notes");
        let root = destinations(Vec::new(), vec![base.clone()]).remove(0);
        assert_eq!(root.name(), "notes");
        let entry = |name: &str, path: &str| FileEntry {
            name: name.into(), relative_path: path.into(), is_directory: true, document_id: None, size: None, modified: None,
        };
        let child = root.child(entry("A", "C:/book/notes/A")).child(entry("B", "C:/book/notes/A/B"));
        assert_eq!(child.reference, Some(base));
        assert_eq!(child.dir, "A/B");
        assert_eq!(child.display_path(), "host · C:/book/notes/A/B");
    }
}
