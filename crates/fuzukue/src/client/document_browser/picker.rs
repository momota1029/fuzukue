use super::*;
use crate::{
    sidebar_flyout::{next_row, Cascade, FlyoutHover, FlyoutScroll, Placement},
    sizes::ROW_HEIGHT,
};
use fuzukue_server_protocol::ReferenceFolder;
use gpui_kit::{
    component::{scroll::ScrollableElement as _, Icon, Sizable as _},
    point, size, Bounds, FocusHandle, KeyDownEvent, Pixels, Role, Task,
};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FolderAction {
    Open,
    Create,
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
    let projects = legacy_document_roots(address).await?;
    match wire::command(address, &Request::ListReferenceFolders).await? {
        Response::ReferenceFolders { folders } => Ok(destinations(projects, folders)),
        other => Err(unexpected(other)),
    }
}

async fn subfolders(address: SocketAddr, folder: &mut Destination) -> Result<Vec<Destination>> {
    let host = &folder.root.toryo_id;
    let mut entries = if folder.root.root_id == ENVIRONMENT_DOCUMENT_ROOT {
        list_environment_files(address, host, &folder.path).await?
    } else {
        list_folder(address, host, &folder.path).await?
    };
    entries.retain(|entry| entry.is_directory);
    if !folder.can_select() {
        // An empty environment path lists the host's home. An empty saved
        // path would instead identify the project. Only save an absolute path.
        if let Some(home) = entries.iter().find_map(|entry| environment_parent(&entry.relative_path)) {
            folder.path = home;
        }
    }
    entries.retain(|entry| !entry.name.starts_with('.') && !matches!(entry.name.as_str(), "target" | "node_modules"));
    Ok(tree::ordered_entries(entries).into_iter().map(|entry| folder.child(entry)).collect())
}

struct Column {
    parent_row: usize,
    folder: Option<Destination>,
    entries: Vec<Destination>,
    loading: bool,
    error: Option<String>,
    scroll: FlyoutScroll,
    // Dropping a column cancels its pending request when the pointer switches branches.
    _request: Task<()>,
}

impl Column {
    fn enabled(&self) -> bool {
        !self.loading && self.error.is_none() && self.folder.as_ref().is_some_and(Destination::can_select)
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
}

impl Client {
    pub(crate) fn pick_folder(&mut self, action: FolderAction, anchor: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        let previous_focus = window.focused(cx);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.folder_picker = Some(cx.new(|cx| {
            let mut picker = FolderPicker {
                owner, address: self.address, locale: self.locale, action, anchor, focus, previous_focus,
                columns: Vec::new(), keyboard: None, hover: FlyoutHover::default(),
            };
            picker.push(None, 0, cx);
            picker
        }));
        cx.notify();
    }
}

impl FolderPicker {
    fn push(&mut self, mut folder: Option<Destination>, parent_row: usize, cx: &mut Context<Self>) {
        let depth = self.columns.len();
        let (address, action) = (self.address, self.action);
        let target = folder.clone();
        let request = cx.spawn(async move |view, cx| {
            let result = if let Some(folder) = &mut folder {
                subfolders(address, folder).await
            } else {
                roots(address, action).await
            };
            let _ = view.update(cx, |this, cx| {
                let column = &mut this.columns[depth];
                column.loading = false;
                column.folder = folder;
                match result {
                    Ok(entries) => column.entries = entries,
                    Err(error) => column.error = Some(error.to_string()),
                }
                cx.notify();
            });
        });
        self.columns.push(Column {
            parent_row, folder: target, entries: Vec::new(), loading: true, error: None,
            scroll: FlyoutScroll::default(), _request: request,
        });
        cx.notify();
    }

    fn expand(&mut self, depth: usize, row: usize, cx: &mut Context<Self>) {
        if self.columns.get(depth + 1).is_some_and(|column| column.parent_row == row && column.error.is_none()) {
            return;
        }
        let prefix = usize::from(depth > 0);
        let next = row.checked_sub(prefix).and_then(|index| self.columns[depth].entries.get(index)).cloned();
        self.columns.truncate(depth + 1);
        if let Some(folder) = next {
            self.push(Some(folder), row, cx);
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
        } else if depth == 0 || row > 0 {
            self.expand(depth, row, cx);
        }
    }

    fn close(&mut self, selection: Option<Destination>, window: &mut Window, cx: &mut Context<Self>) {
        self.hover.cancel();
        if let Some(previous) = self.previous_focus.take() {
            previous.focus(window, cx);
        }
        let _ = self.owner.update(cx, |client, cx| {
            client.folder_picker = None;
            cx.notify();
            if let Some(folder) = selection {
                match self.action {
                    FolderAction::Create => client.name_file(folder, window, cx),
                    FolderAction::Open => {
                        let reference = ReferenceFolder { toryo_id: folder.root.toryo_id.clone(), path: folder.path };
                        client.save_reference_folder(reference, Some(folder.root), window, cx);
                    }
                }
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
        if depth > 0 && row == 0 {
            let column = &self.columns[depth];
            if column.enabled() {
                self.close(column.folder.clone(), window, cx);
            }
        } else {
            self.expand(depth, row, cx);
            self.keyboard = window.last_input_was_keyboard().then_some(0);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.hover.cancel();
        let depth = self.columns.len() - 1;
        let column = &self.columns[depth];
        let count = column.entries.len() + usize::from(depth > 0);
        match event.keystroke.key.as_str() {
            "escape" => self.close(None, window, cx),
            "left" if depth > 0 => self.back(depth, cx),
            key @ ("up" | "down" | "tab") => {
                let backwards = key == "up" || key == "tab" && event.keystroke.modifiers.shift;
                self.keyboard = next_row(self.keyboard, count, backwards, |index| depth == 0 || index > 0 || column.enabled());
                if let Some(row) = self.keyboard {
                    column.scroll.handle.scroll_to_item(row);
                }
                cx.notify();
            }
            key @ ("right" | "enter" | "space") => {
                let row = self.keyboard.unwrap_or(0);
                if row < count && !(key == "right" && depth > 0 && row == 0) {
                    self.activate(depth, row, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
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
        let mut layout = Cascade::new(anchor, viewport, ROW_HEIGHT);
        let mut overlay = div().id("folder-picker-overlay").absolute().inset_0()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down));
        for (depth, column) in self.columns.iter().enumerate() {
            let prefix = usize::from(depth > 0);
            let status = if column.loading {
                Some(self.locale.text("fuzukue-client-folder-loading").to_owned())
            } else if let Some(error) = &column.error {
                Some(error.clone())
            } else if column.entries.is_empty() && depth == 0 {
                Some(self.locale.text(match self.action {
                    FolderAction::Open => "fuzukue-client-no-toryos",
                    FolderAction::Create => "file-create-no-roots",
                }).to_owned())
            } else if column.entries.is_empty() && !column.enabled() {
                Some(self.locale.text("fuzukue-client-folder-empty").to_owned())
            } else {
                None
            };
            let rows = prefix + column.entries.len() + usize::from(status.is_some());
            let Some(Placement { bounds, content_height, back }) = layout.push(column.parent_row, rows, &column.scroll, true) else { break };
            let height = bounds.size.height;
            let id = format!("folder-picker-{depth}");
            let child = self.columns.get(depth + 1);
            let row = |index: usize, id: String, enabled: bool| {
                let selected = child.map_or(self.keyboard == Some(index), |next| next.parent_row == index);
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
            let list = v_flex().id(("folder-picker-list", depth)).size_full().min_h_0()
                .overflow_y_scroll().track_scroll(&column.scroll.handle)
                .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                .when(content_height > height, |list| list.pr_4())
                .when(depth > 0, |list| {
                    let (key, glyph) = match self.action {
                        FolderAction::Open => ("workspace-open-this-folder", include_bytes!("../../../assets/icons/folder.svg").as_slice()),
                        FolderAction::Create => ("file-create-here", include_bytes!("../../../assets/icons/plus.svg").as_slice()),
                    };
                    let label = self.locale.text(key);
                    list.child(row(0, format!("folder-here-{depth}"), column.enabled())
                        .aria_label(label)
                        .border_b_1().border_color(theme.border)
                        .child(icon(glyph, cx))
                        .child(div().min_w_0().truncate().child(label)))
                })
                .children(status.map(|message| h_flex().h(ROW_HEIGHT).flex_none().px_2().text_xs()
                    .text_color(if column.error.is_some() { theme.danger } else { theme.muted_foreground })
                    .child(div().min_w_0().truncate().child(message))))
                .children(column.entries.iter().enumerate().map(|(index, entry)| {
                    let id = if depth == 0 { format!("folder-root-{index}") } else { format!("folder-row-{depth}-{}", entry.path) };
                    let name = entry.name().to_owned();
                    let hint = if depth == 0 { entry.hint(&column.entries, self.locale) } else { None };
                    row(index + prefix, id, true)
                        .aria_label(entry.display_path())
                        .aria_expanded(child.is_some_and(|next| next.parent_row == index + prefix))
                        .child(icon(include_bytes!("../../../assets/icons/folder.svg"), cx))
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .children(hint.map(|hint| div().max_w(bounds.size.width * 0.5).truncate().text_xs()
                            .text_color(theme.muted_foreground).child(hint)))
                        .child(icon(include_bytes!("../../../assets/icons/chevron-right.svg"), cx))
                }))
                .when(back, |list| list.child(touch_button(("folder-back", depth)).ghost().w_full()
                    .icon(icon(include_bytes!("../../../assets/icons/arrow-left.svg"), cx))
                    .accessibility_label(self.locale.text("file-browser-back"))
                    .on_click(cx.listener(move |this, _, _, cx| this.back(depth, cx)))));
            let panel = v_flex().id(id.clone()).role(Role::Menu).relative().occlude()
                .w(bounds.size.width).rounded_sm().shadow_lg()
                .border_1().border_color(theme.border).bg(theme.background)
                .child(div().relative().flex_1().min_h_0().overflow_hidden()
                    .child(list).vertical_scrollbar(&column.scroll.handle));
            let panel = column.scroll.edges(panel, &id, height, content_height, self.locale, cx);
            overlay = overlay.child(gpui_kit::anchored().position(bounds.origin + origin).child(panel));
        }
        let overlay = overlay.capture_any_mouse_down(cx.listener(move |this, event: &gpui_kit::MouseDownEvent, window, cx| {
            if !layout.panels.iter().any(|bounds| bounds.contains(&(event.position - origin))) {
                this.close(None, window, cx);
            }
        }));
        gpui_kit::deferred(overlay).with_priority(3)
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
