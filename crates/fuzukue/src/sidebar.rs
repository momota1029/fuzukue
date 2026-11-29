use std::{collections::{HashMap, HashSet}, path::PathBuf};

use fuzukue_i18n::{Locale, STATUS_SEPARATOR};
use fuzukue_proto::{GitStatus, TabView, WorkspaceInfo};
use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::DropdownMenu as _,
    scroll::ScrollableElement as _,
    v_flex, ActiveTheme as _, Sizable as _,
};
use gpui_kit::{
    div, prelude::*, px, Anchor, Context, Div, ElementId, FocusHandle, Pixels,
    SharedString, Stateful, WeakEntity, Window,
};
use toml::{Table, Value};

use crate::{icons::Symbol, threads::ThreadDragPreview, wire_deck, RightPane, Workbench};

pub(super) const SIDEBAR_ROW_INSET: Pixels = px(12.);
pub(super) const SIDEBAR_ICON_GAP: Pixels = px(8.);
const SIDEBAR_ICON_SIZE: Pixels = px(16.);
const SIDEBAR_ROW_MIN_HEIGHT: Pixels = px(34.);

pub(super) fn sidebar_row() -> Div {
    h_flex()
        .px(SIDEBAR_ROW_INSET)
        .py_1()
        .gap(SIDEBAR_ICON_GAP)
        .min_h(SIDEBAR_ROW_MIN_HEIGHT)
}

pub(super) fn row_button(id: impl Into<ElementId>, icon: Symbol, label: &'static str) -> Button {
    Button::new(id).ghost().xsmall().compact().icon(icon.icon())
        .tooltip(label).accessibility_label(label)
}

pub(super) fn tree_branch(cx: &Context<Workbench>) -> Div {
    div().absolute().left(px(-4.)).top(px(16.)).w(px(6.)).h(px(1.)).bg(cx.theme().sidebar_border)
}

pub(super) fn tree_trunk(cx: &Context<Workbench>) -> Div {
    div().absolute().left_0().top_0().bottom(px(16.)).w(px(1.)).bg(cx.theme().sidebar_border)
}

pub(super) fn tree_disclosure(open: bool, cx: &Context<Workbench>) -> Div {
    sidebar_icon((if open { Symbol::ChevronDown } else { Symbol::ChevronRight })
        .tinted(cx.theme().muted_foreground).size(px(12.)))
}

pub(super) fn sidebar_icon(icon: impl IntoElement) -> Div {
    h_flex().size(SIDEBAR_ICON_SIZE).flex_none().justify_center().child(icon)
}

#[derive(Default)]
pub(super) struct Sidebar {
    pub server_settings: bool,
    pub(super) workspace_collapsed: bool,
    pub(super) diary_collapsed: bool,
    pub(super) closed_threads: HashSet<String>,
    pub(super) hidden_threads: HashSet<String>,
    pub(super) thread_materials: Option<crate::thread_materials::ThreadMaterials>,
    pub(super) material_search: u64,
    pub(super) memo_hits: Vec<fuzukue_proto::LibraryHit>,
    pub(super) closed_memos: HashSet<String>,
    pub(super) git_open: bool,
    workspace_settings_open: bool,
    global_previous: Option<(bool, bool)>,
    pub(super) mobile_open: bool,
    preferences: SidebarPreferences,
    pub(super) thread_focus: HashMap<String, FocusHandle>,
    pub(super) thread_drag: Option<WeakEntity<ThreadDragPreview>>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct SidebarPreferences {
    manual_order: HashMap<String, Vec<String>>,
    group_open: HashMap<String, HashMap<String, bool>>,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl SidebarPreferences {
    fn load(settings_path: Option<&std::path::Path>, state_path: Option<PathBuf>) -> Self {
        let read = |path: &std::path::Path| -> Option<Self> {
            let settings = crate::settings_file::read(path).ok()?;
            settings.get("sidebar")?.clone().try_into().ok()
        };
        // Older clients stored sidebar preferences together with appearance settings.
        let mut preferences = settings_path.and_then(read).unwrap_or_default();
        if let Some(state) = state_path.as_deref().and_then(read) {
            preferences.manual_order.extend(state.manual_order);
            preferences.group_open.extend(state.group_open);
        }
        preferences.path = state_path;
        preferences
    }
}

fn preference_table<'a>(settings: &'a mut Table, key: &str) -> anyhow::Result<&'a mut Table> {
    settings.entry(key.to_owned()).or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut().ok_or_else(|| anyhow::anyhow!("invalid settings table: {key}"))
}

fn card_collection_target<'a>(
    attached: &'a [String],
    open: Option<&'a str>,
    tabs: &[TabView],
    is_paper: impl Fn(&str) -> bool,
) -> Option<&'a str> {
    let is_collection = |deck: &str| {
        !is_paper(deck) && tabs.iter().any(|tab| tab.deck.as_deref() == Some(deck))
    };
    open.filter(|deck| is_collection(deck)).or_else(|| {
        attached.iter().map(|path| wire_deck(path)).find(|deck| is_collection(deck))
    })
}

#[derive(Clone, Copy)]
pub(super) enum ViewDestination {
    Library,
    Overview,
    Inbox,
    ResearchIssues,
    BranchReview,
    Trash,
}

impl ViewDestination {
    pub(super) const ALL: [Self; 6] = [
        Self::Library, Self::Overview, Self::Inbox, Self::ResearchIssues,
        Self::BranchReview, Self::Trash,
    ];

    pub(super) fn item(self) -> (&'static str, &'static str, Symbol, u32) {
        match self {
            Self::Library => ("tool-library", tr!("library-title"), Symbol::Library, fuzukue_proto::LIBRARY_PROTOCOL),
            Self::Overview => ("tool-overview", tr!("sidebar-overview"), Symbol::LayoutList, 0),
            Self::Inbox => ("tool-inbox", tr!("inbox-title"), Symbol::Inbox, 13),
            Self::ResearchIssues => ("tool-research-issues", tr!("sidebar-research-issues"), Symbol::CircleDot, 13),
            Self::BranchReview => ("tool-branch-review", tr!("branch-review-title"), Symbol::GitBranch, fuzukue_proto::BRANCH_REVIEW_PROTOCOL),
            Self::Trash => ("tool-trash", tr!("trash-title"), Symbol::Trash, fuzukue_proto::CLOSE_TRASH_PROTOCOL),
        }
    }

    fn pane(self, current: RightPane) -> RightPane {
        match self {
            Self::Library => RightPane::Library,
            Self::Overview => RightPane::Overview,
            Self::Inbox => RightPane::Inbox,
            Self::ResearchIssues if matches!(current, RightPane::ResearchIssue(_)) => current,
            Self::ResearchIssues => RightPane::ResearchIssues,
            Self::BranchReview => RightPane::BranchReview,
            Self::Trash => RightPane::Trash,
        }
    }

    pub(super) fn run(self, view: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>) {
        view.sidebar.mobile_open = false;
        match self {
            Self::Library => view.toggle_library(window, cx),
            Self::BranchReview => view.toggle_branch_review(cx),
            Self::Trash => view.open_trash(cx),
            _ => {
                view.settings_open = false;
                let pane = self.pane(view.right);
                view.right = if view.right == pane { RightPane::None } else { pane };
                cx.notify();
            }
        }
    }
}

pub(super) fn section_header(
    id: &'static str,
    label: &'static str,
    open: bool,
    cx: &Context<Workbench>,
) -> Stateful<Div> {
    let theme = cx.theme();
    sidebar_row()
        .id(id)
        .rounded_md()
        .text_xs()
        .text_color(theme.muted_foreground)
        .cursor_pointer()
        .hover(|row| row.bg(theme.accent))
        .child(sidebar_icon(
            (if open {
                Symbol::ChevronDown
            } else {
                Symbol::ChevronRight
            })
            .tinted(theme.muted_foreground)
            .size(px(13.)),
        ))
        .child(label)
}

pub(super) fn action(
    id: impl Into<ElementId>,
    icon: Symbol,
    label: impl Into<SharedString>,
    active: bool,
    cx: &Context<Workbench>,
) -> Stateful<Div> {
    let theme = cx.theme();
    sidebar_row()
        .id(id)
        .min_w_0()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .when(active, |row| row.bg(theme.accent))
        .hover(|row| row.bg(theme.accent))
        .child(sidebar_icon(icon.tinted(theme.muted_foreground)))
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
}

struct WorkspaceDetails {
    title: String,
    rows: [(&'static str, String); 5],
}

fn workspace_details(
    locale: Locale,
    workspace: Option<&WorkspaceInfo>,
    title: &str,
    git: Option<&GitStatus>,
    address: &str,
    status: &str,
    build: Option<&str>,
    client_update: Option<bool>,
) -> WorkspaceDetails {
    let unknown = locale.text("settings-workspace-unknown");
    let path = workspace.map_or(unknown, |workspace| workspace.path.as_str());
    let branch = git.map_or_else(
        || unknown.to_owned(),
        |git| {
            let branch = git.branch.as_deref().unwrap_or("HEAD");
            let changes = locale.text(if git.files.is_empty() {
                "settings-workspace-clean"
            } else {
                "settings-workspace-dirty"
            });
            format!("{branch}{STATUS_SEPARATOR}{changes}")
        },
    );
    let build = build
        .filter(|id| !id.is_empty())
        .map_or_else(|| unknown.to_owned(), |id| id.chars().take(12).collect());
    let client_update = match client_update {
        Some(true) => locale.text("settings-workspace-update-available"),
        Some(false) => locale.text("settings-workspace-update-none"),
        None => unknown,
    };
    let server = if address == "/ws" { unknown } else { address };
    WorkspaceDetails {
        title: title.to_owned(),
        rows: [
            (locale.text("settings-workspace-path"), path.to_owned()),
            (locale.text("settings-workspace-git"), branch),
            (locale.text("settings-connection"), format!("{status}{STATUS_SEPARATOR}{server}")),
            (locale.text("settings-workspace-build"), build),
            (locale.text("settings-workspace-update"), client_update.to_owned()),
        ],
    }
}

impl Workbench {
    fn load_sidebar_preferences(&mut self) {
        let settings_path = self.appearance.settings_path();
        let state_path = settings_path.as_ref().map(|path| path.with_extension("state.toml"));
        if self.sidebar.preferences.path == state_path {
            return;
        }
        self.sidebar.preferences = SidebarPreferences::load(settings_path.as_deref(), state_path);
    }

    fn save_sidebar_preference(
        &mut self,
        write: impl FnOnce(&mut Table) -> anyhow::Result<()>,
    ) {
        if let Some(path) = &self.sidebar.preferences.path {
            if let Err(error) = crate::settings_file::update(path, |settings| {
                write(preference_table(settings, "sidebar")?)?;
                Ok(true)
            }) {
                self.notice = Some(tr!("settings-cannot-save-settings", e = error.to_string()).into());
            }
        }
    }

    pub(super) fn thread_manual_order(&self) -> &[String] {
        let workspace = self.workspaces.active.as_deref().unwrap_or_default();
        self.sidebar.preferences.manual_order.get(workspace).map_or(&[], Vec::as_slice)
    }

    pub(super) fn remember_thread_manual_order(&mut self, order: Vec<String>) {
        let workspace = self.workspaces.active.clone().unwrap_or_default();
        self.sidebar.preferences.manual_order.insert(workspace.clone(), order.clone());
        self.save_sidebar_preference(move |settings| {
            preference_table(settings, "manual_order")?.insert(workspace, Value::try_from(order)?);
            Ok(())
        });
    }

    pub(super) fn thread_group_open(&self, group: fuzukue_proto::ThreadGroup) -> bool {
        let workspace = self.workspaces.active.as_deref().unwrap_or_default();
        self.sidebar.preferences.group_open.get(workspace)
            .and_then(|groups| groups.get(group.key())).copied()
            .unwrap_or(group != fuzukue_proto::ThreadGroup::Archived)
    }

    pub(super) fn set_thread_group_open(&mut self, group: fuzukue_proto::ThreadGroup, open: bool, cx: &mut Context<Self>) {
        if self.thread_group_open(group) == open {
            return;
        }
        let workspace = self.workspaces.active.clone().unwrap_or_default();
        self.sidebar.preferences.group_open.entry(workspace.clone()).or_default().insert(group.key().into(), open);
        self.save_sidebar_preference(move |settings| {
            let groups = preference_table(settings, "group_open")?;
            preference_table(groups, &workspace)?.insert(group.key().into(), Value::Boolean(open));
            Ok(())
        });
        cx.notify();
    }

    pub(super) fn close_sidebar_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let thread = self.sidebar.thread_materials.take().is_some();
        if thread { cx.notify(); }
        self.close_workspace_file_flyout(cx) || thread
    }

    pub(super) fn show_sidebar_settings(&mut self, server: bool, cx: &mut Context<Self>) {
        self.close_sidebar_menu(cx);
        if server {
            self.sidebar.global_previous = None;
            self.sidebar.workspace_collapsed = false;
            self.sidebar.workspace_settings_open = true;
        } else if !self.settings_open || self.sidebar.server_settings {
            self.sidebar.global_previous = Some((
                self.settings_open && self.sidebar.server_settings,
                self.sidebar.mobile_open,
            ));
        }
        self.sidebar.mobile_open = false;
        self.sidebar.server_settings = server;
        self.agent_management.tab = Default::default();
        self.settings_open = true;
        if !server {
            self.refresh_github_report_status(cx);
        }
        if server && self.protocol >= fuzukue_proto::SELF_UPDATE_PROTOCOL {
            let _ = self.out.send(fuzukue_proto::ClientMsg::SelfUpdateStatus);
        }
        cx.notify();
    }

    pub(super) fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings_open && !self.sidebar.server_settings {
            self.close_sidebar_settings(cx);
        } else {
            self.show_sidebar_settings(false, cx);
        }
    }

    pub(super) fn close_sidebar_settings(&mut self, cx: &mut Context<Self>) {
        let (workspace, mobile) = self.sidebar.global_previous.take().unwrap_or_default();
        self.settings_open = workspace;
        self.sidebar.server_settings = workspace;
        self.sidebar.mobile_open = mobile;
        self.trash_error = None;
        self.close_sidebar_menu(cx);
        cx.notify();
    }

    pub(super) fn collection_edit_target(&self) -> Option<&str> {
        let attached = self.threads.iter().find(|thread| thread.id == self.active)
            .map_or(&[][..], |thread| thread.attached.as_slice());
        card_collection_target(
            attached,
            matches!(self.right, RightPane::Overview | RightPane::DeckCards | RightPane::Card)
                .then_some(self.deck.as_str()),
            &self.tabs,
            |deck| self.paper_deck(deck),
        )
    }

    pub(super) fn render_sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.load_sidebar_preferences();
        let thread_ids: HashSet<_> = self.threads.iter().map(|thread| thread.id.as_str()).collect();
        self.sidebar.thread_focus.retain(|id, _| thread_ids.contains(id.as_str()));
        self.sidebar.closed_threads.retain(|id| thread_ids.contains(id.as_str()));
        for thread in &self.threads {
            self.sidebar.thread_focus.entry(thread.id.clone())
                .or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
        let theme = cx.theme().clone();
        let diary_open = !self.sidebar.diary_collapsed;
        let memos = self.protocol >= fuzukue_proto::MEMOS_PROTOCOL;
        let active = self.workspaces.current();
        let mut tree = v_flex().min_w_0().gap_1()
            .child(h_flex().gap_1().pr_1()
                .child(section_header("sidebar-diary", tr!("sidebar-diary"), diary_open, cx)
                    .flex_1()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar.diary_collapsed = !this.sidebar.diary_collapsed;
                        cx.notify();
                    })))
                .child(row_button("sidebar-new-memo", Symbol::Plus, tr!("sidebar-new-memo"))
                    .disabled(!memos)
                    .on_click(cx.listener(|this, _, window, cx| this.compose_memo(window, cx))))
                .child(row_button("sidebar-memo-settings", Symbol::Settings, tr!("menu-memos"))
                    .disabled(!memos)
                    .on_click(cx.listener(|this, _, window, cx| this.show_memos(window, cx)))))
            .children((diary_open && memos).then(|| self.render_sidebar_memos(cx)))
            .child(div().my_2().mx_2().border_t_1().border_color(theme.sidebar_border))
            .when(!self.active_workspace_closed(), |tree| tree.child(self.workspace_tree_row(active, true, cx)));
        if !self.active_workspace_closed() && !self.sidebar.workspace_collapsed {
            let children = v_flex().relative().min_w_0().ml_4().pl_1()
                .child(tree_trunk(cx))
                .children(self.sidebar.git_open.then(|| self.render_workspace_tool(false, cx)))
                .children(self.sidebar.workspace_settings_open.then(|| self.render_workspace_tool(true, cx)))
                .when(self.protocol >= 4, |list| list.child(self.render_threads(cx)))
                .child(self.render_material_tabs("", cx))
                .child(self.render_open_workspace_folders(cx));
            tree = tree.child(children);
        }
        for workspace in self.workspaces.entries.iter().filter(|entry| {
            Some(&entry.id) != self.workspaces.active.as_ref() && !self.workspaces.closed.contains(&entry.id)
        }) {
            tree = tree.child(div().mt_2().child(self.workspace_tree_row(Some(workspace), false, cx)));
        }
        tree = tree.children(self.workspace_navigation_error().map(|error| {
            div().px_2().text_xs().text_color(theme.danger).child(error)
        }));
        v_flex()
            .id("workspace-sidebar")
            .size_full()
            .min_w_0()
            .bg(theme.sidebar)
            .p_2()
            .child(div().id("workspace-navigation").flex_1().min_h_0().w_full().overflow_y_scrollbar()
                .child(tree))
    }

    fn workspace_tree_row(&self, workspace: Option<&WorkspaceInfo>, active: bool, cx: &Context<Self>) -> Div {
        let id = workspace.map(|entry| entry.id.clone());
        let title = workspace.map(|entry| entry.title.as_str())
            .or(self.workspace_title.as_deref()).unwrap_or(tr!("sidebar-server-connection"));
        let select = id.clone();
        let settings = id.clone();
        let close = id.clone();
        let open = active && !self.sidebar.workspace_collapsed;
        let details = workspace.map(|workspace| {
            let status = if workspace.running { Some(tr!("workspace-running")) }
                else if workspace.last_opened.is_none() { Some(tr!("workspace-new")) }
                else { None };
            [Some(workspace.path.as_str()), status].into_iter().flatten().collect::<Vec<_>>().join("\n")
        });
        h_flex().min_w_0().pr_1().gap_1()
            .child(h_flex().id(if active { "workspace-account".to_owned() } else {
                format!("workspace-{}", id.as_deref().unwrap_or_default())
            }).flex_1().min_w_0().h_8().px_2().gap_1().rounded_sm().cursor_pointer()
                .hover(|row| row.bg(cx.theme().accent))
                .when_some(details, |row, details| row.tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(details.clone()).build(window, cx)
                }))
                .child(tree_disclosure(open, cx))
                .child(div().min_w_0().truncate().text_sm().font_semibold().child(title.to_owned()))
                .when_some(workspace.and_then(crate::workspaces::workspace_path_hint), |row, hint| {
                    row.aria_description(hint.to_owned())
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if active {
                        this.sidebar.workspace_collapsed = !this.sidebar.workspace_collapsed;
                        this.close_sidebar_menu(cx);
                        cx.notify();
                    } else if let Some(id) = &select {
                        this.switch_workspace(id.clone(), cx);
                    }
                })))
            .children((self.protocol >= 4).then(|| {
                self.workspace_new_thread_button(if active { None } else { id.as_deref() }, cx)
            }))
            .child(row_button(if active { "workspace-settings".into() } else {
                format!("workspace-settings-{}", id.as_deref().unwrap_or_default())
            }, Symbol::Settings, tr!("settings-workspace-details"))
                .disabled(self.workspaces.pending)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run_workspace_row_action(settings.clone(), crate::workspaces::RowAction::Settings, window, cx);
                })))
            .children(self.file_browser_supported().then(|| self.workspace_folder_button(id, active, cx)))
            .children(close.is_some().then(|| row_button(if active { "workspace-close".into() } else {
                format!("workspace-close-{}", close.as_deref().unwrap_or_default())
            }, Symbol::X, tr!("sidebar-close-workspace"))
                .disabled(self.workspaces.pending)
                .on_click(cx.listener(move |this, _, _, cx| this.close_workspace_row(close.clone(), cx)))))
    }

    fn render_workspace_tool(&self, settings: bool, cx: &Context<Self>) -> Div {
        let (id, title, icon, selected) = if settings {
            ("workspace-settings-item", tr!("settings-title"), Symbol::Settings, self.settings_open && self.sidebar.server_settings)
        } else {
            ("workspace-git-item", "Git", Symbol::GitBranch, !self.settings_open && self.right == RightPane::WorkspaceGit)
        };
        let view = cx.weak_entity();
        let branch = (!settings).then(|| self.thread_info.git.branch_indicator()).flatten();
        h_flex().relative().min_w_0().pr_1().rounded_sm().when(selected, |row| row.bg(cx.theme().accent))
            .child(tree_branch(cx))
            .child(action(id, icon, title, selected, cx).flex_1().pr_0()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if settings { this.show_sidebar_settings(true, cx); }
                    else { this.open_workspace_git(cx); }
                })))
            .child(row_button(format!("{id}-menu"), Symbol::Ellipsis, tr!("threads-thread-actions"))
                .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                    if !settings {
                        if let Some(branch) = &branch { menu = menu.label(branch.clone()).separator(); }
                        menu = menu.item(crate::menu_bar::item(&view, "workspace-git-refresh",
                            tr!("sidebar-refresh"), None, |this, _, _| this.refresh_workspace_git()));
                    }
                    menu.item(crate::menu_bar::item(&view, "workspace-tool-close", tr!("editor-close-tab"),
                        None, move |this, _, cx| this.close_workspace_tool(settings, cx)))
                }))
            .child(row_button(format!("{id}-close"), Symbol::X, tr!("editor-close-tab"))
                .on_click(cx.listener(move |this, _, _, cx| this.close_workspace_tool(settings, cx))))
    }

    fn close_workspace_tool(&mut self, settings: bool, cx: &mut Context<Self>) {
        if settings {
            self.sidebar.workspace_settings_open = false;
            if let Some((workspace, _)) = &mut self.sidebar.global_previous {
                *workspace = false;
            }
            if self.sidebar.server_settings {
                self.settings_open = false;
            }
        } else {
            self.sidebar.git_open = false;
            if self.right == RightPane::WorkspaceGit {
                self.close_right_pane(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn reset_workspace_tree(&mut self) {
        self.sidebar.workspace_collapsed = false;
        self.sidebar.closed_threads.clear();
        self.sidebar.hidden_threads.clear();
        self.sidebar.thread_materials = None;
        self.sidebar.memo_hits.clear();
        self.sidebar.closed_memos.clear();
        self.sidebar.git_open = false;
        self.sidebar.workspace_settings_open = false;
        self.sidebar.global_previous = None;
    }

    pub(super) fn render_workspace_details(&self, cx: &Context<Self>) -> impl IntoElement {
        let workspace = self.workspaces.current();
        let title = workspace.map(|entry| entry.title.as_str())
            .or(self.workspace_title.as_deref()).unwrap_or(tr!("sidebar-server-connection"));
        let status = match self.status {
            super::ConnectionStatus::Connected => tr!("sidebar-connected"),
            super::ConnectionStatus::ServerSwap => tr!("self-update-notice"),
            super::ConnectionStatus::Reconnecting(_) => tr!("sidebar-reconnecting"),
            super::ConnectionStatus::Switching => tr!("settings-switching-connection"),
            _ => tr!("sidebar-waiting-for-a-connection"),
        };
        let details = workspace_details(
            crate::i18n::current(), workspace, title, self.thread_info.git.status.as_ref(),
            &self.http.url(), status,
            self.self_update.status.as_ref().map(|status| status.build_id.as_str()),
            (matches!(self.status, super::ConnectionStatus::Connected)
                && self.protocol >= fuzukue_proto::DISTRIBUTION_PROTOCOL
                && crate::updater::platform().is_some())
                .then_some(self.distribution.manifest.is_some()),
        );
        v_flex().id("workspace-account-menu").gap_2()
            .child(div().text_sm().font_semibold().child(details.title))
            .child(h_flex().items_start().gap_3().flex_wrap().children(details.rows.map(|(label, value)| {
                v_flex().min_w_0().max_w(px(300.)).text_sm()
                    .child(div().text_color(cx.theme().muted_foreground).child(label))
                    .child(crate::chat::chat_activity::status_row(&value, cx.theme().foreground))
            })))
    }

    pub(super) fn render_inbox(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let rows: Vec<_> = self
            .threads
            .iter()
            .filter_map(|thread| self.chats.get(&thread.id).map(|chat| (thread, chat)))
            .flat_map(|(thread, chat)| chat.inbox_files().map(move |path| (thread, path)))
            .enumerate()
            .map(|(index, (thread, path))| {
                let session = thread.id.clone();
                action(
                    ("inbox-file", index),
                    Symbol::FileText,
                    path.rsplit('/').next().unwrap_or(path).to_owned(),
                    false,
                    cx,
                )
                .child(
                    div()
                        .max_w(px(140.))
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(crate::thread_title(thread).to_owned()),
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.select_thread(session.clone(), cx)),
                )
            })
            .collect();
        v_flex()
            .size_full()
            .min_w_0()
            .child(
                self.pane_heading(div().font_bold().child(tr!("inbox-title")), cx)
                    .px(crate::pane_resize::PANE_INSET)
                    .py_3()
                    .border_b_1()
                    .border_color(theme.sidebar_border),
            )
            .child(
                div()
                    .id("inbox-files")
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .overflow_y_scrollbar()
                    .children(self.render_workspace_request_inbox(cx))
                    .children(rows.is_empty().then(|| {
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(tr!("sidebar-no-attachments"))
                    }))
                    .children(rows),
            )
    }
}

#[cfg(test)]
mod workspace_details_tests {
    use super::*;
    use fuzukue_proto::GitFile;
    use gpui_kit::{AlignItems, JustifyContent};

    #[test]
    fn sidebar_rows_align_icons_and_labels_to_shared_columns() {
        let mut row = sidebar_row();
        let row = row.style();
        let mut icon = sidebar_icon(div());
        let icon = icon.style();
        assert_eq!(row.padding.left, Some(SIDEBAR_ROW_INSET.into()));
        assert_eq!(row.gap.width, Some(SIDEBAR_ICON_GAP.into()));
        assert_eq!(row.min_size.height, Some(SIDEBAR_ROW_MIN_HEIGHT.into()));
        assert_eq!(row.align_items, Some(AlignItems::Center));
        assert_eq!(icon.size.width, Some(SIDEBAR_ICON_SIZE.into()));
        assert_eq!(icon.size.height, Some(SIDEBAR_ICON_SIZE.into()));
        assert_eq!(icon.justify_content, Some(JustifyContent::Center));
        assert_eq!(icon.flex_shrink, Some(0.));
    }

    #[test]
    fn sidebar_preferences_keep_disclosure_order_and_group_state_by_workspace() {
        let mut settings: Table = toml::from_str(
            "future = true\n[sidebar]\nfuture = 4\n[sidebar.manual_order]\nother = ['x']\n[sidebar.group_open.other]\narchived = true\n",
        ).unwrap();
        let read = |settings: &Table| -> SidebarPreferences {
            settings["sidebar"].clone().try_into().unwrap()
        };
        let sidebar = preference_table(&mut settings, "sidebar").unwrap();
        preference_table(sidebar, "manual_order").unwrap()
            .insert("lab".into(), Value::try_from(vec!["b", "a"]).unwrap());
        let groups = preference_table(sidebar, "group_open").unwrap();
        preference_table(groups, "lab").unwrap().insert("current".into(), Value::Boolean(false));
        let preferences = read(&settings);
        assert_eq!(preferences.manual_order["lab"], ["b", "a"]);
        assert_eq!(preferences.manual_order["other"], ["x"]);
        assert_eq!(preferences.group_open["lab"].get("current"), Some(&false));
        assert_eq!(preferences.group_open["other"].get("archived"), Some(&true));
        assert_eq!(settings["future"].as_bool(), Some(true));
        assert_eq!(settings["sidebar"]["future"].as_integer(), Some(4));
    }

    #[test]
    fn sidebar_reads_legacy_order_and_prefers_the_state_file() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let settings = dir.path().join("settings.toml");
        let state = settings.with_extension("state.toml");
        std::fs::write(&settings, "[sidebar]\nmore_open = true\n[sidebar.manual_order]\na = ['x']\nb = ['y']\n")?;
        std::fs::write(&state, "[sidebar.manual_order]\na = ['z']\n[sidebar.group_open.a]\ncurrent = false\n")?;
        let preferences = SidebarPreferences::load(Some(&settings), Some(state));
        assert_eq!(preferences.manual_order["a"], ["z"]);
        assert_eq!(preferences.manual_order["b"], ["y"]);
        assert_eq!(preferences.group_open["a"]["current"], false);
        Ok(())
    }

    #[test]
    fn card_collection_action_uses_attached_or_open_collections() {
        let tabs: Vec<TabView> = serde_json::from_value(serde_json::json!([
            {"id":"cards","title":"Cards","kind":"research","deck":"cards","summary":"","status":"","next":"",
             "papers":[],"notes":[],"lean":[],"related":[]},
            {"id":"paper","title":"Paper","kind":"paper","deck":"paper","summary":"","status":"","next":"",
             "papers":[],"notes":[],"lean":[],"related":[]}
        ])).unwrap();
        let is_paper = |deck: &str| deck == "paper";
        assert_eq!(card_collection_target(&[], None, &tabs, is_paper), None);
        assert_eq!(card_collection_target(&["paper".into()], Some("paper"), &tabs, is_paper), None);
        assert_eq!(card_collection_target(&["cards".into()], None, &tabs, is_paper), Some("cards"));
        assert_eq!(card_collection_target(&[], Some("cards"), &tabs, is_paper), Some("cards"));
    }

    #[test]
    fn workspace_details_show_current_workspace_and_dirty_git() {
        let workspace = WorkspaceInfo {
            id: "project".into(),
            path: "/srv/lab".into(),
            title: "研究室".into(),
            last_opened: None,
            running: false,
        };
        let git = GitStatus {
            branch: Some("main".into()),
            upstream: None,
            ahead: 0,
            behind: 0,
            files: vec![GitFile { status: " M".into(), path: "paper.tex".into(), old_path: None }],
            read_only: false,
        };
        let details = workspace_details(
            Locale::JAPANESE,
            Some(&workspace),
            &workspace.title,
            Some(&git),
            "ws://server:7878/ws",
            "接続済み",
            Some("0123456789abcdef"),
            Some(true),
        );
        assert_eq!(details.title, "研究室");
        assert_eq!(
            details.rows,
            [
                ("パス", "/srv/lab".into()),
                ("Git ブランチ", format!("main{STATUS_SEPARATOR}変更あり")),
                ("接続先", format!("接続済み{STATUS_SEPARATOR}ws://server:7878/ws")),
                ("サーバービルド ID", "0123456789ab".into()),
                ("クライアントの更新", "更新あり".into()),
            ]
        );
    }

    #[test]
    fn workspace_details_distinguish_clean_detached_head_and_unknown_data() {
        let english = Locale::supported("en").unwrap();
        let git = GitStatus {
            branch: None,
            upstream: None,
            ahead: 0,
            behind: 0,
            files: Vec::new(),
            read_only: false,
        };
        let details = workspace_details(
            english, None, "Server connection", Some(&git), "/ws", "Reconnecting…", Some(""), None,
        );
        assert_eq!(details.title, "Server connection");
        assert_eq!(
            details.rows,
            [
                ("Path", "Unknown".into()),
                ("Git branch", format!("HEAD{STATUS_SEPARATOR}No local changes")),
                ("Connection", format!("Reconnecting…{STATUS_SEPARATOR}Unknown")),
                ("Server build ID", "Unknown".into()),
                ("Client update", "Unknown".into()),
            ]
        );
        let details = workspace_details(
            english, None, "Server connection", None, "ws://localhost:7878/ws", "Connected",
            Some("dev"), Some(false),
        );
        assert_eq!(details.rows[1].1, "Unknown");
        assert_eq!(details.rows[3].1, "dev");
        assert_eq!(details.rows[4].1, "No update notice");
    }
}
