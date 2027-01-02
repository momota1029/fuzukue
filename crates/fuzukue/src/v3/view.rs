use super::*;
use fuzukue_v3::layout::source_labels;
mod chat_files;
mod composition;
mod editor;
mod finder;
mod notation;
pub(crate) use editor::{AutoArchive, EditorOptions, SourceJump};
pub(crate) use finder::Navigator;
mod tex;
pub(crate) use tex::TexState;
mod development;
pub(crate) use development::Changes;
mod projects;
pub(super) mod scroll;
mod templates;
pub(crate) use projects::{Library, Migration, TaskReview, WritingCards};
mod comments;
mod diagnostic;
pub(crate) use diagnostic::PaperError;
mod drawing;
pub(crate) use drawing::fit_shape;
mod github;
mod insert;
mod layout;
mod page;
mod presentation;
mod ribbon;
use crate::{appearance::rgb, rows::Rows};
pub(crate) use comments::Comments;
use gpui_kit::base::InteractiveElementExt as _;
use gpui_kit::Focusable as _;
use gpui_kit::{
    base::StyledExt as _,
    component::{h_flex, input::Editor, v_flex, Icon, Sizable as _},
    div, relative, AnyElement, Div, KeyDownEvent,
};
pub(crate) use layout::Layout;

const INK: u32 = 0x203138;
const MUTED: u32 = 0x657876;
const GREEN: u32 = 0x126759;
const SOFT: u32 = 0xe2f1eb;
const LINE: u32 = 0xdfe6e3;
const PAPER: u32 = 0xffffff;
const BAR: f32 = 48.;
const NEW: &str = include_str!("document.yu");
const SLIDE: &str = include_str!("slides.yu");
macro_rules! icon {
    ($name:literal) => {
        Icon::default()
            .data(include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/icons/",
                $name,
                ".svg"
            )))
            .with_size(px(16.))
    };
}
mod activity;
mod article;
pub(crate) use article::Article;
mod guide;
mod reception;
mod tree;
pub(crate) use tree::Tree;

fn label(t: impl Into<String>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(MUTED))
        .child(t.into())
}
fn line() -> Div {
    div().w_full().h(px(1.)).flex_none().bg(rgb(LINE))
}

fn btn(
    id: &str,
    title: impl Into<String>,
    on: bool,
    cx: &Cx,
    f: impl Fn(&mut Desk, &mut Window, &mut Cx) + 'static,
) -> AnyElement {
    h_flex()
        .id(id.to_owned())
        .flex_none()
        .h(px(30.))
        .px(px(9.))
        .rounded_md()
        .cursor_pointer()
        .text_size(px(13.))
        .whitespace_nowrap()
        .when(on, |d| {
            d.bg(rgb(SOFT)).text_color(rgb(GREEN)).font_semibold()
        })
        .when(!on, |d| {
            d.text_color(rgb(MUTED))
                .hover(|s| s.bg(rgb(0xedf3f0)).text_color(rgb(INK)))
        })
        .child(title.into())
        .on_click(cx.listener(move |this, _, w, cx| {
            f(this, w, cx);
            cx.notify()
        }))
        .into_any_element()
}
fn bar() -> Div {
    h_flex()
        .w_full()
        .h(px(BAR))
        .flex_none()
        .px_4()
        .gap_2()
        .border_b_1()
        .border_color(rgb(LINE))
}
/// Keep at least one surface visible. The two surfaces share an input,
/// selection and undo history, even when only the paper is visible.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Panes {
    Paper,
    Both,
    Code,
}

impl Panes {
    pub(super) fn paper(self) -> bool {
        self != Self::Code
    }

    pub(crate) fn code(self) -> bool {
        self != Self::Paper
    }

    fn toggle_code(self) -> Self {
        match self {
            Self::Paper => Self::Both,
            Self::Code | Self::Both => Self::Paper,
        }
    }

    fn toggle_paper(self) -> Self {
        match self {
            Self::Code => Self::Both,
            Self::Paper | Self::Both => Self::Code,
        }
    }
}

impl Desk {
    // The paper may not have a focused child yet. A field-local listener
    // misses the first shortcut after launch or after returning from chat.
    pub(super) fn bind_chat(w: &Window, cx: &mut Cx) {
        use gpui_kit::component::WindowExt as _;
        let window_id = w.window_handle().window_id();
        let desk = cx.weak_entity();
        let shortcut = cx.intercept_keystrokes(move |event, w, cx| {
            let key = &event.keystroke;
            let mods = key.modifiers;
            // Navigation must also work immediately after launch or dismissing
            // search, when there is no focused editor in the event path.
            if w.window_handle().window_id() == window_id
                && ((matches!(key.key.as_str(), "f" | "[" | "]")
                    && (mods.platform || mods.control))
                    || key.key == "escape" && w.focused(cx).is_none())
            {
                let _ = desk.update(cx, |this, cx| {
                    if this.foreground && this.rename.is_none() && this.reading_key(key, w, cx) {
                        cx.stop_propagation();
                        cx.notify();
                    }
                });
                return;
            }
            if mods.control
                && !mods.shift
                && !mods.alt
                && !mods.platform
                && key.key.len() == 1
                && w.window_handle().window_id() == window_id
                && !w.has_active_dialog(cx)
                && !w.has_marked_text(cx)
            {
                if let Ok(number) = key.key.parse::<usize>() {
                    let _ = desk.update(cx, |this, cx| {
                        if this.foreground
                            && !this.paper.read(cx).composing()
                            && number <= this.visible_apps().len()
                        {
                            this.activity_shortcut(number, w, cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    });
                    return;
                }
            }
            let save_on_mac =
                cfg!(target_os = "macos") && mods.platform && !mods.control && key.key == "s";
            if !matches!(
                (key.key.as_str(), mods.shift),
                ("l" | "w" | "s" | "m" | "g" | "space", false) | ("t" | "o", true)
            ) || !(mods.control || save_on_mac)
                || mods.alt
                || (mods.platform && !save_on_mac)
                || w.window_handle().window_id() != window_id
                || w.has_active_dialog(cx)
                || w.has_marked_text(cx)
            {
                return;
            }
            let _ = desk.update(cx, |this, cx| {
                if this.foreground && key.key == "o" && this.office.enabled {
                    this.toggle_office(w, cx);
                    cx.stop_propagation();
                    return;
                }
                if this.foreground && key.key == "s" && !mods.shift && this.writing_cards.is_some()
                {
                    this.preview_card(w, cx);
                    cx.stop_propagation();
                    return;
                }
                if !this.foreground
                    || this.special()
                    || this.rename.is_some()
                    || this.paper.read(cx).composing()
                {
                    return;
                }
                if this.article.is_some() && matches!(key.key.as_str(), "space" | "m" | "g") {
                    return;
                }
                match key.key.as_str() {
                    "space"
                        if this.panes.code()
                            && this.source.read(cx).focus_handle(cx).is_focused(w) =>
                    {
                        this.language.complete()
                    }
                    "g" if this.paper.read(cx).board_info().0 > 0 => return,
                    "g" if !this.dialogue()
                        && this.panes.paper()
                        && this.pages > 1
                        && (w.focused(cx).is_none()
                            || (this.paper.read(cx).on_paper()
                                && this.source.read(cx).focus_handle(cx).is_focused(w))) =>
                    {
                        this.choose_page(w, cx)
                    }
                    "m" if !this.dialogue() && this.panes.paper() => this.start_note(w, cx),
                    "t" => this.reopen_last(w, cx),
                    "w" => this.close_tab(&this.file.clone(), w, cx),
                    "s" if !this.dialogue() && this.article.is_some() => {
                        if is_draft(&this.file) {
                            this.save_article_as(w, cx)
                        } else {
                            this.next_sync = Instant::now()
                        }
                    }
                    "s" if is_draft(&this.file) => this.choose_manuscript(true, w, cx),
                    "s" if !this.dialogue()
                        && this.panes.code()
                        && this.source.read(cx).focus_handle(cx).is_focused(w)
                        && !this.paper.read(cx).on_paper() =>
                    {
                        this.next_sync = Instant::now();
                        if this.editor_options.preview_on_save {
                            this.request_jump(true, w, cx);
                        }
                    }
                    "l" if !this.file.is_empty() => {
                        if this.dialogue() {
                            w.focus(&this.prompt.read(cx).focus_handle(cx), cx)
                        } else {
                            this.attach_selection(w, cx)
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            });
        });
        cx.on_release(move |_, _| drop(shortcut)).detach();
    }

    fn set_panes(&mut self, panes: Panes, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) {
            return;
        }
        self.panes = panes;
        if !panes.code() || !panes.paper() {
            self.source_jump = None;
        }
        if panes.code() {
            self.paper.update(cx, |p, cx| p.focus_source(cx));
            self.source.update(cx, |editor, cx| editor.focus(w, cx));
        } else {
            self.paper.update(cx, |p, cx| p.focus_paper(w, cx));
        }
        cx.notify();
    }

    fn rail(&self, width: f32, cx: &Cx) -> AnyElement {
        let mut files = v_flex()
            .id("files")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(10.))
            .gap_1();
        let global = self.office.in_rail() || self.tab_app().is_empty();
        let history = self.tabs.show_history;
        let entries = self.entries(global, history, cx);
        let mixed = self.servers.items.len() > 1;
        if history && entries.is_empty() {
            files = files.child(
                label(if global {
                    tr!("v3-no-closed-chat")
                } else {
                    tr!("v3-no-closed")
                })
                .p_2(),
            );
        }
        for tabs::TabEntry {
            server,
            key,
            title,
            running,
            closed_at,
            archive_at,
        } in entries
        {
            let close_key = key.clone();
            let title = title.strip_prefix(fuzukue_v3::DRAFT).unwrap_or(&title);
            let selected =
                !self.office.in_rail() && server == self.servers.current && self.file == key;
            files = files.child(
                h_flex()
                    .id(format!("file-{server}-{key}"))
                    .h(px(40.))
                    .flex_none()
                    .w_full()
                    .gap_2()
                    .pl_3()
                    .pr_1()
                    .cursor_pointer()
                    .rounded_md()
                    .text_size(px(14.))
                    .text_color(rgb(if selected { GREEN } else { INK }))
                    .when(selected, |v| v.bg(rgb(0xddeee7)).font_semibold())
                    .when(!selected, |v| v.hover(|s| s.bg(rgb(0xe9efec))))
                    .child(if is_dialogue(&key) {
                        icon!("message-square")
                    } else if is_draft(&key) {
                        icon!("file-pen-line")
                    } else {
                        icon!("file-text")
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(title.to_owned()))
                            .when(mixed, |v| {
                                v.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(MUTED))
                                        .truncate()
                                        .child(self.servers.name(server).to_owned()),
                                )
                            }),
                    )
                    .when(running, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(rgb(GREEN))
                                .child(tr!("v3-working")),
                        )
                    })
                    .when(!history && archive_at.is_some() && !running, |el| {
                        el.child(
                            label(if archive_at == Some(0) {
                                tr!("v3-archive-manual")
                            } else {
                                tr!("v3-archive-wait")
                            })
                            .flex_none(),
                        )
                    })
                    .when(!history, |el| {
                        use gpui_kit::component::button::{Button, ButtonVariants as _};
                        let (icon, hint) = if archive_at.is_some() {
                            (icon!("archive"), tr!("v3-archive-action"))
                        } else if is_dialogue(&key) {
                            (icon!("x"), tr!("v3-close-chat-hint"))
                        } else {
                            (icon!("x"), tr!("v3-close"))
                        };
                        el.child(
                            Button::new(format!("close-tab-{server}-{key}-{closed_at}"))
                                .ghost()
                                .size(px(24.))
                                .tooltip(hint)
                                .accessibility_label(hint)
                                .icon(icon.with_size(px(14.)).text_color(rgb(MUTED)))
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    cx.stop_propagation();
                                    if archive_at.is_some() {
                                        s.archive_now(server, close_key.clone(), closed_at, w, cx)
                                    } else {
                                        s.close_at(server, close_key.clone(), w, cx)
                                    }
                                })),
                        )
                    })
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.visit(server, key.clone(), w, cx)),
                    ),
            );
        }
        let mut folders = v_flex()
            .id("workspace-folders")
            .max_h(px(176.))
            .overflow_y_scroll()
            .px(px(10.))
            .gap_1();
        let mut count = 0;
        let mut readable = 0;
        let chat = is_dialogue(&self.file);
        if !history && !self.office.in_rail() {
            if let Some(host) = self.workspace.upgrade() {
                for (i, desk) in host.read(cx).desks.iter().enumerate() {
                    let other = if self.servers.current == i {
                        self
                    } else {
                        desk.read(cx)
                    };
                    for (j, alias) in other.tabs.workspaces.iter().enumerate() {
                        let name = alias.clone();
                        let caption = if mixed {
                            format!("{} · {}", self.servers.name(i), alias)
                        } else {
                            alias.clone()
                        };
                        count += 1;
                        let available = chat
                            && self.tabs.desktop_projects.is_some()
                            && other
                                .tabs
                                .desktop_projects
                                .as_ref()
                                .is_some_and(|names| names.contains(alias))
                            && (i == self.servers.current || !self.servers.name(i).contains(':'));
                        if available {
                            readable += 1;
                        }
                        let mention = if i == self.servers.current {
                            name.clone()
                        } else {
                            format!("{}:{name}", self.servers.name(i))
                        };
                        let row = h_flex()
                            .id(format!("workspace-{i}-{j}"))
                            .flex_none()
                            .cursor_pointer()
                            .gap_2()
                            .rounded_md()
                            .p_2()
                            .text_color(rgb(if chat && !available { MUTED } else { GREEN }))
                            .hover(|d| d.bg(rgb(SOFT)))
                            .child(icon!("folder"))
                            .child(div().flex_1().min_w_0().text_sm().truncate().child(caption))
                            .when(available, |d| {
                                d.child(div().text_size(px(11.)).child("MCP"))
                            })
                            .on_click(cx.listener(move |s, _, w, cx| {
                                if available {
                                    s.compose_request(&format!("「{mention}」"), w, cx)
                                } else {
                                    s.open_workspace(i, &name, w, cx)
                                }
                            }));
                        if chat {
                            folders = folders.child(row)
                        } else {
                            files = files.child(row)
                        }
                    }
                }
            }
        }
        if !history && !chat && !self.office.in_rail() && roots::available(&self.servers) {
            files = files.child(self.add_workspace("rail-add", false, cx));
        }
        let mut pane = v_flex()
            .w(px(width))
            .overflow_hidden()
            .h_full()
            .flex_none()
            .bg(rgb(0xf6f8f7))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(
                bar()
                    .child(div().font_semibold().child(if global {
                        tr!("v3-dialogue").to_string()
                    } else {
                        self.apps[self.active].name.clone()
                    }))
                    .child(div().flex_1())
                    .when(!global, |row| {
                        row.child(symbol(
                            "open-manuscript",
                            tr!("v3-open-manuscript"),
                            icon!("folder"),
                            false,
                            cx,
                            |s, w, cx| s.choose_manuscript(false, w, cx),
                        ))
                    })
                    .child(self.new_menu(global, "new", cx)),
            )
            .child(
                h_flex()
                    .h(px(42.))
                    .flex_none()
                    .pl_4()
                    .pr_3()
                    .justify_between()
                    .child(label(match (history, global) {
                        (true, true) => tr!("v3-closed-chat"),
                        (true, false) => tr!("v3-closed"),
                        (false, true) => tr!("v3-thread"),
                        (false, false) => tr!("v3-workspace"),
                    }))
                    .child(symbol(
                        "tab-history",
                        if history {
                            tr!("v3-return-tab")
                        } else if global {
                            tr!("v3-closed-chat")
                        } else {
                            tr!("v3-closed")
                        },
                        icon!("archive"),
                        history,
                        cx,
                        |s, _, cx| s.set_history(!s.tabs.show_history, cx),
                    )),
            )
            .when(global && !history, |pane| {
                pane.children(self.pinned_offices(cx))
            })
            .child(files)
            .when(history && (global || self.tab_app() == "research"), |d| {
                d.child(
                    label(tr!("v3-closed-chat-hint"))
                        .px_4()
                        .py_2()
                        .whitespace_normal(),
                )
            })
            .when(chat && !history && count > 0, |d| {
                d.child(
                    v_flex()
                        .flex_none()
                        .border_t_1()
                        .border_color(rgb(LINE))
                        .py_2()
                        .child(label(tr!("v3-workspace")).px_4().py_1())
                        .child(folders)
                        .when(readable > 0, |v| {
                            v.child(label(tr!("v3-chat-roots")).px_4().py_1())
                        }),
                )
            })
            .when(
                chat && !history && !self.office.in_rail() && roots::available(&self.servers),
                |d| {
                    d.child(
                        div()
                            .flex_none()
                            .px_2()
                            .child(self.add_workspace("chat-add", false, cx)),
                    )
                },
            );
        if self.layout.invite
            && self.apps[0].origin.is_none()
            && !self.apps_open
            && !self.office.in_rail()
        {
            pane = pane.child(self.github_invite(cx));
        }
        pane.when(self.apps[self.active].origin.is_some(), |d| {
            d.child(btn("issue", "＋ Issue", false, cx, |s, w, cx| {
                s.submit(false, w, cx)
            }))
        })
        .into_any_element()
    }
    fn last_entry(&self, cx: &Cx) -> Option<(&str, usize)> {
        if self.dirty(cx) || self.busy() || !self.conflicts.is_empty() {
            return None;
        }
        let turn = self.chat.iter().rev().find(|turn| {
            turn.journal
                .as_ref()
                .is_some_and(|e| e.revision == self.known.source)
        })?;
        let offset = turn.journal.as_ref()?.offset;
        self.base
            .is_char_boundary(offset)
            .then_some((&turn.manuscript, offset))
    }
    fn undo_entry(&mut self, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) {
            return;
        }
        let Some((original, at)) = self.last_entry(cx) else {
            return;
        };
        let end = self.base.len();
        if text(&self.source, cx) != self.base
            || !self.source.read(cx).is_editable()
            || original != stamp(&self.base[..at])
        {
            return;
        }
        self.source.update(cx, |s, cx| {
            s.replace_range_atomically(at..end, "", w, cx);
        });
    }
    fn add_workspace(&self, id: &str, active: bool, cx: &Cx) -> AnyElement {
        btn(
            id,
            format!("＋ {}", tr!("v3-manage-roots")),
            active,
            cx,
            |s, w, cx| roots::open(s.servers.clone(), None, w, cx),
        )
    }
    fn new_menu(&self, global: bool, id: &'static str, cx: &Cx) -> AnyElement {
        use gpui_kit::component::{
            button::{Button, ButtonVariants as _},
            menu::{DropdownMenu as _, PopupMenuItem},
        };

        let desk = cx.weak_entity();
        let title = if global && !self.office_links(cx).is_empty() {
            tr!("v3-office-new-menu")
        } else if global {
            tr!("v3-new-chat")
        } else {
            tr!("v3-new")
        };
        Button::new(id)
            .ghost()
            .size(px(33.))
            .icon(icon!("plus").with_size(px(18.)).text_color(rgb(MUTED)))
            .tooltip(title.to_owned())
            .accessibility_label(title.to_owned())
            .dropdown_menu_with_anchor(gpui_kit::Anchor::TopRight, move |mut menu, _, cx| {
                menu = menu.min_w(px(154.));
                if global {
                    // A thread belongs to the chosen host and has no Save As.
                    let Some(owner) = desk.upgrade() else {
                        return menu;
                    };
                    let servers = &owner.read(cx).servers;
                    if servers.items.len() > 1 {
                        menu = menu.label(tr!("v3-new-chat").to_owned());
                    }
                    for (i, (name, _)) in servers.items.iter().enumerate() {
                        let label = if servers.items.len() == 1 {
                            tr!("v3-new-chat").to_owned()
                        } else {
                            name.clone()
                        };
                        let desk = desk.clone();
                        menu = menu.item(
                            PopupMenuItem::new(label)
                                .icon(icon!("message-square"))
                                .on_click(move |_, w, cx| {
                                    let _ = desk.update(cx, |s, cx| {
                                        s.create_at(i, sync::Operation::CreateThread, w, cx)
                                    });
                                }),
                        );
                    }
                    for link in owner.read(cx).office_links(cx) {
                        let label = if servers.items.len() > 1 {
                            format!("{} · {}", tr!("v3-office"), link.name)
                        } else {
                            tr!("v3-office").to_owned()
                        };
                        let desk = desk.clone();
                        menu = menu.item(PopupMenuItem::new(label).icon(icon!("inbox")).on_click(
                            move |_, w, cx| {
                                let _ = desk.update(cx, |s, cx| {
                                    s.office_at(
                                        link.target.clone(),
                                        reception::OfficeAction::Intake,
                                        w,
                                        cx,
                                    );
                                });
                            },
                        ));
                    }
                    if owner.read(cx).guide_actions_enabled() {
                        for (name, icon, topic) in [
                            (
                                tr!("v3-guide"),
                                icon!("book-open"),
                                fuzukue_v3::guide::Topic::Fuzukue,
                            ),
                            (
                                tr!("v3-development"),
                                icon!("git-branch"),
                                fuzukue_v3::guide::Topic::Development,
                            ),
                        ] {
                            let desk = desk.clone();
                            menu =
                                menu.item(PopupMenuItem::new(name.to_owned()).icon(icon).on_click(
                                    move |_, _, cx| {
                                        let _ = desk.update(cx, |s, cx| s.show_guide(topic, cx));
                                    },
                                ));
                        }
                    }
                } else {
                    if desk.upgrade().is_some_and(|d| {
                        d.read(cx).tab_app() == "research" && d.read(cx).tabs.thread_settings
                    }) {
                        let desk = desk.clone();
                        menu = menu.item(
                            PopupMenuItem::new(tr!("v3-new-study").to_owned())
                                .icon(icon!("message-square"))
                                .on_click(move |_, w, cx| {
                                    let _ = desk.update(cx, |s, cx| {
                                        s.create_at(
                                            s.servers.current,
                                            sync::Operation::CreateResearch,
                                            w,
                                            cx,
                                        )
                                    });
                                }),
                        );
                    }
                    for (slides, label, icon) in [
                        (false, tr!("v3-document"), icon!("file-text")),
                        (true, tr!("v3-slides"), icon!("panels-top-left")),
                    ] {
                        let desk = desk.clone();
                        menu = menu.item(PopupMenuItem::new(label.to_owned()).icon(icon).on_click(
                            move |_, w, cx| {
                                let _ = desk.update(cx, |s, cx| s.new_manuscript(slides, w, cx));
                            },
                        ));
                    }
                    if desk
                        .upgrade()
                        .is_some_and(|d| d.read(cx).tab_app() == "studio")
                    {
                        let desk = desk.clone();
                        menu = menu.item(
                            PopupMenuItem::new(tr!("v3-article").to_owned())
                                .icon(icon!("file-pen-line"))
                                .on_click(move |_, w, cx| {
                                    let _ = desk.update(cx, |s, cx| s.new_article(w, cx));
                                }),
                        );
                    }
                }
                if let Some(owner) = desk
                    .upgrade()
                    .filter(|d| roots::available(&d.read(cx).servers))
                {
                    menu = menu.item(
                        PopupMenuItem::new(tr!("v3-manage-roots").to_owned())
                            .icon(icon!("folder"))
                            .on_click(move |_, w, cx| {
                                roots::open(owner.read(cx).servers.clone(), None, w, cx)
                            }),
                    );
                }
                if !global
                    && std::env::var_os("FUZUKUE_YUMARK_EXAMPLES").is_some_and(|x| !x.is_empty())
                {
                    for (slides, label) in [
                        (false, tr!("v3-sample-paper")),
                        (true, tr!("v3-sample-slides")),
                    ] {
                        let desk = desk.clone();
                        menu = menu.item(PopupMenuItem::new(label.to_owned()).on_click(
                            move |_, w, cx| {
                                let _ = desk.update(cx, |s, cx| {
                                    s.sample(s.tab_app().to_owned(), slides, w, cx)
                                });
                            },
                        ));
                    }
                }
                let desk = desk.clone();
                menu.item(
                    PopupMenuItem::new(tr!("v3-template").to_owned())
                        .icon(icon!("book-open"))
                        .on_click(move |_, w, cx| {
                            let _ = desk.update(cx, |s, cx| s.templates(w, cx));
                        }),
                )
            })
            .into_any_element()
    }

    fn sample(&mut self, app: String, slides: bool, w: &mut Window, cx: &mut Cx) {
        let example = if slides {
            "yumark_slides"
        } else {
            "yumark_structure"
        };
        let source = match std::env::var_os("FUZUKUE_YUMARK_EXAMPLES").filter(|dir| !dir.is_empty())
        {
            Some(dir) => std::fs::read_to_string(PathBuf::from(dir).join(example).join("main.yu")),
            None => Ok(if slides { SLIDE } else { NEW }.to_owned()),
        };
        match source {
            Ok(source) => self.create_at(
                self.draft_server(cx),
                sync::Operation::CreateDraft {
                    slides,
                    source,
                    app,
                },
                w,
                cx,
            ),
            Err(e) => {
                self.status = e.to_string();
                cx.notify();
            }
        }
    }
    fn draft_server(&self, cx: &Cx) -> usize {
        // The Windows + WSL pair keeps its existing primary draft folder.
        // A separately connected machine owns its own new drafts.
        if self
            .workspace
            .upgrade()
            .is_some_and(|host| host.read(cx).links.remote(self.config.addr))
        {
            self.servers.current
        } else {
            0
        }
    }
    fn new_manuscript(&mut self, slides: bool, w: &mut Window, cx: &mut Cx) {
        let app = self.apps[self.active].key.clone();
        let source = if slides {
            SLIDE
        } else if app == "research" {
            include_str!("notebook.yu")
        } else {
            NEW
        };
        self.create_at(
            self.draft_server(cx),
            sync::Operation::CreateDraft {
                slides,
                source: source.into(),
                app,
            },
            w,
            cx,
        )
    }
    fn node(&self, node: &Node, cx: &Cx) -> AnyElement {
        // The VM retains each field while the panel is closed. Folding is
        // presentation state, so it never rewrites a user's work record.
        let id = match node {
            Node::Editor { id, .. } | Node::Button { id, .. } => id.as_str(),
            _ => "",
        };
        let group = match id {
            "desk-query" | "desk-results" => "desk-query",
            "math-find" | "math-find-count" | "math-find-preview" => "math-find",
            "study-filter" | "math-query" | "ref-search" => id,
            _ if id.starts_with("math-hit-") => "math-find",
            _ => "",
        };
        if self.study_restricted()
            && (matches!(
                id,
                "desk-results"
                    | "math-find-preview"
                    | "math-find-count"
                    | "route-literature"
                    | "math-detail"
                    | "home-tree"
                    | "desk-outline-record"
                    | "study-left"
                    | "study-center"
                    | "study-right"
            ) || id.starts_with("math-hit-"))
        {
            return div().into_any_element();
        }
        if !group.is_empty() {
            let open = self.navigator.app_queries.contains(group);
            if id == group {
                let key = group.to_owned();
                let title = format!("{} {}", if open { "⌄" } else { "›" }, tr!("nav-find"));
                let mut pane = v_flex().gap_1().child(btn(
                    &format!("fold-{key}"),
                    title,
                    open,
                    cx,
                    move |s, w, cx| {
                        if w.has_marked_text(cx) {
                            return;
                        }
                        if !s.navigator.app_queries.remove(&key) {
                            s.navigator.app_queries.insert(key.clone());
                            if let Some(input) = s.app_inputs.get(&key) {
                                input.update(cx, |e, cx| e.focus(w, cx));
                            }
                        }
                    },
                ));
                if open {
                    pane = pane.child(self.render_node(node, cx));
                }
                return pane.into_any_element();
            }
            if !open {
                return div().into_any_element();
            }
        }
        self.render_node(node, cx)
    }
    fn render_node(&self, node: &Node, cx: &Cx) -> AnyElement {
        match node {
            Node::Text { text }
                if self.tab_app() == "studio"
                    && self.inbox == "notes"
                    && text.trim() == source_labels::LEGACY_MEMO =>
            {
                label(tr!("nav-document-old")).into_any_element()
            }
            Node::Text { text } => div()
                .font_semibold()
                .text_size(px(14.))
                .child(text.clone())
                .into_any_element(),
            Node::Editor { id, .. } if id == "manuscript" => self.document(cx),
            // A legacy free-form field is still loaded and synchronized.
            // Structured records (reading passages, answers, sources) remain editable.
            Node::Editor {
                id,
                value,
                action: Some(action),
            } if id == "memo" && action == "edit_memo" && self.tab_app() == "studio" => {
                let previous = self
                    .app_inputs
                    .get(id)
                    .map(|e| text(e, cx))
                    .unwrap_or_else(|| value.clone());
                let mut area = v_flex().gap_1();
                if !previous.trim().is_empty() {
                    area = area
                        .child(div().whitespace_normal().child(previous.clone()))
                        .child(btn(
                            "remark-legacy",
                            tr!("nav-as-comment"),
                            false,
                            cx,
                            move |s, w, cx| s.comment_record(None, previous.clone(), w, cx),
                        ));
                }
                area.child(btn(
                    "remark-new",
                    tr!("v3-add-comment"),
                    false,
                    cx,
                    |s, w, cx| s.comment_record(None, String::new(), w, cx),
                ))
                .into_any_element()
            }
            Node::Editor { id, value, .. } => {
                if let Some(e) = self.app_inputs.get(id) {
                    div()
                        .h(px(if self.active == 0 { 145. } else { 84. }))
                        .w_full()
                        .overflow_hidden()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(LINE))
                        .child(
                            Editor::new(e)
                                .w_full()
                                .h(relative(1.))
                                .bordered(false)
                                .aria_label(id.clone()),
                        )
                        .into_any_element()
                } else {
                    div()
                        .text_size(px(19.))
                        .child(value.clone())
                        .into_any_element()
                }
            }
            Node::Button { id, title } => {
                let key = id.clone();
                if title.starts_with("← ")
                    || title.starts_with("→ ")
                    || matches!(
                        id.as_str(),
                        "study-link"
                            | "study-base"
                            | "study-use"
                            | "study-need"
                            | "study-pair"
                            | "study-return"
                            | "study-reset"
                            | "math-use"
                            | "math-partner"
                            | "math-prerequisite"
                    )
                {
                    let full = title.clone();
                    let disabled = self.navigator.hover_disabled();
                    let delay = self.navigator.hover_wait();
                    return div()
                        .id(format!("action-{key}"))
                        .flex_none()
                        .max_w_full()
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .text_size(px(13.))
                        .bg(rgb(SOFT))
                        .text_color(rgb(GREEN))
                        .cursor_pointer()
                        .child(div().truncate().child(title.clone()))
                        .when(!disabled, |v| {
                            v.tooltip_show_delay(delay).tooltip(move |w, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(full.clone())
                                    .build(w, cx)
                            })
                        })
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if s.vm.is_some()
                                && s.app_reply.is_none()
                                && s.app_event.is_none()
                                && s.app_error.is_empty()
                                && !w.has_marked_text(cx)
                            {
                                s.app_event = Some(
                                    json!({"op":"click","id":key,"revision":s.frame.revision}),
                                );
                                cx.notify()
                            }
                        }))
                        .into_any_element();
                }
                btn(
                    &format!("action-{key}"),
                    title,
                    true,
                    cx,
                    move |s, w, cx| {
                        if s.vm.is_some()
                            && s.app_reply.is_none()
                            && s.app_event.is_none()
                            && s.app_error.is_empty()
                            && !w.has_marked_text(cx)
                        {
                            s.app_error.clear();
                            s.app_event =
                                Some(json!({"op":"click","id":key,"revision":s.frame.revision}));
                        }
                    },
                )
            }
            _ => div()
                .flex()
                .min_w_0()
                .min_h_0()
                .gap_2()
                .when(matches!(node, Node::Row { .. }), |d| d.flex_wrap())
                .when(!matches!(node, Node::Row { .. }), |d| d.flex_col())
                .when(matches!(node, Node::Workspace { .. }), |d| d.size_full())
                .children(node.children().iter().map(|n| self.node(n, cx)))
                .into_any_element(),
        }
    }
    fn inbox(&self, width: f32, w: &mut Window, cx: &mut Cx) -> AnyElement {
        let mut tabs = layout::strip();
        let mut panels = Vec::new();
        let mut content = None;
        let mut section = "TODO";
        if self.tab_app().is_empty() && self.tabs.chat_permissions == Some(true) {
            panels.push(("@dev", tr!("v3-development"), icon!("git-branch")));
            if self.inbox == "@dev" {
                content = Some(self.dev_panel(cx));
            }
        }
        for (key, title, pic) in [
            ("todo", "TODO", icon!("v3-todo")),
            ("materials", tr!("v3-materials"), icon!("folder")),
        ]
        .into_iter()
        .filter(|(key, ..)| !is_dialogue(&self.file) || *key == "todo")
        .chain(self.frame.screen.iter().filter_map(|n| {
            if let Node::Inbox { id, title, .. } = n {
                if self.active == 1
                    && !self.reading_more
                    && matches!(id.as_str(), "relations" | "passage")
                {
                    return None;
                }
                if self.research()
                    && !self.research_more
                    && matches!(id.as_str(), "inquiry" | "evidence" | "review")
                {
                    return None;
                }
                let pic = match id.as_str() {
                    "chapters" | "policy" => icon!("layout-list"),
                    "inquiry" => icon!("v3-research"),
                    "references" => icon!("book-open"),
                    "passage" => icon!("v3-reading"),
                    "cards" | "evidence" => icon!("library"),
                    "relations" => icon!("git-branch"),
                    "review" => icon!("file-diff"),
                    _ => icon!("file-pen-line"),
                };
                let title = if id == "notes" && self.tab_app() == "studio" {
                    tr!("nav-proofreading")
                } else {
                    title.as_str()
                };
                Some((id.as_str(), title, pic))
            } else {
                None
            }
        })) {
            panels.push((key, title, pic));
        }
        for n in &self.frame.screen {
            if let Node::Inbox { id, .. } = n {
                if self.inbox == *id {
                    content = Some(
                        div()
                            .id("app-view")
                            .p_4()
                            .overflow_y_scroll()
                            .flex_1()
                            .min_h_0()
                            .child(self.node(n, cx))
                            .into_any_element(),
                    )
                }
            }
        }
        if !self.file.is_empty() {
            panels.push(("@files", tr!("v3-attachments"), icon!("file-text")));
            if self.inbox == "@files" {
                section = tr!("v3-attachments");
                content = Some(self.chat_files(cx));
            }
        }
        if !self.file.is_empty() && !is_dialogue(&self.file) {
            panels.push(("@comments", tr!("v3-comments"), icon!("message-square")));
            if self.inbox == "@comments" {
                section = tr!("v3-comments");
                content = Some(self.comment_panel(cx));
            }
        }
        if tree::directory(&self.file).is_some() {
            panels.push(("@tree", tr!("v3-tree"), icon!("folder-git")));
            if self.inbox == "@tree" {
                content = Some(self.file_tree(cx));
            }
        }
        if self.inbox == "materials" {
            content = Some(self.materials.clone().into_any_element())
        }
        if self.tab_app().is_empty() {
            panels.push(("@guide", tr!("v3-guide"), icon!("book-open")));
            if self.inbox == "@guide" {
                content = Some(self.guide_panel(cx));
            }
        }
        let seats = layout::seats(width);
        let overflow = panels.len() > seats;
        let active = panels.iter().position(|p| p.0 == self.inbox).unwrap_or(0);
        let mut more = v_flex()
            .id("all-panels")
            .max_h(px(222.))
            .overflow_y_scroll()
            .p_2();
        for i in layout::visible(
            panels.len(),
            seats.saturating_sub(usize::from(overflow)),
            active,
        ) {
            let (key, title, pic) = &panels[i];
            let name = key.to_string();
            if self.inbox == name {
                section = title;
            }
            tabs = tabs.child(layout::tab(
                &format!("inbox-{name}"),
                title,
                pic.clone(),
                self.inbox == name,
                cx,
                move |s, _, cx| s.select_panel(&name, cx),
            ));
        }
        if overflow {
            tabs = tabs.child(layout::tab(
                "inbox-more",
                tr!("v3-more-panels"),
                icon!("ellipsis"),
                self.more_panels,
                cx,
                |s, _, _| s.more_panels = !s.more_panels,
            ));
            if self.more_panels {
                for (i, (key, title, _)) in panels.iter().enumerate() {
                    let name = key.to_string();
                    more = more.child(btn(
                        &format!("panel-{i}"),
                        *title,
                        self.inbox == name,
                        cx,
                        move |s, _, cx| s.select_panel(&name, cx),
                    ));
                }
            }
        }
        v_flex()
            .w(px(width))
            .overflow_hidden()
            .h_full()
            .flex_none()
            .bg(rgb(PAPER))
            .border_l_1()
            .border_color(rgb(LINE))
            .child(
                bar()
                    .child(icon!("inbox"))
                    .child(div().font_semibold().text_size(px(16.)).child("inbox"))
                    .child(div().flex_1())
                    .child(label(section)),
            )
            .when(!self.app_error.is_empty(), |d| {
                d.child(
                    div()
                        .p_3()
                        .text_color(rgb(0x983d2d))
                        .child(self.app_error.clone()),
                )
                .child(btn(
                    "retry",
                    tr!("v3-copy-reload"),
                    true,
                    cx,
                    |s, w, cx| {
                        if w.has_marked_text(cx) || s.vm.is_none() {
                            return;
                        }
                        let mut drafts = s.changed_fields(cx);
                        if !drafts.is_empty() {
                            let value = if drafts.len() == 1 {
                                drafts.pop().unwrap().1
                            } else {
                                serde_json::to_string_pretty(&drafts).unwrap()
                            };
                            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(value))
                        }
                        s.app_inputs.clear();
                        s.known.app.clear();
                        s.app_error.clear();
                        s.next_sync = Instant::now();
                    },
                ))
            })
            .child(content.unwrap_or_else(|| self.tasks(w, cx)))
            .when(
                !self.special()
                    && self.active == 1
                    && !self.file.is_empty()
                    && !is_dialogue(&self.file),
                |d| {
                    d.child(
                        v_flex()
                            .p_2()
                            .gap_1()
                            .flex_none()
                            .when(self.inbox == "materials", |d| {
                                d.child(label(tr!("v3-read-hint")).whitespace_normal())
                                    .child(
                                        h_flex()
                                            .flex_wrap()
                                            .child(btn(
                                                "illustrate",
                                                tr!("v3-read-figure"),
                                                true,
                                                cx,
                                                |s, w, cx| {
                                                    s.compose_request(
                                                        tr!("v3-reading-request"),
                                                        w,
                                                        cx,
                                                    )
                                                },
                                            ))
                                            .child(btn(
                                                "supplement",
                                                tr!("v3-supplement"),
                                                false,
                                                cx,
                                                |s, w, cx| {
                                                    if !w.has_marked_text(cx) {
                                                        let current =
                                                            s.prompt.read(cx).text().to_string();
                                                        if current.is_empty() {
                                                            s.compose_request("/supplement ", w, cx)
                                                        } else if !current
                                                            .starts_with("/supplement ")
                                                        {
                                                            s.status =
                                                                tr!("v3-search-request").into();
                                                            s.chatting = true;
                                                            w.focus(
                                                                &s.prompt.read(cx).focus_handle(cx),
                                                                cx,
                                                            );
                                                        }
                                                    }
                                                },
                                            )),
                                    )
                            })
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .child(btn(
                                        "to-slides",
                                        tr!("v3-to-slides"),
                                        true,
                                        cx,
                                        |s, w, cx| {
                                            if w.has_marked_text(cx)
                                                || s.known.source.is_empty()
                                                || !s.can_close(cx)
                                            {
                                                return;
                                            }
                                            match s.materials.read(cx).transfer(text(&s.source, cx))
                                            {
                                                Ok(items) => s.schedule(
                                                    sync::Operation::SlidesFromReading(items),
                                                    cx,
                                                ),
                                                Err(err) => s.status = err.to_string(),
                                            }
                                        },
                                    ))
                                    .child(btn(
                                        "extra-fields",
                                        tr!("v3-read-more"),
                                        self.reading_more,
                                        cx,
                                        |s, _, _| {
                                            s.reading_more = !s.reading_more;
                                            if !s.reading_more
                                                && matches!(
                                                    s.inbox.as_str(),
                                                    "passage" | "relations"
                                                )
                                            {
                                                s.inbox = "materials".into()
                                            }
                                        },
                                    )),
                            ),
                    )
                },
            )
            .when(
                !self.special()
                    && !is_dialogue(&self.file)
                    && !self.file.is_empty()
                    && self.active == 2
                    && self.sheet.0 <= self.sheet.1,
                |d| {
                    let request = tr!("v3-make-book");
                    d.child(
                        h_flex()
                            .p_2()
                            .gap_1()
                            .flex_wrap()
                            .child(btn("generate", request, true, cx, move |s, w, cx| {
                                if w.has_marked_text(cx) {
                                    return;
                                }
                                if s.prompt.read(cx).text() == "" {
                                    s.prompt.update(cx, |e, cx| e.set_value(request, w, cx));
                                    s.ask(w, cx)
                                } else {
                                    s.chatting = true;
                                }
                            }))
                            .when(self.offers_read_workers(), |d| {
                                d.child(self.read_worker_menu("book-read-workers", cx))
                            }),
                    )
                },
            )
            .when(!self.special() && self.research(), |d| {
                d.child(
                    v_flex()
                        .p_2()
                        .gap_1()
                        .flex_none()
                        .child(
                            label(if self.journal && !self.paper.read(cx).slides() {
                                tr!("v3-journal-mode")
                            } else {
                                tr!("v3-journal-off")
                            })
                            .whitespace_normal(),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .child(btn(
                                    "research-chat",
                                    if self.chatting {
                                        tr!("v3-journal-show")
                                    } else {
                                        tr!("v3-journal-chat")
                                    },
                                    true,
                                    cx,
                                    |s, w, cx| {
                                        if w.has_marked_text(cx) {
                                            return;
                                        }
                                        if s.chatting {
                                            s.close_chat(w, cx)
                                        } else {
                                            s.chatting = true;
                                            w.focus(&s.prompt.read(cx).focus_handle(cx), cx);
                                        }
                                    },
                                ))
                                .child(btn(
                                    "research-more",
                                    tr!("v3-read-more"),
                                    self.research_more,
                                    cx,
                                    |s, _, _| {
                                        s.research_more = !s.research_more;
                                        if !s.research_more
                                            && matches!(
                                                s.inbox.as_str(),
                                                "inquiry" | "evidence" | "review"
                                            )
                                        {
                                            s.inbox = "materials".into()
                                        }
                                    },
                                ))
                                .when(self.last_entry(cx).is_some(), |d| {
                                    d.child(btn(
                                        "undo-entry",
                                        tr!("v3-undo-entry"),
                                        false,
                                        cx,
                                        Self::undo_entry,
                                    ))
                                }),
                        ),
                )
            })
            .when(overflow && self.more_panels, |d| {
                d.child(line()).child(more)
            })
            .child(tabs)
            .into_any_element()
    }
    fn document(&self, cx: &Cx) -> AnyElement {
        if let Some(article) = &self.article {
            return self.article_document(article, cx);
        }
        // Without a reliable map (including an invalid initial manuscript),
        // expose the very same editor for repairs. Keep the user's pane choice.
        let repair = self.panes == Panes::Paper
            && self.layout_error.is_some()
            && !self.paper.read(cx).mapped(cx);
        let code_visible = self.panes.code() || repair;
        self.paper
            .read(cx)
            .italic_variables
            .set(self.editor_options.italic_variables);
        self.paper
            .read(cx)
            .linked_source
            .set(self.panes == Panes::Both && self.editor_options.click_sync && !repair);
        let code = Editor::new(&self.source)
            .font_family(self.appearance.code_family())
            .w_full()
            .h(relative(1.))
            .bordered(false)
            .aria_label("Yumark")
            .readonly(
                !self.conflicts.is_empty()
                    || self.known.source.is_empty()
                    || (!code_visible && self.navigator.reading()),
            );
        let panes = h_flex().size_full().relative().min_w_0().min_h_0().child(
            v_flex()
                .when(code_visible, |d| d.child(self.notation_tools(cx)))
                .h_full()
                .overflow_hidden()
                .when(self.panes == Panes::Code || repair, |d| d.w_full())
                .when(self.panes == Panes::Both, |d| {
                    d.w(relative(0.45)).min_w(px(240.))
                })
                // GPUI dispatches text input and composition through the mounted editor.
                .when(!code_visible, |d| {
                    d.absolute().left_0().top_0().w(px(1.)).opacity(0.)
                })
                .child(
                    div()
                        .relative()
                        .min_h_0()
                        .flex_1()
                        .w_full()
                        .overflow_hidden()
                        .when(code_visible, |d| {
                            d.capture_any_mouse_down(cx.listener(
                                |s, event: &gpui_kit::MouseDownEvent, w, cx| {
                                    s.source_press = None;
                                    s.source_pulse = None;
                                    let m = event.modifiers;
                                    if event.button != gpui_kit::MouseButton::Left
                                        || w.has_marked_text(cx)
                                        || s.paper.read(cx).composing()
                                    {
                                        return;
                                    }
                                    let input = s.source.read(cx);
                                    let r = input.selected_range();
                                    if event.click_count == 1
                                        && !m.alt
                                        && !m.shift
                                        && (m.control
                                            || (cfg!(target_os = "macos") && m.platform)
                                            || (s.panes == Panes::Both
                                                && s.editor_options.click_sync
                                                && !m.platform))
                                    {
                                        s.source_press = Some((
                                            event.position,
                                            (r.start, r.end, input.is_selection_reversed()),
                                        ));
                                    }
                                    s.paper.update(cx, |p, cx| p.focus_source(cx));
                                    s.source_jump = None;
                                },
                            ))
                            .on_mouse_up(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|s, e: &gpui_kit::MouseUpEvent, w, cx| {
                                    let Some((start, prior)) = s.source_press.take() else {
                                        return;
                                    };
                                    if (start.x - e.position.x).abs() > px(4.)
                                        || (start.y - e.position.y).abs() > px(4.)
                                        || !s.source.read(cx).selected_range().is_empty()
                                        || e.modifiers.shift
                                        || e.modifiers.alt
                                    {
                                        return;
                                    }
                                    s.request_jump(true, w, cx);
                                    if let Some(job) = &mut s.source_jump {
                                        job.before_click = Some(prior);
                                    }
                                }),
                            )
                        })
                        .relative()
                        .child(code)
                        .when_some(
                            self.source_pulse.and_then(|(_, at)| {
                                let input = self.source.read(cx);
                                let (caret, line) = input.cursor_layout()?;
                                let center = caret.center() + input.scroll_offset();
                                let bounds = input.input_bounds();
                                (code_visible
                                    && at == input.cursor()
                                    && input.selected_range().is_empty()
                                    && bounds.contains(&center))
                                .then_some((
                                    caret.top() + input.scroll_offset().y - bounds.top(),
                                    line,
                                ))
                            }),
                            |d, (y, h)| {
                                d.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top(y)
                                        .w_full()
                                        .h(h)
                                        .bg(gpui_kit::rgba(0x16ab9824)),
                                )
                            },
                        ),
                ),
        );
        if !self.panes.paper() {
            return self.with_diagnostics(panes, cx);
        }
        let mut canvas = v_flex()
            .id("paper")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(self.paper.read(cx).scroll_handle())
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, w, _| w.prevent_default())
            .when(
                !self.editing_slides(cx) || self.navigator.ribbon.zoom == 0,
                |d| d.items_center(),
            )
            .bg(rgb(0xe9eeeb))
            .when(!self.editing_slides(cx), |d| d.px(px(26.)).py_5())
            .when(self.editing_slides(cx), |d| d.p_3().overflow_x_scroll());
        if self.pages == 0 && self.layout_error.is_none() {
            canvas = canvas.child(div().pt_12().child(label(tr!("v3-typesetting"))));
        }
        canvas = canvas.child(
            div()
                .when(
                    !self.editing_slides(cx) || self.navigator.ribbon.zoom == 0,
                    |d| d.w_full(),
                )
                .when(
                    self.editing_slides(cx) && self.navigator.ribbon.zoom > 0,
                    |d| {
                        d.w(px(self.sheet.0 * self.navigator.ribbon.zoom as f32 / 100.))
                            .mx_auto()
                    },
                )
                .max_w(px(if !self.editing_slides(cx) {
                    900.
                } else if self.navigator.ribbon.zoom == 0 {
                    self.navigator.ribbon.fit_width
                } else {
                    self.sheet.0 * 2.2
                }))
                .flex_none()
                .child(self.paper.clone()),
        );
        let handle = self.paper.read(cx).scroll_handle();
        let panes = panes.when(!repair, |panes| {
            panes.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .when(self.columns_active() && !self.editing_slides(cx), |d| {
                        d.child(
                            h_flex()
                                .w_full()
                                .h(px(26.))
                                .px_2()
                                .flex_none()
                                .child(self.dock_location(cx)),
                        )
                    })
                    .child(self.nav_bar(cx))
                    .when(self.navigator.writing, |d| d.child(self.ribbon(cx)))
                    .when(!self.editing_slides(cx), |d| {
                        d.children(self.directions(false, cx))
                    })
                    .child(
                        if self.editing_slides(cx) && self.navigator.ribbon.handout {
                            self.handout(cx)
                        } else {
                            self.dock_center(scroll::frame(canvas, handle).into_any_element(), cx)
                        },
                    )
                    .when(self.editing_slides(cx), |d| d.child(self.speaker_strip(cx))),
            )
        });
        self.with_diagnostics(panes, cx)
    }
    fn approve(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(Review {
            source: draft,
            checkout,
            id,
            ..
        }) = &self.review
        else {
            return;
        };
        let code = text(draft, cx);
        if self.review.as_ref().is_some_and(|r| r.manuscript.is_none())
            && *checkout != local_apps::selected(&self.config.profile)
        {
            self.status = tr!("v3-proposal-stale").into();
            return;
        }
        if let Some((key, base)) = self.review.as_ref().and_then(|r| r.skill.as_ref()) {
            let result = app_skills::approve(
                &self.config.profile,
                *key,
                self.apps[0].origin.as_ref(),
                base,
                &code,
            );
            match result {
                Ok(()) => {
                    self.status = tr!("v3-skill-saved", path = key.path());
                    self.review = None;
                }
                Err(e) => self.status = format!("{e:#}"),
            }
            cx.notify();
            return;
        }
        if let Some(base) = self.review.as_ref().and_then(|r| r.manuscript.as_ref()) {
            let old = text(&self.source, cx);
            if self.busy()
                || self.dirty(cx)
                || w.has_marked_text(cx)
                || self.known.source != *base
                || stamp(&old) != *base
            {
                self.status = tr!("v3-proposal-stale").into();
                return;
            }
            self.review = None;
            self.chatting = false;
            self.source.update(cx, |s, cx| {
                s.focus(w, cx);
                s.replace_range_atomically(0..old.len(), &code, w, cx);
            });
            return;
        }
        if let (Some(root), Some(key)) = (checkout, self.editable_app()) {
            let base = self
                .chat
                .iter()
                .find(|t| &t.id == id)
                .map(|t| t.base.clone());
            let result = base
                .context(tr!("v3-proposal-stale"))
                .and_then(|base| local_apps::save(&self.config.profile, root, key, &base, &code));
            match result {
                Ok(()) => {
                    self.review = None;
                    self.status = match self.refresh_local() {
                        Ok(_) => tr!("v3-task-saved").into(),
                        Err(e) => e.to_string(),
                    };
                    cx.notify()
                }
                Err(e) => self.status = format!("{e:#}"),
            }
            return;
        }
        let result = catalog::install(&self.config.profile, tr!("v3-app"), &code)
            .and_then(|path| Application::load(&self.config.profile, &path));
        match result {
            Ok(app) => {
                self.apps.push(app);
                self.select_app(self.apps.len() - 1, w, cx);
            }
            Err(e) => self.status = format!("{e:#}"),
        }
    }
    fn workspace(&self, cx: &Cx) -> AnyElement {
        if let Some(review) = self.tex_review(cx) {
            return review;
        }
        if let Some(form) = &self.market {
            return form.clone().into_any_element();
        }
        if let Some(form) = &self.submission {
            return form.clone().into_any_element();
        }
        if let Some((index, merge::Merge::Conflict { local, remote })) = self
            .conflicts
            .iter()
            .enumerate()
            .find(|(_, c)| matches!(c, merge::Merge::Conflict { .. }))
        {
            let mut prefix = String::new();
            let mut suffix = String::new();
            if let Some(merge::Merge::Clean(text)) = self.conflicts[..index].last() {
                let end = text.rsplit('\n').next().unwrap_or("");
                let start = end.char_indices().rev().nth(15).map(|v| v.0).unwrap_or(0);
                prefix.push_str(&end[start..]);
            }
            if let Some(merge::Merge::Clean(text)) = self.conflicts.get(index + 1) {
                suffix.extend(text.chars().take_while(|ch| *ch != '\n').take(16));
            }
            let mut compare = v_flex()
                .id("conflict")
                .size_full()
                .overflow_y_scroll()
                .p_6()
                .gap_3()
                .child(tr!("v3-conflict"))
                .child(label(tr!("v3-keep-both")));
            for (side, value) in [(false, local), (true, remote)] {
                let value = if value.is_empty() {
                    tr!("v3-deleted")
                } else {
                    value.as_str()
                };
                let snippet = gpui_kit::StyledText::new(format!("{prefix}{value}{suffix}"))
                    .with_highlights([(
                        prefix.len()..prefix.len() + value.len(),
                        gpui_kit::HighlightStyle {
                            background_color: Some(rgb(0xc9e5d7).into()),
                            color: Some(rgb(GREEN).into()),
                            ..Default::default()
                        },
                    )]);
                compare = compare
                    .child(
                        div()
                            .p_3()
                            .bg(rgb(0xf5f8f6))
                            .whitespace_normal()
                            .child(snippet),
                    )
                    .child(btn(
                        if side {
                            "remote-choice"
                        } else {
                            "local-choice"
                        },
                        if side {
                            tr!("v3-use-server")
                        } else {
                            tr!("v3-use-local")
                        },
                        true,
                        cx,
                        move |s, w, cx| s.resolve(side, w, cx),
                    ));
            }
            return compare.into_any_element();
        }
        if let Some(Review {
            skill,
            manuscript,
            source: proposed,
            diff,
            full,
            ..
        }) = &self.review
        {
            let body = if let Some(change) = diff.as_ref().filter(|_| !*full) {
                div()
                    .id("review-diff")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .bg(rgb(0xf8faf9))
                    .p_4()
                    .whitespace_normal()
                    .line_height(px(21.))
                    .child(change.preview())
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Editor::new(proposed)
                            .w_full()
                            .h(relative(1.))
                            .bordered(false)
                            .readonly(true),
                    )
                    .into_any_element()
            };
            return v_flex()
                .size_full()
                .child(
                    bar()
                        .child(if skill.is_some() {
                            tr!("v3-skill-proposal")
                        } else {
                            tr!("v3-proposal")
                        })
                        .when(diff.is_some(), |d| {
                            d.child(btn("patch", tr!("v3-diff"), !*full, cx, |s, _, _| {
                                if let Some(r) = &mut s.review {
                                    r.full = false
                                }
                            }))
                            .child(btn(
                                "full",
                                tr!("v3-full"),
                                *full,
                                cx,
                                |s, _, _| {
                                    if let Some(r) = &mut s.review {
                                        r.full = true
                                    }
                                },
                            ))
                        })
                        .when(diff.is_none(), |d| d.child(label(tr!("v3-older-proposal"))))
                        .child(div().flex_1())
                        .when(
                            manuscript.is_none()
                                && (if skill.is_some() {
                                    self.apps[0].origin.is_some()
                                } else {
                                    self.apps[self.active].origin.is_some()
                                }),
                            |d| {
                                d.child(btn("pr", "Draft PR", false, cx, |s, w, cx| {
                                    s.submit(true, w, cx)
                                }))
                            },
                        )
                        .when(
                            (skill.is_some() && diff.is_some())
                                || skill.is_none()
                                    && (manuscript.is_none()
                                        || diff.is_some()
                                            && manuscript.as_ref() == Some(&self.known.source)),
                            |d| {
                                d.child(btn(
                                    "install",
                                    if skill.is_some() {
                                        if local_apps::selected(&self.config.profile).is_some() {
                                            tr!("v3-skill-write")
                                        } else {
                                            tr!("v3-skill-apply")
                                        }
                                    } else if manuscript.is_some() {
                                        tr!("v3-apply")
                                    } else if self.editable_app().is_some()
                                        && local_apps::selected(&self.config.profile).is_some()
                                    {
                                        tr!("v3-apps-write")
                                    } else {
                                        tr!("v3-enable")
                                    },
                                    true,
                                    cx,
                                    |s, w, cx| s.approve(w, cx),
                                ))
                            },
                        )
                        .child(btn("back", tr!("v3-back"), false, cx, |s, _, _| {
                            s.review = None
                        })),
                )
                .when_some(skill.as_ref(), |d, (key, _)| d.child(label(key.path())))
                .child(body)
                .into_any_element();
        }
        if self.file.is_empty() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    div()
                        .text_size(px(19.))
                        .font_semibold()
                        .child(tr!("v3-start")),
                )
                .when(roots::available(&self.servers), |v| {
                    v.child(label(tr!("v3-workspace-hint")))
                        .child(self.add_workspace("home-add", true, cx))
                })
                .when(
                    self.tab_app() == "research" && self.tabs.thread_settings,
                    |v| {
                        v.child(btn(
                            "home-study",
                            tr!("v3-new-study"),
                            true,
                            cx,
                            |s, w, cx| {
                                s.create_at(
                                    s.servers.current,
                                    sync::Operation::CreateResearch,
                                    w,
                                    cx,
                                )
                            },
                        ))
                    },
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(btn(
                            "blank-doc",
                            tr!("v3-new-document"),
                            true,
                            cx,
                            |s, w, cx| s.new_manuscript(false, w, cx),
                        ))
                        .child(btn(
                            "blank-slide",
                            tr!("v3-new-slides"),
                            true,
                            cx,
                            |s, w, cx| s.new_manuscript(true, w, cx),
                        ))
                        .child(btn(
                            "open-file",
                            tr!("v3-open-manuscript"),
                            false,
                            cx,
                            |s, w, cx| s.choose_manuscript(false, w, cx),
                        )),
                )
                .child(btn(
                    "home-templates",
                    tr!("v3-template"),
                    false,
                    cx,
                    |s, w, cx| s.templates(w, cx),
                ))
                .child(label(tr!("v3-auto-save")))
                .child(btn(
                    "restore-tabs",
                    tr!("v3-closed"),
                    false,
                    cx,
                    |s, _, _| s.tabs.show_history = true,
                ))
                .into_any_element();
        }
        self.frame
            .screen
            .iter()
            .find(|n| matches!(n, Node::Workspace { .. }))
            .map(|n| self.node(n, cx))
            .unwrap_or_else(|| self.document(cx))
    }

    fn tasks(&self, w: &mut Window, cx: &mut Cx) -> AnyElement {
        let list = v_flex()
            .id("todo")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4();
        let turns: Vec<_> = self
            .chat
            .iter()
            .rev()
            .filter(|t| {
                !t.tasks.is_empty()
                    || matches!(
                        t.phase,
                        fuzukue_v3::Phase::Proposed | fuzukue_v3::Phase::Failed
                    )
            })
            .collect();
        let key = format!("tasks-{}", self.room_key());
        if turns.is_empty() {
            return scroll::Panel {
                id: key,
                body: list
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .text_color(rgb(MUTED))
                            .child(icon!("v3-todo"))
                            .child(tr!("v3-no-tasks")),
                    )
                    .child(label(tr!("v3-tasks-hint")).whitespace_normal()),
            }
            .into_any_element();
        }
        let rows = Rows::new(
            &key,
            turns.iter().map(|t| t.id.as_str()),
            |i, _| px(60. + 80. * turns[i].tasks.len() as f32),
            None,
            w,
            cx,
        );
        let mut entries = Vec::with_capacity(rows.range.len());
        for turn in &turns[rows.range.clone()] {
            let mut entry = v_flex()
                .flex_none()
                .w_full()
                .min_w_0()
                .gap_3()
                .pb_3()
                .child(
                    div()
                        .text_size(px(14.))
                        .font_semibold()
                        .whitespace_normal()
                        .child(turn.message.clone()),
                );
            if turn.phase.active() && !turn.reply.is_empty() {
                entry = entry.child(
                    div()
                        .flex_none()
                        .whitespace_normal()
                        .child(turn.reply.clone()),
                );
            }
            for (n, task) in conversation::visible_tasks(turn) {
                entry = entry.child(
                    conversation::task(format!("inbox-{}-{n}", turn.id), task, turn.phase)
                        .flex_none(),
                );
            }
            if turn.phase == fuzukue_v3::Phase::Proposed {
                let id = turn.id.clone();
                entry = entry.child(btn(
                    &format!("task-{id}"),
                    if turn.skill_edit.is_some() {
                        tr!("v3-skill-proposal")
                    } else if turn.document_edit {
                        tr!("v3-manuscript-proposal")
                    } else {
                        tr!("v3-app-proposal")
                    },
                    true,
                    cx,
                    move |s, w, cx| s.show_proposal(id.clone(), None, w, cx),
                ));
            } else if turn.phase == fuzukue_v3::Phase::Failed {
                entry = entry.child(label(turn.reply.clone()).whitespace_normal());
            }
            entries.push(rows.row(entry.child(line())));
        }
        let handle = rows.scroll.clone();
        let list = rows.fill(list, entries).track_scroll(&handle);
        v_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(rows.settle())
            .child(scroll::frame(list, &handle))
            .into_any_element()
    }
    pub(super) fn special(&self) -> bool {
        self.settings
            || self.office.open
            || self.tex.reviewing()
            || self.library.is_some()
            || self.migration.is_some()
            || self.writing_cards.is_some()
            || self.dev_changes.is_some()
            || self.task.is_some()
            || self.review.is_some()
            || self.market.is_some()
            || self.submission.is_some()
            || !self.conflicts.is_empty()
    }
    pub(crate) fn dialogue(&self) -> bool {
        is_dialogue(&self.file) || self.chatting
    }
    fn close_chat(&mut self, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) {
            return;
        }
        w.blur(cx);
        self.leave_archive();
        self.chatting = false;
        cx.notify()
    }
    fn language_bar(&self, cx: &Cx) -> Option<AnyElement> {
        if self.language.choices.is_empty()
            || self.language.last.as_ref() != Some(&self.language_key())
        {
            return None;
        }
        let mut row = h_flex()
            .id("language-help")
            .h(px(32.))
            .flex_none()
            .overflow_x_scroll()
            .px_3()
            .gap_1();
        for (idx, (range, word)) in self.language.choices.iter().enumerate() {
            let (bytes, insert) = (range.clone(), word.clone());
            row = row.child(btn(
                &format!("complete-{idx}"),
                word,
                true,
                cx,
                move |s, w, cx| {
                    if w.has_marked_text(cx) || s.language.last.as_ref() != Some(&s.language_key())
                    {
                        return;
                    }
                    s.source.update(cx, |e, cx| {
                        e.replace_range_atomically(bytes.clone(), &insert, w, cx);
                        e.focus(w, cx)
                    });
                    s.language.choices.clear();
                },
            ));
        }
        Some(row.into_any_element())
    }
    fn toolbar(&self, cx: &Cx) -> AnyElement {
        if let Some(cards) = &self.writing_cards {
            return cards.bar(self.exporting, cx);
        }
        if let Some(batch) = &self.migration {
            return bar()
                .child(tr!("v3-tex-folder"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(batch.project.clone()),
                )
                .when(!self.exporting, |d| {
                    d.child(btn("exit-batch", tr!("v3-close"), false, cx, |s, w, cx| {
                        s.migration = None;
                        w.blur(cx)
                    }))
                })
                .into_any_element();
        }
        if self.settings {
            return bar()
                .child(tr!("v3-settings"))
                .child(div().flex_1())
                .child(btn(
                    "back-settings",
                    tr!("v3-close"),
                    false,
                    cx,
                    |s, _, _| s.settings = false,
                ))
                .into_any_element();
        }
        let dialogue = self.dialogue() && !self.special();
        if dialogue && is_dialogue(&self.file) {
            if let Some((previous, editor)) = &self.rename {
                let title = editor.clone();
                let original = previous.clone();
                return bar()
                    .child(
                        div().flex_1().min_w_0().h(px(34.)).overflow_hidden().child(
                            Editor::new(editor)
                                .w_full()
                                .h_full()
                                .aria_label(tr!("v3-thread-name")),
                        ),
                    )
                    .child(btn(
                        "save-title",
                        tr!("v3-save"),
                        true,
                        cx,
                        move |s, w, cx| {
                            if !w.has_marked_text(cx) {
                                s.schedule(
                                    sync::Operation::RenameThread {
                                        previous: original.clone(),
                                        title: text(&title, cx),
                                    },
                                    cx,
                                )
                            }
                        },
                    ))
                    .child(btn(
                        "cancel-title",
                        tr!("v3-dismiss"),
                        false,
                        cx,
                        |s, w, cx| {
                            s.rename = None;
                            w.blur(cx)
                        },
                    ))
                    .into_any_element();
            }
        }
        let saving = if !self.conflicts.is_empty() {
            tr!("v3-await-choice")
        } else if self.exporting {
            tr!("v3-exporting")
        } else if !self.online {
            tr!("v3-reconnecting")
        } else if self.file.is_empty() {
            ""
        } else if self.known.source.is_empty() {
            tr!("v3-syncing")
        } else if self.article.is_some() && !is_draft(&self.file) {
            if self.dirty(cx) || self.unconfirmed.is_some() {
                tr!("v3-saving")
            } else {
                tr!("v3-article-saved")
            }
        } else if is_draft(&self.file) {
            if self.dirty(cx) || self.unconfirmed.is_some() {
                tr!("v3-saving-draft")
            } else {
                tr!("v3-draft")
            }
        } else {
            ""
        };
        bar()
            .when(dialogue, |d| {
                d.child(icon!("message-square"))
                    .child(if is_dialogue(&self.file) {
                        tr!("v3-dialogue")
                    } else {
                        tr!("v3-manuscript-chat")
                    })
            })
            .when(dialogue && is_dialogue(&self.file), |d| {
                let Some(t) = self.threads.iter().find(|t| t.key == self.file) else {
                    return d;
                };
                let title = t.title.clone();
                d.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_semibold()
                        .child(title.clone()),
                )
                .child(btn(
                    "rename",
                    tr!("v3-rename"),
                    false,
                    cx,
                    move |s, w, cx| {
                        if w.has_marked_text(cx) {
                            return;
                        }
                        let editor = input(w, cx, &title);
                        w.focus(&editor.read(cx).focus_handle(cx), cx);
                        s.rename = Some((title.clone(), editor));
                    },
                ))
            })
            .when(
                dialogue && is_dialogue(&self.file) && self.previous.is_some(),
                |d| {
                    let project = self.project();
                    d.child(btn(
                        "project",
                        if project.is_empty() {
                            tr!("v3-project").to_string()
                        } else {
                            let short: String = project
                                .chars()
                                .rev()
                                .take(34)
                                .collect::<Vec<_>>()
                                .into_iter()
                                .rev()
                                .collect();
                            format!(
                                "{} · {}{short}",
                                tr!("v3-project"),
                                if short.len() < project.len() {
                                    "…"
                                } else {
                                    ""
                                }
                            )
                        },
                        !project.is_empty(),
                        cx,
                        |s, w, cx| s.choose_project(w, cx),
                    ))
                    .when(!project.is_empty(), |d| {
                        d.child(btn("unbind", "×", false, cx, |s, _, cx| {
                            s.bind_project(String::new(), cx)
                        }))
                        .child(btn(
                            "tex-folder",
                            tr!("v3-tex-folder"),
                            false,
                            cx,
                            |s, w, cx| s.list_migration(w, cx),
                        ))
                        .child(btn(
                            "writing-cards",
                            tr!("v3-writing-cards"),
                            false,
                            cx,
                            |s, w, cx| s.open_cards(w, cx),
                        ))
                    })
                    .when(
                        self.tab_app().is_empty() && self.tabs.chat_permissions == Some(true),
                        |d| {
                            d.child(btn(
                                "develop",
                                tr!("v3-dev-continue"),
                                self.inbox == "@dev",
                                cx,
                                |s, _, cx| {
                                    s.inbox = "@dev".into();
                                    s.reveal_inbox(cx);
                                    cx.notify();
                                },
                            ))
                        },
                    )
                },
            )
            .when(
                dialogue
                    && self.office.enabled
                    && is_dialogue(&self.file)
                    && self.tab_app().is_empty(),
                |d| d.child(self.team_button("chat-team", cx)),
            )
            .when(!is_dialogue(&self.file), |d| {
                d.child(
                    div().truncate().min_w_0().font_semibold().child(
                        self.file
                            .strip_prefix(fuzukue_v3::DRAFT)
                            .unwrap_or(&self.file)
                            .to_owned(),
                    ),
                )
            })
            .child(label(saving))
            .child(div().flex_1())
            .when(dialogue, |d| {
                d.when(
                    !is_dialogue(&self.file) && self.previous != Some(false),
                    |d| {
                        let reading = self.archive.is_some();
                        d.child(btn(
                            "previous",
                            if reading {
                                tr!("v3-current-chat")
                            } else {
                                tr!("v3-previous-chat")
                            },
                            reading,
                            cx,
                            move |s, w, cx| {
                                if w.has_marked_text(cx) {
                                    return;
                                }
                                if reading {
                                    s.leave_archive();
                                    cx.notify()
                                } else {
                                    s.schedule(sync::Operation::Previous, cx);
                                }
                            },
                        ))
                    },
                )
                .child(label(if self.demo {
                    tr!("v3-demo")
                } else {
                    agents::provider(self.agent_choice().map_or("", agents::responder))
                }))
                .when(!is_dialogue(&self.file), |d| {
                    d.child(btn(
                        "exit-chat",
                        tr!("v3-back-manuscript"),
                        true,
                        cx,
                        |s, w, cx| s.close_chat(w, cx),
                    ))
                })
            })
            .when(!dialogue && !self.file.is_empty() && !self.special(), |d| {
                if let Some(article) = &self.article {
                    return self.article_tools(article, d, cx);
                }
                let slides = self.paper.read(cx).slides();
                let insert = self.can_insert(cx) && (self.pages > 0 || self.panes.code());
                let d = d.when(insert && !slides, |bar| {
                    bar.child(self.composition_button(cx))
                        .child(self.insert_button(cx))
                });
                d.when(
                    self.tab_app() == "studio" && !self.tex.paired && !slides,
                    |bar| {
                        bar.child(symbol(
                            "write-body",
                            tr!("v3-article-open"),
                            icon!("file-pen-line"),
                            false,
                            cx,
                            Self::write_body,
                        ))
                    },
                )
                .when(
                    self.panes.paper() && self.paper.read(cx).selected_text(cx).is_some(),
                    |d| {
                        d.child(btn(
                            "annotate",
                            tr!("v3-add-comment"),
                            true,
                            cx,
                            |s, w, cx| s.start_note(w, cx),
                        ))
                        .child(btn(
                            "selection-ask",
                            tr!("nav-ask-selection"),
                            false,
                            cx,
                            Self::attach_selection,
                        ))
                    },
                )
                .when(self.panes.paper() && insert && !slides, |d| {
                    d.child(btn("drawing", tr!("v3-draw"), false, cx, |s, w, cx| {
                        s.open_drawing(None, w, cx)
                    }))
                })
                .when(
                    self.panes.paper() && self.pages > 1 && !self.editing_slides(cx),
                    |d| {
                        d.child(self.page_step(false, cx))
                            .child(self.page_number(cx))
                            .child(self.page_step(true, cx))
                    },
                )
                .when(insert && slides && !self.editing_slides(cx), |bar| {
                    bar.child(self.insert_button(cx))
                })
                .when(self.tex.paired, |d| d.child(self.tex.button(cx)))
                .when(slides && !self.editing_slides(cx), |d| {
                    d.child(btn(
                        "slide-viewer",
                        tr!("v3-show-open"),
                        true,
                        cx,
                        Self::open_presentation,
                    ))
                })
                .child(symbol(
                    "save-manuscript",
                    tr!("v3-save-as"),
                    icon!("v3-save"),
                    false,
                    cx,
                    |s, w, cx| s.choose_manuscript(true, w, cx),
                ))
                .child(symbol(
                    "preview",
                    if self.panes.paper() {
                        tr!("v3-hide-paper")
                    } else {
                        tr!("v3-show-paper")
                    },
                    icon!("file-text"),
                    self.panes.paper(),
                    cx,
                    |s, w, cx| s.set_panes(s.panes.toggle_paper(), w, cx),
                ))
                .child(symbol(
                    "source",
                    if self.panes.code() {
                        tr!("v3-hide-code")
                    } else {
                        tr!("v3-show-code")
                    },
                    icon!("v3-code"),
                    self.panes.code(),
                    cx,
                    |s, w, cx| s.set_panes(s.panes.toggle_code(), w, cx),
                ))
                .child(div().w(px(1.)).h(px(16.)).bg(rgb(LINE)))
                .child(btn("pdf", "PDF", false, cx, |s, w, cx| {
                    s.export("pdf", w, cx)
                }))
                .child(btn("tex", "TeX", false, cx, |s, w, cx| {
                    s.export("tex", w, cx)
                }))
                .child(btn("tex-zip", tr!("v3-tex-zip"), false, cx, |s, w, cx| {
                    s.export("zip", w, cx)
                }))
            })
            .id("workspace-tools")
            .overflow_x_scroll()
            .into_any_element()
    }
    fn composer(&self, cx: &mut Cx) -> AnyElement {
        use gpui_kit::{
            base::Disableable as _,
            component::{button::ButtonVariants as _, IconName},
        };
        let mut d = v_flex().id("composer").w_full().flex_none().bg(rgb(PAPER));
        if self.dialogue() {
            let count = self.materials.read(cx).count();
            let files = self.uploads.pending(&self.room_key());
            let loading = self.uploads.loading(&self.room_key());
            let busy = self.pending.is_some() || self.sending;
            let room = self.room_key();
            let target = self.supplement_target().map(str::to_owned);
            let key_target = target.clone();
            let key_room = room.clone();
            let steering = self.supplement_sending();
            let selected = self.agent_choice().filter(|_| target.is_none());
            let dedicated = selected.is_some_and(fuzukue_v3::AgentRun::dedicated);
            let text_only = dedicated && selected.is_some_and(|run| run.workers == 0);
            let agent_error = selected.and_then(|run| {
                self.check_agents(run, !files.is_empty())
                    .err()
                    .map(|e| e.to_string())
            });
            let can_start = agent_error.is_none();
            let blocked = target.is_some()
                && (!self.accepts_supplement() || !self.uploads.supported && !files.is_empty());
            let send_label = if steering {
                tr!("v3-steering")
            } else if target.is_some() {
                tr!("v3-steer")
            } else {
                tr!("v3-send")
            };
            let notice = self
                .supplements
                .get(&room)
                .and_then(|p| p.error.clone())
                .or(agent_error)
                .or_else(|| {
                    if steering {
                        Some(tr!("v3-steering").to_owned())
                    } else if target.is_none() {
                        None
                    } else if !self.uploads.supported && !files.is_empty() {
                        Some(tr!("v3-attachment-upgrade").to_owned())
                    } else if blocked {
                        Some(tr!("v3-steer-unavailable").to_owned())
                    } else {
                        Some(tr!("v3-steer").to_owned())
                    }
                });
            let has_content =
                !files.is_empty() || !self.prompt.read(cx).text().to_string().trim().is_empty();
            let enabled = has_content
                && can_start
                && (!busy || target.is_some())
                && !loading
                && self.online
                && !steering
                && !blocked;
            let stop = self
                .chat
                .last()
                .filter(|t| t.phase.active() && t.cancellable)
                .and_then(|turn| self.turn_stop_button(&turn.id, cx));
            let show_send = stop.is_none() || has_content || loading;
            d = d
                .max_w(px(conversation::WIDTH))
                .mx_auto()
                .px(px(20.))
                .pb_2()
                .gap_1()
                .children(self.target_chip(cx))
                .when_some(notice, |d, text| d.child(label(text).whitespace_normal()))
                .when(loading, |d| d.child(label(tr!("v3-loading-attachments"))))
                .when(!files.is_empty(), |d| {
                    d.child(self.attachment_chips(cx))
                        .child(label(tr!("v3-keep-files")).whitespace_normal())
                })
                .child(
                    h_flex()
                        .id("chat-options")
                        .h(px(30.))
                        .gap_1()
                        .overflow_x_scroll()
                        .when(!is_dialogue(&self.file), |d| {
                            d.child(btn(
                                "material-picker",
                                tr!("v3-add-material"),
                                false,
                                cx,
                                |s, w, cx| {
                                    s.inbox = "materials".into();
                                    s.materials.update(cx, |m, cx| m.pick(w, cx))
                                },
                            ))
                            .child(btn(
                                "paste-material",
                                tr!("v3-paste"),
                                false,
                                cx,
                                |s, w, cx| {
                                    s.inbox = "materials".into();
                                    s.materials.update(cx, |m, cx| m.paste(w, cx))
                                },
                            ))
                            .when(self.active == 0, |d| {
                                d.child(btn(
                                    "policy",
                                    tr!("v3-guidelines"),
                                    self.inbox == "policy",
                                    cx,
                                    |s, _, _| s.inbox = "policy".into(),
                                ))
                            })
                        })
                        .when(count > 0, |d| {
                            d.child(btn(
                                "unpin",
                                tr!("v3-material-count", count = count),
                                false,
                                cx,
                                |s, _, cx| s.materials.update(cx, |m, cx| m.clear(cx)),
                            ))
                        })
                        .when(self.previous.is_some() && !dedicated, |d| {
                            let keys = self
                                .references
                                .get(&self.room_key())
                                .map_or(&[][..], Vec::as_slice);
                            let count = keys.len();
                            d.child(btn(
                                "library",
                                if count == 0 {
                                    tr!("v3-reference-library").to_string()
                                } else {
                                    let first = fuzukue_v3::leaf(&keys[0]);
                                    let name = first.chars().take(28).collect::<String>();
                                    let more = if name.len() < first.len() { "…" } else { "" };
                                    format!(
                                        "{} · {count}  {name}{more}",
                                        tr!("v3-reference-library")
                                    )
                                },
                                count > 0,
                                cx,
                                |s, w, cx| s.load_library(None, w, cx),
                            ))
                        })
                        .child(div().flex_1())
                        .when(self.offers_agents(), |d| d.child(self.agent_button(cx)))
                        .when(self.offers_read_workers() && target.is_none(), |d| {
                            d.child(self.read_worker_menu("chat-read-workers", cx))
                        })
                        .when(text_only, |d| d.child(label(tr!("v3-agent-text"))))
                        .when(self.tabs.initialized, |d| d.child(self.permission_menu(cx)))
                        .child(
                            label(tr!(
                                "v3-chat-key",
                                key = if cfg!(target_os = "macos") {
                                    "⌘ Enter"
                                } else {
                                    "Ctrl + Enter"
                                }
                            ))
                            .flex_none(),
                        ),
                )
                .child(
                    h_flex()
                        .id("chat-input-box")
                        .w_full()
                        .items_end()
                        .gap(sizes::TARGET_GAP)
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(LINE))
                        .p(sizes::TARGET_GAP)
                        .child(
                            sizes::touch_button("attach")
                                .icon(IconName::Plus)
                                .outline()
                                .tooltip(tr!("v3-attach"))
                                .accessibility_label(tr!("v3-attach"))
                                .disabled(
                                    dedicated || loading || files.len() >= fuzukue_v3::UPLOAD_COUNT,
                                )
                                .on_click(cx.listener(|s, _, w, cx| s.pick_attachment(w, cx))),
                        )
                        .child(
                            v_flex()
                                .min_h(sizes::CONTROL_HEIGHT)
                                .justify_center()
                                .flex_1()
                                .min_w_0()
                                .on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
                                    if event.keystroke.key == "enter"
                                        && !event.keystroke.modifiers.shift
                                        && (event.keystroke.modifiers.control
                                            || event.keystroke.modifiers.platform)
                                    {
                                        s.submit_to(&key_room, key_target.as_deref(), w, cx);
                                        cx.stop_propagation();
                                    }
                                }))
                                .child(
                                    sizes::touch_textarea(&self.prompt, tr!("v3-compose"))
                                        .on_paste({
                                            let desk = cx.weak_entity();
                                            move |item, _, cx| {
                                                desk.update(cx, |s, cx| s.paste_files(item, cx))
                                                    .unwrap_or(false)
                                            }
                                        }),
                                ),
                        )
                        .when_some(stop, |row, button| row.child(button))
                        .when(show_send, |row| {
                            row.child(
                                // A held click must not turn a supplement into a new request.
                                sizes::touch_button(format!("send-{room:?}-{target:?}"))
                                    .icon(IconName::ArrowUp)
                                    .primary()
                                    .disabled(!enabled)
                                    .tooltip(send_label)
                                    .accessibility_label(send_label)
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        s.submit_to(&room, target.as_deref(), w, cx)
                                    })),
                            )
                        }),
                );
        } else {
            d = d.border_t_1().border_color(rgb(LINE)).px_4();
            d = d
                .cursor_pointer()
                .on_click(cx.listener(|s, _, w, cx| {
                    s.attach_selection(w, cx);
                }))
                .child(
                    h_flex()
                        .h(px(BAR))
                        .gap_3()
                        .text_color(rgb(MUTED))
                        .child(icon!("message-square"))
                        .child(if self.prompt.read(cx).text() == "" {
                            tr!("v3-chat-manuscript")
                        } else {
                            tr!("v3-resume")
                        })
                        .child(div().flex_1())
                        .when(self.paper.read(cx).selected_text(cx).is_some(), |r| {
                            r.child(label(tr!("nav-prompt-scope")))
                        })
                        .child(label("Ctrl + L"))
                        .child(icon!("chevron-up")),
                );
        }
        d.into_any_element()
    }
    fn title(&self, w: &mut Window, cx: &mut Cx) -> AnyElement {
        use gpui_kit::{assets::IconName, MouseButton, WindowControlArea as Area};
        let drag = w.use_keyed_state("v3-title-drag", cx, |_, _| std::cell::Cell::new(false));
        let title = if self.office.in_rail() || self.tab_app().is_empty() {
            tr!("v3-dialogue").to_owned()
        } else {
            self.apps[self.active].name.clone()
        };
        let bar = h_flex()
            .h(px(40.))
            .flex_none()
            .px_2()
            .border_b_1()
            .border_color(rgb(LINE))
            .bg(rgb(0xf6f8f7))
            .when(cfg!(target_os = "macos"), |d| d.pl(px(82.)))
            .child(
                h_flex()
                    .h_full()
                    .flex_1()
                    .id("v3-title")
                    .gap_2()
                    .px_2()
                    .window_control_area(Area::Drag)
                    .on_double_click(|_, w, _| {
                        if !cfg!(target_os = "windows") {
                            w.zoom_window()
                        }
                    })
                    .on_mouse_down(MouseButton::Left, {
                        let drag = drag.clone();
                        move |_, _, cx| drag.read(cx).set(true)
                    })
                    .on_mouse_move(move |ev, w, cx| {
                        if drag.read(cx).replace(false)
                            && ev.pressed_button == Some(MouseButton::Left)
                            && !cfg!(target_os = "windows")
                        {
                            w.start_window_move()
                        }
                    })
                    .child(
                        h_flex()
                            .size(px(24.))
                            .justify_center()
                            .rounded_md()
                            .bg(rgb(GREEN))
                            .text_color(rgb(PAPER))
                            .child(icon!("book-open")),
                    )
                    .child(div().font_semibold().child("fuzukue"))
                    .child(label(" / "))
                    .child(label(title))
                    .child(label(" / "))
                    .child(label(self.servers.items[self.servers.current].0.clone())),
            )
            .when(self.office.enabled, |d| d.child(self.office_button(cx)))
            .child(btn(
                "connections",
                self.workspace
                    .upgrade()
                    .map(|h| h.read(cx).links.status())
                    .unwrap_or_default(),
                false,
                cx,
                |s, w, cx| connections::open(s, w, cx),
            ))
            .child(symbol(
                "settings",
                tr!("v3-common-settings"),
                icon!("settings"),
                self.settings,
                cx,
                |s, w, cx| s.set_settings(!s.settings, w, cx),
            ));
        if cfg!(target_os = "macos") {
            return bar.into_any_element();
        }
        let controls = w.window_controls();
        let wrap = |area, icon| {
            div()
                .when(cfg!(target_os = "windows"), |d| d.window_control_area(area))
                .child(icon)
        };
        bar.when(controls.minimize, |d| {
            d.child(wrap(
                Area::Min,
                symbol(
                    "min",
                    tr!("v3-minimize"),
                    Icon::new(IconName::WindowMinimize),
                    false,
                    cx,
                    |_, w, _| w.minimize_window(),
                ),
            ))
        })
        .when(controls.maximize, |d| {
            d.child(wrap(
                Area::Max,
                symbol(
                    "max",
                    if w.is_maximized() {
                        tr!("v3-undo")
                    } else {
                        tr!("v3-maximize")
                    },
                    Icon::new(if w.is_maximized() {
                        IconName::WindowRestore
                    } else {
                        IconName::WindowMaximize
                    }),
                    false,
                    cx,
                    |_, w, _| w.zoom_window(),
                ),
            ))
        })
        .child(wrap(
            Area::Close,
            symbol(
                "close",
                tr!("v3-close"),
                Icon::new(IconName::WindowClose),
                false,
                cx,
                |s, w, cx| s.close_workspace(w, cx),
            ),
        ))
        .into_any_element()
    }
}
fn symbol(
    id: &str,
    title: &str,
    icon: Icon,
    active: bool,
    cx: &Cx,
    f: impl Fn(&mut Desk, &mut Window, &mut Cx) + 'static,
) -> AnyElement {
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    div()
        .flex_none()
        .rounded_md()
        .when(active, |d| d.bg(rgb(SOFT)))
        .child(
            Button::new(id.to_owned())
                .ghost()
                .size(px(33.))
                .icon(
                    icon.with_size(px(18.))
                        .text_color(rgb(if active { GREEN } else { MUTED })),
                )
                .tooltip(title.to_owned())
                .accessibility_label(title.to_owned())
                .on_click(cx.listener(move |s, _, w, cx| {
                    f(s, w, cx);
                    cx.notify()
                })),
        )
        .into_any_element()
}
impl Render for Desk {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        if self.office.open {
            return v_flex()
                .id("v3-desk")
                .capture_any_mouse_down(cx.listener(|s, _, _, _| {
                    s.live.waiting = None;
                }))
                .capture_key_down(cx.listener(|s, _, _, _| {
                    s.live.waiting = None;
                }))
                .size_full()
                .text_color(rgb(INK))
                .text_size(px(14.))
                .bg(rgb(PAPER))
                .child(self.title(w, cx))
                .child(self.with_activities(
                    if self.office.in_rail() {
                        let (left, _) = self.column_widths(false, w);
                        h_flex()
                            .relative()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .child(self.rail(left, cx))
                            .child(self.office_screen(cx))
                            .child(layout::handle(true, left, cx))
                            .when(self.layout.dragging(), |d| d.child(layout::capture(cx)))
                            .into_any_element()
                    } else {
                        self.office_screen(cx)
                    },
                    w,
                    cx,
                ));
        }
        if self.prompt.read(cx).focus_handle(cx).is_focused(w) && !self.special() {
            self.chatting = true
        }
        let docked = self.prepare_columns(w, cx);
        let content = if self.settings {
            let mut panel = v_flex()
                .size_full()
                .p_5()
                .gap_3()
                .child(
                    h_flex()
                        .gap_2()
                        .child(icon!("server"))
                        .child(label(self.config.addr.to_string()).min_w_0().truncate())
                        .child(btn(
                            "memory-settings",
                            tr!("v3-memory"),
                            self.models.is_none() && !self.github.open && !self.style_open,
                            cx,
                            |s, _, _| {
                                s.models = None;
                                s.github.open = false;
                                s.style_open = false;
                            },
                        ))
                        .child(btn(
                            "model-settings",
                            tr!("v3-models"),
                            self.models.is_some(),
                            cx,
                            Self::open_model_settings,
                        ))
                        .child(btn(
                            "connection-settings",
                            tr!("v3-connections"),
                            false,
                            cx,
                            |s, w, cx| connections::open(s, w, cx),
                        ))
                        .when(roots::available(&self.servers), |row| {
                            row.child(btn(
                                "root-settings",
                                tr!("v3-manage-roots"),
                                false,
                                cx,
                                |s, w, cx| roots::open(s.servers.clone(), None, w, cx),
                            ))
                        })
                        .child(btn("github", "GitHub", self.github.open, cx, |s, w, cx| {
                            s.open_github(w, cx)
                        }))
                        .child(btn(
                            "appearance",
                            tr!("v3-appearance"),
                            self.style_open,
                            cx,
                            |s, _, _| {
                                s.github.open = false;
                                s.models = None;
                                s.style_open = true
                            },
                        )),
                )
                .child(line())
                .when(self.tabs.initialized, |d| {
                    d.child(self.permission_defaults(cx))
                });
            if self.style_open {
                panel = panel.child(self.appearance_panel(cx))
            } else if self.github.open {
                panel = panel.child(self.github_panel(cx));
            } else if let Some(models) = &self.models {
                if self.tabs.agents {
                    panel = panel.child(self.dialogue_defaults(&models.read(cx).catalog, cx));
                }
                panel = panel.child(models.clone());
            } else {
                panel = panel
                    .when(self.tabs.agents, |d| d.child(self.agent_defaults(cx)))
                    .when(self.tabs.initialized, |d| d.child(self.router_settings(cx)))
                    .child(self.editor_options(cx));
                if let Some(host) = self.workspace.upgrade() {
                    let updates = &host.read(cx).updates;
                    let mut row = h_flex().flex_none().flex_wrap().gap_2();
                    if let Some(generation) = updates.apply_generation() {
                        use gpui_kit::component::button::{Button, ButtonVariants as _};
                        panel = panel.child(
                            h_flex()
                                .w_full()
                                .flex_none()
                                .flex_wrap()
                                .gap_2()
                                .p_3()
                                .rounded_md()
                                .bg(rgb(SOFT))
                                .child(
                                    v_flex()
                                        .min_w(px(180.))
                                        .flex_1()
                                        .gap_1()
                                        .child(
                                            div()
                                                .font_semibold()
                                                .text_color(rgb(GREEN))
                                                .child(updates.label()),
                                        )
                                        .child(label(tr!("v3-update-scope")).whitespace_normal()),
                                )
                                .child(
                                    Button::new("close-all-and-update")
                                        .primary()
                                        .label(tr!("v3-update-apply"))
                                        .on_click(cx.listener(move |s, _, w, cx| {
                                            s.apply_update(generation, w, cx)
                                        })),
                                ),
                        );
                    } else {
                        row = row.child(label(updates.label()).min_w_0().truncate());
                    }
                    if let Some(on) = updates.toggle() {
                        row = row.child(btn(
                            "auto-update",
                            if on {
                                tr!("v3-update-disable")
                            } else {
                                tr!("v3-update-enable")
                            },
                            on,
                            cx,
                            |s, w, cx| s.toggle_updates(false, w, cx),
                        ));
                        if on {
                            row = row.child(btn(
                                "update-channel",
                                if updates.dev() {
                                    tr!("v3-update-preview")
                                } else {
                                    tr!("v3-update-dev")
                                },
                                false,
                                cx,
                                |s, w, cx| s.toggle_updates(true, w, cx),
                            ));
                        }
                    }
                    panel = panel.child(row);
                }
                if self.tabs.thread_archive {
                    panel = panel.child(self.archive_options(cx));
                }
                panel = panel.child(
                    div()
                        .font_semibold()
                        .child(tr!("v3-shared-memory", status = self.memory_status)),
                );
                if let Some((_, recall)) = &self.recall {
                    panel = panel.child(recall.clone())
                }
            }
            panel.into_any_element()
        } else if let Some(dev) = &self.dev_changes {
            dev.render(cx)
        } else if let Some(cards) = &self.writing_cards {
            cards.render(self.exporting, cx)
        } else if let Some(batch) = &self.migration {
            batch.render(cx)
        } else if let Some(library) = &self.library {
            library.render(self, cx)
        } else if let Some(task) = &self.task {
            task.render(cx)
        } else if self.dialogue() && !self.special() {
            let (key, history) = if let Some((turns, _)) = &self.archive {
                (format!("previous:{}", self.file), turns)
            } else {
                (self.room_key(), &self.chat)
            };
            // Acceptance can precede the snapshot that contains our question.
            let show_sent = self.archive.is_none()
                && self
                    .sent_turn
                    .as_ref()
                    .is_some_and(|id| history.iter().rev().any(|turn| &turn.id == id));
            if show_sent {
                self.sent_turn = None;
            }
            let conversation = conversation::conversation(
                &key,
                history,
                show_sent,
                self.demo,
                &self.apps[self.active].key,
                (history.is_empty() && self.guide_actions_enabled())
                    .then(|| self.guide_shortcuts(cx)),
                if self.archive.is_none() {
                    Some(Self::reuse_reply)
                } else {
                    None
                },
                if self.archive.is_none() {
                    Some(Self::show_proposal)
                } else {
                    None
                },
                w,
                cx,
            );
            if docked && f32::from(w.viewport_size().height) >= 640. {
                v_flex()
                    .size_full()
                    .min_h_0()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .child(self.workspace(cx)),
                    )
                    .child(
                        div()
                            .h(relative(0.32))
                            .min_h_0()
                            .border_t_1()
                            .border_color(rgb(LINE))
                            .child(conversation),
                    )
                    .into_any_element()
            } else {
                conversation
            }
        } else {
            self.workspace(cx)
        };
        let center = v_flex()
            .relative()
            .h_full()
            .flex_1()
            .min_w_0()
            .when(self.apps_open, |d| d.child(self.manage_activities(cx)))
            .when(
                !self.special() && !self.file.is_empty() && !is_dialogue(&self.file),
                |d| d.child(self.document_tabs(cx)),
            )
            .child(self.toolbar(cx))
            .when(
                self.article.is_none() && self.panes.code() && !self.dialogue() && !self.special(),
                |d| d.children(self.language_bar(cx)),
            )
            .when(self.insert_open && self.can_insert(cx), |d| {
                d.child(self.insert_bar(cx))
            })
            .when(
                self.composition_open && self.can_insert(cx) && !self.paper.read(cx).slides(),
                |d| d.child(self.composition_panel(cx)),
            )
            .when(!self.status.is_empty(), |d| {
                d.child(
                    h_flex()
                        .w_full()
                        .px_3()
                        .py_1()
                        .bg(rgb(0xfff4dc))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .child(self.status.clone()),
                        )
                        .child(btn("clear-message", "×", false, cx, |s, _, _| {
                            s.status.clear()
                        })),
                )
            })
            .child(
                v_flex()
                    .min_h_0()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(content),
            )
            .when(
                self.archive.is_some() && self.dialogue() && !self.special(),
                |d| d.child(label(tr!("v3-archive-hint")).p_3()),
            )
            .when(
                self.archive.is_none() && !self.special() && !self.file.is_empty(),
                |d| {
                    d.when(self.dialogue(), |d| {
                        d.on_drop(cx.listener(|s, paths: &gpui_kit::ExternalPaths, _, cx| {
                            s.drop_files(paths.paths(), cx)
                        }))
                    })
                    .child(self.composer(cx))
                },
            );
        let (mut left, mut right) = self.column_widths(docked, w);
        let editing = self.editing_slides(cx)
            && !self.dialogue()
            && !self.special()
            && self.review.is_none()
            && self.conflicts.is_empty()
            && self.archive.is_none()
            && self.article.is_none()
            && !self.office.open;
        let strip = editing && !self.navigator.ribbon.library && !self.ribbon_searching();
        let properties = editing && !self.navigator.ribbon.reference && !self.ribbon_pinned();
        let wide = f32::from(w.viewport_size().width);
        let available = f32::from(w.viewport_size().height)
            - if self.navigator.ribbon.expanded {
                430.
            } else {
                332.
            };
        self.navigator.ribbon.fit_width =
            (available.max(160.) * self.sheet.0 / self.sheet.1.max(1.)).clamp(260., 2000.);
        if strip {
            left = if wide < 700. {
                0.
            } else if wide < 1000. {
                132.
            } else {
                176.
            }
        }
        if properties {
            right = if wide < 1110. { 0. } else { 212. }
        }

        v_flex()
            .id("v3-desk")
            .capture_any_mouse_down(cx.listener(|s, _, _, _| {
                s.live.waiting = None;
            }))
            .capture_key_down(cx.listener(|s, ev: &KeyDownEvent, w, cx| {
                if s.peek_key(ev, w, cx)
                    || (matches!(
                        ev.keystroke.key.as_str(),
                        "escape" | "enter" | "up" | "down"
                    ) && s.reading_key(&ev.keystroke, w, cx))
                {
                    cx.stop_propagation();
                    w.prevent_default();
                }

                s.live.waiting = None;
            }))
            .size_full()
            .text_color(rgb(INK))
            .text_size(px(14.))
            .bg(rgb(PAPER))
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, w, cx| {
                if ev.keystroke.key == "escape" && s.dialogue() && !s.special() {
                    if s.rename.is_some() && !w.has_marked_text(cx) {
                        s.rename = None;
                        w.blur(cx);
                        cx.notify();
                    } else {
                        s.close_chat(w, cx)
                    }
                }
            }))
            .child(self.title(w, cx))
            .child(
                self.with_activities(
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .relative()
                        .when(left > 0., |row| {
                            row.child(if strip {
                                self.thumb_strip(left, cx)
                            } else if docked {
                                self.dock_side(0, left, w, cx)
                            } else {
                                self.rail(left, cx)
                            })
                        })
                        .child(center)
                        .when(right > 0., |row| {
                            row.child(if properties {
                                self.properties(right, cx)
                            } else if docked {
                                self.dock_side(1, right, w, cx)
                            } else {
                                self.inbox(right, w, cx)
                            })
                        })
                        .when(left > 0. && !strip, |row| {
                            row.child(layout::handle(true, left, cx))
                        })
                        .when(right > 0. && !properties, |row| {
                            row.child(layout::handle(false, right, cx))
                        })
                        .when(self.layout.dragging(), |d| d.child(layout::capture(cx)))
                        .into_any_element(),
                    w,
                    cx,
                ),
            )
            .children(self.peek_card(w, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::Panes::{Both, Code, Paper};

    #[test]
    fn toggling_either_surface_never_hides_both() {
        assert_eq!(Code.toggle_paper(), Both);
        assert_eq!(Paper.toggle_code(), Both);
        assert_eq!(Both.toggle_paper(), Code);
        assert_eq!(Both.toggle_code(), Paper);
        assert_eq!(Paper.toggle_paper(), Code);
        assert_eq!(Code.toggle_code(), Paper);
    }
}
