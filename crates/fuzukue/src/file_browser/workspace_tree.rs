use std::{cell::Cell, collections::HashSet, rc::Rc};

use super::*;
use crate::{
    materials::Material,
    sidebar::{
        row_button, sidebar_icon, tree_branch, tree_children, tree_disclosure_slot, tree_row_button,
        tree_row_height, SIDEBAR_ROW_INSET, TREE_NAME_GAP, TREE_ROW_HEIGHT,
    },
    sidebar_flyout::{child_column, column_height, flyout_row_height, root_column, FlyoutScroll},
    workspaces::RowAction,
};
use gpui_kit::{base::ElementExt as _, Bounds, Div};

#[derive(Default)]
pub(super) struct WorkspaceTree {
    anchor: Rc<Cell<Bounds<Pixels>>>,
    flyout: Option<Vec<Column>>,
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
}

impl Workbench {
    pub(crate) fn workspace_folder_button(&self, workspace: Option<String>, active: bool, cx: &Context<Self>) -> impl IntoElement {
        let id = if active { "workspace-folder".into() } else {
            format!("workspace-folder-{}", workspace.as_deref().unwrap_or_default())
        };
        let anchor = self.files.tree.anchor.clone();
        h_flex().id(id.clone()).flex_none().self_stretch()
            .when(active, |row| row.on_prepaint(move |bounds, _, _| anchor.set(bounds)))
            .child(tree_row_button(id, Symbol::Folder, tr!("material-browse"), cx)
                .disabled(self.workspaces.pending)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run_workspace_row_action(workspace.clone(), RowAction::Files, window, cx);
                })))
    }

    pub(crate) fn toggle_workspace_file_flyout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_workspace_file_flyout(cx) {
            return;
        }
        self.close_sidebar_menu(cx);
        self.expand_focused_workspace();
        self.sidebar.mobile_open = crate::materials::sidebar_hidden(window);
        self.files.sidebar_error = None;
        self.files.listings.remove("");
        self.files.tree.flyout = Some(vec![Column::new(String::new(), 0)]);
        self.request_file_list("", cx);
    }

    pub(crate) fn workspace_file_flyout_open(&self) -> bool {
        self.files.tree.flyout.is_some()
    }

    pub(crate) fn close_workspace_file_flyout(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.files.tree.flyout.take().is_some();
        if open {
            self.files.sidebar_opening = None;
            cx.notify();
        }
        open
    }

    fn set_flyout_child(
        &mut self, depth: usize, index: usize, path: String, toggle: bool, cx: &mut Context<Self>,
    ) {
        let Some(columns) = &mut self.files.tree.flyout else { return };
        if depth >= columns.len() {
            return;
        }
        let child = columns.get(depth + 1);
        // A pointer crossing other rows on the way to an open column leaves it in place.
        if child.is_some() && !toggle {
            return;
        }
        let already_open = child.is_some_and(|column| column.dir == path);
        columns.truncate(depth + 1);
        if !already_open {
            columns.push(Column::new(path.clone(), index));
            self.request_file_list(&path, cx);
        }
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

    pub(crate) fn render_open_workspace_folders(&self, width: Pixels, window: &Window, cx: &Context<Self>) -> Div {
        v_flex().min_w_0()
            .children(self.files.tree.folders.iter().map(|entry| self.render_workspace_folder(None, &self.files, entry, width, window, cx)))
            .children(self.files.sidebar_error.as_ref().filter(|_| self.files.tree.flyout.is_none()).map(|error| {
                div().px_2().text_xs().text_color(cx.theme().danger).child(error.clone())
            }))
    }

    pub(crate) fn render_saved_workspace_folders(
        &self, workspace: &str, width: Pixels, window: &Window, cx: &Context<Self>,
    ) -> Div {
        v_flex().min_w_0().children(self.workspaces.saved.get(workspace).into_iter().flat_map(|saved| {
            saved.files.tree.folders.iter().map(|entry| self.render_workspace_folder(Some(workspace), &saved.files, entry, width, window, cx))
        }))
    }

    fn render_workspace_folder(
        &self, workspace: Option<&str>, files: &Files, entry: &FileEntry, width: Pixels,
        window: &Window, cx: &Context<Self>,
    ) -> Div {
        let path = entry.path.clone();
        let toggle_path = path.clone();
        let close_path = path.clone();
        let disclosable = files.listings.get(&path).and_then(|page| page.as_ref().ok())
            .is_none_or(|page| !page.entries.is_empty() || page.truncated);
        let expanded = disclosable && files.tree.expanded.contains(&path);
        let selected = workspace.is_none() && self.right == RightPane::WorkspaceFolder && files.tree.folder.as_ref() == Some(&path);
        let name_insets = if disclosable { TREE_ROW_HEIGHT } else { SIDEBAR_ROW_INSET + px(16.) }
            + TREE_NAME_GAP + window.rem_size() / 2.;
        let inline = selected && self.sidebar_name_width(entry.name.clone().into(), window)
            + TREE_ROW_HEIGHT * 2. + name_insets <= width;
        let workspace = workspace.map(str::to_owned);
        let toggle_workspace = workspace.clone();
        let view_workspace = workspace.clone();
        let menu_workspace = workspace.clone();
        let close_workspace = workspace.clone();
        let theme = cx.theme();
        let details = cx.weak_entity();
        let menu_path = path.clone();
        let view_path = path.clone();
        let hover_key = format!("folder-{}-{path}", workspace.as_deref().unwrap_or_default());
        let actions = selected || self.sidebar.hovered_tree_row.as_ref() == Some(&hover_key)
            || self.tree_menu_open(&hover_key);
        let track_menu = self.track_tree_menu(hover_key.clone(), cx);
        v_flex().min_w_0()
            .child(v_flex().id(format!("workspace-folder-row-{path}")).relative().min_w_0().rounded_sm()
                .when(selected, |row| row.bg(theme.muted))
                .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                    if *hovering { this.sidebar.hovered_tree_row = Some(hover_key.clone()); }
                    else if this.sidebar.hovered_tree_row.as_ref() == Some(&hover_key) { this.sidebar.hovered_tree_row = None; }
                    cx.notify();
                }))
                .child(h_flex().relative().min_w_0().min_h(tree_row_height(selected)).items_stretch()
                .line_height(crate::appearance::UI_LINE_HEIGHT).rounded_sm()
                .when(self.workspace_tree_nested(), |row| row.child(tree_branch(cx)))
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
                    .pl(if disclosable { TREE_NAME_GAP } else { SIDEBAR_ROW_INSET }).pr_2().gap(TREE_NAME_GAP)
                    .cursor_pointer()
                    .aria_label(entry.name.clone())
                    .children((!disclosable).then(|| sidebar_icon(Symbol::Folder.tinted(theme.muted_foreground).size(px(15.)))))
                    .child(div().min_w_0().text_sm()
                        .when(selected, |name| name.whitespace_normal().line_clamp(2).text_ellipsis())
                        .when(!selected, |name| name.truncate()).child(entry.name.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let path = view_path.clone();
                        this.navigate_workspace(view_workspace.clone(), move |this, _, cx| this.open_folder_overview(path, cx), window, cx);
                    }))))
                .children(actions.then(|| h_flex().justify_end().min_h(TREE_ROW_HEIGHT)
                    .when(!selected, |row| row.absolute().right_0().top_0().bg(theme.sidebar))
                    .when(inline, |row| row.absolute().right_0().top(px(3.)).occlude().bg(theme.muted))
                .child(tree_row_button(format!("workspace-folder-menu-{path}"), Symbol::Ellipsis, tr!("threads-thread-actions"), cx)
                    .dropdown_menu(move |menu, _, _| {
                        let (target, workspace) = (menu_path.clone(), menu_workspace.clone());
                        menu.label(menu_path.clone()).separator()
                            .item(crate::menu_bar::item(&details, "workspace-folder-details", tr!("sidebar-folder-contents"), None,
                            move |this, window, cx| {
                                let path = target.clone();
                                this.navigate_workspace(workspace.clone(), move |this, _, cx| this.open_folder_overview(path, cx), window, cx);
                            }))
                    }).on_open_change(track_menu))
                .child(tree_row_button(format!("workspace-folder-close-{path}"), Symbol::X, tr!("editor-close-tab"), cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(saved) = close_workspace.as_ref().and_then(|id| this.workspaces.saved.get_mut(id)) {
                            saved.files.tree.remove_folder(&close_path);
                            cx.notify();
                        } else {
                            this.close_workspace_folder(&close_path, cx);
                        }
                    }))))))
            .when(expanded, |folder| folder.child(
                tree_children(true, cx)
                    .children(files.listings.get(&entry.path).and_then(|page| page.as_ref().ok())
                        .into_iter().flat_map(|page| &page.entries).map(|child| {
                            let child = child.clone();
                            let workspace = workspace.clone();
                            let icon = if child.kind == FileKind::Directory { Symbol::Folder } else { Symbol::FileText };
                            h_flex().id(format!("workspace-child-{}", child.path)).relative().min_h(TREE_ROW_HEIGHT)
                                .line_height(crate::appearance::UI_LINE_HEIGHT).pl(SIDEBAR_ROW_INSET).gap(TREE_NAME_GAP).min_w_0()
                                .cursor_pointer()
                                .child(tree_branch(cx))
                                .child(icon.tinted(theme.muted_foreground).size(px(15.)).flex_none())
                                .child(div().text_sm().truncate().min_w_0().child(child.name.clone()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let child = child.clone();
                                    this.navigate_workspace(workspace.clone(), move |this, _, cx| this.open_overview_entry(child, cx), window, cx);
                                }))
                        })),
            ))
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
            .child(div().id("workspace-folder-list").flex_1().min_h_0().overflow_y_scroll().p_2()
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
    }

    pub(crate) fn render_workspace_file_flyout(&self, window: &Window, cx: &Context<Self>) -> Option<impl IntoElement> {
        let columns = self.files.tree.flyout.as_ref()?;
        let viewport = window.viewport_size();
        let row_height = flyout_row_height(window, cx);
        let theme = cx.theme();
        let anchor = self.files.tree.anchor.get();
        let mut overlay = div().absolute().inset_0();
        let mut panel_bounds = Vec::new();
        let mut parent: Option<Bounds<Pixels>> = None;
        for (depth, column) in columns.iter().enumerate() {
            let page = self.files.listings.get(&column.dir);
            let entries = page.and_then(|page| page.as_ref().ok()).map_or(&[][..], |page| page.entries.as_slice());
            let show_search = page.and_then(|page| page.as_ref().ok()).is_some_and(|page| page.truncated);
            let total_rows = entries.len().max(1) + usize::from(show_search);
            let selected_folder = columns.get(depth + 1).map(|column| column.dir.as_str());
            let selected_extra = px(4.);
            let extra = if selected_folder.is_some_and(|path| entries.iter().any(|entry| entry.path == path)) {
                selected_extra
            } else {
                px(0.)
            };
            let content_height = row_height * total_rows as f32 + px(2.) + extra;
            let height = column_height(content_height, viewport);
            let bounds = if let Some(parent) = parent {
                let row_top = parent.top() + px(1.) + row_height * column.parent_index as f32
                    + columns[depth - 1].scroll.handle.offset().y;
                if row_top + row_height + selected_extra <= parent.top() || row_top >= parent.bottom() {
                    break;
                }
                let Some(bounds) = child_column(parent, row_top, height, viewport) else { break };
                bounds
            } else {
                root_column(self.files.tree.anchor.get(), height, viewport)
            };
            let panel = v_flex().id(if depth == 0 { "workspace-files-panel".to_owned() } else { format!("workspace-files-panel-{depth}") })
                .relative().occlude().w(bounds.size.width).max_h(height).rounded_sm()
                .bg(theme.background).border_1().border_color(theme.border).shadow_lg()
                .child(v_flex().id(("workspace-files-list", depth)).min_h_0().w_full().flex_1()
                    .overflow_y_scroll().track_scroll(&column.scroll.handle)
                    .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                    .when(entries.is_empty(), |list| list.child(folder_message(page, cx).min_h(row_height).flex_none()))
                    .children(entries.iter().enumerate().map(|(index, entry)| {
                        let target = entry.clone();
                        let directory = target.kind == FileKind::Directory;
                        let expandable = directory && self.files.listings.get(&target.path)
                            .and_then(|result| result.as_ref().ok())
                            .is_none_or(|page| !page.entries.is_empty() || page.truncated);
                        let selected = selected_folder == Some(&target.path);
                        let hover_path = expandable.then(|| target.path.clone());
                        let expand_path = target.path.clone();
                        let icon = if directory { Symbol::Folder } else { Symbol::FileText };
                        h_flex().id(format!("workspace-flyout-{}", target.path))
                            .min_h(row_height + if selected { selected_extra } else { px(0.) })
                            .line_height(crate::appearance::UI_LINE_HEIGHT)
                            .flex_none().pl_2().pr_0().gap_1().rounded_sm().cursor_pointer()
                            .when(selected, |row| row.bg(theme.muted))
                            .aria_label(entry.name.clone())
                            .child(icon.tinted(theme.muted_foreground).size(px(16.)).flex_none())
                            .child(div().flex_1().min_w_0().truncate().text_sm().child(entry.name.clone()))
                            .when(expandable, |row| row.child(
                                tree_row_button(format!("workspace-flyout-expand-{expand_path}"),
                                    Symbol::ChevronRight, tr!("sidebar-folder-contents"), cx)
                                    .min_h(row_height)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.set_flyout_child(depth, index, expand_path.clone(), true, cx);
                                    }))))
                            .when_some(hover_path, |row, path| {
                                row.on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                                    if *hovered && !window.last_input_was_touch() {
                                        this.set_flyout_child(depth, index, path.clone(), false, cx);
                                    }
                                }))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if directory {
                                    if !this.files.tree.folders.iter().any(|folder| folder.path == target.path) {
                                        this.files.tree.folders.push(target.clone());
                                    }
                                    this.close_workspace_file_flyout(cx);
                                    this.open_folder_overview(target.path.clone(), cx);
                                } else {
                                    this.open_workspace_tree_entry(target.clone(), cx);
                                }
                            }))
                    }))
                    .children(show_search.then(|| row_button(("workspace-files-search", depth), Symbol::Search, tr!("menu-open-file"))
                        .w_full().h(row_height).on_click(cx.listener(|this, _, window, cx| {
                            this.close_workspace_file_flyout(cx);
                            this.open_file_browser(window, cx);
                        })))))
                .children(self.files.sidebar_error.as_ref().filter(|_| depth + 1 == columns.len())
                    .map(|error| div().px_2().text_xs().text_color(theme.danger).child(error.clone())));
            let id = if depth == 0 { "workspace-files".to_owned() } else { format!("workspace-files-{depth}") };
            let panel = column.scroll.edges(panel, &id, height, content_height, cx);
            overlay = overlay.child(gpui_kit::anchored().position(bounds.origin).child(panel));
            panel_bounds.push(bounds);
            parent = Some(bounds);
        }
        let overlay = overlay.capture_any_mouse_down(cx.listener(move |this, event: &gpui_kit::MouseDownEvent, _, cx| {
            if !anchor.contains(&event.position) && !panel_bounds.iter().any(|panel| panel.contains(&event.position)) {
                this.close_workspace_file_flyout(cx);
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
