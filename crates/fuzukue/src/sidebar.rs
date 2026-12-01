use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    time::SystemTime,
};

use fuzukue_i18n::{Locale, STATUS_SEPARATOR};
use fuzukue_proto::{GitStatus, TabView, WorkspaceInfo};
use gpui_kit::base::{Disableable as _, ElementExt as _, StyledExt as _, TooltipOverlay, TooltipRequest};
use gpui_kit::component::{
    button::{Button, ButtonCustomVariant, ButtonVariants as _},
    h_flex,
    menu::DropdownMenu as _,
    scroll::ScrollableElement as _,
    v_flex, ActiveTheme as _, Sizable as _,
};
use gpui_kit::{
    canvas, div, point, prelude::*, px, Anchor, Bounds, Context, Div, ElementId,
    Entity, FocusHandle, PathBuilder, Pixels, SharedString, Stateful, WeakEntity, Window,
};
use toml::{Table, Value};

use crate::{icons::Symbol, threads::ThreadDragPreview, wire_deck, RightPane, Workbench};

pub(super) const SIDEBAR_ROW_INSET: Pixels = px(12.);
pub(super) const SIDEBAR_ICON_GAP: Pixels = px(8.);
const SIDEBAR_ICON_SIZE: Pixels = px(16.);
pub(super) const TREE_ROW_HEIGHT: Pixels = px(32.);
// The guide runs from the center of the parent's disclosure target.
pub(super) const TREE_CHILD_INDENT: Pixels = px(20.);
pub(super) const TREE_LEADING_WIDTH: Pixels = px(32.);
pub(super) const TREE_NAME_GAP: Pixels = px(4.);

// Each row owns half the inter-row space at both edges.
pub(super) const TREE_ROW_PADDING: Pixels = px(3.);
pub(super) const TREE_ROW_PITCH: Pixels = px(38.);
const SIDEBAR_SCROLLBAR_GUTTER: Pixels = px(16.);

// Keep the first text line centered in the single-line pitch as rows grow.
pub(super) fn tree_text_padding(window: &Window) -> Pixels {
    ((TREE_ROW_PITCH - tree_line_height(window)) / 2.).max(px(0.))
}

fn tree_line_height(window: &Window) -> Pixels {
    let rem = window.rem_size();
    crate::appearance::UI_LINE_HEIGHT.to_pixels((rem * 0.875).into(), rem).round()
}

pub(super) fn tree_first_line() -> Div {
    h_flex().h(TREE_ROW_PITCH).self_start().flex_none()
}

pub(super) fn sidebar_row() -> Div {
    h_flex()
        .px(SIDEBAR_ROW_INSET)
        .gap(SIDEBAR_ICON_GAP)
        .min_h(TREE_ROW_HEIGHT)
}

pub(super) fn row_button(id: impl Into<ElementId>, icon: Symbol, label: &'static str) -> Button {
    Button::new(id).ghost().xsmall().compact().icon(icon.icon())
        .size(TREE_ROW_HEIGHT).flex_none()
        .tooltip(label).accessibility_label(label)
}

pub(super) fn tree_row_button(
    id: impl Into<ElementId>, icon: Symbol, label: &'static str, cx: &Context<Workbench>,
) -> Button {
    let theme = cx.theme();
    let hover = theme.sidebar_foreground.opacity(0.10);
    let bounds = Rc::new(Cell::new(Bounds::default()));
    let prepaint = bounds.clone();
    let id = id.into();
    let trigger = id.clone();
    let prepaint_trigger = trigger.clone();
    let prepaint_view = cx.weak_entity();
    let view = cx.weak_entity();
    // Use the standard tooltip timing and positioning without the component's
    // width animation, which clips the new label on a rapid same-row switch.
    Button::new(id).ghost().xsmall().compact().icon(icon.icon())
        .size(TREE_ROW_HEIGHT).flex_none().self_center().relative().accessibility_label(label)
        .on_prepaint(move |rect, _, cx| {
            prepaint.set(rect);
            if let Some(view) = prepaint_view.upgrade() {
                let sidebar = &view.read(cx).sidebar;
                if sidebar.row_tooltip_owner.as_ref().is_some_and(|(owner, anchor)| {
                    owner == &prepaint_trigger && *anchor == rect
                }) {
                    sidebar.row_tooltip_seen.set(true);
                }
            }
        })
        .on_hover(move |hover, window, cx| {
            let _ = view.update(cx, |this, cx| {
                if *hover {
                    if this.sidebar_popup_open() { return; }
                    this.sidebar.row_tooltip_owner = Some((trigger.clone(), bounds.get()));
                } else if this.sidebar.row_tooltip_owner.as_ref().is_some_and(|(owner, _)| owner == &trigger) {
                    this.sidebar.row_tooltip_owner = None;
                } else {
                    return;
                }
                let overlay = this.sidebar.row_tooltip.get_or_insert_with(|| cx.new(|_| TooltipOverlay::new()));
                overlay.update(cx, |overlay, cx| {
                    if *hover {
                        let request = TooltipRequest::new(bounds.get(), move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(label).build(window, cx)
                        });
                        overlay.request_show(request, window, cx);
                    } else {
                        overlay.request_hide(window, cx);
                    }
                });
                cx.notify();
            });
        })
        .custom(ButtonCustomVariant::new(cx)
            .color(gpui_kit::transparent_black()).foreground(theme.sidebar_foreground)
            .hover(hover).active(hover))
}

const TREE_ELBOW_END: Pixels = px(7.);

pub(super) fn tree_selection(nested: bool, color: gpui_kit::Hsla) -> Stateful<Div> {
    div().id("tree-selected-background").absolute().right_0().top_0().bottom_0()
        .left(if nested { TREE_ELBOW_END } else { px(0.) }).rounded_md().bg(color)
}

#[derive(Clone, Default)]
pub(super) struct TreeGuide {
    branches: Rc<RefCell<Vec<Pixels>>>,
    start: Rc<Cell<Option<Pixels>>>,
}

impl TreeGuide {
    pub(super) fn disclosure(&self, open: bool, cx: &Context<Workbench>) -> Div {
        tree_first_line().w(TREE_ROW_HEIGHT).justify_center()
            .relative()
            .mr(TREE_LEADING_WIDTH - TREE_ROW_HEIGHT)
            .pl(SIDEBAR_ROW_INSET * 2. - SIDEBAR_ICON_SIZE)
            .child(tree_disclosure(open, cx))
            .when(open, |slot| {
                let start = self.start.clone();
                slot.on_prepaint(move |bounds, _, _| {
                    start.set(Some(bounds.center().y + SIDEBAR_ICON_SIZE / 2. + px(1.)));
                })
            })
    }

    pub(super) fn branch(&self) -> Stateful<Div> {
        let branches = self.branches.clone();
        div().id("tree-branch").absolute().left_0().top_0().size(px(1.))
            .on_prepaint(move |bounds, _, _| {
                // Add the first-line offset after layout so it stays fractional
                // at display scales where half a row is between device pixels.
                branches.borrow_mut().push(bounds.top() + TREE_ROW_PITCH / 2.);
            })
    }

    pub(super) fn children(&self, nested: bool, cx: &Context<Workbench>) -> Div {
        let theme = cx.theme();
        // Use the sidebar as the compositing surface for every guide, including
        // the part that passes over the parent row's selection or hover color.
        let color = theme.sidebar.blend(theme.sidebar_border.opacity(0.55));
        v_flex().relative().min_w_0().when(nested, |list| {
            let clear = self.clone();
            let guide = self.clone();
            list.ml(TREE_CHILD_INDENT).child(canvas(
                move |_, _, _| clear.branches.borrow_mut().clear(),
                move |bounds, _, window, _| {
                    // Each row's first line registers its branch during prepaint.
                    // An expanded last row can extend below that branch.
                    let rows = guide.branches.borrow();
                    let (Some(start), Some((&last, middle))) = (guide.start.get(), rows.split_last()) else {
                        return;
                    };
                    let spine_right = bounds.left();
                    let spine_left = spine_right - px(1.);
                    let elbow_end = spine_right + TREE_ELBOW_END;
                    let bend_x = spine_right + px(3.);
                    let bend_y = last - px(3.);
                    let last_bottom = last + px(1.);

                    // Trace the outer edge down into the last elbow, then walk
                    // back up the inner edge and around each earlier branch.
                    let mut outline = PathBuilder::fill();
                    outline.move_to(point(spine_left, start));
                    outline.line_to(point(spine_left, bend_y));
                    outline.curve_to(point(bend_x, last_bottom), point(spine_left, last_bottom));
                    outline.line_to(point(elbow_end, last_bottom));
                    outline.line_to(point(elbow_end, last));
                    outline.line_to(point(bend_x, last));
                    outline.curve_to(point(spine_right, bend_y), point(spine_right, last));

                    for &y in middle.iter().rev() {
                        outline.line_to(point(spine_right, y + px(1.)));
                        outline.line_to(point(elbow_end, y + px(1.)));
                        outline.line_to(point(elbow_end, y));
                        outline.line_to(point(spine_right, y));
                    }
                    outline.line_to(point(spine_right, start));
                    outline.close();
                    if let Ok(path) = outline.build() {
                        window.paint_path(path, color);
                    }
                },
            ).absolute().left_0().top_0().bottom_0().w(TREE_ELBOW_END))
        })
    }
}

fn tree_disclosure(open: bool, cx: &Context<Workbench>) -> Div {
    h_flex().size(SIDEBAR_ICON_SIZE).flex_none().justify_center()
        .child((if open { Symbol::ChevronDown } else { Symbol::ChevronRight })
            .tinted(cx.theme().muted_foreground).size(SIDEBAR_ICON_SIZE))
}

pub(super) fn sidebar_icon(icon: impl IntoElement) -> Div {
    h_flex().size(SIDEBAR_ICON_SIZE).flex_none().justify_center().child(icon)
}

#[derive(Default)]
pub(super) struct WorkspaceItems {
    pub closed_threads: HashSet<String>,
    destinations: HashSet<ViewDestination>,
    settings_open: bool,
}

pub(super) type ThreadRowKey = (Option<String>, String);

#[derive(Default)]
pub(super) struct Sidebar {
    pub server_settings: bool,
    pub(super) workspace_collapsed: bool,
    pub(super) diary_collapsed: bool,
    pub(super) diary_show_more: bool,
    pub(super) closed_threads: HashSet<String>,
    pub(super) memo_hits: Vec<fuzukue_proto::LibraryHit>,
    pub(super) destinations: HashSet<ViewDestination>,
    workspace_settings_open: bool,
    global_previous: Option<(bool, bool)>,
    pub(super) mobile_open: bool,
    preferences: SidebarPreferences,
    server_rows: BTreeMap<String, fuzukue_proto::SidebarRows>,
    default_workspace: Option<String>,
    importing_rows: HashSet<String>,
    checked_row_imports: HashSet<String>,
    pub(super) pending_attention: HashMap<String, BTreeMap<String, BTreeMap<String, i64>>>,
    pub(super) hovered_thread: Option<ThreadRowKey>,
    pub(super) thread_menu_owner: Option<ThreadRowKey>,
    pub(super) hovered_tree_row: Option<String>,
    pub(super) row_tooltip: Option<Entity<TooltipOverlay>>,
    pub(super) row_tooltip_owner: Option<(ElementId, Bounds<Pixels>)>,
    pub(super) row_tooltip_seen: Rc<Cell<bool>>,
    tree_menu_owner: Option<String>,
    pub(super) thread_focus: HashMap<ThreadRowKey, FocusHandle>,
    pub(super) thread_drag: Option<WeakEntity<ThreadDragPreview>>,
}

#[derive(Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct ClosedRows {
    threads: BTreeSet<String>,
    memos: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    thread_closes: BTreeMap<String, ThreadClose>,
}

impl ClosedRows {
    fn reopen_thread(&mut self, id: &str) -> bool {
        self.thread_closes.remove(id);
        self.threads.remove(id)
    }

    fn is_empty(&self) -> bool {
        self.threads.is_empty() && self.memos.is_empty()
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
struct ThreadClose {
    at: i64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pending: BTreeMap<String, i64>,
}

impl ThreadClose {
    fn precedes(&self, key: &str, since: i64) -> bool {
        since > self.at && self.pending.get(key) != Some(&since)
    }
}

fn state_file_version(path: &Path) -> Option<(SystemTime, u64)> {
    let metadata = path.metadata().ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct SidebarPreferences {
    manual_order: HashMap<String, Vec<String>>,
    group_open: HashMap<String, HashMap<String, bool>>,
    workspace_open: HashMap<String, bool>,
    closed_rows: HashMap<String, HashMap<String, ClosedRows>>,
    imported_rows: HashMap<String, BTreeSet<String>>,
    #[serde(skip)]
    path: Option<PathBuf>,
    #[serde(skip)]
    state_version: Option<(SystemTime, u64)>,
}

impl SidebarPreferences {
    fn load(settings_path: Option<&std::path::Path>, state_path: Option<PathBuf>) -> Self {
        // Older clients stored sidebar preferences together with appearance settings.
        let mut preferences = settings_path.and_then(Self::read).unwrap_or_default();
        preferences.state_version = state_path.as_deref().and_then(state_file_version);
        if let Some(state) = state_path.as_deref().and_then(Self::read) {
            preferences.manual_order.extend(state.manual_order);
            preferences.group_open.extend(state.group_open);
            preferences.workspace_open.extend(state.workspace_open);
            preferences.closed_rows = state.closed_rows;
            preferences.imported_rows = state.imported_rows;
        }
        preferences.path = state_path;
        preferences
    }

    fn read(path: &Path) -> Option<Self> {
        let settings = crate::settings_file::read(path).ok()?;
        settings.get("sidebar").cloned().map(Value::try_into).transpose().ok()
            .map(Option::unwrap_or_default)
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

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum ViewDestination {
    Git,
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

    pub(super) const WORKSPACE_MENU: [Self; 7] = [
        Self::Git, Self::Inbox, Self::Library, Self::Overview, Self::ResearchIssues,
        Self::BranchReview, Self::Trash,
    ];

    pub(super) fn listed(self, protocol: u32) -> bool {
        self != Self::Git || self.available(protocol)
    }

    pub(super) fn available(self, protocol: u32) -> bool {
        protocol >= self.item().3
    }

    pub(super) fn item(self) -> (&'static str, &'static str, Symbol, u32) {
        match self {
            Self::Git => ("more-workspace-git", "Git", Symbol::GitBranch, 12),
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
            Self::Git => RightPane::WorkspaceGit,
            Self::Library => RightPane::Library,
            Self::Overview => RightPane::Overview,
            Self::Inbox => RightPane::Inbox,
            Self::ResearchIssues if matches!(current, RightPane::ResearchIssue(_)) => current,
            Self::ResearchIssues => RightPane::ResearchIssues,
            Self::BranchReview => RightPane::BranchReview,
            Self::Trash => RightPane::Trash,
        }
    }

    pub(super) fn open(self, view: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>) {
        if !self.available(view.protocol) {
            return;
        }
        if self == Self::Git {
            view.open_workspace_git(cx);
            return;
        }
        view.sidebar.destinations.insert(self);
        view.expand_focused_workspace();
        view.sidebar.mobile_open = false;
        if self.selected(view) {
            cx.notify();
            return;
        }
        view.settings_open = false;
        match self {
            Self::Library => view.open_library(window, cx),
            Self::BranchReview => view.open_branch_review(cx),
            Self::Trash => view.open_trash(cx),
            _ => {
                view.material_navigation_changed();
                view.right = self.pane(view.right);
                cx.notify();
            }
        }
    }

    fn selected(self, view: &Workbench) -> bool {
        !view.settings_open && self.pane(view.right) == view.right
    }

    pub(super) fn run(self, view: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>) {
        view.sidebar.mobile_open = false;
        match self {
            Self::Git => view.open_workspace_git(cx),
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkspaceTool {
    View(ViewDestination),
    Settings,
}

pub(super) fn section_header(
    id: &'static str,
    label: &'static str,
    open: bool,
    guide: &TreeGuide,
    cx: &Context<Workbench>,
) -> Stateful<Div> {
    let theme = cx.theme();
    h_flex().min_h(TREE_ROW_PITCH).gap(TREE_NAME_GAP)
        .id(id)
        .rounded_md()
        .text_xs()
        .text_color(theme.muted_foreground)
        .cursor_pointer()
        .child(guide.disclosure(open, cx).id(format!("{id}-disclosure")))
        .child(div().id(format!("{id}-name")).child(label))
}

pub(super) fn action(
    id: impl Into<ElementId>,
    icon: Symbol,
    label: impl Into<SharedString>,
    active: bool,
    window: Option<&Window>,
    cx: &Context<Workbench>,
) -> Stateful<Div> {
    let theme = cx.theme();
    let id = id.into();
    let element_name = match &id {
        ElementId::Name(name) => name.to_string(),
        _ => format!("{id:?}"),
    };
    sidebar_row()
        .id(id)
        .min_w_0()
        .min_h(TREE_ROW_PITCH)
        .rounded_md()
        .text_sm().line_height(crate::appearance::UI_LINE_HEIGHT)
        .cursor_pointer()
        .when_some(window, |row, _| row.items_start())
        .when(active, |row| row.bg(theme.muted))
        .child(tree_first_line().child(
            sidebar_icon(icon.tinted(theme.muted_foreground)).id(format!("{element_name}-glyph")),
        ))
        .child(div().id(format!("{element_name}-name")).flex_1().min_w_0()
            .when_some(window, |name, window| name.py(tree_text_padding(window)))
            .when(active, |name| name.whitespace_normal())
            .when(!active, |name| name.truncate()).child(label.into()))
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
    pub(super) fn load_sidebar_preferences(&mut self) {
        let settings_path = self.appearance.settings_path();
        let state_path = settings_path.as_ref().map(|path| path.with_extension("state.toml"));
        let preferences = &mut self.sidebar.preferences;
        if preferences.path != state_path {
            *preferences = SidebarPreferences::load(settings_path.as_deref(), state_path);
        } else if let Some(path) = state_path.as_deref() {
            let version = state_file_version(path);
            if version != preferences.state_version {
                if let Some(state) = SidebarPreferences::read(path) {
                    preferences.closed_rows = state.closed_rows;
                    preferences.imported_rows = state.imported_rows;
                }
                preferences.state_version = version;
            }
        }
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

    pub(super) fn syncs_sidebar_rows(&self) -> bool {
        self.protocol >= fuzukue_proto::SIDEBAR_ROWS_PROTOCOL && self.sidebar.default_workspace.is_some()
    }

    pub(super) fn reset_server_sidebar_rows(&mut self) {
        self.sidebar.server_rows.clear();
        self.sidebar.default_workspace = None;
        self.sidebar.importing_rows.clear();
        self.sidebar.checked_row_imports.clear();
        self.sidebar.pending_attention.clear();
    }

    pub(super) fn receive_server_sidebar_rows(
        &mut self, default_workspace: String, rows: BTreeMap<String, fuzukue_proto::SidebarRows>,
        cx: &mut Context<Self>,
    ) {
        let previous = std::mem::replace(&mut self.sidebar.server_rows, rows);
        self.sidebar.default_workspace = Some(default_workspace);
        if self.sidebar.server_rows.iter().any(|(id, rows)| {
            !rows.materials.is_empty() && previous.get(id).is_none_or(|old| rows.materials != old.materials)
        }) {
            self.apply_server_material_rows(cx);
        }
    }

    pub(super) fn server_sidebar_rows(&self, workspace: Option<&str>) -> Option<&fuzukue_proto::SidebarRows> {
        self.sidebar.server_rows.get(workspace.or(self.workspaces.active.as_deref())?)
    }

    pub(super) fn server_material_rows(&self, workspace: Option<&str>) -> Option<&BTreeMap<String, bool>> {
        self.server_sidebar_rows(workspace).map(|rows| &rows.materials)
    }

    pub(super) fn set_server_sidebar_rows(&self, workspace: Option<&str>, rows: Vec<fuzukue_proto::SidebarRow>, closed: bool) {
        if self.syncs_sidebar_rows() && !rows.is_empty() {
            if let Some(id) = workspace.or(self.workspaces.active.as_deref()) {
                let _ = self.out.send(fuzukue_proto::ClientMsg::SetSidebarRows { id: id.into(), rows, closed });
            }
        }
    }

    fn migrate_sidebar_rows(&mut self) {
        use fuzukue_proto::{ClientMsg, SidebarRow, SidebarRowImport};
        let Some(default) = self.sidebar.default_workspace.clone().filter(|_| self.syncs_sidebar_rows()) else { return };
        self.load_sidebar_preferences();
        if self.sidebar.preferences.path.is_none() {
            return;
        }
        let server = self.http.server_endpoint().to_owned();
        let workspaces: BTreeSet<_> = self.workspaces.entries.iter().map(|entry| entry.id.clone())
            .chain(self.workspaces.active.clone())
            .chain([default.clone(), fuzukue_proto::DIARY_WORKSPACE.into()]).collect();
        for id in workspaces {
            if self.sidebar.checked_row_imports.contains(&id)
                || self.sidebar.importing_rows.contains(&id)
                || self.sidebar.preferences.imported_rows.get(&server).is_some_and(|imported| imported.contains(&id))
            {
                continue;
            }
            let mut rows = Vec::new();
            for legacy in self.closed_rows(Some(&id)).into_iter()
                .chain((id == default).then(|| self.closed_rows(Some(""))).flatten())
            {
                rows.extend(legacy.threads.iter().map(|key| {
                    let close = legacy.thread_closes.get(key);
                    SidebarRowImport {
                        row: SidebarRow::Thread(key.clone()),
                        closed_at: close.map(|close| close.at),
                        pending: close.map(|close| close.pending.clone()).unwrap_or_default(),
                    }
                }));
                rows.extend(legacy.memos.iter().map(|key| SidebarRowImport {
                    row: SidebarRow::Memo(key.clone()), closed_at: None, pending: BTreeMap::new(),
                }));
            }
            rows.extend(self.load_background_materials(&id).legacy_closed_materials().map(|key| SidebarRowImport {
                row: SidebarRow::Material(key), closed_at: None, pending: BTreeMap::new(),
            }));
            if rows.is_empty() {
                self.sidebar.checked_row_imports.insert(id);
            } else if self.out.send(ClientMsg::ImportSidebarRows { id: id.clone(), rows }).is_ok() {
                self.sidebar.importing_rows.insert(id);
            }
        }
    }

    pub(super) fn retry_sidebar_row_imports_after_reconnect(&mut self) {
        self.sidebar.importing_rows.clear();
        self.sidebar.checked_row_imports.clear();
    }

    pub(super) fn sidebar_rows_imported(&mut self, id: String) {
        if !self.sidebar.importing_rows.remove(&id) {
            return;
        }
        let server = self.http.server_endpoint().to_owned();
        self.sidebar.preferences.imported_rows.entry(server.clone()).or_default().insert(id.clone());
        self.save_sidebar_preference(move |sidebar| {
            let servers = preference_table(sidebar, "imported_rows")?;
            let mut workspaces: BTreeSet<String> = servers.get(&server).cloned()
                .map(Value::try_into).transpose()?.unwrap_or_default();
            workspaces.insert(id);
            servers.insert(server, Value::try_from(workspaces)?);
            Ok(())
        });
    }

    fn closed_rows(&self, workspace: Option<&str>) -> Option<&ClosedRows> {
        let workspace = workspace.or(self.workspaces.active.as_deref()).unwrap_or_default();
        self.sidebar.preferences.closed_rows.get(self.http.server_endpoint())?.get(workspace)
    }

    pub(super) fn thread_row_closed(&self, workspace: Option<&str>, id: &str) -> bool {
        if self.syncs_sidebar_rows() {
            workspace.or(self.workspaces.active.as_deref()).and_then(|workspace| self.thread_edits.closed(workspace, id))
                .unwrap_or_else(|| self.server_sidebar_rows(workspace).is_some_and(|rows| rows.threads.contains(id)))
        } else {
            self.closed_rows(workspace).is_some_and(|rows| rows.threads.contains(id))
        }
    }

    pub(super) fn close_thread_row(&mut self, workspace: Option<&str>, id: &str, cx: &mut Context<Self>) {
        let target_workspace = workspace.or(self.workspaces.active.as_deref());
        if self.workspaces.pending_thread.as_ref().is_some_and(|(workspace, thread)| {
            target_workspace == Some(workspace.as_str()) && thread == id
        }) {
            self.workspaces.pending_thread = None;
        }
        if self.syncs_sidebar_rows() {
            self.edit_thread(workspace, id, fuzukue_proto::ThreadEdit::Closed(true), cx);
            return;
        }
        let pending = workspace.or(self.workspaces.active.as_deref())
            .and_then(|workspace| self.sidebar.pending_attention.get(workspace))
            .and_then(|threads| threads.get(id)).cloned().unwrap_or_default();
        let at = chrono::Utc::now().timestamp_millis();
        self.update_closed_rows(workspace, |rows| {
            rows.threads.insert(id.to_owned());
            rows.thread_closes.insert(id.to_owned(), ThreadClose { at, pending: pending.clone() });
            true
        });
    }

    pub(super) fn reopen_selected_thread(&mut self, workspace: Option<&str>, id: &str, cx: &mut Context<Self>) {
        self.load_sidebar_preferences();
        if self.thread_row_closed(workspace, id) {
            if self.syncs_sidebar_rows() {
                self.edit_thread(workspace, id, fuzukue_proto::ThreadEdit::Closed(false), cx);
            } else {
                self.update_closed_rows(workspace, |rows| rows.reopen_thread(id));
            }
        }
    }

    pub(super) fn receive_sidebar_attention(
        &mut self, workspace: String, pending: BTreeMap<String, BTreeMap<String, i64>>,
    ) {
        self.load_sidebar_preferences();
        let changes_closed_rows = !self.syncs_sidebar_rows() && self.closed_rows(Some(&workspace)).is_some_and(|rows| {
            rows.threads.iter().any(|id| !rows.thread_closes.contains_key(id))
                || pending.iter().any(|(id, actions)| rows.thread_closes.get(id).is_some_and(|close| {
                    actions.iter().any(|(key, since)| close.precedes(key, *since))
                }))
        });
        if changes_closed_rows {
            let now = chrono::Utc::now().timestamp_millis();
            self.update_closed_rows(Some(&workspace), |rows| {
                let mut changed = false;
                for id in rows.threads.clone() {
                    let actions = pending.get(&id);
                    if let Some(close) = rows.thread_closes.get(&id) {
                        if actions.is_some_and(|actions| actions.iter().any(|(key, since)| close.precedes(key, *since))) {
                            changed |= rows.reopen_thread(&id);
                        }
                    } else {
                        // Older close marks have no timestamp. Use their first snapshot as the baseline.
                        rows.thread_closes.insert(id, ThreadClose {
                            at: now, pending: actions.cloned().unwrap_or_default(),
                        });
                        changed = true;
                    }
                }
                changed
            });
        }
        self.sidebar.pending_attention.insert(workspace, pending);
    }

    pub(super) fn legacy_sidebar_input(&mut self, id: &str, since: Option<i64>) {
        if self.protocol >= fuzukue_proto::SIDEBAR_ATTENTION_PROTOCOL {
            return;
        }
        self.load_sidebar_preferences();
        if !self.thread_row_closed(None, id) {
            return;
        }
        self.update_closed_rows(None, |rows| {
            let after_close = since.is_none_or(|since| {
                rows.thread_closes.get(id).is_some_and(|close| since > close.at)
            });
            after_close && rows.reopen_thread(id)
        });
    }

    pub(super) fn memo_row_closed(&self, path: &str) -> bool {
        if self.syncs_sidebar_rows() {
            self.server_sidebar_rows(None).is_some_and(|rows| rows.memos.contains(path))
        } else {
            self.closed_rows(None).is_some_and(|rows| rows.memos.contains(path))
        }
    }

    pub(super) fn close_memo_row(&mut self, path: &str) {
        if self.syncs_sidebar_rows() {
            self.set_server_sidebar_rows(None, vec![fuzukue_proto::SidebarRow::Memo(path.into())], true);
        } else {
            self.update_closed_rows(None, |rows| rows.memos.insert(path.to_owned()));
        }
    }

    pub(super) fn reopen_memo_rows(&mut self) {
        if self.syncs_sidebar_rows() {
            if let Some(id) = &self.workspaces.active {
                let _ = self.out.send(fuzukue_proto::ClientMsg::ReopenSidebarMemos { id: id.clone() });
            }
            return;
        }
        self.update_closed_rows(None, |rows| {
            let changed = !rows.memos.is_empty();
            rows.memos.clear();
            changed
        });
    }

    fn update_closed_rows(&mut self, workspace: Option<&str>, change: impl Fn(&mut ClosedRows) -> bool) {
        self.load_sidebar_preferences();
        let server = self.http.server_endpoint().to_owned();
        let workspace = workspace.or(self.workspaces.active.as_deref()).unwrap_or_default().to_owned();
        let preferences = &mut self.sidebar.preferences;
        let mut committed = None;
        if let Some(path) = &preferences.path {
            let result = crate::settings_file::update(path, |settings| {
                let servers = preference_table(preference_table(settings, "sidebar")?, "closed_rows")?;
                let workspaces = preference_table(servers, &server)?;
                let mut rows: ClosedRows = workspaces.get(&workspace).cloned()
                    .map(Value::try_into).transpose()?.unwrap_or_default();
                let changed = change(&mut rows);
                if changed {
                    if rows.is_empty() {
                        workspaces.remove(&workspace);
                    } else {
                        workspaces.insert(workspace.clone(), Value::try_from(&rows)?);
                    }
                    if workspaces.is_empty() {
                        servers.remove(&server);
                    }
                }
                committed = Some(rows);
                Ok(changed)
            });
            if let Err(error) = result {
                committed = None;
                self.notice = Some(tr!("settings-cannot-save-settings", e = error.to_string()).into());
            }
        }

        let workspaces = preferences.closed_rows.entry(server.clone()).or_default();
        let rows = workspaces.entry(workspace.clone()).or_default();
        if let Some(committed) = committed {
            *rows = committed;
        } else {
            change(rows);
        }
        if rows.is_empty() {
            workspaces.remove(&workspace);
        }
        if workspaces.is_empty() {
            preferences.closed_rows.remove(&server);
        }
    }

    pub(super) fn workspace_tree_nested(&self) -> bool {
        self.workspaces.entries.len() != 1
    }

    pub(super) fn workspace_expanded(&self, id: Option<&str>) -> bool {
        let Some(id) = id else { return !self.sidebar.workspace_collapsed };
        if id == fuzukue_proto::DIARY_WORKSPACE {
            return self.protocol >= fuzukue_proto::DIARY_PROTOCOL && !self.sidebar.diary_collapsed;
        }
        if self.workspaces.entries.len() == 1 && self.workspaces.entries[0].id == id {
            return true;
        }
        let active = self.workspaces.active.as_deref() == Some(id);
        (active || self.protocol >= fuzukue_proto::WORKSPACE_SIDEBAR_PROTOCOL)
            && self.sidebar.preferences.workspace_open.get(id).copied().unwrap_or(active)
    }

    pub(super) fn remember_workspace_expansion(&mut self, id: String, open: bool) {
        self.load_sidebar_preferences();
        if self.sidebar.preferences.workspace_open.insert(id.clone(), open) == Some(open) {
            return;
        }
        self.save_sidebar_preference(move |settings| {
            preference_table(settings, "workspace_open")?.insert(id, Value::Boolean(open));
            Ok(())
        });
    }

    pub(super) fn subscribe_workspace_sidebars(&mut self) {
        if self.protocol < fuzukue_proto::WORKSPACE_SIDEBAR_PROTOCOL {
            return;
        }
        self.load_sidebar_preferences();
        self.migrate_sidebar_rows();
        let mut ids: Vec<_> = self.workspaces.entries.iter()
            .filter(|entry| Some(&entry.id) != self.workspaces.active.as_ref()
                && !self.workspaces.closed.contains(&entry.id)
                && self.workspace_expanded(Some(&entry.id)))
            .map(|entry| entry.id.clone()).collect();
        if !self.diary_active() && self.workspace_expanded(Some(fuzukue_proto::DIARY_WORKSPACE)) {
            ids.push(fuzukue_proto::DIARY_WORKSPACE.into());
        }
        self.workspaces.sidebar_listings.retain(|id, _| {
            self.workspaces.active.as_ref() == Some(id)
                || id == fuzukue_proto::DIARY_WORKSPACE
                || self.workspaces.entries.iter().any(|entry| &entry.id == id)
        });
        for id in self.thread_edits.watched_workspaces() {
            if self.workspaces.active.as_deref() != Some(id) && !ids.iter().any(|entry| entry == id) {
                ids.push(id.to_owned());
            }
        }
        for id in &ids {
            if id != fuzukue_proto::DIARY_WORKSPACE && !self.workspaces.saved.contains_key(id) {
                let mut materials = self.load_background_materials(id);
                if let Some(rows) = self.server_material_rows(Some(id)) {
                    materials.restore_server_open_tabs(rows);
                }
                self.workspaces.saved.entry(id.clone()).or_default().materials = materials;
            }
        }
        if self.protocol >= fuzukue_proto::SIDEBAR_ATTENTION_PROTOCOL {
            if let Some(active) = &self.workspaces.active {
                ids.push(active.clone());
            }
        }
        let _ = self.out.send(fuzukue_proto::ClientMsg::WatchWorkspaceSidebars { ids });
    }

    fn toggle_workspace_expansion(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let open = !self.workspace_expanded(id.as_deref());
        if let Some(id) = id {
            if open && self.protocol < fuzukue_proto::WORKSPACE_SIDEBAR_PROTOCOL
                && self.workspaces.active.as_ref() != Some(&id)
            {
                self.switch_workspace(id.clone(), cx);
                if self.workspaces.pending {
                    self.remember_workspace_expansion(id, true);
                }
                return;
            }
            self.remember_workspace_expansion(id, open);
            self.subscribe_workspace_sidebars();
        } else {
            self.sidebar.workspace_collapsed = !open;
        }
        self.close_sidebar_menu(cx);
        cx.notify();
    }

    pub(super) fn remember_focused_workspace_expansion(&mut self, id: &str) {
        self.load_sidebar_preferences();
        if self.protocol >= fuzukue_proto::WORKSPACE_SIDEBAR_PROTOCOL
            && !self.sidebar.preferences.workspace_open.contains_key(id)
        {
            self.remember_workspace_expansion(id.to_owned(), true);
        }
    }

    pub(super) fn expand_focused_workspace(&mut self) {
        if let Some(id) = self.workspaces.active.clone() {
            self.remember_workspace_expansion(id, true);
        } else {
            self.sidebar.workspace_collapsed = false;
        }
    }

    pub(super) fn thread_manual_order(&self) -> &[String] {
        self.workspace_thread_order(self.workspaces.active.as_deref())
    }

    pub(super) fn workspace_thread_order(&self, workspace: Option<&str>) -> &[String] {
        let workspace = workspace.unwrap_or_default();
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
        self.workspace_thread_group(self.workspaces.active.as_deref(), group)
    }

    pub(super) fn workspace_thread_group(&self, workspace: Option<&str>, group: fuzukue_proto::ThreadGroup) -> bool {
        let workspace = workspace.unwrap_or_default();
        self.sidebar.preferences.group_open.get(workspace)
            .and_then(|groups| groups.get(group.key())).copied()
            .unwrap_or(group != fuzukue_proto::ThreadGroup::Archived)
    }

    pub(super) fn set_thread_group_open(&mut self, group: fuzukue_proto::ThreadGroup, open: bool, cx: &mut Context<Self>) {
        self.set_workspace_thread_group(self.workspaces.active.clone(), group, open, cx);
    }

    pub(super) fn set_workspace_thread_group(&mut self, workspace: Option<String>, group: fuzukue_proto::ThreadGroup, open: bool, cx: &mut Context<Self>) {
        if self.workspace_thread_group(workspace.as_deref(), group) == open {
            return;
        }
        let workspace = workspace.unwrap_or_default();
        self.sidebar.preferences.group_open.entry(workspace.clone()).or_default().insert(group.key().into(), open);
        self.save_sidebar_preference(move |settings| {
            let groups = preference_table(settings, "group_open")?;
            preference_table(groups, &workspace)?.insert(group.key().into(), Value::Boolean(open));
            Ok(())
        });
        cx.notify();
    }

    pub(super) fn sidebar_popup_open(&self) -> bool {
        self.app_menu.is_expanded() || self.sidebar.thread_menu_owner.is_some()
            || self.sidebar.tree_menu_owner.is_some()
            || self.workspace_file_flyout_open()
    }

    pub(super) fn tree_menu_open(&self, key: &str) -> bool {
        self.sidebar.tree_menu_owner.as_deref() == Some(key)
    }

    pub(super) fn track_tree_menu(
        &self, key: String, cx: &Context<Self>,
    ) -> impl Fn(&bool, &mut Window, &mut gpui_kit::App) + 'static {
        let view = cx.weak_entity();
        move |open, _, cx| {
            let _ = view.update(cx, |this, cx| {
                if *open {
                    this.close_sidebar_menu(cx);
                    this.sidebar.tree_menu_owner = Some(key.clone());
                } else if this.tree_menu_open(&key) {
                    this.sidebar.tree_menu_owner = None;
                }
                cx.notify();
            });
        }
    }

    pub(super) fn close_sidebar_menu(&mut self, cx: &mut Context<Self>) -> bool {
        self.sidebar.row_tooltip_owner = None;
        if let Some(tooltip) = &self.sidebar.row_tooltip {
            tooltip.update(cx, |tooltip, cx| tooltip.hide(cx));
        }
        self.close_workspace_file_flyout(cx)
    }

    pub(super) fn show_sidebar_settings(&mut self, server: bool, cx: &mut Context<Self>) {
        self.close_sidebar_menu(cx);
        if server {
            self.sidebar.global_previous = None;
            self.expand_focused_workspace();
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
        if server {
            self.ensure_workspace_git_status();
        } else {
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

    pub(super) fn sidebar_name_width(&self, label: SharedString, window: &Window) -> Pixels {
        window.text_system().shape_line(
            label.clone(), window.rem_size() * 0.875,
            &[gpui_kit::TextRun {
                len: label.len(), font: self.appearance.ui_font.clone(), color: gpui_kit::transparent_black(),
                background_color: None, underline: None, strikethrough: None,
            }],
            None,
        ).width
    }

    pub(super) fn sidebar_title(
        &self, id: String, title: SharedString, width: Pixels, last_inset: Pixels, wrap: bool, window: &Window,
    ) -> Stateful<Div> {
        let mut lines = Vec::new();
        if wrap && (title.contains('\n') || self.sidebar_name_width(title.clone(), window) > width) {
            let shaped = window.text_system().shape_text(
                title.clone(), window.rem_size() * 0.875,
                &[gpui_kit::TextRun {
                    len: title.len(), font: self.appearance.ui_font.clone(), color: gpui_kit::transparent_black(),
                    background_color: None, underline: None, strikethrough: None,
                }],
                Some(width.max(px(1.))), None,
            );
            if let Ok(shaped) = shaped {
                for line in shaped {
                    let mut start = 0;
                    for boundary in line.wrap_boundaries() {
                        let end = line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index;
                        if let Some(text) = line.text.get(start..end).filter(|text| !text.is_empty()) {
                            lines.push(SharedString::from(text.trim().to_owned()));
                            start = end;
                        }
                    }
                    let tail = &line.text[start..];
                    lines.push(SharedString::from(if start == 0 { tail } else { tail.trim_start() }.to_owned()));
                }
            }
        }
        if lines.is_empty() {
            lines.push(title);
        }

        // The controls take space on the final line only. Wrap at the same width in every row state.
        let last = lines.pop().unwrap();
        let line_height = tree_line_height(window);
        let last_line_id = format!("{id}-last-line");
        v_flex().id(id).flex_1().min_w_0().text_sm().line_height(crate::appearance::UI_LINE_HEIGHT)
            .py(tree_text_padding(window))
            .children(lines.into_iter().enumerate().map(|(index, line)|
                div().id(("sidebar-title-line", index)).min_h(line_height).truncate().child(line)))
            .child(div().w_full().pr(last_inset).child(
                div().id(last_line_id).min_h(line_height).truncate().child(last)))
    }

    pub(super) fn render_sidebar(&mut self, width: Pixels, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.load_sidebar_preferences();
        if self.threads_loaded {
            let thread_ids: HashSet<_> = self.threads.iter().map(|thread| thread.id.as_str()).collect();
            self.sidebar.closed_threads.retain(|id| thread_ids.contains(id.as_str()));
        }
        let focus_keys: HashSet<_> = self.active_sidebar_threads().iter().map(|thread| (None, thread.id.clone()))
            .chain(self.workspaces.sidebar_listings.iter().flat_map(|(workspace, listing)| {
                listing.threads.iter().map(|thread| (Some(workspace.clone()), thread.id.clone()))
            })).collect();
        self.sidebar.thread_focus.retain(|key, _| focus_keys.contains(key));
        for key in focus_keys {
            self.sidebar.thread_focus.entry(key).or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
        let theme = cx.theme().clone();
        let workspace_width = width - window.rem_size() * 0.5 - SIDEBAR_SCROLLBAR_GUTTER;
        let row_width = workspace_width - if self.workspace_tree_nested() { TREE_CHILD_INDENT } else { px(0.) };
        let mut tree = v_flex().min_w_0()
            .child(self.render_diary_sidebar(workspace_width, window, cx));
        if !self.diary_active() && self.workspaces.current().is_none() && !self.active_workspace_closed() {
            let guide = TreeGuide::default();
            tree = tree.child(self.workspace_tree_row(None, true, workspace_width, window, cx, &guide))
                .children(self.workspace_expanded(self.workspaces.active.as_deref()).then(|| {
                    self.render_active_workspace(row_width, window, cx, &guide)
                }));
        }
        for workspace in self.workspaces.entries.iter().filter(|entry| !self.workspaces.closed.contains(&entry.id)) {
            let active = Some(&workspace.id) == self.workspaces.active.as_ref();
            let guide = TreeGuide::default();
            tree = tree.child(v_flex().id(format!("workspace-tree-{}", workspace.id))
                .child(self.workspace_tree_row(Some(workspace), active, workspace_width, window, cx, &guide))
                .children(self.workspace_expanded(Some(&workspace.id)).then(|| {
                    if active {
                        self.render_active_workspace(row_width, window, cx, &guide)
                    } else {
                        self.render_background_workspace(&workspace.id, row_width, window, cx, &guide)
                    }
                })));
        }
        let tree = tree.children(self.workspace_navigation_error().map(|error| {
            div().px_2().text_xs().text_color(theme.danger).child(error)
        }));
        let edit_failures = self.thread_edit_failures(cx);
        v_flex()
            .id("workspace-sidebar")
            .size_full()
            .min_w_0()
            .bg(theme.sidebar)
            .p_2().pr_0()
            .children(self.thread_edits.slow().map(|status| {
                div().id("sidebar-thread-edit-pending").px_2().text_xs()
                    .text_color(theme.muted_foreground).child(status)
            }))
            .children((!edit_failures.is_empty()).then(|| {
                div().id("sidebar-thread-edit-failures").max_h(px(160.)).overflow_y_scrollbar()
                    .child(v_flex().children(edit_failures))
            }))
            .child(div().id("workspace-navigation").flex_1().min_h_0().w_full().overflow_y_scrollbar()
                // A long tree can scroll without the scrollbar covering row actions.
                .child(tree.pr(SIDEBAR_SCROLLBAR_GUTTER)))
    }

    fn workspace_disclosable(&self, id: Option<&str>, active: bool) -> bool {
        if active {
            !self.threads_loaded || !self.threads.is_empty()
                || !self.sidebar.destinations.is_empty() || self.sidebar.workspace_settings_open
                || self.files.has_sidebar_folders() || self.has_sidebar_materials(None, None)
        } else if let Some(id) = id {
            self.workspaces.sidebar_listings.get(id).is_none_or(|listing| !listing.loaded || !listing.threads.is_empty())
                || self.workspaces.saved.get(id).is_some_and(|saved| {
                    !saved.sidebar.destinations.is_empty() || saved.sidebar.settings_open || saved.files.has_sidebar_folders()
                }) || self.has_sidebar_materials(Some(id), None)
        } else {
            true
        }
    }

    fn workspace_tree_row(
        &self, workspace: Option<&WorkspaceInfo>, active: bool, width: Pixels,
        window: &Window, cx: &Context<Self>, guide: &TreeGuide,
    ) -> impl IntoElement {
        let id = workspace.map(|entry| entry.id.clone());
        let title = workspace.map(|entry| entry.title.as_str())
            .or(self.workspace_title.as_deref()).unwrap_or(tr!("sidebar-server-connection"));
        let select = id.clone();
        let settings = id.clone();
        let open = self.workspace_expanded(id.as_deref());
        let disclosure = self.workspace_tree_nested() && self.workspace_disclosable(id.as_deref(), active);
        let toggle = id.clone();
        let details = workspace.map(|workspace| {
            let status = if workspace.running { Some(tr!("workspace-running")) }
                else if workspace.last_opened.is_none() { Some(tr!("workspace-new")) }
                else { None };
            [Some(workspace.path.as_str()), status].into_iter().flatten().collect::<Vec<_>>().join("\n")
        });
        let theme = cx.theme();
        let hover_key = format!("workspace-{}", id.as_deref().unwrap_or_default());
        let show_actions = active || self.workspace_files_open(id.as_deref()) || self.tree_menu_open(&hover_key)
            || window.last_input_was_touch() || self.sidebar.hovered_tree_row.as_ref() == Some(&hover_key);
        let new_thread = self.protocol >= 4;
        let action_width = TREE_ROW_HEIGHT * (2 + usize::from(new_thread)) as f32;
        let running = workspace.is_some_and(|entry| entry.running);
        let stacked = active && {
            let mut font = self.appearance.ui_font.clone();
            font.weight = gpui_kit::FontWeight::SEMIBOLD;
            let title_width = window.text_system().shape_line(
                title.to_owned().into(), window.rem_size() * 0.875,
                &[gpui_kit::TextRun {
                    len: title.len(), font, color: theme.foreground,
                    background_color: None, underline: None, strikethrough: None,
                }],
                None,
            ).width;
            let leading = if self.workspace_tree_nested() { TREE_LEADING_WIDTH } else { px(6.) };
            title_width + leading + window.rem_size() * 0.75 + action_width
                + if running { TREE_ROW_HEIGHT } else { px(0.) } > width
        };
        let settings_button = tree_row_button(if active { "workspace-settings".into() } else {
            format!("workspace-settings-{}", id.as_deref().unwrap_or_default())
        }, Symbol::Settings, tr!("settings-workspace-details"), cx).disabled(self.workspaces.pending);
        let settings_button = settings_button.on_click(cx.listener(move |this, _, window, cx| {
            this.navigate_workspace(settings.clone(), |this, _, cx| {
                this.show_sidebar_settings(true, cx);
            }, window, cx);
        }));
        let actions = show_actions.then(|| h_flex().justify_end().flex_none().min_h(TREE_ROW_HEIGHT)
            .when(!active && !window.last_input_was_touch(), |row| row.absolute().right_0().top(TREE_ROW_PADDING).bg(theme.sidebar))
            .children(new_thread.then(|| self.workspace_new_thread_button(if active { None } else { id.as_deref() }, cx)))
            .child(settings_button)
            .child(self.workspace_folder_button(id.clone(), active, cx)));
        let (inline, below) = if active && !stacked || !active && window.last_input_was_touch() { (actions, None) } else { (None, actions) };
        let name = h_flex().min_w_0().min_h(TREE_ROW_PITCH).items_stretch()
            .when(disclosure, |row| row.child(
                guide.disclosure(open, cx).id(format!("workspace-disclosure-{}", id.as_deref().unwrap_or_default()))
                .cursor_pointer().rounded_sm()
                .aria_label(title.to_owned())
                .aria_expanded(open)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_workspace_expansion(toggle.clone(), cx)))))
            .child(h_flex().id(if active { "workspace-account".to_owned() } else {
                format!("workspace-{}", id.as_deref().unwrap_or_default())
            }).flex_1().min_w_0().min_h(TREE_ROW_HEIGHT).self_stretch().pr_2().gap_1().rounded_sm().items_start()
                .when(!self.workspace_tree_nested(), |row| row.pl(px(6.)))
                .when(disclosure, |row| row.pl_1())
                .when(self.workspace_tree_nested() && !disclosure, |row| row.child(
                    tree_first_line().w(TREE_LEADING_WIDTH).justify_center()
                        .pl(SIDEBAR_ROW_INSET * 2. - SIDEBAR_ICON_SIZE)
                        .child(Symbol::Folder.tinted(cx.theme().muted_foreground).size(px(12.)))))
                .when(!active, |row| row.cursor_pointer())
                .when(!self.sidebar_popup_open(), |row| {
                    row.when_some(details, |row, details| row.tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(details.clone()).build(window, cx)
                    }))
                })
                .child(div().id(format!("{hover_key}-name")).min_w_0().text_sm().font_semibold().py(tree_text_padding(window))
                    .when(active, |name| name.whitespace_normal())
                    .when(!active, |name| name.truncate())
                    .line_height(crate::appearance::UI_LINE_HEIGHT).child(title.to_owned()))
                .when_some(workspace.and_then(crate::workspaces::workspace_path_hint), |row, hint| {
                    row.aria_description(hint.to_owned())
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !active {
                        if let Some(id) = &select {
                            this.switch_workspace(id.clone(), cx);
                        }
                    }
                })))
            .children(running.then(|| tree_first_line().w(TREE_ROW_HEIGHT).justify_center()
                .child(crate::chat::activity_spinner("workspace-running", theme.muted_foreground))))
            .children(inline);
        v_flex().id(format!("{hover_key}-header")).relative().min_w_0()
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.sidebar.hovered_tree_row = Some(hover_key.clone());
                } else if this.sidebar.hovered_tree_row.as_ref() == Some(&hover_key) {
                    this.sidebar.hovered_tree_row = None;
                }
                cx.notify();
            }))
            .child(name)
            .children(below)
    }

    fn render_active_workspace(&self, row_width: Pixels, window: &Window, cx: &mut Context<Self>, guide: &TreeGuide) -> Div {
        let items = [
            self.render_workspace_material_tabs(None, "", row_width, window, cx, guide).into_any_element(),
            self.render_open_workspace_folders(row_width, window, cx, guide).into_any_element(),
        ];
        let list = guide.children(self.workspace_tree_nested(), cx)
            .children(ViewDestination::WORKSPACE_MENU.into_iter()
                .filter(|destination| self.sidebar.destinations.contains(destination))
                .map(|destination| self.render_workspace_tool(None, WorkspaceTool::View(destination), row_width, window, cx, guide)))
            .children(self.sidebar.workspace_settings_open.then(||
                self.render_workspace_tool(None, WorkspaceTool::Settings, row_width, window, cx, guide)));
        if self.protocol >= 4 {
            list.child(self.render_workspace_threads(None, self.active_sidebar_threads(), row_width, items, window, cx, guide))
        } else {
            list.children(items)
        }
    }

    fn render_background_workspace(&self, id: &str, row_width: Pixels, window: &Window, cx: &mut Context<Self>, guide: &TreeGuide) -> Div {
        let saved = self.workspaces.saved.get(id);
        let listing = self.workspaces.sidebar_listings.get(id);
        let items = listing.and_then(|listing| listing.error.as_ref()).map(|message| {
            div().px_2().text_xs().text_color(cx.theme().danger).child(message.clone()).into_any_element()
        }).into_iter().chain([
            self.render_workspace_material_tabs(Some(id), "", row_width, window, cx, guide).into_any_element(),
            self.render_saved_workspace_folders(id, row_width, window, cx, guide).into_any_element(),
        ]);
        guide.children(self.workspace_tree_nested(), cx)
            .children(ViewDestination::WORKSPACE_MENU.into_iter()
                .filter(|destination| saved.is_some_and(|saved| saved.sidebar.destinations.contains(destination)))
                .map(|destination| self.render_workspace_tool(Some(id), WorkspaceTool::View(destination), row_width, window, cx, guide)))
            .children(saved.filter(|saved| saved.sidebar.settings_open)
                .map(|_| self.render_workspace_tool(Some(id), WorkspaceTool::Settings, row_width, window, cx, guide)))
            .child(self.render_workspace_threads(Some(id),
                listing.map_or(&[][..], |listing| listing.threads.as_slice()), row_width, items, window, cx, guide))
    }

    fn render_workspace_tool(
        &self, workspace: Option<&str>, tool: WorkspaceTool, width: Pixels, window: &Window, cx: &Context<Self>,
        guide: &TreeGuide,
    ) -> impl IntoElement {
        let (id, title, icon, selected) = match tool {
            WorkspaceTool::Settings => ("workspace-settings-item", tr!("settings-title"), Symbol::Settings,
                self.settings_open && self.sidebar.server_settings),
            WorkspaceTool::View(destination) => {
                let (id, title, icon, _) = destination.item();
                let id = if destination == ViewDestination::Git { "workspace-git-item" } else { id };
                (id, title, icon, destination.selected(self))
            }
        };
        let selected = workspace.is_none() && selected;
        let active_git = tool == WorkspaceTool::View(ViewDestination::Git) && workspace.is_none();
        let action_width = if active_git { TREE_ROW_HEIGHT * 2. } else { TREE_ROW_HEIGHT };
        let inline = selected && self.sidebar_name_width(title.into(), window)
            + SIDEBAR_ROW_INSET * 2. + SIDEBAR_ICON_SIZE + SIDEBAR_ICON_GAP + action_width <= width;
        let open_workspace = workspace.map(str::to_owned);
        let menu_workspace = open_workspace.clone();
        let close_workspace = open_workspace.clone();
        let view = cx.weak_entity();
        let branch = active_git.then(|| self.thread_info.git.branch_indicator()).flatten();
        let hover_key = format!("tool-{}-{id}", workspace.unwrap_or_default());
        let actions = selected || window.last_input_was_touch()
            || self.sidebar.hovered_tree_row.as_ref() == Some(&hover_key) || self.tree_menu_open(&hover_key);
        let track_menu = self.track_tree_menu(hover_key.clone(), cx);
        v_flex().id(format!("{id}-row")).relative().min_w_0().rounded_sm()
            .children(selected.then(|| tree_selection(self.workspace_tree_nested(), cx.theme().muted)))
            .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                if *hovering { this.sidebar.hovered_tree_row = Some(hover_key.clone()); }
                else if this.sidebar.hovered_tree_row.as_ref() == Some(&hover_key) { this.sidebar.hovered_tree_row = None; }
                cx.notify();
            }))
            .child(h_flex().relative().min_w_0().items_stretch()
            .when(self.workspace_tree_nested(), |row| row.child(guide.branch()))
            .child(action(id, icon, title, selected, Some(window), cx).bg(gpui_kit::transparent_black()).flex_1().pr_0()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.navigate_workspace(open_workspace.clone(), move |this, window, cx| {
                        match tool {
                            WorkspaceTool::Settings => this.show_sidebar_settings(true, cx),
                            WorkspaceTool::View(destination) => destination.open(this, window, cx),
                        }
                    }, window, cx);
                }))))
            .children(actions.then(|| h_flex().justify_end().min_h(TREE_ROW_HEIGHT)
                .when(!selected, |row| row.absolute().right_0().top(TREE_ROW_PADDING).bg(cx.theme().sidebar))
                .when(inline, |row| row.absolute().right_0().top(TREE_ROW_PADDING).occlude().bg(cx.theme().muted))
            .children(active_git.then(|| tree_row_button(format!("{id}-menu"), Symbol::Ellipsis, tr!("threads-thread-actions"), cx)
                .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                    if let Some(branch) = &branch { menu = menu.label(branch.clone()).separator(); }
                    menu = menu.item(crate::menu_bar::item(&view, "workspace-git-refresh",
                        tr!("sidebar-refresh"), None, |this, _, _| this.refresh_workspace_git()));
                    let workspace = menu_workspace.clone();
                    menu.item(crate::menu_bar::item(&view, "workspace-tool-close", tr!("editor-close-tab"),
                        None, move |this, _, cx| this.close_workspace_tool(workspace.as_deref(), tool, cx)))
                }).on_open_change(track_menu)))
            .child(tree_row_button(format!("{id}-close"), Symbol::X, tr!("editor-close-tab"), cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_workspace_tool(close_workspace.as_deref(), tool, cx);
                })))))
    }

    fn close_workspace_tool(&mut self, workspace: Option<&str>, tool: WorkspaceTool, cx: &mut Context<Self>) {
        if let Some(workspace) = workspace {
            if let Some(saved) = self.workspaces.saved.get_mut(workspace) {
                match tool {
                    WorkspaceTool::Settings => saved.sidebar.settings_open = false,
                    WorkspaceTool::View(destination) => { saved.sidebar.destinations.remove(&destination); }
                }
            }
        } else {
            match tool {
                WorkspaceTool::Settings => {
                    self.sidebar.workspace_settings_open = false;
                    if let Some((workspace, _)) = &mut self.sidebar.global_previous {
                        *workspace = false;
                    }
                    if self.sidebar.server_settings {
                        self.settings_open = false;
                    }
                }
                WorkspaceTool::View(destination) => {
                    self.sidebar.destinations.remove(&destination);
                    if destination.pane(self.right) == self.right {
                        self.close_right_pane(cx);
                    }
                }
            }
        }
        cx.notify();
    }

    pub(super) fn take_workspace_items(&mut self) -> WorkspaceItems {
        WorkspaceItems {
            closed_threads: std::mem::take(&mut self.sidebar.closed_threads),
            destinations: std::mem::take(&mut self.sidebar.destinations),
            settings_open: self.sidebar.workspace_settings_open,
        }
    }

    pub(super) fn restore_workspace_items(&mut self, items: WorkspaceItems) {
        self.sidebar.closed_threads = items.closed_threads;
        self.sidebar.destinations = items.destinations;
        self.sidebar.workspace_settings_open = items.settings_open;
    }

    pub(super) fn reset_workspace_tree(&mut self) {
        self.sidebar.workspace_collapsed = false;
        self.sidebar.closed_threads.clear();
        self.sidebar.memo_hits.clear();
        self.sidebar.destinations.clear();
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
            .children(workspace.filter(|_| self.protocol >= fuzukue_proto::CLOSE_TRASH_PROTOCOL).map(|workspace| {
                let id = workspace.id.clone();
                let title = workspace.title.clone();
                Button::new("settings-remove-workspace").danger().small().label(tr!("trash-workspace-remove"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_removal(fuzukue_proto::ClientMsg::RemoveWorkspace { id: id.clone() }, title.clone(), window, cx);
                    }))
            }))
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
                    None,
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
        assert_eq!(row.min_size.height, Some(TREE_ROW_HEIGHT.into()));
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
