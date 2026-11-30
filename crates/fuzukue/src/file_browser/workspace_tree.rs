use std::{cell::Cell, collections::HashSet, rc::Rc};

use super::*;
use crate::{
    materials::Material,
    sidebar::{
        row_button, sidebar_icon, tree_disclosure_slot, tree_row_button, TreeGuide, ViewDestination, SIDEBAR_ROW_INSET, TREE_LEADING_WIDTH, TREE_NAME_GAP, TREE_ROW_HEIGHT, TREE_ROW_PITCH,
    },
    sidebar_flyout::{child_column, column_height, flyout_row_height, root_column, FlyoutScroll},
};
use gpui_kit::{base::ElementExt as _, component::scroll::ScrollableElement as _, Bounds, Div};

#[derive(Default)]
pub(super) struct WorkspaceTree {
    anchor: Bounds<Pixels>,
    flyout: Option<Vec<Column>>,
    materials: Option<String>,
    workspace: Option<String>,
    listings: HashMap<String, Page>,
    pending: HashMap<u64, String>,
    focus: Option<FocusHandle>,
    previous_focus: Option<FocusHandle>,
    keyboard: Option<(usize, usize)>,
    hover: Option<(usize, usize, Task<()>)>,
    folders: Vec<FileEntry>,
    pub(super) folder: Option<String>,
    expanded: HashSet<String>,
}

impl WorkspaceTree {
    fn remove_folder(&mut self, path: &str) {
        self.folders.retain(|folder| folder.path != path);
        self.expanded.remove(path);
    }
}

struct Column {
    dir: String,
    parent_index: usize,
    scroll: FlyoutScroll,
}

impl Column {
    fn new(dir: String, parent_index: usize) -> Self {
        Self { dir, parent_index, scroll: FlyoutScroll::default() }
    }
}

impl Files {
    pub(crate) fn has_sidebar_folders(&self) -> bool {
        !self.tree.folders.is_empty()
    }

    #[cfg(all(test, target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn add_sidebar_folder_fixture(&mut self, folder: FileEntry, children: Vec<FileEntry>) {
        if !children.is_empty() {
            self.tree.expanded.insert(folder.path.clone());
        }
        self.listings.insert(folder.path.clone(), Ok(fuzukue_proto::FilePage {
            entries: children,
            truncated: false,
        }));
        self.tree.folders.push(folder);
    }
}

impl Workbench {
    pub(crate) fn workspace_folder_button(&self, workspace: Option<String>, active: bool, cx: &Context<Self>) -> impl IntoElement {
        let id = if active { "workspace-folder".into() } else {
            format!("workspace-folder-{}", workspace.as_deref().unwrap_or_default())
        };
        let anchor = Rc::new(Cell::new(Bounds::default()));
        let record = anchor.clone();
        h_flex().id(id.clone()).flex_none().self_stretch()
            .on_prepaint(move |bounds, _, _| record.set(bounds))
            .child(tree_row_button(id, Symbol::Folder, tr!("material-browse"), cx)
                .disabled(self.workspaces.pending)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_file_flyout(workspace.clone(), None, anchor.get(), window, cx);
                })))
    }

    pub(crate) fn thread_materials_open(&self, workspace: Option<&str>, session: &str) -> bool {
        self.files.tree.workspace.as_deref() == workspace && self.materials_flyout_session() == Some(session)
    }

    pub(crate) fn workspace_files_open(&self, workspace: Option<&str>) -> bool {
        self.files.tree.flyout.is_some() && self.files.tree.workspace.as_deref() == workspace
            && self.files.tree.materials.is_none()
    }

    pub(super) fn materials_flyout_session(&self) -> Option<&str> {
        self.files.tree.materials.as_deref()
    }

    pub(crate) fn toggle_file_flyout(
        &mut self, workspace: Option<String>, session: Option<String>, anchor: Bounds<Pixels>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let workspace = workspace.filter(|id| Some(id) != self.workspaces.active.as_ref());
        let already_open = self.files.tree.flyout.is_some() && self.files.tree.workspace == workspace
            && self.files.tree.materials == session;
        let previous_focus = self.files.tree.previous_focus.take().or_else(|| window.focused(cx));
        self.close_sidebar_menu(cx);
        if already_open {
            if let Some(focus) = previous_focus { focus.focus(window, cx); }
            return;
        }
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.files.tree.focus = Some(focus);
        self.files.tree.previous_focus = previous_focus;
        self.files.tree.workspace = workspace;
        self.files.tree.materials = session;
        self.files.tree.anchor = anchor;
        self.files.tree.flyout = Some(vec![Column::new(String::new(), 0)]);
        self.files.sidebar_error = None;
        if self.flyout_can_list() {
            self.request_flyout_list("", cx);
        } else if self.flyout_new_document(0) {
            self.choose_new_flyout_document(window, cx);
        }
        cx.notify();
    }

    fn flyout_can_list(&self) -> bool {
        self.file_browser_supported()
            && (self.files.tree.workspace.is_none() || self.protocol >= fuzukue_proto::STOP_THREAD_PROTOCOL)
    }

    fn flyout_destinations(&self, depth: usize) -> &'static [ViewDestination] {
        if depth != 0 || self.files.tree.materials.is_some() {
            return &[];
        }
        let first = usize::from(!ViewDestination::Git.listed(self.protocol));
        const DESTINATIONS: [ViewDestination; 3] = [
            ViewDestination::Git, ViewDestination::Inbox, ViewDestination::ResearchIssues,
        ];
        &DESTINATIONS[first..]
    }

    fn flyout_new_document(&self, depth: usize) -> bool {
        depth == 0 && self.files.tree.materials.is_some() && self.protocol >= fuzukue_proto::NEW_DOCUMENT_PROTOCOL
    }

    fn choose_flyout_destination(&mut self, destination: ViewDestination, window: &mut Window, cx: &mut Context<Self>) {
        if !destination.available(self.protocol) || self.workspaces.pending {
            return;
        }
        let workspace = self.files.tree.workspace.clone();
        let previous = self.files.tree.previous_focus.take();
        self.close_workspace_file_flyout(cx);
        if let Some(focus) = previous { focus.focus(window, cx); }
        self.navigate_workspace(workspace, move |this, window, cx| destination.open(this, window, cx), window, cx);
    }

    fn request_flyout_list(&mut self, dir: &str, cx: &mut Context<Self>) {
        let tree = &self.files.tree;
        if tree.listings.contains_key(dir) || tree.pending.values().any(|path| path == dir) { return; }
        let workspace = tree.workspace.clone();
        let documents = tree.materials.is_some();
        let request = self.files.request();
        let hidden = self.files.hidden;
        let message = if workspace.is_some() || documents && self.protocol >= fuzukue_proto::STOP_THREAD_PROTOCOL {
            ClientMsg::ListWorkspaceFiles { request, workspace, dir: dir.into(), hidden, documents }
        } else {
            ClientMsg::ListFiles { request, dir: dir.into(), hidden }
        };
        if self.out.send(message).is_ok() {
            self.files.tree.pending.insert(request, dir.into());
        } else {
            self.files.tree.listings.insert(dir.into(), Err(tr!("file-browser-disconnected").into()));
        }
        cx.notify();
    }

    pub(super) fn receive_flyout_list(
        &mut self, request: u64, result: Page, window: &mut Window, cx: &mut Context<Self>,
    ) -> Result<(), Page> {
        let Some(dir) = self.files.tree.pending.remove(&request) else { return Err(result) };
        if dir.is_empty() && self.materials_flyout_session().is_some() {
            if let Ok(page) = &result {
                if !page.truncated {
                    match page.entries.as_slice() {
                        [] if self.flyout_new_document(0) => {
                            self.choose_new_flyout_document(window, cx);
                            return Ok(());
                        }
                        [entry] if !self.flyout_new_document(0)
                            && entry.kind == FileKind::File =>
                        {
                            let entry = entry.clone();
                            self.files.tree.listings.insert(dir, result);
                            self.choose_flyout_entry(entry, window, cx);
                            return Ok(());
                        }
                        _ => {}
                    }
                }
            }
        }
        self.files.tree.listings.insert(dir, result);
        Ok(())
    }

    fn show_flyout_new_document(&self, depth: usize) -> bool {
        self.flyout_new_document(depth) && self.files.tree.listings.contains_key("")
    }

    pub(crate) fn workspace_file_flyout_open(&self) -> bool {
        self.files.tree.flyout.is_some()
    }

    pub(crate) fn close_workspace_file_flyout(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.files.tree.flyout.take().is_some();
        if open {
            self.files.sidebar_opening = None;
            self.files.tree.materials = None;
            self.files.tree.workspace = None;
            self.files.tree.listings.clear();
            self.files.tree.pending.clear();
            self.files.tree.focus = None;
            self.files.tree.previous_focus = None;
            self.files.tree.keyboard = None;
            self.files.tree.hover = None;
            cx.notify();
        }
        open
    }

    fn set_flyout_child(
        &mut self, depth: usize, index: usize, path: String, toggle: bool, cx: &mut Context<Self>,
    ) {
        if toggle { self.files.tree.hover = None; }
        let Some(columns) = &mut self.files.tree.flyout else { return };
        if depth >= columns.len() {
            return;
        }
        let child = columns.get(depth + 1);
        let already_open = child.is_some_and(|column| column.dir == path);
        if already_open && !toggle {
            return;
        }
        columns.truncate(depth + 1);
        if !already_open {
            columns.push(Column::new(path.clone(), index));
            self.request_flyout_list(&path, cx);
        }
        cx.notify();
    }

    fn hover_flyout_row(
        &mut self, depth: usize, index: usize, path: Option<String>, hovered: bool,
        window: &Window, cx: &mut Context<Self>,
    ) {
        if !hovered {
            if self.files.tree.hover.as_ref().is_some_and(|(d, i, _)| (*d, *i) == (depth, index)) {
                self.files.tree.hover = None;
            }
            return;
        }
        if window.last_input_was_touch() { return; }
        self.files.tree.hover = None;
        if self.files.tree.keyboard.take().is_some() { cx.notify(); }
        let child = self.files.tree.flyout.as_ref().and_then(|columns| columns.get(depth + 1));
        if child.is_some_and(|column| path.as_deref() == Some(column.dir.as_str())) { return; }
        if child.is_none() {
            if let Some(path) = path { self.set_flyout_child(depth, index, path, false, cx); }
            return;
        }
        // Crossing a sibling on the way into the flush child column cancels
        // the switch as soon as the pointer leaves that sibling.
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(175)).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(path) = path {
                    this.set_flyout_child(depth, index, path, false, cx);
                } else if let Some(columns) = &mut this.files.tree.flyout {
                    columns.truncate(depth + 1);
                    cx.notify();
                }
            });
        });
        self.files.tree.hover = Some((depth, index, task));
    }

    fn flyout_document(&self, entry: &FileEntry) -> Option<String> {
        self.materials_flyout_session()?;
        let deck = entry.path.as_str();
        let tabs = match self.files.tree.workspace.as_ref() {
            Some(id) => self.workspaces.saved.get(id).map_or(&[][..], |saved| saved.tabs.as_slice()),
            None => &self.tabs,
        };
        entry.document.as_deref().or_else(|| crate::materials::document_title(tabs, deck))
            .filter(|_| entry.kind == FileKind::Directory)
            .map(crate::materials::plain_document_title)
    }

    fn choose_flyout_entry(&mut self, entry: FileEntry, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.files.tree.workspace.clone();
        let session = self.materials_flyout_session().map(str::to_owned);
        let title = self.flyout_document(&entry);
        // For an unscoped file, keep the popup open until ResolveFile replies.
        if workspace.is_none() && title.is_none() && entry.kind == FileKind::File {
            self.open_workspace_tree_entry(entry, cx);
            return;
        }
        if workspace.is_none() && session.is_none() && entry.kind == FileKind::Directory {
            if let Some(page) = self.files.tree.listings.remove(&entry.path) {
                self.files.listings.insert(entry.path.clone(), page);
            }
        }
        self.close_workspace_file_flyout(cx);
        self.navigate_workspace(workspace, move |this, window, cx| {
            if let Some(session) = session {
                this.select_thread(session.clone(), cx);
                this.sidebar.closed_threads.remove(&session);
                if let Some(title) = title {
                    let deck = entry.path;
                    this.open_titled_deck_material(deck.clone(), title, cx);
                    this.assign_material_to_thread(&Material::Deck { deck }, cx);
                } else {
                    this.open_workspace_tree_file(entry.path, window, cx, true);
                }
            } else if entry.kind == FileKind::Directory {
                if !this.files.tree.folders.iter().any(|folder| folder.path == entry.path) {
                    this.files.tree.folders.push(entry.clone());
                }
                this.open_folder_overview(entry.path, cx);
            } else {
                this.open_workspace_tree_entry(entry, cx);
            }
        }, window, cx);
    }

    fn choose_new_flyout_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.materials_flyout_session().map(str::to_owned) else { return };
        let workspace = self.files.tree.workspace.clone();
        self.close_workspace_file_flyout(cx);
        self.navigate_workspace(workspace, move |this, window, cx| {
            this.start_new_document(session, window, cx);
        }, window, cx);
    }

    fn material_flyout_key(&mut self, event: &gpui_kit::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(columns) = &self.files.tree.flyout else { return };
        self.files.tree.hover = None;
        let depth = self.files.tree.keyboard.map_or(columns.len() - 1, |(depth, _)| depth.min(columns.len() - 1));
        let column = &columns[depth];
        let entries = self.files.tree.listings.get(&column.dir)
            .and_then(|page| page.as_ref().ok()).map_or(&[][..], |page| page.entries.as_slice());
        let is_materials = self.files.tree.materials.is_some();
        let create = self.show_flyout_new_document(depth);
        let destinations = self.flyout_destinations(depth);
        let prefix = destinations.len() + usize::from(create);
        let count = entries.len() + prefix;
        let current = self.files.tree.keyboard.map(|(_, index)| index.min(count.saturating_sub(1)));
        match event.keystroke.key.as_str() {
            "escape" => {
                let previous = self.files.tree.previous_focus.take();
                self.close_workspace_file_flyout(cx);
                if let Some(focus) = previous { focus.focus(window, cx); }
            }
            "left" if depth > 0 => {
                let parent_index = column.parent_index + self.flyout_destinations(depth - 1).len()
                    + usize::from(self.show_flyout_new_document(depth - 1));
                self.files.tree.flyout.as_mut().unwrap().truncate(depth);
                self.files.tree.keyboard = Some((depth - 1, parent_index));
            }
            key @ ("up" | "down" | "tab") if count > 0 => {
                let back = key == "up" || key == "tab" && event.keystroke.modifiers.shift;
                let start = current.map_or(if back { 0 } else { count - 1 }, |index| index);
                let next = (1..=count)
                    .map(|step| if back { (start + count - step) % count } else { (start + step) % count })
                    .find(|&index| destinations.get(index).is_none_or(|destination| destination.available(self.protocol)));
                if let Some(index) = next {
                    column.scroll.handle.scroll_to_item(index);
                    self.files.tree.keyboard = Some((depth, index));
                }
            }
            key @ ("right" | "enter" | "space") => {
                let index = current.unwrap_or(0);
                if let Some(&destination) = destinations.get(index) {
                    if key != "right" {
                        self.choose_flyout_destination(destination, window, cx);
                    }
                } else if create && index == 0 {
                    if key != "right" {
                        self.choose_new_flyout_document(window, cx);
                    }
                } else if let Some(entry) = entries.get(index - prefix).cloned() {
                    if entry.kind == FileKind::Directory && (key == "right" || is_materials)
                        && !(entry.path == column.dir && entry.document.is_some()) {
                        self.set_flyout_child(depth, index - prefix, entry.path, false, cx);
                        self.files.tree.keyboard = Some((depth + 1, 0));
                    } else if key != "right" {
                        self.choose_flyout_entry(entry, window, cx);
                    }
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn open_workspace_tree_entry(&mut self, entry: FileEntry, cx: &mut Context<Self>) {
        let request = self.files.request();
        self.files.sidebar_error = None;
        if self.out.send(ClientMsg::ResolveFile { request, path: entry.path.clone(), lookup_deck: false }).is_ok() {
            self.files.sidebar_opening = Some((request, self.material_generation(), entry));
        } else {
            self.files.sidebar_error = Some(tr!("file-browser-disconnected").into());
        }
        cx.notify();
    }

    pub(super) fn open_workspace_tree_file(
        &mut self, path: String, window: &mut Window, cx: &mut Context<Self>, as_material: bool,
    ) {
        self.settings_open = false;
        let item = if crate::materials::is_pdf(&path) { Material::pdf(&path) }
            else if crate::materials::is_tex(&path) { Material::tex(&path) }
            else { Material::File { path } };
        self.open_sidebar_material(item.clone(), window, cx);
        if as_material {
            self.assign_material_to_thread(&item, cx);
        } else {
            self.mark_workspace_material(&item, cx);
        }
    }

    pub(crate) fn render_open_workspace_folders(
        &self, width: Pixels, window: &Window, cx: &Context<Self>, guide: &TreeGuide,
    ) -> Div {
        v_flex().min_w_0()
            .children(self.files.tree.folders.iter().map(|entry| self.render_workspace_folder(None, &self.files, entry, width, window, cx, guide)))
            .children(self.files.sidebar_error.as_ref().filter(|_| self.files.tree.flyout.is_none()).map(|error| {
                div().px_2().text_xs().text_color(cx.theme().danger).child(error.clone())
            }))
    }

    pub(crate) fn render_saved_workspace_folders(
        &self, workspace: &str, width: Pixels, window: &Window, cx: &Context<Self>, guide: &TreeGuide,
    ) -> Div {
        v_flex().min_w_0().children(self.workspaces.saved.get(workspace).into_iter().flat_map(|saved| {
            saved.files.tree.folders.iter().map(|entry| self.render_workspace_folder(Some(workspace), &saved.files, entry, width, window, cx, guide))
        }))
    }

    fn render_workspace_folder(
        &self, workspace: Option<&str>, files: &Files, entry: &FileEntry, width: Pixels,
        window: &Window, cx: &Context<Self>, guide: &TreeGuide,
    ) -> Div {
        let path = entry.path.clone();
        let toggle_path = path.clone();
        let close_path = path.clone();
        let disclosable = files.listings.get(&path).and_then(|page| page.as_ref().ok())
            .is_none_or(|page| !page.entries.is_empty() || page.truncated);
        let expanded = disclosable && files.tree.expanded.contains(&path);
        let selected = workspace.is_none() && self.right == RightPane::WorkspaceFolder && files.tree.folder.as_ref() == Some(&path);
        let name_insets = if disclosable { TREE_LEADING_WIDTH } else { SIDEBAR_ROW_INSET + px(16.) }
            + TREE_NAME_GAP + window.rem_size() / 2.;
        let inline = selected && self.sidebar_name_width(entry.name.clone().into(), window)
            + TREE_ROW_HEIGHT * 2. + name_insets <= width;
        let workspace = workspace.map(str::to_owned);
        let toggle_workspace = workspace.clone();
        let view_workspace = workspace.clone();
        let menu_workspace = workspace.clone();
        let close_workspace = workspace.clone();
        let theme = cx.theme();
        let menu_path = path.clone();
        let view_path = path.clone();
        let hover_key = format!("folder-{}-{path}", workspace.as_deref().unwrap_or_default());
        let actions = selected || self.sidebar.hovered_tree_row.as_ref() == Some(&hover_key)
            || self.tree_menu_open(&hover_key);
        v_flex().min_w_0()
            .child(v_flex().id(format!("workspace-folder-row-{path}")).relative().min_w_0().rounded_sm()
                .children(selected.then(|| crate::sidebar::tree_selection(self.workspace_tree_nested(), theme.muted)))
                .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                    if *hovering { this.sidebar.hovered_tree_row = Some(hover_key.clone()); }
                    else if this.sidebar.hovered_tree_row.as_ref() == Some(&hover_key) { this.sidebar.hovered_tree_row = None; }
                    cx.notify();
                }))
                .child(h_flex().relative().min_w_0().min_h(TREE_ROW_PITCH).items_stretch()
                .line_height(crate::appearance::UI_LINE_HEIGHT).rounded_sm()
                .when(self.workspace_tree_nested(), |row| row.child(guide.branch()))
                .children(disclosable.then(|| tree_disclosure_slot(expanded, cx)
                    .id(format!("workspace-expand-{path}")).cursor_pointer()
                    .aria_label(tr!("sidebar-folder-contents")).aria_expanded(expanded)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(workspace) = &toggle_workspace {
                            if let Some(saved) = this.workspaces.saved.get_mut(workspace) {
                                if !saved.files.tree.expanded.remove(&toggle_path) {
                                    saved.files.tree.expanded.insert(toggle_path.clone());
                                }
                            }
                        } else if !this.files.tree.expanded.remove(&toggle_path) {
                            this.files.tree.expanded.insert(toggle_path.clone());
                            this.request_file_list(&toggle_path, cx);
                        }
                        cx.notify();
                    }))))
                .child(h_flex().id(format!("workspace-file-{path}")).flex_1().min_w_0().self_stretch()
                    .pl(if disclosable { TREE_NAME_GAP } else { SIDEBAR_ROW_INSET }).pr_2().gap(crate::sidebar::SIDEBAR_ICON_GAP)
                    .items_start().cursor_pointer()
                    .aria_label(entry.name.clone())
                    .children((!disclosable).then(|| crate::sidebar::tree_first_line().child(
                        sidebar_icon(Symbol::Folder.tinted(theme.muted_foreground).size(px(15.)))
                            .id(format!("workspace-folder-glyph-{path}")))))
                    .child(div().id(format!("workspace-folder-name-{path}")).min_w_0().text_sm().py(crate::sidebar::tree_text_padding(window))
                        .when(selected, |name| name.whitespace_normal())
                        .when(!selected, |name| name.truncate()).child(entry.name.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let path = view_path.clone();
                        this.navigate_workspace(view_workspace.clone(), move |this, _, cx| this.open_folder_overview(path, cx), window, cx);
                    }))))
                .children(actions.then(|| h_flex().justify_end().min_h(TREE_ROW_HEIGHT)
                    .when(!selected, |row| row.absolute().right_0().top(crate::sidebar::TREE_ROW_PADDING).bg(theme.sidebar))
                    .when(inline, |row| row.absolute().right_0().top(crate::sidebar::TREE_ROW_PADDING).occlude().bg(theme.muted))
                .child(tree_row_button(format!("workspace-folder-menu-{path}"), Symbol::Folder, tr!("sidebar-folder-contents"), cx)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let path = menu_path.clone();
                        this.navigate_workspace(menu_workspace.clone(), move |this, _, cx| this.open_folder_overview(path, cx), window, cx);
                    })))
                .child(tree_row_button(format!("workspace-folder-close-{path}"), Symbol::X, tr!("editor-close-tab"), cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(saved) = close_workspace.as_ref().and_then(|id| this.workspaces.saved.get_mut(id)) {
                            saved.files.tree.remove_folder(&close_path);
                            cx.notify();
                        } else {
                            this.close_workspace_folder(&close_path, cx);
                        }
                    }))))))
            .when(expanded, |folder| {
                let children_guide = TreeGuide::default();
                folder.child(children_guide.children(true, cx)
                    .children(files.listings.get(&entry.path).and_then(|page| page.as_ref().ok())
                        .into_iter().flat_map(|page| &page.entries).map(|child| {
                            let child = child.clone();
                            let workspace = workspace.clone();
                            let icon = if child.kind == FileKind::Directory { Symbol::Folder } else { Symbol::FileText };
                            h_flex().id(format!("workspace-child-{}", child.path)).relative().min_h(TREE_ROW_PITCH)
                                .line_height(crate::appearance::UI_LINE_HEIGHT).pl(SIDEBAR_ROW_INSET).gap(crate::sidebar::SIDEBAR_ICON_GAP).min_w_0()
                                .cursor_pointer()
                                .child(children_guide.branch())
                                .child(sidebar_icon(icon.tinted(theme.muted_foreground).size(px(15.))).id(format!("workspace-child-glyph-{}", child.path)))
                                .child(div().id(format!("workspace-child-name-{}", child.path)).text_sm().truncate().min_w_0().child(child.name.clone()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let child = child.clone();
                                    this.navigate_workspace(workspace.clone(), move |this, _, cx| this.open_overview_entry(child, cx), window, cx);
                                }))
                        })))
            })
    }

    pub(super) fn refresh_open_folder_lists(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<_> = self.files.tree.expanded.iter().cloned().collect();
        for path in paths {
            self.request_file_list(&path, cx);
        }
    }

    pub(super) fn open_folder_overview(&mut self, path: String, cx: &mut Context<Self>) {
        if self.right != RightPane::WorkspaceFolder {
            self.files.browser = None;
        }
        self.files.last_dir.clone_from(&path);
        self.files.sidebar_error = None;
        self.sidebar.mobile_open = false;
        self.settings_open = false;
        self.leave_tex_screen();
        self.material_navigation_changed();
        self.files.tree.folder = Some(path.clone());
        self.right = RightPane::WorkspaceFolder;
        self.request_file_list(&path, cx);
        cx.notify();
    }

    fn close_workspace_folder(&mut self, path: &str, cx: &mut Context<Self>) {
        self.files.tree.remove_folder(path);
        if self.right == RightPane::WorkspaceFolder && self.files.tree.folder.as_deref() == Some(path) {
            self.files.tree.folder = None;
            self.close_right_pane(cx);
        }
        cx.notify();
    }

    pub(super) fn open_overview_entry(&mut self, entry: FileEntry, cx: &mut Context<Self>) {
        if entry.kind == FileKind::Directory {
            self.open_folder_overview(entry.path, cx);
        } else {
            self.open_workspace_tree_entry(entry, cx);
        }
    }

    pub(crate) fn render_workspace_folder_screen(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let controls = self.files.browser.as_ref();
        let path = controls.map_or_else(|| self.files.tree.folder.as_deref().unwrap_or_default(), |browser| browser.dir.as_str());
        let page = self.files.page();
        let rows = self.files.rows();
        let crumbs = breadcrumbs(self.file_root_name(), path);
        v_flex().size_full().min_w_0().min_h_0()
            .child(h_flex().id("workspace-folder-breadcrumb").min_h(px(32.)).px_3().gap_1().flex_none().flex_wrap()
                .border_b_1().border_color(theme.sidebar_border)
                .child(h_flex().gap_1().min_w_0().flex_1().overflow_hidden()
                    .children(crumbs.into_iter().enumerate().map(|(index, (name, dir))| {
                        h_flex().gap_1().min_w_0()
                            .children((index > 0).then(|| Symbol::ChevronRight.tinted(theme.muted_foreground).size(px(12.))))
                            .child(Button::new(("workspace-folder-crumb", index)).ghost().xsmall().compact()
                                .label(name)
                                .on_click(cx.listener(move |this, _, _, cx| this.open_folder_overview(dir.clone(), cx))))
                    })))
                .children(self.render_folder_controls(cx))
                .child(self.pane_close_button("close-pane", cx)))
            .children(self.files.sidebar_error.as_ref().map(|error| div().px_3().text_xs().text_color(theme.danger).child(error.clone())))
            .child(div().relative().flex_1().min_h_0()
                .child(div().id("workspace-folder-list").size_full().min_h_0()
                    .overflow_y_scroll().p_2().pr_4()
                    .when_some(controls, |list, browser| list.track_scroll(&browser.scroll))
                    .child(if rows.is_empty() {
                        folder_message(page, cx)
                    } else {
                        v_flex().children(rows.into_iter().enumerate().map(|(index, entry)| {
                            let icon = if entry.kind == FileKind::Directory { Symbol::Folder } else { Symbol::FileText };
                            let target = entry.clone();
                            let label = if controls.is_some_and(Browser::searching) { &entry.path } else { &entry.name };
                            h_flex().id(format!("workspace-entry-{}", entry.path))
                                .w_full().h_8().px_2().gap_2().rounded_sm().cursor_pointer()
                                .when(controls.is_some_and(|browser| browser.selected == index),
                                    |row| row.bg(theme.secondary))
                                .hover(|row| row.bg(theme.accent))
                                .child(icon.tinted(theme.muted_foreground).size(px(16.)).flex_none())
                                .child(div().flex_1().min_w_0().truncate().text_sm().child(label.clone()))
                                .on_click(cx.listener(move |this, _, _, cx| this.open_overview_entry(target.clone(), cx)))
                        }))
                    }))
                .when_some(controls, |pane, browser| pane.vertical_scrollbar(&browser.scroll)))
    }

    pub(crate) fn render_workspace_file_flyout(&self, window: &Window, cx: &Context<Self>) -> Option<impl IntoElement> {
        let columns = self.files.tree.flyout.as_ref()?;
        let viewport = window.viewport_size();
        let row_height = flyout_row_height(window, cx);
        let theme = cx.theme();
        let materials = self.files.tree.materials.as_ref();
        let list_files = self.flyout_can_list();
        let anchor = self.files.tree.anchor;
        let mut overlay = div().id("workspace-files-overlay").absolute().inset_0()
            .when_some(self.files.tree.focus.as_ref(), |overlay, focus| overlay.track_focus(focus)
                .on_key_down(cx.listener(Self::material_flyout_key)));
        let mut panel_bounds = Vec::new();
        let mut parent: Option<Bounds<Pixels>> = None;
        let mut previous_back = false;
        let mut parent_insets = (px(0.), px(0.));
        for (depth, column) in columns.iter().enumerate() {
            let page = self.files.tree.listings.get(&column.dir);
            let entries = page.and_then(|page| page.as_ref().ok()).map_or(&[][..], |page| page.entries.as_slice());
            let show_search = materials.is_none() && page.and_then(|page| page.as_ref().ok()).is_some_and(|page| page.truncated);
            let create = self.show_flyout_new_document(depth);
            let destinations = self.flyout_destinations(depth);
            let prefix = destinations.len() + usize::from(create);
            let total_rows = entries.len().max(usize::from(list_files)) + usize::from(show_search) + prefix;
            let selected_folder = columns.get(depth + 1).map(|column| column.dir.as_str());
            let content_height = row_height * total_rows as f32 + px(2.);
            let height = column_height(content_height, viewport);
            let mut back = false;
            let bounds = if let Some(parent) = parent {
                let parent_rows = self.flyout_destinations(depth - 1).len()
                    + usize::from(self.show_flyout_new_document(depth - 1)) + usize::from(previous_back);
                let rows_top = parent.top() + px(1.) + parent_insets.0;
                let rows_bottom = parent.bottom() - px(1.) - parent_insets.1;
                let row_top = parent.top() + px(1.) + row_height * (column.parent_index + parent_rows) as f32
                    + columns[depth - 1].scroll.handle.offset().y;
                if row_top + row_height <= rows_top || row_top >= rows_bottom {
                    break;
                }
                if let Some(mut bounds) = child_column(parent, row_top.max(rows_top), height, viewport) {
                    back = materials.is_some() && panel_bounds.iter().take(depth.saturating_sub(1))
                        .any(|ancestor: &Bounds<Pixels>| ancestor.left() < bounds.right() && bounds.left() < ancestor.right());
                    if back {
                        let height = column_height(content_height + row_height, viewport);
                        bounds.size.height = height;
                        bounds.origin.y = bounds.origin.y.min(viewport.height - height);
                    }
                    bounds
                } else if materials.is_some() {
                    back = true;
                    root_column(anchor, column_height(content_height + row_height, viewport), viewport)
                } else {
                    break;
                }
            } else {
                root_column(anchor, height, viewport)
            };
            let content_height = content_height + if back { row_height } else { px(0.) };
            let height = bounds.size.height;
            let panel = v_flex().id(if depth == 0 && materials.is_some() { "thread-materials-flyout".to_owned() }
                else if depth == 0 { "workspace-files-panel".to_owned() } else { format!("workspace-files-panel-{depth}") })
                .relative().occlude().w(bounds.size.width).max_h(height).rounded_sm()
                .bg(theme.background).border_1().border_color(theme.border).shadow_lg()
                .child(div().id(format!("workspace-files-clip-{depth}")).relative().flex_1().min_h_0().overflow_hidden()
                .child(v_flex().id(("workspace-files-list", depth)).h_full().min_h_0().w_full()
                    .overflow_y_scroll().track_scroll(&column.scroll.handle)
                    .when(content_height > height, |list| list.pr_4())
                    .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                    .when(back, |list| list.child(row_button(("materials-back", depth), Symbol::ArrowLeft, tr!("file-browser-back"))
                        .w_full().h(row_height).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(columns) = &mut this.files.tree.flyout { columns.truncate(depth); }
                            this.files.tree.keyboard = None;
                            cx.notify();
                        }))))
                    .children(create.then(|| {
                        h_flex().id("thread-new-document").h(row_height).flex_none().px_2().gap_2().rounded_sm()
                            .cursor_pointer().hover(|row| row.bg(theme.accent))
                            .when(self.files.tree.keyboard == Some((0, 0)), |row| row.bg(theme.muted))
                            .child(Symbol::Plus.tinted(theme.muted_foreground).size(px(16.)))
                            .child(div().text_sm().child(tr!("thread-new-document")))
                            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                                this.hover_flyout_row(depth, usize::MAX, None, *hovered, window, cx);
                            }))
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.choose_new_flyout_document(window, cx);
                            }))
                    }))
                    .children(destinations.iter().enumerate().map(|(index, &destination)| {
                         let (id, label, icon, _) = destination.item();
                         let enabled = destination.available(self.protocol);
                         let selected = self.files.tree.keyboard == Some((0, index));
                         h_flex().id(format!("workspace-destination-{id}")).h(row_height)
                             .flex_none().px_2().gap_1().aria_label(label)
                             .when(list_files && index + 1 == destinations.len(), |row| {
                                 row.border_b_1().border_color(theme.border)
                             })
                             .when(selected, |row| row.bg(theme.muted))
                             .when(enabled, |row| row.cursor_pointer().hover(|row| row.bg(theme.accent)))
                             .text_color(if enabled { theme.foreground } else { theme.muted_foreground })
                             .child(icon.tinted(theme.muted_foreground).size(px(16.)).flex_none())
                             .child(div().flex_1().min_w_0().truncate().text_sm().child(label))
                             .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                                 this.hover_flyout_row(depth, usize::MAX - index, None, *hovered, window, cx);
                             }))
                             .on_click(cx.listener(move |this, _, window, cx| {
                                 cx.stop_propagation();
                                 this.choose_flyout_destination(destination, window, cx);
                             }))
                     }))
                     .when(list_files && entries.is_empty(), |list| list.child(folder_message(page, cx).min_h(row_height).flex_none()))
                    .children(entries.iter().enumerate().map(|(index, entry)| {
                        let target = entry.clone();
                        let document = materials.and_then(|_| (entry.path == column.dir).then(|| self.flyout_document(entry)).flatten());
                        let document_row = document.is_some();
                        let directory = target.kind == FileKind::Directory && !document_row;
                        let label = document.unwrap_or_else(|| entry.name.clone());
                        let is_materials = materials.is_some();
                        let keyboard = self.files.tree.keyboard == Some((depth, index + prefix));
                        let selected = selected_folder == Some(&target.path);
                        let hover_path = directory.then(|| target.path.clone());
                        let expand_path = target.path.clone();
                        let icon = if directory { Symbol::Folder } else { Symbol::FileText };
                        h_flex().id(if document_row { format!("workspace-flyout-document-{}", target.path) }
                            else { format!("workspace-flyout-{}", target.path) })
                            .min_h(row_height)
                            .line_height(crate::appearance::UI_LINE_HEIGHT)
                            .flex_none().pl_2().pr_0().gap_1().rounded_sm().cursor_pointer()
                            .when(entry.path == column.dir && entry.document.is_some(), |row| row.border_b_1().border_color(theme.sidebar_border))
                            .when(selected || keyboard, |row| row.bg(theme.muted))
                            .hover(|row| row.bg(theme.accent))
                            .aria_label(label.clone())
                            .child(icon.tinted(theme.muted_foreground).size(px(16.)).flex_none())
                            .child(div().flex_1().min_w_0().truncate().text_sm().child(label))
                            .when(directory, |row| row.child(
                                tree_row_button(format!("workspace-flyout-expand-{expand_path}"),
                                    Symbol::ChevronRight, tr!("sidebar-folder-contents"), cx)
                                    .min_h(row_height)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.set_flyout_child(depth, index, expand_path.clone(), true, cx);
                                    }))))
                            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                                this.hover_flyout_row(depth, index, hover_path.clone(), *hovered, window, cx);
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if is_materials && directory {
                                    this.set_flyout_child(depth, index, target.path.clone(), false, cx);
                                } else {
                                    this.choose_flyout_entry(target.clone(), window, cx);
                                }
                            }))
                    }))
                    .children(show_search.then(|| row_button(("workspace-files-search", depth), Symbol::Search, tr!("menu-open-file"))
                        .w_full().h(row_height).on_click(cx.listener(|this, _, window, cx| {
                            let workspace = this.files.tree.workspace.clone();
                            this.close_workspace_file_flyout(cx);
                            this.navigate_workspace(workspace, |this, window, cx| this.open_file_browser(window, cx), window, cx);
                        })))))
                    .vertical_scrollbar(&column.scroll.handle))
                .children(self.files.sidebar_error.as_ref().filter(|_| depth + 1 == columns.len())
                    .map(|error| div().px_2().text_xs().text_color(theme.danger).child(error.clone())));
            let id = if depth == 0 { "workspace-files".to_owned() } else { format!("workspace-files-{depth}") };
            let panel = column.scroll.edges(panel, &id, height, content_height, cx);
            overlay = overlay.child(gpui_kit::anchored().position(bounds.origin).child(panel));
            panel_bounds.push(bounds);
            parent = Some(bounds);
            previous_back = back;
            parent_insets = column.scroll.edge_insets(height, content_height);
        }
        let overlay = overlay.capture_any_mouse_down(cx.listener(move |this, event: &gpui_kit::MouseDownEvent, window, cx| {
            if !anchor.contains(&event.position) && !panel_bounds.iter().any(|panel| panel.contains(&event.position)) {
                let focus = this.files.tree.previous_focus.take();
                this.close_workspace_file_flyout(cx);
                if let Some(focus) = focus { focus.focus(window, cx); }
            }
        }));
        Some(gpui_kit::deferred(overlay).with_priority(3))
    }
}

fn folder_message(page: Option<&Page>, cx: &Context<Workbench>) -> Div {
    let (message, color) = match page {
        Some(Ok(_)) => (tr!("file-browser-empty-folder").to_owned(), cx.theme().muted_foreground),
        Some(Err(error)) => (error.clone(), cx.theme().danger),
        None => (tr!("file-browser-reading-folders").to_owned(), cx.theme().muted_foreground),
    };
    h_flex().px_2().py_1().text_xs().text_color(color).child(message)
}
