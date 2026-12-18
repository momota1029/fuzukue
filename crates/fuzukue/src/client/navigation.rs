//! Local navigation only. Tab order, subscriptions and draft protection belong
//! to the existing tab session, even when the sidebar isn't being drawn.
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{EditorTab, EditorTabTarget};
use gpui_kit::{
    base::{Disableable as _, Selectable as _},
    component::{
        button::ButtonVariants as _,
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex, ActiveTheme as _, Icon, WindowExt as _,
    },
    div,
    prelude::*,
    px, Context, Entity, EntityId, Focusable as _, Keystroke, Point, Role, ScrollHandle,
    WeakEntity, Window,
};

use crate::{
    composing,
    sidebar::icon_for,
    sizes::{dialog_title, touch_button, CONTROL_HEIGHT},
    tabs::Tab,
    Client, RightArea,
};

const BOOK: &[u8] = include_bytes!("../../assets/icons/book-open.svg");
const BACK: &[u8] = include_bytes!("../../assets/icons/arrow-left.svg");
const LIST: &[u8] = include_bytes!("../../assets/icons/layout-list.svg");
const FOLDER: &[u8] = include_bytes!("../../assets/icons/folder.svg");

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Controls {
    Icons,
    Text,
    Full,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Editor(EditorTab),
    Files(EntityId),
    Desk,
}

// Most recent last. Visiting Home never breaks an A/B pair. A desk editor
// participates only until the user returns to its live section or review.
#[derive(Default)]
pub(super) struct WorkHistory(Vec<Place>);

impl WorkHistory {
    pub(super) fn visit(&mut self, place: Place) {
        self.forget(&place);
        self.0.push(place);
    }

    pub(super) fn forget(&mut self, place: &Place) {
        self.0.retain(|p| p != place);
    }

    pub(super) fn reconcile(&mut self, tabs: &[Tab]) {
        self.0.retain(|place| match place {
            Place::Editor(opening) => tabs.iter().any(|tab| tab.opening == *opening),
            _ => true,
        });
    }

    fn previous(&self, current: Option<&Place>) -> Option<&Place> {
        self.0.iter().rev().find(|p| Some(*p) != current)
    }
}

impl Client {
    fn current_place(&self) -> Option<Place> {
        if self.sidebar_search.visible || self.right_area == Some(RightArea::History) {
            None
        } else if self.research.active {
            Some(Place::Desk)
        } else if let Some(id) = self.files_panes.active {
            Some(Place::Files(id))
        } else {
            self.active_tab
                .map(|i| Place::Editor(self.tabs[i].opening.clone()))
        }
    }

    pub(super) fn previous_place(&self) -> Option<&Place> {
        self.work_history.previous(self.current_place().as_ref())
    }

    fn is_open(&self, place: &Place) -> bool {
        match place {
            Place::Editor(opening) => self.tabs.iter().any(|t| t.opening == *opening),
            Place::Files(id) => self
                .files_panes
                .tabs
                .iter()
                .any(|tab| tab.entity_id() == *id),
            Place::Desk => self.research.open,
        }
    }

    // Resolve a snapshot by opening (including generation), never by row
    // number. Another window can close, restore or reorder tabs meanwhile.
    fn navigate(&mut self, place: &Place, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_request.is_some()
            || self.folder_picker.is_some()
            || window.has_marked_text(cx)
        {
            return;
        }
        match place {
            Place::Editor(opening) => {
                let Some(index) = self.tabs.iter().position(|t| &t.opening == opening) else {
                    return;
                };
                if self.tab_busy && self.activating.is_none() {
                    return;
                }
                // Supersede a still-pending desk resource check.
                self.local_selection_version += 1;
                self.activate_tab(index, window, cx);
            }
            Place::Files(id) => self.activate_files(*id, window, cx),
            Place::Desk if self.research.open => self.open_research(false, window, cx),
            _ => {}
        }
    }

    pub(super) fn previous_work(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(place) = self.previous_place().cloned() {
            self.navigate(&place, window, cx);
        }
    }

    pub(super) fn navigation_shortcut(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mods = key.modifiers;
        if !mods.control || mods.alt || mods.platform {
            return false;
        }
        let action: fn(&mut Client, &mut Window, &mut Context<Client>) =
            match (mods.shift, key.key.as_str()) {
                (false, "tab") if self.previous_place().is_some() => Self::previous_work,
                (true, "h" | "H") => Self::workspace_home,
                (true, "o" | "O") => Self::switch_work,
                _ => return false,
            };
        if window.has_marked_text(cx) {
            return false;
        }
        action(self, window, cx);
        window.prevent_default();
        true
    }

    pub(super) fn workspace_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.has_marked_text(cx) {
            self.open_research(true, window, cx);
        }
    }

    // Keep the current file identifiable when the sidebar is hidden or
    // scrolled away. Don't construct every switcher row on each keystroke.
    fn work_caption(&self, cx: &Context<Self>) -> Option<String> {
        if self.sidebar_search.visible
            || self.research.active
            || self.right_area == Some(RightArea::History)
        {
            return None;
        }
        if let Some(tab) = self.files_panes.main() {
            return Some(tab.read(cx).sidebar_title());
        }
        let tab = &self.tabs[self.active_tab?];
        Some(self.contextual_tab_label(tab, cx))
    }

    pub(super) fn contextual_tab_label(&self, tab: &Tab, cx: &Context<Self>) -> String {
        let title = self.tab_label(tab, cx);
        let Some(doc) = &tab.document else {
            return title;
        };
        let path = &doc.locator.relative_path;
        let shared = self
            .tabs
            .iter()
            .filter_map(|t| t.document.as_ref())
            .filter(|other| other.id != doc.id && other.display_name == doc.display_name)
            .map(|other| {
                path.rsplit(['/', '\\'])
                    .zip(other.locator.relative_path.rsplit(['/', '\\']))
                    .take_while(|(a, b)| a == b)
                    .count()
            })
            .max();
        if let Some(parent) = shared.and_then(|n| path.rsplit(['/', '\\']).nth(n)) {
            return format!("{parent} · {title}");
        }
        title
    }

    pub(super) fn workspace_controls(
        &self,
        layout: Controls,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let labels = layout != Controls::Icons;
        let previous = self.previous_place();
        let target = match previous {
            Some(Place::Editor(opening)) => {
                self.tabs.iter().find(|t| t.opening == *opening).map(|t| {
                    t.document.as_ref().map_or_else(
                        || self.tab_label(t, cx),
                        |d| d.locator.relative_path.clone(),
                    )
                })
            }
            Some(Place::Files(id)) => self
                .files_panes
                .tabs
                .iter()
                .find(|t| t.entity_id() == *id)
                .map(|t| t.read(cx).sidebar_title()),
            Some(Place::Desk) => Some(self.locale.text("research-title").to_owned()),
            None => None,
        };
        let count = self.tabs.len() + self.files_panes.tabs.len() + usize::from(self.research.open);
        let control = |id, icon, label: Option<&'static str>, hint: String| {
            touch_button(id)
                .ghost()
                .when(layout != Controls::Text, |b| {
                    b.icon(Icon::default().data(icon))
                })
                .when_some(label.filter(|_| labels), |b, text| b.label(text))
                .tooltip(hint.clone())
                .accessibility_label(hint)
                .disabled(self.close_request.is_some())
        };
        let l = self.locale;
        let back = l.text("workspace-previous-hint");
        let caption = self.work_caption(cx);
        let mut hint = format!("{} · {count}", l.text("workspace-tabs-hint"));
        if let Some(name) = &caption {
            hint.push_str(&format!(" · {} · {name}", l.text("workspace-current")));
        }
        h_flex()
            .id("workspace-controls")
            .role(Role::Navigation)
            .aria_label(l.text("workspace-navigation"))
            .flex_none()
            .gap_1()
            .child(
                control(
                    "workspace-home",
                    BOOK,
                    Some(l.text("workspace-home")),
                    l.text("workspace-home-hint").into(),
                )
                .selected(self.current_place() == Some(Place::Desk))
                .on_click(cx.listener(|this, _, w, cx| this.workspace_home(w, cx))),
            )
            .child(
                control(
                    "workspace-previous",
                    BACK,
                    Some(l.text("workspace-previous")),
                    target.map_or_else(|| back.to_owned(), |name| format!("{back} · {name}")),
                )
                .disabled(
                    previous.is_none()
                        || self.close_request.is_some()
                        || (self.tab_busy && self.activating.is_none()),
                )
                .on_click(cx.listener(|this, _, w, cx| this.previous_work(w, cx))),
            )
            .child(
                control("workspace-tabs", LIST, None, hint)
                    .when(labels, |b| {
                        b.child(
                            v_flex()
                                // Keep Home and Previous stationary when the
                                // active title changes in the centered row.
                                .w(px(if layout == Controls::Text { 80. } else { 112. }))
                                .text_left()
                                .line_height(px(18.))
                                .child(format!("{}  {count}", l.text("workspace-tabs")))
                                .when_some(caption, |col, name| {
                                    col.child(
                                        div()
                                            .id("workspace-caption")
                                            .truncate()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(name),
                                    )
                                }),
                        )
                    })
                    .on_click(cx.listener(|this, _, w, cx| this.switch_work(w, cx))),
            )
    }

    fn open_items(&self, cx: &Context<Self>) -> Vec<Item> {
        let current = self.current_place();
        let chats = self.desk_chats();
        let mut hints = self.open_tab_hints(cx);
        let mut items = Vec::new();
        let mut push = |place: Place, icon, title: String, detail: String, path: String, dirty| {
            let mut notes = Vec::new();
            if Some(&place) == current.as_ref() {
                notes.push(self.locale.text("workspace-current"));
            }
            if dirty {
                notes.push(self.locale.text("editor-unsaved"));
            }
            if !detail.is_empty() && detail != title {
                notes.push(&detail);
            }
            items.push(Item {
                place,
                icon,
                title,
                detail: notes.join(" · "),
                path,
            });
        };
        for pinned in [true, false] {
            for (index, tab) in self
                .tabs
                .iter()
                .enumerate()
                .filter(|(_, t)| t.pinned == pinned)
            {
                let target = &tab.opening.target;
                let label = match target {
                    EditorTabTarget::Conversation { thread_id } => chats.get(thread_id).cloned(),
                    _ => None,
                };
                let path = tab
                    .document
                    .as_ref()
                    .map(|doc| doc.locator.relative_path.clone());
                push(
                    Place::Editor(tab.opening.clone()),
                    icon_for(target),
                    label.unwrap_or_else(|| self.tab_label(tab, cx)),
                    hints.remove(&index).unwrap_or_default(),
                    path.unwrap_or_default(),
                    tab.has_unsaved_changes(cx),
                );
            }
        }
        if self.research.open {
            push(
                Place::Desk,
                BOOK,
                self.locale.text("research-title").to_owned(),
                String::new(),
                String::new(),
                false,
            );
        }
        for (tab, label) in self
            .files_panes
            .tabs
            .iter()
            .zip(self.files_panes.labels(cx))
        {
            push(
                Place::Files(tab.entity_id()),
                FOLDER,
                label.title,
                label.detail,
                label.tooltip,
                false,
            );
        }
        items
    }

    pub(super) fn switch_work(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_request.is_some()
            || window.has_marked_text(cx)
            || window.has_active_dialog(cx)
        {
            return;
        }
        let owner = cx.weak_entity();
        let locale = self.locale;
        let items = self.open_items(cx);
        let sidebar = self.sidebar.visible();
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(locale.text("workspace-filter")));
        let picker = cx.new(|cx| {
            cx.subscribe(&input, |this: &mut Switcher, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.filter(cx);
                }
            })
            .detach();
            let handle = cx.weak_entity();
            let window_id = window.window_handle().window_id();
            let keys = cx.intercept_keystrokes(move |event, w, cx| {
                if w.window_handle().window_id() == window_id {
                    let _ = handle.update(cx, |this, cx| this.key(&event.keystroke, w, cx));
                }
            });
            cx.on_release(move |_, _| drop(keys)).detach();
            Switcher {
                owner,
                locale,
                input: input.clone(),
                sidebar,
                matches: (0..items.len()).collect(),
                items,
                selected: 0,
                scroll: ScrollHandle::new(),
                error: None,
            }
        });
        window.open_dialog(cx, move |dialog, w, _| {
            dialog
                .close_button(false)
                .title(dialog_title(
                    locale.text("workspace-tabs-title"),
                    locale.text("fuzukue-client-close"),
                ))
                .w(px(560.).min(w.viewport_size().width - px(24.)))
                .on_ok(|_, _, _| false)
                .child(picker.clone())
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
    }
}

struct Item {
    place: Place,
    icon: &'static [u8],
    title: String,
    detail: String,
    path: String,
}

impl Item {
    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.title.to_lowercase().contains(query)
            || self.detail.to_lowercase().contains(query)
            || self.path.to_lowercase().contains(query)
    }
}

struct Switcher {
    owner: WeakEntity<Client>,
    locale: Locale,
    input: Entity<InputState>,
    sidebar: bool,
    items: Vec<Item>,
    matches: Vec<usize>,
    selected: usize,
    scroll: ScrollHandle,
    error: Option<&'static str>,
}

impl Switcher {
    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_lowercase();
        self.matches = (0..self.items.len())
            .filter(|i| self.items[*i].matches(&query))
            .collect();
        self.selected = 0;
        self.error = None;
        self.scroll.set_offset(Point::default());
        cx.notify();
    }

    fn accept(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.items.get(index) else {
            return;
        };
        if composing(&self.input, w, cx) {
            return;
        }
        let _ = self.owner.update(cx, |client, cx| {
            if client.tab_busy || client.close_request.is_some() {
                self.error = Some("fuzukue-client-updating-tabs");
            } else if !client.is_open(&item.place) {
                self.error = Some("workspace-missing");
            } else {
                w.close_dialog(cx);
                client.navigate(&item.place, w, cx);
            }
        });
        cx.notify();
    }

    fn toggle_sidebar(&self, w: &mut Window, cx: &mut Context<Self>) {
        w.close_dialog(cx);
        let _ = self
            .owner
            .update(cx, |client, cx| client.toggle_sidebar(w, cx));
    }

    fn key(&mut self, stroke: &Keystroke, w: &mut Window, cx: &mut Context<Self>) {
        if !self.input.read(cx).focus_handle(cx).is_focused(w) || composing(&self.input, w, cx) {
            return;
        }
        let count = self.matches.len();
        match (stroke.modifiers.number_of_modifiers(), stroke.key.as_str()) {
            (1, "b") if stroke.modifiers.control => self.toggle_sidebar(w, cx),
            (0, "escape") => w.close_dialog(cx),
            (0, "enter") if count > 0 => self.accept(self.matches[self.selected], w, cx),
            (0, key @ ("up" | "down")) if count > 0 => {
                self.selected = if key == "up" {
                    (self.selected + count - 1) % count
                } else {
                    (self.selected + 1) % count
                };
                self.scroll.scroll_to_item(self.selected);
                cx.notify();
            }
            _ => return,
        }
        w.prevent_default();
        cx.stop_propagation();
    }
}

impl Render for Switcher {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = (w.viewport_size().height - px(280.)).clamp(px(88.), px(420.));
        let muted = cx.theme().muted_foreground;
        let status = self.error.or_else(|| {
            self.matches
                .is_empty()
                .then_some("fuzukue-client-search-empty")
        });
        let toggle = if self.sidebar {
            "workspace-hide-tabs"
        } else {
            "workspace-show-tabs"
        };
        v_flex()
            .id("workspace-switcher")
            .min_w_0()
            .gap_2()
            .child(
                Input::new(&self.input)
                    .id("workspace-query")
                    .h(CONTROL_HEIGHT)
                    .aria_label(self.locale.text("workspace-filter")),
            )
            .when_some(status, |body, key| {
                body.child(div().text_sm().child(self.locale.text(key)))
            })
            .child(
                v_flex()
                    .id("workspace-results")
                    .max_h(height)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(self.matches.iter().enumerate().map(|(row, &index)| {
                        let item = &self.items[index];
                        let name = [&item.title, &item.detail, &item.path]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .map(String::as_str)
                            .collect::<Vec<_>>()
                            .join(" · ");
                        touch_button(format!("workspace-result-{row}"))
                            .ghost()
                            .w_full()
                            .flex_none()
                            .h(px(52.))
                            .justify_start()
                            .icon(Icon::default().data(item.icon))
                            .selected(row == self.selected)
                            .accessibility_label(name.clone())
                            .tooltip(name)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .text_left()
                                    .line_height(px(19.))
                                    .child(div().truncate().child(item.title.clone()))
                                    .when(!item.detail.is_empty(), |col| {
                                        col.child(
                                            div()
                                                .truncate()
                                                .text_xs()
                                                .when(row != self.selected, |d| d.text_color(muted))
                                                .child(item.detail.clone()),
                                        )
                                    }),
                            )
                            .on_click(cx.listener(move |this, _, w, cx| this.accept(index, w, cx)))
                    })),
            )
            .child(
                touch_button("workspace-toggle-sidebar")
                    .ghost()
                    .label(self.locale.text(toggle))
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_sidebar(w, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(id: &str, generation: i64) -> Place {
        Place::Editor(EditorTab {
            target: EditorTabTarget::Document {
                document_id: id.to_owned(),
            },
            generation,
        })
    }

    #[test]
    fn previous_is_local_to_the_window_and_skips_the_desk() {
        let mut left = WorkHistory::default();
        let mut right = WorkHistory::default();
        let source = document("resolve", 1);
        let tests = document("tests", 2);
        let paper = document("paper", 3);
        let pdf = document("pdf", 4);
        left.visit(source.clone());
        left.visit(tests.clone());
        right.visit(paper.clone());
        right.visit(pdf.clone());
        assert_eq!(left.previous(Some(&Place::Desk)), Some(&tests));
        assert_eq!(left.previous(Some(&tests)), Some(&source));
        left.visit(source.clone());
        left.visit(source.clone());
        assert_eq!(left.previous(Some(&source)), Some(&tests));
        assert_eq!(right.previous(Some(&pdf)), Some(&paper));
        assert!(WorkHistory::default().previous(None).is_none());
    }

    #[test]
    fn returning_to_an_editor_consumes_its_temporary_desk_destination() {
        let mut history = WorkHistory::default();
        let chapter = document("chapter", 1);
        let source = document("source", 2);
        history.visit(chapter.clone());
        history.visit(source.clone());
        history.visit(Place::Desk);
        history.visit(source.clone());
        assert_eq!(history.previous(Some(&source)), Some(&Place::Desk));
        history.forget(&Place::Desk);
        assert_eq!(history.previous(Some(&Place::Desk)), Some(&source));
        assert_eq!(history.previous(Some(&source)), Some(&chapter));
    }

    #[test]
    fn closed_and_reopened_generations_are_not_return_destinations() {
        let mut history = WorkHistory::default();
        let older = document("one", 1);
        let closed = document("two", 2);
        let current = document("three", 3);
        history.visit(older.clone());
        history.visit(closed.clone());
        history.visit(current.clone());
        let tabs = [current.clone(), document("two", 4), older.clone()].map(|place| {
            let Place::Editor(opening) = place else {
                unreachable!()
            };
            Tab {
                opening,
                viewer: None,
                activity: Default::default(),
                last_activity: None,
                memo: None,
                document: None,
                error: None,
                pinned: false,
            }
        });
        history.reconcile(&tabs);
        assert_eq!(history.previous(Some(&current)), Some(&older));
        history.forget(&older);
        assert_eq!(history.previous(Some(&current)), None);
    }

    #[test]
    fn filter_uses_paths_for_same_named_chapters_without_changing_order() {
        let items = (1..=40)
            .map(|part| Item {
                place: document(&part.to_string(), part),
                icon: BOOK,
                title: "Chapter.md".into(),
                detail: "Markdown".into(),
                path: format!("Field Guide/Part {part:02}/Drafts/Chapter.md"),
            })
            .collect::<Vec<_>>();
        assert!(items.iter().all(|item| item.matches("chapter")));
        let matches = items
            .iter()
            .filter(|item| item.matches("part 02"))
            .collect::<Vec<_>>();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].place, document("2", 2));
        assert_eq!(items[39].place, document("40", 40));
    }
}
