use std::{cell::Cell, cmp::Ordering, collections::HashMap, path::Path};

use fuzukue_server_protocol::{DocumentLocator, FileEntry, Request, Response};
use gpui_kit::{
    base::Disableable as _,
    component::{
        button::ButtonVariants as _,
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        ActiveTheme as _, Icon, WindowExt as _,
    },
    div,
    prelude::*,
    px, Anchor, AnyElement, ClickEvent, ClipboardItem, Context, Div, ScrollHandle, Stateful, Window,
};

use super::{list_environment_files, touch_button, wire, DocumentBrowser, DocumentFile};
use crate::sizes::{ROW_HEIGHT, TOUCH_TARGET};

const FOLDER_ICON: &[u8] = include_bytes!("../../../assets/icons/folder.svg");
const FILE_ICON: &[u8] = include_bytes!("../../../assets/icons/file-text.svg");
const COPY_ICON: &[u8] = include_bytes!("../../../assets/icons/copy.svg");
const PIN_ICON: &[u8] = include_bytes!("../../../assets/icons/pin.svg");

#[derive(Default)]
pub(super) struct EnvironmentTree {
    branches: HashMap<String, Branch>,
    selected_folder: Option<String>,
    revealed: Option<String>,
    reveal_request: Option<u128>,
    scroll_to_reveal: Cell<bool>,
    scroll: ScrollHandle,
    show_hidden: bool,
}

struct Branch {
    expanded: bool,
    listing: Listing,
}

enum Listing {
    Loading(u128),
    Ready(Vec<FileEntry>),
    Failed,
}

impl EnvironmentTree {
    pub(super) fn reset(&mut self) {
        *self = Self {
            show_hidden: self.show_hidden,
            ..Self::default()
        };
    }

    pub(super) fn selected_folder(&self) -> Option<&str> {
        self.selected_folder.as_deref()
    }

    pub(super) fn folder_available(&self, path: &str) -> bool {
        self.branches
            .get(path)
            .is_none_or(|branch| matches!(branch.listing, Listing::Ready(_)))
    }
}

impl DocumentBrowser {
    pub(super) fn tree_options(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let actions = self.locale.text("fuzukue-client-tree-options");
        let hidden = self.locale.text(if self.tree.show_hidden {
            "file-browser-hide-hidden"
        } else {
            "file-browser-show-hidden"
        });
        touch_button("document-tree-options")
            .ghost()
            .flex_none()
            .accessibility_label(actions)
            .tooltip(actions)
            .icon(icon(include_bytes!("../../../assets/icons/ellipsis.svg")))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let view = view.clone();
                menu.item(
                    menu_item("document-tree-show-hidden", hidden, FOLDER_ICON).on_click(
                        move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.tree.show_hidden = !this.tree.show_hidden;
                                cx.notify();
                            });
                        },
                    ),
                )
            })
    }

    fn toggle_branch(
        &mut self,
        index: usize,
        path: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(branch) = self.tree.branches.get_mut(&path) {
            branch.expanded = !branch.expanded;
            cx.notify();
        } else {
            self.load_branch(index, path, window, cx);
        }
    }

    fn load_branch(&mut self, index: usize, path: String, window: &Window, cx: &mut Context<Self>) {
        let request = rand::random();
        self.tree.branches.insert(
            path.clone(),
            Branch {
                expanded: true,
                listing: Listing::Loading(request),
            },
        );
        let address = self.address;
        let toryo = self.roots[index].toryo_id.clone();
        cx.spawn_in(window, async move |view, cx| {
            let result = list_environment_files(address, &toryo, &path).await;
            let _ = view.update_in(cx, |this, _, cx| {
                if let Some(branch) = this.tree.branches.get_mut(&path).filter(
                    |branch| matches!(branch.listing, Listing::Loading(id) if id == request),
                ) {
                    branch.listing = match result {
                        Ok(entries) => Listing::Ready(ordered_entries(entries)),
                        Err(_) => Listing::Failed,
                    };
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_environment_tree(
        &self,
        listing: Stateful<Div>,
        index: usize,
        path: &str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let mut rows = Vec::new();
        self.render_branches(index, &self.entries, &mut vec![path], "", &mut rows, cx);
        listing.track_scroll(&self.tree.scroll).children(rows)
    }

    pub(super) fn tree_entry_visible(&self, entry: &FileEntry) -> bool {
        let explicit_path = self
            .folder
            .as_ref()
            .is_some_and(|(_, path)| *path == entry.relative_path);
        (self.select_folder.is_none() || entry.is_directory)
            && (explicit_path
                || self.tree.show_hidden
                || !entry.name.starts_with('.')
                    && !matches!(entry.name.as_str(), "target" | "node_modules"))
    }

    fn render_branches<'a>(
        &'a self,
        index: usize,
        entries: &'a [FileEntry],
        ancestors: &mut Vec<&'a str>,
        relative_parent: &str,
        rows: &mut Vec<AnyElement>,
        cx: &Context<Self>,
    ) {
        for entry in entries
            .iter()
            .filter(|entry| self.tree_entry_visible(entry))
        {
            let path = entry.relative_path.as_str();
            let relative = if relative_parent.is_empty() {
                entry.name.clone()
            } else {
                format!("{relative_parent}/{}", entry.name)
            };
            let branch = self
                .tree
                .branches
                .get(path)
                .filter(|_| !ancestors.contains(&path));
            let expanded = branch.is_some_and(|branch| branch.expanded);
            let indent = px(16. * ancestors.len().saturating_sub(1).min(12) as f32);
            if self.tree.revealed.as_deref() == Some(path)
                && self.tree.scroll_to_reveal.replace(false)
            {
                self.tree.scroll.scroll_to_item(rows.len());
            }
            rows.push(self.render_tree_entry(
                index,
                entry,
                ancestors.last().unwrap(),
                &relative,
                indent,
                expanded,
                !ancestors.contains(&path),
                cx,
            ));
            match branch
                .filter(|branch| branch.expanded)
                .map(|branch| &branch.listing)
            {
                Some(Listing::Ready(children))
                    if children.iter().any(|entry| self.tree_entry_visible(entry)) =>
                {
                    ancestors.push(path);
                    self.render_branches(index, children, ancestors, &relative, rows, cx);
                    ancestors.pop();
                }
                Some(listing) => {
                    let label = match listing {
                        Listing::Loading(_) => "fuzukue-client-folder-loading",
                        Listing::Ready(_) => "fuzukue-client-folder-empty",
                        Listing::Failed => "fuzukue-client-folder-list-error",
                    };
                    let path = path.to_owned();
                    rows.push(
                        h_flex()
                            .pl(indent + TOUCH_TARGET + px(16.))
                            .gap_2()
                            .min_h(ROW_HEIGHT)
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(self.locale.text(label))
                            .when(matches!(listing, Listing::Failed), |row| {
                                row.child(
                                    touch_button(format!("document-branch-retry:{path}"))
                                        .ghost()
                                        .label(self.locale.text("fuzukue-client-refresh"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.load_branch(index, path.clone(), window, cx);
                                        })),
                                )
                            })
                            .into_any_element(),
                    );
                }
                None => {}
            }
        }
    }

    fn render_tree_entry(
        &self,
        index: usize,
        entry: &FileEntry,
        parent: &str,
        relative: &str,
        indent: gpui_kit::Pixels,
        expanded: bool,
        can_expand: bool,
        cx: &Context<Self>,
    ) -> gpui_kit::AnyElement {
        let path = entry.relative_path.clone();
        let open_path = path.clone();
        let directory = entry.is_directory;
        let root = &self.roots[index];
        let file = entry.document_id.as_ref().map(|id| DocumentFile {
            id: id.clone(),
            locator: DocumentLocator {
                toryo_id: root.toryo_id.clone(),
                root_id: root.root_id.clone(),
                relative_path: path.clone(),
            },
        });
        let open_file = file.clone();
        let disclose = if expanded {
            include_bytes!("../../../assets/icons/chevron-down.svg").as_slice()
        } else {
            include_bytes!("../../../assets/icons/chevron-right.svg").as_slice()
        };
        let disclose_label = self.locale.text(if expanded {
            "fuzukue-client-collapse-folder"
        } else {
            "fuzukue-client-expand-folder"
        });
        let selected = self.tree.revealed.as_ref() == Some(&path)
            || self.tree.selected_folder.as_ref() == Some(&path);
        h_flex()
            .id(format!("document-row:{path}"))
            .when(directory && self.tab_owner.is_some(), |row| {
                let path = path.clone();
                row.on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.is_middle_click() {
                        cx.stop_propagation();
                        this.open_folder_tab(index, path.clone(), window, cx);
                    }
                }))
            })
            .min_w_0()
            .min_h(ROW_HEIGHT)
            .pl(indent)
            .rounded_sm()
            .when(selected, |row| row.bg(cx.theme().secondary))
            .child(if directory && can_expand {
                let path = path.clone();
                touch_button(format!("document-expand:{path}"))
                    .ghost()
                    .flex_none()
                    .accessibility_label(disclose_label)
                    .tooltip(disclose_label)
                    .icon(icon(disclose))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_branch(index, path.clone(), window, cx);
                    }))
                    .into_any_element()
            } else {
                div().w(TOUCH_TARGET).flex_none().into_any_element()
            })
            .child(
                touch_button(format!("document-entry:{path}"))
                    .ghost()
                    .flex_1()
                    .min_w(TOUCH_TARGET)
                    .accessibility_label(entry.relative_path.clone())
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(crate::desk_ui::icon(if directory { FOLDER_ICON } else { FILE_ICON }, cx))
                            .child(div().min_w_0().truncate().text_left().child(entry.name.clone())),
                    )
                    .disabled(if directory {
                        !can_expand
                    } else {
                        file.is_none()
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if directory && this.select_folder.is_some() {
                            this.tree.selected_folder = Some(open_path.clone());
                            this.path_input
                                .update(cx, |input, cx| input.set_value(&open_path, window, cx));
                            if !this
                                .tree
                                .branches
                                .get(&open_path)
                                .is_some_and(|branch| branch.expanded)
                            {
                                this.toggle_branch(index, open_path.clone(), window, cx);
                            }
                            cx.notify();
                        } else if directory {
                            this.load_document_folder(Some((index, open_path.clone())), window, cx);
                        } else if let Some(file) = &open_file {
                            this.choose_file(file.clone(), window, cx);
                        }
                    })),
            )
            .child(self.tree_entry_menu(index, entry, parent, relative, file, cx))
            .into_any_element()
    }

    fn open_folder_tab(&self, index: usize, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(owner), Some(root)) = (&self.tab_owner, self.roots.get(index)) else { return };
        window.close_dialog(cx);
        let _ = owner.update(cx, |client, cx| client.open_folder_overview(root.clone(), path, window, cx));
    }

    fn tree_entry_menu(
        &self,
        index: usize,
        entry: &FileEntry,
        parent: &str,
        relative: &str,
        file: Option<DocumentFile>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let locale = self.locale;
        let path = entry.relative_path.clone();
        let directory = entry.is_directory;
        let parent = parent.to_owned();
        let relative = relative.to_owned();
        let view = cx.weak_entity();
        let can_open_tab = directory && self.tab_owner.is_some();
        let resource = if directory {
            self.roots.get(index).map(|root| crate::research::Resource::Folder {
                root: root.clone(), path: path.clone(),
            })
        } else {
            file.clone().map(|file| crate::research::Resource::File { file })
        };
        let desk = self.tab_owner.clone().zip(resource);
        let tab_owner = self.tab_owner.clone().filter(|_| file.is_some());
        let pinned = tab_owner
            .as_ref()
            .zip(file.as_ref())
            .and_then(|(owner, file)| {
                owner
                    .read_with(cx, |client, _| client.document_is_pinned(&file.id))
                    .ok()
            })
            .unwrap_or(false);
        let actions = locale.text(if directory { "fuzukue-client-folder-actions" } else { "editor-file-actions" });
        touch_button(format!("document-entry-menu:{path}"))
            .ghost()
            .flex_none()
            .accessibility_label(actions)
            .tooltip(actions)
            .icon(icon(include_bytes!("../../../assets/icons/ellipsis.svg")))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                let open = if directory {
                    "fuzukue-client-tree-open-folder"
                } else {
                    "fuzukue-client-tree-open-file"
                };
                let open_path = path.clone();
                let open_view = view.clone();
                let open_file = file.clone();
                menu = menu.item(
                    menu_item(
                        "document-menu-open",
                        locale.text(open),
                        if directory { FOLDER_ICON } else { FILE_ICON },
                    )
                    .disabled(!directory && file.is_none())
                    .on_click(move |_, window, cx| {
                        let _ = open_view.update(cx, |this, cx| {
                            if directory {
                                this.load_document_folder(
                                    Some((index, open_path.clone())),
                                    window,
                                    cx,
                                );
                            } else if let Some(file) = &open_file {
                                this.choose_file(file.clone(), window, cx);
                            }
                        });
                    }),
                );
                if can_open_tab {
                    let folder_view = view.clone();
                    let folder_path = path.clone();
                    menu = menu.item(menu_item(
                        "document-menu-new-tab",
                        locale.text("fuzukue-client-files-new-tab"),
                        include_bytes!("../../../assets/icons/plus.svg"),
                    ).on_click(move |_, window, cx| {
                        let _ = folder_view.update(cx, |this, cx| {
                            this.open_folder_tab(index, folder_path.clone(), window, cx);
                        });
                    }));
                }
                if let Some((owner, resource)) = desk.clone() {
                    menu = menu.item(menu_item("document-menu-desk", locale.text("desk-add"), PIN_ICON)
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            let _ = owner.update(cx, |client, cx| {
                                client.set_desk_pin(resource.clone(), true, window, cx);
                            });
                        }));
                }
                let reveal_view = view.clone();
                let reveal_path = path.clone();
                let parent = parent.clone();
                menu = menu.item(
                    menu_item(
                        "document-menu-reveal",
                        locale.text("fuzukue-client-tree-reveal"),
                        FOLDER_ICON,
                    )
                    .on_click(move |_, window, cx| {
                        let _ = reveal_view.update(cx, |this, cx| {
                            this.reveal_entry(index, &parent, reveal_path.clone(), window, cx);
                        });
                    }),
                );
                let absolute = path.clone();
                let relative = relative.clone();
                menu = menu
                    .separator()
                    .item(
                        menu_item(
                            "document-menu-copy-path",
                            locale.text("editor-copy-path"),
                            COPY_ICON,
                        )
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(absolute.clone()))
                        }),
                    )
                    .item(
                        menu_item(
                            "document-menu-copy-relative-path",
                            locale.text("fuzukue-client-tree-copy-relative"),
                            COPY_ICON,
                        )
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(relative.clone()))
                        }),
                    );
                if let Some((owner, file)) = tab_owner.clone().zip(file.clone()) {
                    let label = locale.text(if pinned {
                        "fuzukue-client-unpin"
                    } else {
                        "fuzukue-client-pin"
                    });
                    menu = menu.separator().item(
                        menu_item("document-menu-pin", label, PIN_ICON).on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                let _ = owner.update(cx, |client, cx| {
                                    client.pin_browser_document(
                                        file.id.clone(),
                                        !pinned,
                                        window,
                                        cx,
                                    );
                                });
                            },
                        ),
                    );
                }
                menu
            })
    }

    fn reveal_entry(
        &mut self,
        index: usize,
        parent: &str,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let address = self.address;
        if address.ip().is_loopback() && super::super::remote_enrollment::configured().is_none() {
            let request = rand::random();
            self.tree.reveal_request = Some(request);
            let toryo_id = self.roots[index].toryo_id.clone();
            let parent = parent.to_owned();
            cx.spawn_in(window, async move |view, cx| {
                let response = wire::command(
                    address,
                    &Request::ResolveEnvironmentPath {
                        toryo_id,
                        path: path.clone(),
                    },
                )
                .await;
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.tree.reveal_request != Some(request) {
                        return;
                    }
                    this.tree.reveal_request = None;
                    if let Ok(Response::EnvironmentPath {
                        local_path: Some(local_path),
                    }) = response
                    {
                        let local_path = Path::new(&local_path);
                        if local_path.is_absolute() {
                            cx.reveal_path(local_path);
                            return;
                        }
                    }
                    this.reveal_in_tree(index, &parent, path, window, cx);
                });
            })
            .detach();
        } else {
            self.reveal_in_tree(index, parent, path, window, cx);
        }
    }

    fn reveal_in_tree(
        &mut self,
        index: usize,
        parent: &str,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.folder.as_ref().is_some_and(|(_, root)| root != parent) {
            self.load_document_folder(Some((index, parent.to_owned())), window, cx);
        }
        self.tree.revealed = Some(path);
        self.tree.scroll_to_reveal.set(true);
        cx.notify();
    }
}

fn icon(data: &'static [u8]) -> Icon {
    Icon::default().data(data)
}

fn menu_item(id: &'static str, label: &'static str, data: &'static [u8]) -> PopupMenuItem {
    PopupMenuItem::element(move |_, _| {
        h_flex()
            .id(id)
            .min_h(ROW_HEIGHT)
            .min_w(TOUCH_TARGET)
            .flex_1()
            .child(label)
    })
    .icon(icon(data))
}

pub(super) fn ordered_entries(mut entries: Vec<FileEntry>) -> Vec<FileEntry> {
    entries.sort_by(|a, b| {
        b.is_directory
            .cmp(&a.is_directory)
            .then_with(|| name_order(&a.name, &b.name))
    });
    entries
}

// Match the v1 browser's case-insensitive comparison of runs of decimal digits.
pub(super) fn name_order(a: &str, b: &str) -> Ordering {
    let (a_lower, b_lower) = (a.to_lowercase(), b.to_lowercase());
    let (mut left, mut right) = (a_lower.as_str(), b_lower.as_str());
    while let (Some(x), Some(y)) = (left.chars().next(), right.chars().next()) {
        let order;
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let (digits_a, rest_a) =
                left.split_at(left.bytes().take_while(u8::is_ascii_digit).count());
            let (digits_b, rest_b) =
                right.split_at(right.bytes().take_while(u8::is_ascii_digit).count());
            let (digits_a, digits_b) = (
                digits_a.trim_start_matches('0'),
                digits_b.trim_start_matches('0'),
            );
            order = digits_a
                .len()
                .cmp(&digits_b.len())
                .then_with(|| digits_a.cmp(digits_b));
            (left, right) = (rest_a, rest_b);
        } else {
            order = x.cmp(&y);
            (left, right) = (&left[x.len_utf8()..], &right[y.len_utf8()..]);
        }
        if order != Ordering::Equal {
            return order;
        }
    }
    left.cmp(right).then_with(|| a.cmp(b))
}
