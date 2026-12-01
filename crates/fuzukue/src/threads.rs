use std::collections::HashMap;

use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    tooltip::Tooltip,
    v_flex, ActiveTheme as _, Sizable as _,
};
use gpui_kit::{
    div, prelude::*, px, relative, transparent_black, Anchor, AnyElement, Context,
    Focusable, InputPreference, KeystrokeEvent, MouseButton, Pixels, Point, SharedString, Window,
};
use fuzukue_proto::{ClientCommand, ClientMsg, TabView, ThreadEdit, ThreadGroup as ThreadSection, ThreadView};

use gpui_kit::component::WindowExt as _;

use crate::menu_bar::{menu_item, MenuEntry};
use crate::sidebar::{sidebar_icon, tree_row_button, TreeGuide, SIDEBAR_ICON_GAP, SIDEBAR_ROW_INSET, TREE_NAME_GAP, TREE_ROW_HEIGHT};
use crate::{appearance::UI_LINE_HEIGHT, icons::Symbol, wire_deck, Workbench};

// The intake data stays available while its sidebar presentation is redesigned.
const SHOW_SIDEBAR_INTAKE: bool = false;

const THREAD_DRAG_PREVIEW_OFFSET: Pixels = px(8.);
const THREAD_DRAG_PREVIEW_OPACITY: f32 = 0.85;
const THREAD_DRAG_SOURCE_OPACITY: f32 = 0.5;
const THREAD_ARCHIVE_HIGHLIGHT_OPACITY: f32 = 0.28;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArchiveSection {
    Hidden,
    Header,
    DropZone,
}

fn archive_section(has_archived_threads: bool, can_drop_thread: bool) -> ArchiveSection {
    match (has_archived_threads, can_drop_thread) {
        (true, _) => ArchiveSection::Header,
        (false, true) => ArchiveSection::DropZone,
        (false, false) => ArchiveSection::Hidden,
    }
}

enum NavigationShortcut {
    Thread(bool),
    Workspace(usize),
    Waiting,
}

fn apply_thread_order<'a>(threads: &'a [ThreadView], order: &[String]) -> Vec<&'a ThreadView> {
    let ranks: HashMap<_, _> = order.iter().enumerate()
        .map(|(index, id)| (id.as_str(), index + 1)).collect();
    let mut threads: Vec<_> = threads.iter().collect();
    threads.sort_by_key(|thread| (
        ranks.get(thread.id.as_str()).copied().unwrap_or(0),
        std::cmp::Reverse(thread.created),
        std::cmp::Reverse(thread.id.as_str()),
    ));
    threads
}

fn move_thread_in_order(
    mut threads: Vec<&ThreadView>, id: &str, target: &str, after: bool,
) -> Option<Vec<String>> {
    let from = threads.iter().position(|thread| thread.id == id)?;
    let to = threads.iter().position(|thread| thread.id == target)?;
    if from == to || ThreadSection::of(threads[from]) != ThreadSection::of(threads[to]) {
        return None;
    }
    let insertion = to + usize::from(after) - usize::from(from < to);
    if from == insertion {
        return None;
    }
    let thread = threads.remove(from);
    threads.insert(insertion, thread);
    Some(threads.into_iter().map(|thread| thread.id.clone()).collect())
}

#[derive(Clone)]
struct ThreadDrag {
    id: String,
    workspace: Option<String>,
    section: ThreadSection,
}

impl ThreadDrag {
    fn can_archive(&self, workspace: Option<&str>) -> bool {
        self.workspace.as_deref() == workspace && self.section != ThreadSection::Archived
    }

    fn can_reorder(&self, workspace: Option<&str>, section: ThreadSection, target: &str) -> bool {
        self.workspace.as_deref() == workspace && self.section == section && self.id != target
    }
}

pub(super) struct ThreadDragPreview {
    drag: ThreadDrag,
    title: SharedString,
    icon: Symbol,
    cursor_offset: Point<Pixels>,
}

impl Render for ThreadDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        // GPUI subtracts the initial pointer offset when placing the preview root.
        div().child(
            h_flex().id("thread-drag-preview")
                .relative()
                .left(self.cursor_offset.x + THREAD_DRAG_PREVIEW_OFFSET)
                .top(self.cursor_offset.y + THREAD_DRAG_PREVIEW_OFFSET)
                .w(px(190.)).gap(SIDEBAR_ICON_GAP).px(SIDEBAR_ROW_INSET).py_1()
                .rounded_md().border_1().border_color(theme.border).bg(theme.background)
                .opacity(THREAD_DRAG_PREVIEW_OPACITY)
                .text_sm().text_color(theme.foreground)
                .child(sidebar_icon(self.icon.tinted(theme.muted_foreground)).id("thread-drag-preview-icon"))
                .child(div().id("thread-drag-preview-title").min_w_0().truncate().child(self.title.clone())),
        )
    }
}

fn thread_archive_label(archived: bool, blocked: bool, background_wait_only: bool) -> &'static str {
    if archived {
        tr!("threads-restore-from-archive")
    } else if !blocked {
        tr!("threads-archive")
    } else if background_wait_only {
        tr!("threads-archive-waiting")
    } else {
        tr!("threads-archive-busy")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_notice_names_the_stop_action() {
        for (locale, expected) in [
            ("ja", "アーカイブ（先に待つのをやめる）"),
            ("en", "Archive (stop waiting first)"),
        ] {
            crate::i18n::set_test_locale(fuzukue_i18n::Locale::supported(locale).unwrap());
            assert_eq!(thread_archive_label(false, true, true), expected);
            assert_eq!(thread_archive_label(false, true, false), tr!("threads-archive-busy"));
            assert_eq!(thread_archive_label(false, false, false), tr!("threads-archive"));
            assert_eq!(thread_archive_label(true, false, false), tr!("threads-restore-from-archive"));
        }
    }
}

impl Workbench {
    pub(super) fn workbench_navigation_shortcut(
        &mut self, event: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let mods = key.modifiers;
        let exact_primary = mods.secondary(cx) && mods.number_of_modifiers() == 1;
        let thread_modifier = if cfg!(target_os = "macos") {
            // Option+arrows edit text, and Command+Option+arrows add cursors.
            mods.control && mods.platform && mods.number_of_modifiers() == 2
        } else {
            mods.alt && mods.number_of_modifiers() == 1
        };
        let command = match key.key.as_bytes() {
            b"up" if thread_modifier => NavigationShortcut::Thread(false),
            b"down" if thread_modifier => NavigationShortcut::Thread(true),
            [digit @ b'1'..=b'9'] if exact_primary => NavigationShortcut::Workspace(usize::from(*digit - b'1')),
            [b'j' | b'J'] if mods.secondary(cx) && mods.shift && mods.number_of_modifiers() == 2 => {
                NavigationShortcut::Waiting
            }
            _ => return false,
        };
        if event.input_preference == InputPreference::CharacterInput
            || window.has_active_dialog(cx)
            || window.has_active_sheet(cx)
            || window.has_marked_text(cx)
            || cx.has_active_drag()
            || self.workspaces.pending
            || self.workspace_browser_open()
            || self.palette.is_some()
            || self.history.is_open()
            || self.screenshots.preview_open()
            || self.app_menu.is_expanded()
            || (self.paper_pdf_visible() && self.paper_pdf.popup.is_some())
            || event.context_stack.iter().any(|context| {
                context.contains("PopupMenu") || context.contains("WorkbenchJobList")
            })
        {
            return false;
        }
        match command {
            NavigationShortcut::Thread(down) => self.navigate_thread(down, false, window, cx),
            NavigationShortcut::Waiting => self.navigate_thread(true, true, window, cx),
            NavigationShortcut::Workspace(index) => self.switch_workspace_slot(index, cx),
        }
        true
    }

    fn navigate_thread(&mut self, down: bool, waiting: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.threads_loaded {
            return;
        }
        let ordered = apply_thread_order(&self.threads, self.thread_manual_order());
        let groups = [ThreadSection::Pinned, ThreadSection::Current, ThreadSection::Archived];
        let threads: Vec<_> = groups.into_iter().flat_map(|group| {
            ordered.iter().copied().filter(move |thread| ThreadSection::of(thread) == group)
        }).filter(|thread| (waiting || !thread.archived) && !self.thread_row_closed(None, &thread.id)).collect();
        let active = threads.iter().position(|thread| thread.id == self.active);
        let target = if waiting {
            let start = active.map_or(0, |index| index + 1);
            threads[start..].iter().chain(&threads[..start]).find(|thread| {
                thread.id != self.active && self.thread_needs_input(&thread.id, cx)
            })
        } else if let Some(index) = active {
            index.checked_add_signed(if down { 1 } else { -1 }).and_then(|index| threads.get(index))
        } else if down {
            threads.first()
        } else {
            threads.last()
        };
        let Some(target) = target else { return };
        let id = target.id.clone();
        let group = ThreadSection::of(target);
        let sidebar_focused = self.sidebar.thread_focus.values().any(|focus| focus.is_focused(window));
        self.select_sidebar_thread(id.clone(), window, cx);
        if waiting {
            self.reveal_approval_dock();
        }
        if sidebar_focused && (group != ThreadSection::Archived || self.thread_needs_input(&id, cx) || self.thread_group_open(group)) {
            if let Some(focus) = self.sidebar.thread_focus.get(&(None, id.clone())) {
                focus.focus(window, cx);
            }
        }
    }

    pub(super) fn thread_needs_input(&self, id: &str, cx: &gpui_kit::App) -> bool {
        self.thread_info.plan_needs_attention(id) || self.approval_count(id) > 0
            || self.chats.get(id).is_some_and(|chat| !chat.pending_questions(cx).is_empty())
    }

    pub(super) fn select_thread(&mut self, id: String, cx: &mut Context<Self>) {
        if !id.is_empty() {
            self.reopen_selected_thread(None, &id, cx);
        }
        self.show_thread(id, cx);
    }

    pub(super) fn show_thread(&mut self, id: String, cx: &mut Context<Self>) {
        if matches!(self.right, super::RightPane::Library | super::RightPane::Handoff | super::RightPane::ResearchIssues | super::RightPane::ResearchIssue(_) | super::RightPane::Exploration) {
            self.close_right_pane(cx);
        }
        self.thread_title_edit = None;
        self.settings_open = false;
        self.sidebar.mobile_open = false;
        self.switch_session(id, cx);
    }

    pub(super) fn tab_attachment(tab: &TabView) -> Option<&str> {
        tab.deck
            .as_deref()
            .map(|path| if path.is_empty() { "." } else { path })
    }

    pub(super) fn render_thread_metadata(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let thread = self
            .threads
            .iter()
            .find(|thread| thread.id == self.active)?;
        let theme = cx.theme().clone();
        let mut chips = h_flex().gap_2().items_center().flex_wrap();
        for deck in &thread.attached {
            let id = thread.id.clone();
            let path = deck.clone();
            let open_path = deck.clone();
            chips = chips.child(
                h_flex()
                    .gap_1()
                    .px_2()
                    .rounded_md()
                    .bg(theme.secondary)
                    .text_xs()
                    .min_w_0()
                    .max_w_full()
                    .child(
                        Button::new(SharedString::from(format!("open-attachment-{deck}")))
                            .ghost()
                            .xsmall()
                            .line_height(UI_LINE_HEIGHT)
                            .min_w_0()
                            .flex_shrink_1()
                            .label(self.deck_title(deck))
                            .tooltip(tr!("threads-open", deck = deck.to_string()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_attachment(&open_path, cx);
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("detach-{deck}")))
                            .ghost()
                            .xsmall()
                            .flex_none()
                            .icon(Symbol::X.icon())
                            .accessibility_label(tr!("threads-detach", deck = deck.to_string()))
                            .tooltip(tr!("threads-detach", deck = deck.to_string()))
                            .on_click(cx.listener(move |this, _, _, _| {
                                let _ = this.out.send(ClientMsg::DetachThread {
                                    id: id.clone(),
                                    deck: path.clone(),
                                });
                            })),
                    ),
            );
        }

        if self.protocol >= 13 {
            for route in &thread.suggestions {
                let id = thread.id.clone();
                let deck = route.deck.clone();
                chips = chips.child(Button::new(SharedString::from(format!("suggest-{}", route.deck)))
                    .ghost().xsmall().line_height(UI_LINE_HEIGHT)
                    .label(tr!("threads-confirm-attach", title = route.title.to_string()))
                    .on_click(cx.listener(move |this, _, _, _| {
                        let _ = this.out.send(ClientMsg::AttachThread { id: id.clone(), decks: vec![deck.clone()] });
                    })));
            }
        }

        let attachments = !thread.attached.is_empty()
            || (self.protocol >= 13 && !thread.suggestions.is_empty());
        attachments.then(|| chips.into_any_element())
    }

    pub(super) fn render_thread_actions(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let thread = self.threads.iter().find(|thread| thread.id == self.active)?;
        let github = self.github_chips(thread, cx);
        let watch = self.github_watch_status(cx);
        (github.is_some() || watch.is_some()).then(|| {
            crate::chat::chat_column().flex().items_center().flex_none().min_w_0().gap_2().flex_wrap()
                .children(github).children(watch).into_any_element()
        })
    }

    fn thread_attachment_menu(&self, thread: &ThreadView) -> Vec<MenuEntry> {
        let mut items: Vec<_> = self.tabs.iter().filter_map(|tab| {
            let deck = Self::tab_attachment(tab)?;
            if thread.attached.iter().any(|path| path == deck) {
                return None;
            }
            let id = thread.id.clone();
            let path = deck.to_owned();
            Some(MenuEntry::command(format!("{} · {deck}", tab.title), move |this, _, _| {
                let _ = this.out.send(ClientMsg::AttachThread {
                    id: id.clone(),
                    decks: vec![path.clone()],
                });
            }))
        }).collect();
        if items.is_empty() {
            items.push(MenuEntry::Label(tr!("threads-no-decks-available").into()));
        }
        items
    }

    pub(super) fn thread_menu(
        &self, menu: PopupMenu, thread: &ThreadView, row_menu: bool,
        view: gpui_kit::WeakEntity<Self>, cx: &gpui_kit::App,
    ) -> impl FnOnce(&mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let items = self.thread_menu_items(thread, row_menu, cx);
        move |window, cx| MenuEntry::append_to_popup(items, menu, &view, window, cx)
    }

    pub(super) fn thread_menu_items(
        &self, thread: &ThreadView, row_menu: bool, cx: &gpui_kit::App,
    ) -> Vec<MenuEntry> {
        let thread = self.thread_edits.visible_thread(self.workspaces.active.as_deref(), thread);
        let thread = thread.as_ref();
        let id = thread.id.clone();
        let title = thread.title.clone();
        let rename_id = id.clone();
        let mut items = vec![menu_item("thread-rename", tr!("threads-rename"), None,
            move |this, window, cx| {
                // The inline rename editor lives in the sidebar.
                this.begin_thread_rename(rename_id.clone(), title.clone(), window, cx);
            })];

        let archived = thread.archived;
        let busy = self.sidebar_thread_busy(None, &id, cx);
        if row_menu && self.protocol >= 15 && !archived {
            let id = id.clone();
            let pinned = thread.pinned;
            let label = if pinned { tr!("threads-unpin") } else { tr!("threads-pinned") };
            items.push(MenuEntry::command(label, move |this, _, cx| {
                this.edit_thread(None, &id, ThreadEdit::Pinned(!pinned), cx);
            }).icon(Symbol::Pin.icon()));
        }
        if row_menu && self.protocol >= fuzukue_proto::CLOSE_TRASH_PROTOCOL {
            let id = id.clone();
            let label = crate::thread_title(thread).to_owned();
            items.push(MenuEntry::command(tr!("trash-delete"), move |this, window, cx| {
                if this.sidebar_thread_busy(None, &id, cx) {
                    return;
                }
                this.confirm_removal(ClientMsg::Trash {
                    action: fuzukue_proto::TrashAction::Delete {
                        target: fuzukue_proto::TrashTarget::Thread { id: id.clone() },
                    },
                }, label.clone(), window, cx);
            }).icon(Symbol::Trash.icon()).disabled(busy));
        }

        if !row_menu || SHOW_SIDEBAR_INTAKE {
            items.extend(self.intake_menu_items(thread));
        }
        if let Some((label, request)) = self.diary_privacy_action(thread) {
            items.push(menu_item("diary-thread-privacy", label, None, move |this, _, _| {
                let _ = this.out.send(request.clone());
            }));
        }
        if row_menu {
            items.push(MenuEntry::Separator);
        }
        items.push(MenuEntry::submenu(tr!("menu-attach-deck"), self.thread_attachment_menu(thread)));
        if self.protocol >= fuzukue_proto::ISSUE_THREADS_PROTOCOL {
            items.push(MenuEntry::submenu(tr!("menu-link-issue"), self.issue_link_menu(thread)));
        }
        let tools = self.thread_tool_menu(thread);
        if !tools.is_empty() {
            items.push(MenuEntry::Separator);
            items.extend(tools);
        }
        if self.protocol >= 7 {
            let blocked = !archived && busy;
            let label = thread_archive_label(archived, blocked,
                blocked && self.sidebar_background_wait_only(None, &id, cx));
            items.push(menu_item("thread-archive", label, None, move |this, _, cx| {
                if archived || !this.sidebar_thread_busy(None, &id, cx) {
                    this.edit_thread(None, &id, ThreadEdit::Archived(!archived), cx);
                }
            }).disabled(blocked));
        }
        items
    }

    fn background_thread_menu(
        &self, mut menu: PopupMenu, workspace: &str, thread: &ThreadView,
        view: gpui_kit::WeakEntity<Self>, cx: &gpui_kit::App,
    ) -> PopupMenu {
        let id = thread.id.clone();
        let title = thread.title.clone();
        let rename_workspace = workspace.to_owned();
        let rename_view = view.clone();
        menu = menu.item(crate::menu_bar::item(&rename_view, "thread-background-rename", tr!("threads-rename"), None,
            move |this, window, cx| {
                let (id, title) = (id.clone(), title.clone());
                this.navigate_workspace(Some(rename_workspace.clone()), move |this, window, cx| {
                    this.begin_thread_rename(id, title, window, cx);
                }, window, cx);
            }));
        if self.sidebar_thread_activity(workspace, &thread.id).has_plan {
            let workspace = workspace.to_owned();
            let session = thread.id.clone();
            let tool = crate::thread_info::ThreadTool::Plan;
            menu = menu.item(crate::menu_bar::item(&view, "thread-tool-plan", tool.label(), None,
                move |this, window, cx| {
                    let session = session.clone();
                    this.navigate_workspace(Some(workspace.clone()), move |this, _, cx| {
                        this.select_thread(session, cx);
                        this.open_thread_tool(tool, cx);
                    }, window, cx);
                }));
        }
        let mut commands = Vec::new();
        if !thread.archived {
            commands.push((if thread.pinned { tr!("threads-unpin") } else { tr!("threads-pinned") },
                ClientMsg::PinThread { id: thread.id.clone(), pinned: !thread.pinned }));
        }
        let blocked = !thread.archived && self.sidebar_thread_busy(Some(workspace), &thread.id, cx);
        let label = thread_archive_label(thread.archived, blocked,
            blocked && self.sidebar_background_wait_only(Some(workspace), &thread.id, cx));
        commands.push((label, ClientMsg::ArchiveThread { id: thread.id.clone(), archived: !thread.archived }));
        for (label, command) in commands {
            let workspace = workspace.to_owned();
            let archive = matches!(command, ClientMsg::ArchiveThread { archived: true, .. });
            let session = thread.id.clone();
            menu = menu.item(PopupMenuItem::new(label).disabled(archive && blocked).on_click({
                let view = view.clone();
                move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if archive && this.sidebar_thread_busy(Some(&workspace), &session, cx) {
                            return;
                        }
                        if this.negotiated_thread_edits() {
                            let desired = match &command {
                                ClientMsg::PinThread { pinned, .. } => ThreadEdit::Pinned(*pinned),
                                ClientMsg::ArchiveThread { archived, .. } => ThreadEdit::Archived(*archived),
                                _ => unreachable!(),
                            };
                            this.edit_thread(Some(&workspace), &session, desired, cx);
                        } else {
                            let command = command.clone();
                            this.navigate_workspace(Some(workspace.clone()), move |this, _, _| {
                                let _ = this.out.send(command);
                            }, window, cx);
                        }
                    });
                }
            }));
        }
        menu
    }

    fn begin_thread_rename(
        &mut self,
        id: String,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(thread) = self.threads.iter().find(|thread| thread.id == id) else { return };
        let section = ThreadSection::of(&self.thread_edits.visible_thread(self.workspaces.active.as_deref(), thread));
        let title = self.thread_edits.draft(self.workspaces.active.as_deref().unwrap_or_default(), &id)
            .map(str::to_owned).unwrap_or(title);
        self.set_thread_group_open(section, true, cx);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
        input.read(cx).focus_handle(cx).focus(window, cx);
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.commit_thread_title(cx);
            }
        })
        .detach();
        self.thread_title_edit = Some((id, input));
        cx.notify();
    }

    fn commit_thread_title(&mut self, cx: &mut Context<Self>) {
        let Some((id, input)) = &self.thread_title_edit else {
            return;
        };
        let title = input.read(cx).value().to_string();
        if !title.trim().is_empty() {
            let id = id.clone();
            self.thread_title_edit = None;
            self.edit_thread(None, &id, ThreadEdit::Title(title), cx);
            cx.notify();
        }
    }

    pub(super) fn deck_title(&self, path: &str) -> String {
        if let Some((workspace, deck)) = path.split_once(':') {
            if let Some(entry) = self.workspaces.entries.iter().find(|entry| entry.id == workspace) {
                return format!("{} · {deck}", entry.title);
            }
        }
        let title = self.tabs
            .iter()
            .find(|tab| Self::tab_attachment(tab) == Some(path))
            .map(|tab| tab.title.clone())
            .or_else(|| {
                self.tabs
                    .iter()
                    .flat_map(|tab| &tab.papers)
                    .find(|paper| paper.decks.iter().any(|deck| deck == wire_deck(path)))
                    .map(|paper| paper.name.clone())
            })
            .unwrap_or_else(|| path.to_owned());
        crate::materials::plain_document_title(&title)
    }

    pub(super) fn render_workspace_threads(
        &self, background: Option<&str>, threads: &[ThreadView], row_width: Pixels,
        items: impl IntoIterator<Item = AnyElement>, window: &Window, cx: &mut Context<Self>,
        guide: &TreeGuide,
    ) -> impl IntoElement {
        let workspace = background.or(self.workspaces.active.as_deref());
        let threads = apply_thread_order(threads, self.workspace_thread_order(workspace));
        let active_drag = self.sidebar.thread_drag.as_ref()
            .filter(|_| background.is_none())
            .filter(|_| cx.has_active_drag())
            .and_then(|preview| preview.upgrade())
            .and_then(|preview| {
                let drag = &preview.read(cx).drag;
                (drag.workspace == self.workspaces.active).then(|| drag.clone())
            });
        let is_dragged = |thread: &ThreadView| active_drag.as_ref().is_some_and(|drag| drag.id == thread.id);
        let threads: Vec<_> = threads.into_iter()
            .filter(|thread| !self.thread_row_closed(background, &thread.id))
            .map(|thread| self.thread_edits.visible_thread(workspace, thread))
            .collect();
        let visible = threads.iter().map(|thread| thread.as_ref());
        let current = visible.clone().filter(|thread| !thread.archived);
        let archived = visible.filter(|thread| thread.archived);
        let mut list = v_flex()
            .children(current.clone().filter(|thread| thread.pinned)
                .chain(current.filter(|thread| !thread.pinned))
                .map(|thread| self.render_thread(background, thread, is_dragged(thread), row_width, window, cx, guide)))
            .children(items);
        let archive = archive_section(
            archived.clone().next().is_some(),
            active_drag.as_ref().is_some_and(|drag| drag.can_archive(workspace)),
        );
        if self.protocol >= 7 && archive != ArchiveSection::Hidden {
            let open = self.workspace_thread_group(workspace, ThreadSection::Archived);
            let highlight = cx.theme().link.opacity(THREAD_ARCHIVE_HIGHLIGHT_OPACITY);
            let foreground = cx.theme().foreground;
            let workspace = workspace.map(str::to_owned);
            let archive_workspace = workspace.clone();
            let archive_guide = TreeGuide::default();
            let target = if archive == ArchiveSection::Header {
                let id = background.map_or_else(|| "archived-threads-toggle".to_owned(),
                    |id| format!("archived-threads-toggle-{id}"));
                h_flex().id(id).relative().min_h(crate::sidebar::TREE_ROW_PITCH)
                    .gap(TREE_NAME_GAP).cursor_pointer().aria_expanded(open)
                    .text_sm().line_height(UI_LINE_HEIGHT).text_color(cx.theme().muted_foreground)
                    .when(self.workspace_tree_nested(), |row| row.child(guide.branch()))
                    .child(archive_guide.disclosure(open, cx)
                        .id(background.map_or_else(|| "archived-threads-arrow".to_owned(),
                            |id| format!("archived-threads-arrow-{id}"))))
                    .child(div().id("archived-threads-label").child(tr!("threads-archive")))
                    .child(div().id("archived-threads-rule").ml_1().flex_1().h(px(1.)).bg(cx.theme().sidebar_border))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let group = ThreadSection::Archived;
                        let open = this.workspace_thread_group(archive_workspace.as_deref(), group);
                        this.set_workspace_thread_group(archive_workspace.clone(), group, !open, cx);
                    }))
            } else {
                div().id("archived-threads-drop-zone")
                    .mx(SIDEBAR_ROW_INSET).px_2().py_1()
                    .rounded_sm().border_1().border_dashed().border_color(cx.theme().border)
                    .text_sm().text_color(cx.theme().muted_foreground)
                    .child(tr!("threads-archive-drop-zone"))
            };
            let target = target.can_drop(move |drag, _, _| drag.downcast_ref::<ThreadDrag>().is_some_and(|drag| {
                    drag.can_archive(workspace.as_deref())
                }))
                .drag_over::<ThreadDrag>(move |style, _, _, _| style.bg(highlight).text_color(foreground))
                .on_drop(cx.listener(|this, drag: &ThreadDrag, _, cx| {
                    if drag.can_archive(this.workspaces.active.as_deref())
                        && !this.sidebar_thread_busy(None, &drag.id, cx)
                        && this.threads.iter().any(|thread| thread.id == drag.id && !thread.archived)
                    {
                        this.edit_thread(None, &drag.id, ThreadEdit::Archived(true), cx);
                    }
                }));
            list = list.child(target).when(open, |list| {
                let width = row_width - crate::sidebar::TREE_CHILD_INDENT;
                list.child(archive_guide.children(true, cx).children(archived.map(|thread| {
                    self.render_thread(background, thread, is_dragged(thread), width, window, cx, &archive_guide)
                })))
            });
        }
        list
    }

    pub(super) fn on_client_command(&mut self, command: ClientCommand, cx: &mut Context<Self>) {
        match command {
            ClientCommand::ReorderThread { id, target, after } => self.reorder_thread(&id, &target, after, cx),
            ClientCommand::SetGroupState { group, open } => self.set_thread_group_open(group, open, cx),
        }
    }

    fn reorder_thread(&mut self, id: &str, target: &str, after: bool, cx: &mut Context<Self>) {
        let threads = apply_thread_order(&self.threads, self.thread_manual_order());
        if let Some(order) = move_thread_in_order(threads, id, target, after) {
            self.remember_thread_manual_order(order);
            cx.notify();
        }
    }

    fn move_thread_with_key(&mut self, id: &str, down: bool, cx: &mut Context<Self>) {
        let Some(thread) = self.threads.iter().find(|thread| thread.id == id) else { return };
        let section = ThreadSection::of(thread);
        let threads = apply_thread_order(&self.threads, self.thread_manual_order());
        let siblings: Vec<_> = threads.iter().filter(|thread| ThreadSection::of(thread) == section).collect();
        let Some(index) = siblings.iter().position(|thread| thread.id == id) else { return };
        if let Some(target) = index.checked_add_signed(if down { 1 } else { -1 })
            .and_then(|index| siblings.get(index))
        {
            let target = target.id.clone();
            self.reorder_thread(id, &target, down, cx);
        }
    }

    pub(super) fn active_sidebar_threads(&self) -> &[ThreadView] {
        self.loading_sidebar_workspace()
            .and_then(|id| self.workspaces.sidebar_listings.get(id))
            .map_or(&self.threads, |cached| &cached.threads)
    }

    fn loading_sidebar_workspace(&self) -> Option<&str> {
        self.workspaces.active.as_deref().filter(|id| {
            !self.threads_loaded && self.workspaces.sidebar_listings.contains_key(*id)
        })
    }

    fn sidebar_thread_activity(&self, workspace: &str, id: &str) -> fuzukue_proto::SidebarThreadActivity {
        self.workspaces.sidebar_listings.get(workspace)
            .and_then(|listing| listing.activity.get(id)).copied().unwrap_or_default()
    }

    fn sidebar_thread_needs_input(&self, background: Option<&str>, id: &str, cx: &gpui_kit::App) -> bool {
        if let Some(pending) = background.or(self.workspaces.active.as_deref())
            .and_then(|workspace| self.sidebar.pending_attention.get(workspace))
        {
            return pending.contains_key(id);
        }
        let cached = background.or_else(|| self.loading_sidebar_workspace());
        cached.map_or_else(|| self.thread_needs_input(id, cx), |workspace| {
            self.sidebar_thread_activity(workspace, id).needs_input
        })
    }

    pub(super) fn sidebar_thread_status(&self, workspace: Option<&str>, id: &str, cx: &gpui_kit::App) -> (bool, bool) {
        let needs_input = self.sidebar_thread_needs_input(workspace, id, cx);
        if let Some(workspace) = workspace.or_else(|| self.loading_sidebar_workspace()) {
            let status = self.sidebar_thread_activity(workspace, id);
            (status.running, status.waiting || needs_input)
        } else {
            (self.thread_working(id) && !self.thread_usage_paused(id), self.thread_waiting(id) || needs_input)
        }
    }

    pub(super) fn sidebar_background_wait_only(&self, workspace: Option<&str>, id: &str, cx: &gpui_kit::App) -> bool {
        if self.sidebar_thread_needs_input(workspace, id, cx) {
            return false;
        }
        if let Some(workspace) = workspace.or_else(|| self.loading_sidebar_workspace()) {
            let status = self.sidebar_thread_activity(workspace, id);
            !status.running && status.background_wait_only
        } else {
            !self.thread_working(id) && !self.thread_usage_paused(id)
                && self.chat_waiting.background_wait_only(id)
        }
    }

    pub(super) fn sidebar_thread_busy(&self, workspace: Option<&str>, id: &str, cx: &gpui_kit::App) -> bool {
        let (running, waiting) = self.sidebar_thread_status(workspace, id, cx);
        running || waiting
    }

    pub(super) fn render_thread(
        &self, background: Option<&str>, thread: &ThreadView, is_dragged: bool,
        row_width: Pixels, window: &Window, cx: &mut Context<Self>, guide: &TreeGuide,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let diary = background.or(self.workspaces.active.as_deref()) == Some(fuzukue_proto::DIARY_WORKSPACE);
        let workspace_id = background.or(self.workspaces.active.as_deref());
        let selected = if let Some((workspace, session)) = &self.workspaces.pending_thread {
            workspace_id == Some(workspace.as_str()) && thread.id == *session
        } else {
            background.is_none() && thread.id == self.active && !self.settings_open
                && matches!(self.right, crate::RightPane::None | crate::RightPane::ThreadTool(_))
        };
        let (running, waiting) = self.sidebar_thread_status(background, &thread.id, cx);
        let needs_input = self.sidebar_thread_needs_input(background, &thread.id, cx);
        let busy = running || waiting;
        let mark = if thread.archived {
            Symbol::Archive
        } else if thread.pinned {
            Symbol::Pin
        } else {
            Symbol::MessageSquare
        };
        let id = thread.id.clone();
        let nested = diary || thread.archived || self.workspace_tree_nested();
        if let Some((_, input)) = self
            .thread_title_edit
            .as_ref()
            .filter(|(editing, _)| background.is_none() && editing == &id)
        {
            return v_flex().child(Input::new(input)).child(
                h_flex()
                    .px_2()
                    .gap_2()
                    .text_xs()
                    .child(
                        div()
                            .id("save-thread-title")
                            .cursor_pointer()
                            .text_color(theme.link)
                            .child(tr!("threads-save"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.commit_thread_title(cx)),
                            ),
                    )
                    .child(
                        div()
                            .id("cancel-thread-title")
                            .cursor_pointer()
                            .child(tr!("threads-cancel"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.thread_title_edit = None;
                                    cx.notify();
                                }),
                            ),
                    ),
            );
        }
        let focus = self.sidebar.thread_focus[&(background.map(str::to_owned), id.clone())].clone();
        let section = ThreadSection::of(thread);
        let workspace = background.map(str::to_owned);
        let drag = ThreadDrag { id: id.clone(), workspace: workspace.clone().or_else(|| self.workspaces.active.clone()), section };
        let title = SharedString::from(crate::thread_title(thread).to_owned());
        let preview_title = title.clone();
        let drag_view = cx.weak_entity();
        let drag_focus = focus.clone();
        let select_id = id.clone();
        let keyboard_id = id.clone();
        let mark_color = if needs_input { theme.link } else { theme.muted_foreground };
        let mark_icon = mark.tinted(mark_color).flex_none();
        let materials_guide = TreeGuide::default();
        let has_documents = self.has_sidebar_materials(background, Some(&id));
        let open = if let Some(workspace) = background {
            !self.workspaces.saved.get(workspace).is_some_and(|saved| saved.sidebar.closed_threads.contains(&id))
        } else {
            !self.sidebar.closed_threads.contains(&id)
        };
        let toggle = id.clone();
        let toggle_workspace = workspace.clone();
        let select_workspace = workspace.clone();
        let keyboard_workspace = workspace.clone();
        let close_workspace = workspace.clone();
        let disclosure = materials_guide.disclosure(open, cx)
            .id(format!("thread-documents-toggle-{id}")).cursor_pointer()
            .aria_label(tr!("thread-documents")).aria_expanded(open)
            .on_click(cx.listener(move |this, _, _, cx| {
                let closed = if let Some(workspace) = &toggle_workspace {
                    &mut this.workspaces.saved.entry(workspace.clone()).or_default().sidebar.closed_threads
                } else {
                    &mut this.sidebar.closed_threads
                };
                if !closed.remove(&toggle) {
                    closed.insert(toggle.clone());
                }
                cx.notify();
            }));
        let hover_key = (workspace.clone(), id.clone());
        let hovered = !window.last_input_was_touch() && self.sidebar.hovered_thread.as_ref() == Some(&hover_key);
        let menu_open = self.sidebar.thread_menu_owner.as_ref() == Some(&hover_key);
        let materials_open = self.thread_materials_open(workspace.as_deref(), &id);
        let show_actions = selected || hovered || menu_open || materials_open;

        let intake = SHOW_SIDEBAR_INTAKE.then(|| self.intake_badge(thread, cx)).flatten();
        let badge_width = if intake.is_some() { px(6.) + TREE_NAME_GAP } else { px(0.) };
        let date = (diary && !show_actions && !busy).then(|| crate::diary::date_label(thread.updated)).flatten();
        let date_width = date.as_ref().map_or(px(0.), |date| {
            self.sidebar_name_width(date.clone().into(), window) + window.rem_size() * 0.5
        });
        let show_close = show_actions && (!busy || needs_input);
        let control_count = 2 * u8::from(show_actions) + u8::from(busy) + u8::from(show_close);
        let controls_width = badge_width + date_width + TREE_ROW_HEIGHT * f32::from(control_count);
        let name_width = row_width - crate::sidebar::TREE_LEADING_WIDTH - TREE_NAME_GAP - window.rem_size() * 0.25;
        let title_lines = self.sidebar_title(
            format!("thread-row-title-{id}"), title.clone(), name_width, controls_width, !diary, window,
        )
            .when(!self.sidebar_popup_open() && (title.contains('\n')
                || self.sidebar_name_width(title.clone(), window) + controls_width > name_width), |name| {
                let title = title.clone();
                name.tooltip(move |window, cx| Tooltip::new(title.clone()).max_w(px(360.)).build(window, cx))
            });
        let content = h_flex()
            .id("thread-select")
            .track_focus(&focus)
            .rounded_sm()
            .focus_visible(|content| content.bg(theme.sidebar_foreground.opacity(0.10)))
            .flex_1()
            .self_stretch()
            .min_w_0()
            .items_start()
            .gap(TREE_NAME_GAP)
            .when(has_documents, |content| content.pl(TREE_NAME_GAP))
            .pr_1()
            .cursor_pointer()
            .aria_label(title.clone())
            .when(!diary, |content| content.aria_description(tr!("threads-reorder", shortcut = if cfg!(target_os = "macos") {
                "⌘⇧↑/↓"
            } else {
                "Ctrl+Shift+↑/↓"
            })))
            .children((!has_documents).then(|| crate::sidebar::tree_first_line().child(
                sidebar_icon(mark_icon).w(TREE_ROW_HEIGHT)
                    .mr(crate::sidebar::TREE_LEADING_WIDTH - TREE_ROW_HEIGHT)
                    .pl(SIDEBAR_ROW_INSET * 2. - px(16.))
                    .id(format!("thread-row-icon-{id}"))
                    .when(needs_input, |icon| icon.tooltip(|window, cx| {
                        Tooltip::new(tr!("threads-needs-response")).build(window, cx)
                    })),
            )))
            .child(title_lines)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_workspace_thread(select_workspace.clone(), select_id.clone(), window, cx);
            }))
            .when(background.is_none() && !diary, |content| content.on_drag(drag, move |drag, cursor_offset, window, cx| {
                drag_focus.focus(window, cx);
                let preview = cx.new(|_| ThreadDragPreview {
                    drag: drag.clone(),
                    title: preview_title.clone(),
                    icon: mark,
                    cursor_offset,
                });
                let _ = drag_view.update(cx, |this, _| {
                    this.sidebar.thread_drag = Some(preview.downgrade());
                });
                // GPUI can discard a rejected drop without redrawing the source row.
                window.observe_release(&preview, cx, |_, window, _| window.refresh()).detach();
                preview
            }))
            .capture_key_down(cx.listener(move |this, event: &gpui_kit::KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                match key.key.as_str() {
                    "up" | "down" if key.modifiers.secondary(cx) && key.modifiers.shift
                        && key.modifiers.number_of_modifiers() == 2 && keyboard_workspace.is_none() && !diary => {
                        this.move_thread_with_key(&keyboard_id, key.key == "down", cx);
                    }
                    "enter" | "space" if key.modifiers.number_of_modifiers() == 0 => {
                        this.select_workspace_thread(keyboard_workspace.clone(), keyboard_id.clone(), window, cx);
                    }
                    "escape" if this.sidebar.thread_drag.as_ref().is_some_and(|preview| preview.upgrade().is_some())
                        && cx.stop_active_drag(window) => {}
                    _ => return,
                }
                cx.stop_propagation();
            }));

        let approvals = if background.is_none() { self.approval_count(&id) } else { 0 };
        let activity = busy.then(|| {
            h_flex().id(format!("thread-busy-{id}"))
                .size(TREE_ROW_HEIGHT).justify_center().flex_none()
                .when(running, |slot| slot.child(super::chat::activity_spinner(format!("thread-spinner-{id}"), mark_color)))
                .when(!running, |slot| slot.child(Symbol::Pause.tinted(mark_color).size(px(14.))))
                .when(needs_input, |slot| {
                    let label = if approvals > 0 { tr!("approval-dock-pending-badge", count = approvals) }
                        else { tr!("threads-needs-response").to_owned() };
                    slot.aria_label(label.clone())
                        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                })
        });
        let view = cx.weak_entity();
        let menu_owner_view = view.clone();
        let menu_owner = hover_key.clone();
        let menu_id = id.clone();
        let menu_workspace = workspace.clone();
        let menu = tree_row_button(format!("thread-menu-{id}"), Symbol::Ellipsis, tr!("threads-thread-actions"), cx)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
                let Some(entity) = view.upgrade() else { return menu };
                let workbench = entity.read(cx);
                if let Some(workspace) = &menu_workspace {
                    let Some(thread) = workbench.workspaces.sidebar_listings.get(workspace)
                        .and_then(|listing| listing.threads.iter().find(|thread| thread.id == menu_id)) else { return menu };
                    return workbench.background_thread_menu(menu, workspace, thread, view.clone(), cx);
                }
                let Some(thread) = workbench.active_sidebar_threads().iter().find(|thread| thread.id == menu_id) else {
                    return menu;
                };
                let build = workbench.thread_menu(menu, thread, true, view.clone(), cx);
                build(window, cx)
            })
            .on_open_change(move |open, _, cx| {
                let _ = menu_owner_view.update(cx, |this, cx| {
                    if *open {
                        this.close_sidebar_menu(cx);
                        this.sidebar.thread_menu_owner = Some(menu_owner.clone());
                    } else if this.sidebar.thread_menu_owner.as_ref() == Some(&menu_owner) {
                        this.sidebar.thread_menu_owner = None;
                    }
                    cx.notify();
                });
            });
        let drop_targets = [false, true].map(|after| {
            let (target_id, workspace) = (id.clone(), self.workspaces.active.clone());
            let drop_id = target_id.clone();
            let line = theme.link;
            div().id(if after { "thread-drop-after" } else { "thread-drop-before" })
                .absolute().left_0().right_0().h(relative(0.5))
                .map(|half| if after { half.bottom_0().border_b_1() } else { half.top_0().border_t_1() })
                .border_color(transparent_black())
                .can_drop(move |drag, _, _| drag.downcast_ref::<ThreadDrag>().is_some_and(|drag| {
                    drag.can_reorder(workspace.as_deref(), section, &target_id)
                }))
                .drag_over::<ThreadDrag>(move |style, _, _, _| style.border_color(line))
                .on_drop(cx.listener(move |this, drag: &ThreadDrag, _, cx| {
                    this.reorder_thread(&drag.id, &drop_id, after, cx);
                }))
        });
        let close_id = id.clone();
        let close = tree_row_button(format!("thread-close-button-{id}"), Symbol::X, tr!("sidebar-close-thread"), cx)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                if this.active == close_id
                    && close_workspace.as_ref().is_none_or(|id| this.workspaces.active.as_ref() == Some(id))
                {
                    this.select_sidebar_thread(String::new(), window, cx);
                }
                this.close_thread_row(close_workspace.as_deref(), &close_id, cx);
                cx.notify();
            }));
        let right = h_flex().id(format!("thread-row-controls-{id}"))
            .justify_end().min_h(TREE_ROW_HEIGHT).flex_none()
            .children(intake.map(|mark| div().mr(TREE_NAME_GAP).child(mark)))
            .when(show_actions, |controls| controls
                .child(self.thread_materials_button(thread, workspace, cx))
                .child(menu))
            .children(activity)
            .children(date.map(|date| div().px_1().text_xs().text_color(theme.muted_foreground).child(date)))
            .children(show_close.then_some(close))
            .absolute().right_0().bottom(crate::sidebar::TREE_ROW_PADDING)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        v_flex().child(
            v_flex().id(format!("thread-row-all-{id}")).relative().min_w_0().rounded_md()
                .children(selected.then(|| crate::sidebar::tree_selection(nested, theme.muted)
                    .id(format!("thread-row-selection-{id}"))))
                .when(is_dragged, |row| row.opacity(THREAD_DRAG_SOURCE_OPACITY))
                .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                    if *hovering {
                        this.sidebar.hovered_thread = Some(hover_key.clone());
                    } else if this.sidebar.hovered_thread.as_ref() == Some(&hover_key) {
                        this.sidebar.hovered_thread = None;
                    }
                    cx.notify();
                }))
                .child(h_flex().relative().min_h(crate::sidebar::TREE_ROW_PITCH).min_w_0().items_stretch()
                    .when(nested, |row| row.child(guide.branch()))
                    .children(has_documents.then_some(disclosure))
                    .child(content))
                .children((controls_width > px(0.)).then_some(right))
                .when(background.is_none() && cx.has_active_drag(), |row| row.children(drop_targets)),
        ).children((has_documents && open).then(|| {
            self.render_workspace_material_tabs(background, &id, row_width, window, cx, &materials_guide)
        }))
    }
}

#[cfg(test)]
mod order_tests {
    use super::*;

    fn thread(id: &str, pinned: bool, archived: bool) -> ThreadView {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "updated": 0, "pinned": pinned, "archived": archived,
        })).unwrap()
    }

    #[test]
    fn manual_order_uses_saved_positions_and_keeps_new_threads_at_the_top() {
        let threads = [
            thread("newest", false, false),
            thread("second", false, false),
            thread("also-new", false, false),
            thread("first", false, false),
        ];
        let order = ["deleted".into(), "first".into(), "second".into()];
        let ids: Vec<_> = apply_thread_order(&threads, &order).into_iter()
            .map(|thread| thread.id.as_str()).collect();
        assert_eq!(ids, ["newest", "also-new", "first", "second"]);
    }

    #[test]
    fn manual_order_moves_before_or_after_targets_in_the_same_section() {
        let threads = [
            thread("a", false, false),
            thread("b", false, false),
            thread("c", false, false),
            thread("pinned", true, false),
            thread("archived", false, true),
        ];
        let move_to = |id, target, after| move_thread_in_order(threads.iter().collect(), id, target, after);
        assert_eq!(move_to("a", "c", true).unwrap(), ["b", "c", "a", "pinned", "archived"]);
        assert_eq!(move_to("c", "a", false).unwrap(), ["c", "a", "b", "pinned", "archived"]);
        assert_eq!(move_to("a", "b", false), None);
        assert_eq!(move_to("a", "a", true), None);
        assert_eq!(move_to("a", "pinned", true), None);
        assert_eq!(move_to("a", "archived", false), None);
    }

    #[test]
    fn archive_section_tracks_archived_threads_and_eligible_drags() {
        assert_eq!(archive_section(false, false), ArchiveSection::Hidden);
        assert_eq!(archive_section(true, false), ArchiveSection::Header);
        assert_eq!(archive_section(false, true), ArchiveSection::DropZone);
        assert_eq!(archive_section(false, false), ArchiveSection::Hidden);
        assert_eq!(archive_section(true, true), ArchiveSection::Header);
    }

    #[test]
    fn thread_drop_targets_respect_the_workspace_and_section() {
        let current = ThreadDrag { id: "a".into(), workspace: Some("project".into()), section: ThreadSection::Current };
        assert!(current.can_archive(Some("project")));
        assert!(!current.can_archive(Some("other")));
        assert!(!current.can_archive(None));
        assert!(current.can_reorder(Some("project"), ThreadSection::Current, "b"));
        assert!(!current.can_reorder(Some("project"), ThreadSection::Current, "a"));
        assert!(!current.can_reorder(Some("project"), ThreadSection::Pinned, "b"));
        assert!(!current.can_reorder(Some("other"), ThreadSection::Current, "b"));

        let pinned = ThreadDrag { section: ThreadSection::Pinned, ..current.clone() };
        assert!(pinned.can_archive(Some("project")));
        let archived = ThreadDrag { workspace: None, section: ThreadSection::Archived, ..current };
        assert!(!archived.can_archive(None));
        assert!(archived.can_reorder(None, ThreadSection::Archived, "b"));
    }
}
