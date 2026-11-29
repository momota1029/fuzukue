use std::rc::Rc;

use gpui_kit::component::{
    menu::{PopupMenu, PopupMenuItem},
    Icon,
};
use gpui_kit::{div, prelude::*, Context, SharedString, WeakEntity, Window};

use crate::Workbench;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuShortcut {
    OpenFile,
    Search,
    QuoteReply,
    Screenshot,
}

impl MenuShortcut {
    fn display(self) -> &'static str {
        match self {
            Self::OpenFile if cfg!(target_os = "macos") => "⌘O",
            Self::OpenFile => "Ctrl+O",
            Self::Search => super::SEARCH_SHORTCUT,
            Self::QuoteReply => crate::chat::QUOTE_REPLY_SHORTCUT,
            Self::Screenshot => "Ctrl+Shift+S",
        }
    }
}

pub(super) type MenuCallback = Rc<dyn Fn(&mut Workbench, &mut Window, &mut Context<Workbench>)>;

#[derive(Clone)]
pub(crate) enum MenuEntry {
    Separator,
    Label(SharedString),
    Submenu(SharedString, Vec<MenuEntry>),
    Command(MenuCommand),
}

#[derive(Clone)]
pub(crate) struct MenuCommand {
    pub(super) label: SharedString,
    pub(super) shortcut: Option<MenuShortcut>,
    pub(super) disabled: bool,
    pub(super) checked: bool,
    pub(super) run: MenuCallback,
    icon: Option<Icon>,
    style: RowStyle,
}

// Keep the component's default rows and the existing custom rows and element IDs.
#[derive(Clone)]
enum RowStyle {
    Plain,
    Inline(SharedString),
    WithShortcut(SharedString),
}

impl MenuEntry {
    pub(crate) fn command(
        label: impl Into<SharedString>,
        run: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
    ) -> Self {
        Self::Command(MenuCommand::new(label, run))
    }

    pub(crate) fn submenu(label: impl Into<SharedString>, mut items: Vec<Self>) -> Self {
        let label = label.into();
        if let [Self::Command(command)] = items.as_mut_slice() {
            command.label = format!("{label} · {}", command.label).into();
            return items.pop().unwrap();
        }
        Self::Submenu(label, items)
    }

    pub(crate) fn inline(mut self, id: impl Into<SharedString>) -> Self {
        if let Self::Command(command) = &mut self {
            command.style = RowStyle::Inline(id.into());
        }
        self
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        if let Self::Command(command) = &mut self {
            command.disabled = disabled;
        }
        self
    }

    pub(crate) fn icon(mut self, icon: Icon) -> Self {
        if let Self::Command(command) = &mut self {
            command.icon = Some(icon);
        }
        self
    }

    pub(crate) fn append_to_popup(
        items: Vec<Self>,
        mut menu: PopupMenu,
        view: &WeakEntity<Workbench>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        for item in items {
            menu = match item {
                Self::Separator => menu.separator(),
                Self::Label(label) => menu.label(label),
                Self::Submenu(label, items) => {
                    let view = view.clone();
                    menu.submenu(label, window, cx, move |menu, window, cx| {
                        Self::append_to_popup(items.clone(), menu, &view, window, cx)
                    })
                }
                Self::Command(command) => menu.item(command.into_popup(view)),
            };
        }
        menu
    }
}

impl MenuCommand {
    fn new(
        label: impl Into<SharedString>,
        run: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            shortcut: None,
            disabled: false,
            checked: false,
            run: Rc::new(run),
            icon: None,
            style: RowStyle::Plain,
        }
    }

    fn into_popup(self, view: &WeakEntity<Workbench>) -> PopupMenuItem {
        let Self { label, shortcut, disabled, checked, run, icon, style } = self;
        let item = match style {
            RowStyle::Plain => PopupMenuItem::new(label),
            RowStyle::Inline(id) => {
                PopupMenuItem::element(move |_, _| div().id(id.clone()).child(label.clone()))
            }
            RowStyle::WithShortcut(id) => super::popup_item(id, label, shortcut.map(MenuShortcut::display)),
        };
        let view = view.clone();
        item.disabled(disabled).checked(checked)
            .when_some(icon, PopupMenuItem::icon)
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| run(this, window, cx));
            })
    }
}

pub(crate) fn menu_item(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    shortcut: Option<MenuShortcut>,
    run: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> MenuEntry {
    let mut command = MenuCommand::new(label, run);
    command.shortcut = shortcut;
    command.style = RowStyle::WithShortcut(id.into());
    MenuEntry::Command(command)
}

#[cfg(test)]
mod tests {
    use super::MenuEntry;

    #[test]
    fn submenu_promotes_a_single_command_and_keeps_a_choice() {
        let open = || MenuEntry::command("Open", |_, _, _| {});
        let single = MenuEntry::submenu("Document", vec![open()]);
        assert!(matches!(single, MenuEntry::Command(command) if command.label.as_ref() == "Document · Open"));

        let multiple = MenuEntry::submenu("Document", vec![open(), MenuEntry::command("Edit", |_, _, _| {})]);
        assert!(matches!(multiple, MenuEntry::Submenu(_, items) if items.len() == 2));

        let empty = MenuEntry::submenu("Document", vec![MenuEntry::Label("No documents".into())]);
        assert!(matches!(empty, MenuEntry::Submenu(_, items) if items.len() == 1));
    }
}
