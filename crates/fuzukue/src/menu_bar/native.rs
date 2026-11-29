use gpui_kit::base::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::{Action, AnyWindowHandle, App, Context, Entity, KeyBinding, Menu, MenuItem, Window};

use crate::Workbench;

gpui_kit::actions!(fuzukue, [QuitApplication]);

use super::entry::{MenuCallback, MenuCommand, MenuEntry, MenuShortcut};
use super::Menu as Group;

impl MenuShortcut {
    const ALL: [Self; 4] = [Self::OpenFile, Self::Search, Self::QuoteReply, Self::Screenshot];

    fn binding(self) -> &'static str {
        match self {
            Self::OpenFile => "cmd-o",
            Self::Search => "cmd-k",
            Self::QuoteReply => "ctrl-shift-q",
            Self::Screenshot => "ctrl-shift-s",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Action)]
#[action(namespace = fuzukue, no_json)]
enum RunMenuItem {
    Shortcut(MenuShortcut),
    Item { revision: u64, index: usize },
}

// AppKit asks GPUI whether an action has a listener when validating a menu.
// Give disabled commands an action with no listener, even when they have a key equivalent.
#[derive(Clone, Debug, PartialEq, Eq, Action)]
#[action(namespace = fuzukue, no_json)]
struct UnavailableMenuItem(Option<MenuShortcut>);

#[derive(Default)]
pub(super) struct NativeMenu {
    groups: Option<[Vec<MenuEntry>; Group::ALL.len()]>,
    revision: u64,
}

impl NativeMenu {
    pub(super) fn update(
        &mut self,
        groups: [Vec<MenuEntry>; Group::ALL.len()],
    ) -> Option<Vec<Menu>> {
        let unchanged = self.groups.as_ref().is_some_and(|previous| {
            previous.iter().zip(&groups).all(|(a, b)| same_presentation(a, b))
        });
        // The visible menu may be identical after a thread change, while its
        // callbacks now refer to a different thread.
        let menus = if unchanged {
            None
        } else {
            self.revision += 1;
            Some(self.menus(&groups))
        };
        self.groups = Some(groups);
        menus
    }

    fn menus(&self, groups: &[Vec<MenuEntry>; Group::ALL.len()]) -> Vec<Menu> {
        let mut index = 0;
        let mut menus = vec![Menu::new("fuzukue")
            .items([MenuItem::action(tr!("menu-quit-app"), QuitApplication)])];
        for (group, entries) in Group::ALL.into_iter().zip(groups) {
            let mut items = native_items(entries, self.revision, &mut index);
            if group == Group::Edit {
                items.extend([
                    MenuItem::separator(),
                    MenuItem::action(tr!("menu-undo"), Undo),
                    MenuItem::action(tr!("menu-redo"), Redo),
                    MenuItem::separator(),
                    MenuItem::action(tr!("menu-cut"), Cut),
                    MenuItem::action(tr!("menu-copy"), Copy),
                    MenuItem::action(tr!("menu-paste"), Paste),
                    MenuItem::action(tr!("menu-select-all"), SelectAll),
                ]);
            }
            menus.push(Menu::new(tr!(group.id())).items(items));
        }
        menus
    }

    fn command(&self, action: RunMenuItem) -> Option<MenuCallback> {
        if matches!(action, RunMenuItem::Item { revision, .. } if revision != self.revision) {
            return None;
        }
        let mut index = 0;
        self.groups.as_ref()?.iter()
            .find_map(|items| find_command(items, action, &mut index))
            .filter(|command| !command.disabled)
            .map(|command| command.run.clone())
    }
}

fn same_presentation(a: &[MenuEntry], b: &[MenuEntry]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| match (a, b) {
        (MenuEntry::Separator, MenuEntry::Separator) => true,
        (MenuEntry::Label(a), MenuEntry::Label(b)) => a == b,
        (MenuEntry::Submenu(a, left), MenuEntry::Submenu(b, right)) => {
            a == b && same_presentation(left, right)
        }
        (MenuEntry::Command(a), MenuEntry::Command(b)) => {
            a.label == b.label && a.shortcut == b.shortcut
                && a.disabled == b.disabled && a.checked == b.checked
        }
        _ => false,
    })
}

fn native_items(entries: &[MenuEntry], revision: u64, index: &mut usize) -> Vec<MenuItem> {
    entries.iter().map(|item| match item {
        MenuEntry::Separator => MenuItem::separator(),
        MenuEntry::Label(label) => {
            MenuItem::action(label.clone(), UnavailableMenuItem(None)).disabled(true)
        }
        MenuEntry::Submenu(label, children) => MenuItem::submenu(
            Menu::new(label.clone()).items(native_items(children, revision, index)),
        ),
        MenuEntry::Command(command) => {
            let position = *index;
            *index += 1;
            let item = if command.disabled {
                MenuItem::action(command.label.clone(), UnavailableMenuItem(command.shortcut))
            } else {
                let action = match command.shortcut {
                    Some(shortcut) => RunMenuItem::Shortcut(shortcut),
                    None => RunMenuItem::Item { revision, index: position },
                };
                MenuItem::action(command.label.clone(), action)
            };
            item.disabled(command.disabled).checked(command.checked)
        }
    }).collect()
}

fn find_command<'a>(
    entries: &'a [MenuEntry],
    action: RunMenuItem,
    index: &mut usize,
) -> Option<&'a MenuCommand> {
    entries.iter().find_map(|entry| match entry {
        MenuEntry::Submenu(_, children) => find_command(children, action, index),
        MenuEntry::Command(command) => {
            let position = *index;
            *index += 1;
            let matches = match action {
                RunMenuItem::Item { index, .. } => position == index,
                RunMenuItem::Shortcut(shortcut) => command.shortcut == Some(shortcut),
            };
            matches.then_some(command)
        }
        _ => None,
    })
}

pub(crate) fn install(window: AnyWindowHandle, view: &Entity<Workbench>, cx: &mut App) {
    // The native menu uses these bindings for its key equivalents. The
    // Workbench keystroke interceptor still handles shortcuts in the window.
    cx.bind_keys(MenuShortcut::ALL.into_iter().flat_map(|shortcut| [
        KeyBinding::new(shortcut.binding(), RunMenuItem::Shortcut(shortcut), Some("NativeMenu")),
        KeyBinding::new(shortcut.binding(), UnavailableMenuItem(Some(shortcut)), Some("NativeMenu")),
    ]));
    cx.bind_keys([KeyBinding::new("cmd-q", QuitApplication, None)]);
    let quit_view = view.downgrade();
    cx.on_action(move |_: &QuitApplication, cx| {
        let quit_view = quit_view.clone();
        cx.defer(move |cx| {
            if window.update(cx, |_, window, cx| {
                let _ = quit_view.update(cx, |workbench, cx| workbench.quit_workbench(window, cx));
            }).is_err() {
                cx.quit();
            }
        });
    });
    let command_view = view.downgrade();
    cx.on_action(move |action: &RunMenuItem, cx| {
        let (action, view) = (*action, command_view.clone());
        // The action is dispatched while GPUI has the window borrowed.
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = view.update(cx, |workbench, cx| {
                    let native = workbench.app_menu.native.as_ref();
                    if let Some(run) = native.and_then(|menu| menu.command(action)) {
                        run(workbench, window, cx);
                    }
                });
            });
        });
    });
    let _ = window.update(cx, |_, window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.app_menu.native = Some(NativeMenu::default());
            workbench.sync_native_menu(window, cx);
        });
    });
}

impl Workbench {
    pub(crate) fn sync_native_menu(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.app_menu.native.is_none() {
            return;
        }
        let groups = Group::ALL.map(|group| self.app_menu_items(group, window, cx));
        if let Some(menus) = self.app_menu.native.as_mut().and_then(|menu| menu.update(groups)) {
            cx.set_menus(menus);
        }
    }
}
