use chrono::{DateTime, Local};
use filer_core::{project_columns, Column, EntryKind, RowColumns, ROW_PADDING_X};
use fuzukue_i18n::FluentArgs;
use fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT;
use gpui_kit::{
    assets::IconName,
    base::{Disableable as _, Selectable as _, StyledExt as _},
    canvas,
    component::{
        button::ButtonVariants as _, h_flex, input::Input, popover::Popover, v_flex,
        ActiveTheme as _, Icon, WindowExt as _,
    },
    div, img,
    prelude::*,
    px, uniform_list, Anchor, AnyElement, ClickEvent, Context, KeyDownEvent, ObjectFit, Window,
};

use crate::{
    desk_ui, fonts,
    research::Resource,
    sizes::{touch_button, TOUCH_TARGET},
};

use super::{
    location::{breadcrumbs, Folder, Row},
    FilesTab, Listing, Pane, Preview,
};

const FILE_ICON: &[u8] = include_bytes!("../../../assets/icons/file-text.svg");

#[derive(Clone, Copy, PartialEq)]
enum FileStatus {
    ListingLoading,
    ListingUnavailable,
    NoRoots,
    EmptyFolder,
    PreviewLoading,
    PreviewUnsupported,
    PreviewTooLarge,
    PreviewUnavailable,
}

impl gpui_kit::Render for FilesTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = self.measure_width(cx);
        let toolbar = self.toolbar(cx);
        let breadcrumbs = self.breadcrumb_bar(cx);
        let preview = self.preview(cx);
        let content = match &self.listing {
            Listing::Loading => self.status(FileStatus::ListingLoading, cx),
            Listing::Unavailable => self.status(FileStatus::ListingUnavailable, cx),
            Listing::Roots(roots) if roots.is_empty() => {
                self.status(FileStatus::NoRoots, cx)
            }
            Listing::Roots(roots) => {
                let roots = roots.clone();
                desk_ui::group(cx)
                    .id(self.pane.id("environments"))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.root_scroll)
                    .gap_1()
                    .p_2()
                    .children(roots.into_iter().enumerate().map(|(index, root)| {
                        let route =
                            self.locale
                                .text(if root.root_id == ENVIRONMENT_DOCUMENT_ROOT {
                                    "fuzukue-client-files-environment"
                                } else {
                                    "fuzukue-client-files-workspace"
                                });
                        let label = root.name.clone();
                        let folder = Folder {
                            root,
                            path: String::new(),
                        };
                        let target = folder.clone();
                        let button = touch_button(self.pane.id(&format!("root-{index}")))
                            .ghost()
                            .min_w_0()
                            .flex_1()
                            .justify_start()
                            .h(px(58.))
                            .child(self.font().styled(desk_ui::context(
                                desk_ui::FOLDER, label.clone(), None,
                                format!("{route} · {}", folder.root.toryo_id), cx,
                            )))
                            .accessibility_label(format!("{label} · {route} · {}", folder.root.toryo_id))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.navigate(Some(target.clone()), window, cx);
                            }));
                        self.item_actions(
                            format!("root-{index}"),
                            Resource::Folder {
                                root: folder.root,
                                path: folder.path,
                            },
                            label,
                            button,
                            cx,
                        )
                    }))
                    .into_any_element()
            }
            Listing::Rows(rows) => self.file_rows(rows.len(), cx),
        };
        v_flex()
            .id(format!("{}-{}", self.pane.id("tab"), cx.entity_id()))
            .relative()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(bounds)
            .child(toolbar)
            .children(breadcrumbs)
            .when(
                !matches!(self.preview, Some((_, Preview::Reader(_)))),
                |root| {
                    root.child(
                        v_flex()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .track_focus(&self.focus)
                            .on_key_down(cx.listener(Self::row_key))
                            .child(content),
                    )
                },
            )
            .children(preview)
    }
}

impl FilesTab {
    fn measure_width(&self, cx: &Context<Self>) -> impl IntoElement {
        let weak = cx.weak_entity();
        let previous = self.width;
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let width = f32::from(bounds.size.width);
                if width != previous {
                    window.on_next_frame(move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            if this.width != width {
                                this.width = width;
                                cx.notify();
                            }
                        });
                    });
                }
            },
        )
        .absolute()
        .size_full()
    }

    fn toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let label = |key| self.locale.text(key);
        let refresh = label("fuzukue-client-refresh");
        let close = label("fuzukue-client-close");
        let pane = self.pane;
        let back = label("fuzukue-client-folder-back");
        let forward = label("fuzukue-client-folder-forward");
        let history = h_flex()
            .flex_1()
            .min_w(TOUCH_TARGET * 2.)
            .child(
                h_flex().flex_1().min_w_0().overflow_hidden().gap_2().pl_2()
                    .when(self.width >= 350., |title| title.child(desk_ui::icon(desk_ui::FOLDER, cx)))
                    .child(div().min_w_0().truncate().font_semibold().child(self.sidebar_title())),
            )
            .child(
                touch_button(pane.id("back"))
                    .ghost()
                    .icon(
                        Icon::default()
                            .data(include_bytes!("../../../assets/icons/arrow-left.svg")),
                    )
                    .tooltip(back)
                    .accessibility_label(back)
                    .disabled(self.history.back.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.travel(false, window, cx))),
            )
            .child(
                touch_button(pane.id("forward"))
                    .ghost()
                    .icon(
                        Icon::default()
                            .data(include_bytes!("../../../assets/icons/arrow-right.svg")),
                    )
                    .tooltip(forward)
                    .accessibility_label(forward)
                    .disabled(self.history.forward.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.travel(true, window, cx))),
            );
        h_flex()
            .w_full()
            .flex_none()
            .flex_wrap()
            .min_h(TOUCH_TARGET)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(history)
            .child(
                h_flex()
                    .flex_none()
                    .child(self.view_menu(cx))
                    .child(
                        touch_button(pane.id("refresh"))
                            .ghost()
                            .icon(IconName::Redo)
                            .tooltip(refresh)
                            .accessibility_label(refresh)
                            .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
                    )
                    .child(
                        touch_button(pane.id("close"))
                            .ghost()
                            .icon(IconName::Close)
                            .tooltip(close)
                            .accessibility_label(close)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let id = cx.entity_id();
                                let _ = this
                                    .client
                                    .update(cx, |client, cx| client.close_files(id, window, cx));
                            })),
                    ),
            )
    }

    fn view_menu(&self, cx: &Context<Self>) -> Popover {
        let label = self.locale.text("fuzukue-client-files-view");
        let font_label = self.locale.text("fuzukue-client-files-font");
        let weak = cx.weak_entity();
        let prefs = self.view.columns();
        let has_folder = self.history.current.is_some();
        let pane = self.pane;
        let locale = self.locale;
        Popover::new(pane.id("column-menu"))
            .anchor(Anchor::TopRight)
            .trigger(
                touch_button(pane.id("columns"))
                    .ghost()
                    .icon(IconName::Menu)
                    .tooltip(label)
                    .accessibility_label(label),
            )
            .content(move |_, _, cx| {
                v_flex()
                    .min_w(px(120.))
                    .gap_1()
                    .child({
                        let weak = weak.clone();
                        touch_button(pane.id("font"))
                            .ghost()
                            .label(font_label)
                            .on_click(cx.listener(move |menu, _, window, cx| {
                                menu.dismiss(window, cx);
                                let target = fonts::Target::Files(weak.clone());
                                window.open_dialog(cx, move |dialog, w, cx| {
                                    dialog
                                        .close_button(false)
                                        .w(desk_ui::dialog_width(w, 460.))
                                        .title(desk_ui::dialog_title(desk_ui::SETTINGS, font_label, locale, cx))
                                        .child(desk_ui::group(cx).p_2().child(fonts::controls(target.clone(), locale, cx)))
                                });
                            }))
                    })
                    .children(
                        [
                            (Column::Size, prefs.size),
                            (Column::Modified, prefs.modified),
                        ]
                        .into_iter()
                        .filter(|_| has_folder)
                        .map(|(column, visible)| {
                            let weak = weak.clone();
                            let label = locale.text(column_label(column));
                            touch_button(pane.id(&format!("column-{column:?}")))
                                .ghost()
                                .selected(visible)
                                .label(label)
                                .on_click(cx.listener(move |menu, _, window, cx| {
                                    menu.dismiss(window, cx);
                                    let _ = weak.update(cx, |this, cx| {
                                        match column {
                                            Column::Size => {
                                                this.view.size_column = !this.view.size_column
                                            }
                                            Column::Modified => {
                                                this.view.modified_column =
                                                    !this.view.modified_column
                                            }
                                            _ => {}
                                        }
                                        this.save_view(cx);
                                    });
                                }))
                        }),
                    )
            })
    }

    fn breadcrumb_bar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let folder = self.history.current.as_ref()?;
        let crumbs = breadcrumbs(&folder.path);
        let is_environment = folder.is_environment();
        let location = self.locale.text("fuzukue-client-files-location");
        let home = self.locale.text("fuzukue-client-files-home");
        let open = self.locale.text("fuzukue-client-files-go");
        let crumb = |index, label: String, target: Option<Folder>| {
            let pane = self.pane;
            touch_button(pane.id(&format!("crumb-{index}")))
                .ghost()
                .flex_none()
                .max_w(px(self.width.clamp(88., 168.)))
                .tooltip(label.clone())
                .accessibility_label(label.clone())
                .child(div().min_w_0().truncate().child(label))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.navigate(target.clone(), window, cx);
                }))
        };
        let navigation = h_flex()
            .id(self.pane.id("breadcrumbs"))
            .w_full()
            .min_w_0()
            .min_h(TOUCH_TARGET)
            .flex_none()
            .overflow_x_scroll()
            .track_scroll(&self.crumb_scroll)
            .child(crumb(
                0,
                self.locale.text("fuzukue-client-environments").into(),
                None,
            ))
            .child(div().flex_none().child("›"))
            .child(crumb(
                1,
                folder.root.name.clone(),
                Some(folder.at(String::new())),
            ))
            .when(is_environment && folder.path.is_empty(), |bar| {
                bar.child(
                    div()
                        .flex_none()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(home),
                )
            })
            .children(
                crumbs
                    .into_iter()
                    .enumerate()
                    .map(|(index, (label, path))| {
                        h_flex().flex_none().child("›").child(crumb(
                            index + 2,
                            label,
                            Some(folder.at(path)),
                        ))
                    }),
            );
        Some(
            v_flex()
                .w_full()
                .flex_none()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(navigation)
                .when(is_environment, |bar| {
                    bar.child(
                        h_flex()
                            .w_full()
                            .min_h(TOUCH_TARGET)
                            .gap_1()
                            .px_2()
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&self.path_input)
                                        .id(self.pane.id("path"))
                                        .min_h(TOUCH_TARGET)
                                        .aria_label(location),
                                ),
                            )
                            .child(
                                touch_button(self.pane.id("go"))
                                    .ghost()
                                    .label(open)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_path(window, cx)
                                    })),
                            ),
                    )
                })
                .children(self.invalid_path.then(|| {
                    desk_ui::status(self.locale.text("fuzukue-client-files-invalid-path"), true, cx).px_2()
                }))
                .into_any_element(),
        )
    }

    fn row_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.alt
            && key.modifiers.number_of_modifiers() == 1
            && matches!(key.key.as_str(), "left" | "right")
        {
            self.travel(key.key == "right", window, cx);
            cx.stop_propagation();
            return;
        }
        if key.modifiers.number_of_modifiers() != 0 {
            return;
        }
        if key.key == "enter" {
            if let Listing::Rows(rows) = &self.listing {
                if let Some(index) = self.selected_index(rows) {
                    self.activate_row(index, window, cx);
                    cx.stop_propagation();
                }
            }
        } else if self.move_selection(&key.key, cx) {
            cx.stop_propagation();
        }
    }

    pub(super) fn move_selection(&mut self, direction: &str, cx: &mut Context<Self>) -> bool {
        let Listing::Rows(rows) = &self.listing else { return false };
        let Some(last) = rows.len().checked_sub(1) else { return false };
        let selected = self.selected_index(rows);
        let index = match direction {
            "down" => selected.map_or(0, |index| (index + 1).min(last)),
            "up" => selected.map_or(last, |index| index.saturating_sub(1)),
            "home" => 0,
            "end" => last,
            _ => return false,
        };
        self.select_row(index, cx);
        true
    }

    fn file_rows(&self, count: usize, cx: &Context<Self>) -> AnyElement {
        let prefs = self.view.columns();
        // Every row reserves the same touch target for item actions.
        let width = self.width - f32::from(TOUCH_TARGET);
        let mut columns = project_columns(width, prefs, false);
        columns.name_width = columns.name_width.min((width - 2. * ROW_PADDING_X).max(0.));
        let header = h_flex()
            .h(TOUCH_TARGET)
            .flex_none()
            .px(px(ROW_PADDING_X))
            .overflow_hidden()
            .bg(cx.theme().muted)
            .border_b_1()
            .border_color(cx.theme().border)
            .children(columns.visible_columns().map(|column| {
                let label = self.locale.text(column_label(column));
                let marker = if self.sort.column() == Some(column) {
                    if self.sort.is_descending() {
                        " ↓"
                    } else {
                        " ↑"
                    }
                } else {
                    ""
                };
                touch_button(self.pane.id(&format!("sort-{column:?}")))
                    .ghost()
                    .h(TOUCH_TARGET)
                    .w(px(columns.width(column, prefs)))
                    .flex_none()
                    .justify_start()
                    .px_2()
                    .accessibility_label(label)
                    .child(
                        self.font()
                            .styled(div().text_sm())
                            .w_full()
                            .text_left()
                            .truncate()
                            .child(format!("{label}{marker}")),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_sort(column, cx)))
            }));
        let body = if count == 0 {
            self.status(FileStatus::EmptyFolder, cx)
        } else {
            let this = cx.weak_entity();
            uniform_list(self.pane.id("rows"), count, move |range, _, cx| {
                this.update(cx, |this, cx| {
                    let Listing::Rows(rows) = &this.listing else {
                        return Vec::new();
                    };
                    range
                        .filter_map(|index| {
                            rows.get(index).map(|row| this.row(index, row, columns, cx))
                        })
                        .collect()
                })
                .unwrap_or_default()
            })
            .track_scroll(&self.row_scroll)
            .size_full()
            .min_h_0()
            .into_any_element()
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(body),
            )
            .into_any_element()
    }

    fn row(&self, index: usize, row: &Row, columns: RowColumns, cx: &Context<Self>) -> AnyElement {
        let selected = self.selected.as_ref() == Some(&row.key.path);
        let hover = cx.theme().muted;
        let pane = self.pane;
        let label = row.name.clone();
        let unknown = self.locale.text("fuzukue-client-files-unknown");
        let prefs = self.view.columns();
        let content = h_flex()
            .id(pane.id(&format!("row-{}", row.name)))
            .role(gpui_kit::Role::Button)
            .aria_label(label.clone())
            .h(TOUCH_TARGET)
            .flex_1()
            .min_w_0()
            .px(px(ROW_PADDING_X))
            .overflow_hidden()
            .cursor_pointer()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(!selected, |row| row.hover(move |style| style.bg(hover)))
            .when(selected, |row| desk_ui::selected(row, cx))
            .children(columns.visible_columns().map(|column| {
                let cell = self
                    .font()
                    .styled(h_flex().text_sm())
                    .h_full()
                    .w(px(columns.width(column, prefs)))
                    .flex_none()
                    .px_2()
                    .gap_2()
                    .overflow_hidden();
                match column {
                    Column::Name => cell
                        .child(desk_ui::icon(match row.kind {
                            EntryKind::Folder => desk_ui::FOLDER,
                            EntryKind::File => FILE_ICON,
                        }, cx))
                        .child(div().min_w_0().truncate().child(label.clone())),
                    Column::Size => {
                        let value = row.size.map_or_else(
                            || unknown.to_owned(),
                            |size| {
                                let mut args = FluentArgs::new();
                                args.set("bytes", size.to_string());
                                self.locale.format("fuzukue-client-files-bytes", &args)
                            },
                        );
                        cell.child(div().truncate().child(value))
                    }
                    Column::Modified => {
                        let value = row.modified.map_or_else(
                            || unknown.to_owned(),
                            |time| {
                                DateTime::<Local>::from(time)
                                    .format("%Y-%m-%d %H:%M")
                                    .to_string()
                            },
                        );
                        cell.child(div().truncate().child(value))
                    }
                    Column::Kind => cell,
                }
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.standard_click() {
                    this.focus.focus(window, cx);
                    this.select_row(index, cx);
                    // Folders open on a single click or tap, like the
                    // environment tree; files still need a second click.
                    if event.click_count() >= 2
                        || this.row_is_folder(index)
                        || matches!(event, ClickEvent::Touch(_))
                        || event.is_keyboard()
                    {
                        this.activate_row(index, window, cx);
                    }
                }
            }));
        let resource = self.history.current.as_ref().and_then(|folder| {
            if row.kind == EntryKind::Folder {
                Some(Resource::Folder {
                    root: folder.root.clone(),
                    path: row.key.path.clone(),
                })
            } else {
                Self::row_file(folder, row).map(|file| Resource::File { file })
            }
        });
        if let Some(resource) = resource {
            self.item_actions(format!("row-{}", row.name), resource, label, content, cx)
        } else {
            h_flex().w_full().child(content).into_any_element()
        }
    }

    fn item_actions(
        &self,
        id: String,
        resource: Resource,
        name: String,
        content: impl IntoElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let pane = self.pane;
        let open = self.locale.text("fuzukue-client-files-new-tab");
        let add = self.locale.text("desk-add");
        let folder = match &resource {
            Resource::Folder { root, path } => Some(Folder {
                root: root.clone(),
                path: path.clone(),
            }),
            _ => None,
        };
        let actions = self.locale.text(if folder.is_some() {
            "fuzukue-client-folder-actions"
        } else {
            "editor-file-actions"
        });
        let view = cx.weak_entity();
        let owner = self.client.clone();
        let target = folder.clone();
        h_flex()
            .id(pane.id(&format!("folder-{id}")))
            .on_drag(
                crate::research::DeskDrag::file(self.address, resource.clone(), name.clone()),
                crate::research::DeskDrag::preview,
            )
            .w_full()
            .flex_none()
            .when_some(target, |row, target| {
                row.on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.is_middle_click() {
                        cx.stop_propagation();
                        this.open_folder_tab(target.clone(), window, cx);
                    }
                }))
            })
            .child(content)
            .child(
                Popover::new(pane.id(&format!("actions-{id}")))
                    .anchor(Anchor::TopRight)
                    .trigger(
                        touch_button(pane.id(&format!("menu-{id}")))
                            .ghost()
                            .icon(
                                Icon::default()
                                    .data(include_bytes!("../../../assets/icons/ellipsis.svg")),
                            )
                            .tooltip(actions)
                            .accessibility_label(format!("{actions} · {name}")),
                    )
                    .content(move |_, _, cx| {
                        let view = view.clone();
                        let owner = owner.clone();
                        let resource = resource.clone();
                        desk_ui::group(cx)
                            .children(folder.clone().map(|folder| {
                                desk_ui::action(pane.id("open-new-tab"), desk_ui::FOLDER, open, cx).w_full()
                                    .on_click(cx.listener(move |menu, _, window, cx| {
                                        menu.dismiss(window, cx);
                                        let _ = view.update(cx, |this, cx| {
                                            this.open_folder_tab(folder.clone(), window, cx);
                                        });
                                    }))
                            }))
                            .child(
                                desk_ui::action(pane.id("desk-add"), desk_ui::BOOK, add, cx).w_full()
                                    .on_click(cx.listener(move |menu, _, window, cx| {
                                        menu.dismiss(window, cx);
                                        let _ = owner.update(cx, |this, cx| {
                                            this.set_desk_pin(resource.clone(), true, window, cx);
                                        });
                                    })),
                            )
                    }),
            )
            .into_any_element()
    }

    fn status(&self, status: FileStatus, cx: &Context<Self>) -> AnyElement {
        use FileStatus::*;
        let key = match status {
            ListingLoading => "fuzukue-client-files-loading-folder",
            ListingUnavailable => "fuzukue-client-files-folder-unavailable",
            NoRoots => "fuzukue-client-no-toryos",
            EmptyFolder => "fuzukue-client-files-empty",
            PreviewLoading => "fuzukue-client-files-loading-preview",
            PreviewUnsupported => "fuzukue-client-files-preview-unsupported",
            PreviewTooLarge => "fuzukue-client-files-preview-too-large",
            PreviewUnavailable => "fuzukue-client-files-preview-unavailable",
        };
        let unavailable = status == ListingUnavailable;
        let listing = matches!(status, ListingUnavailable | NoRoots | EmptyFolder);
        let preview = status == PreviewUnavailable;
        let pane = self.pane;
        let back = !self.history.back.is_empty();
        let actions = desk_ui::actions()
            .when(listing && back, |actions| actions.child(
                desk_ui::back(pane.id("status-back"), self.locale, cx)
                    .on_click(cx.listener(|this, _, w, cx| this.travel(false, w, cx)))))
            .child(touch_button(pane.id(if preview { "retry-preview" } else { "retry-list" }))
                .outline().label(self.locale.text("fuzukue-client-refresh"))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.focus.focus(w, cx);
                    if preview {
                        if let Some((file, _)) = &this.preview {
                            this.load_preview(file.clone(), false, w, cx);
                        }
                    } else {
                        this.load_listing(cx);
                    }
                })));
        v_flex().id(pane.id(key))
            .size_full().min_h_0().overflow_y_scroll().p_2()
            .child(desk_ui::group(cx).flex_none().gap_1().p_2()
                .child(desk_ui::status(self.locale.text(key), unavailable || preview, cx))
                .when(unavailable, |notice| notice.child(div().text_sm()
                    .child(self.locale.text("desktop-files-retry"))))
                .when(listing || preview, |notice| notice.child(actions)))
            .into_any_element()
    }

    fn preview(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (file, preview) = self.preview.as_ref()?;
        let label = self.locale.text(match self.pane.other() {
            Pane::Main => "fuzukue-client-files-preview-main",
            Pane::Right => "fuzukue-client-files-preview-right",
        });
        let compact = self.width < 500.;
        let body = match preview {
            Preview::Reader(reader) => {
                let reader = reader.clone();
                reader.update(cx, |reader, _| {
                    reader.layout(self.width, self.view.font.clone())
                });
                reader.into_any_element()
            }
            Preview::Text(text) => self
                .font()
                .styled(
                    fonts::editing(cx).styled(
                        div()
                            .id(self.pane.id("preview-text"))
                            .size_full()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.preview_scroll)
                            .px_4()
                            .py_3()
                            .font_family("monospace")
                            .text_size(fonts::theme_size(cx) * 0.875),
                    ),
                )
                .child(text.clone())
                .into_any_element(),
            Preview::Image(data) => img(data.clone())
                .id(self.pane.id("preview-image"))
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Preview::Loading => self.status(FileStatus::PreviewLoading, cx),
            Preview::Unsupported => self.status(FileStatus::PreviewUnsupported, cx),
            Preview::TooLarge => self.status(FileStatus::PreviewTooLarge, cx),
            Preview::Unavailable => self.status(FileStatus::PreviewUnavailable, cx),
        };
        Some(
            v_flex()
                .id(self.pane.id("preview"))
                .w_full()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(
                    h_flex()
                        .w_full()
                        .h(TOUCH_TARGET)
                        .flex_none()
                        .px_2()
                        .gap_1()
                        .bg(cx.theme().muted)
                        .child(
                            self.font()
                                .styled(div().text_sm())
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .font_semibold()
                                .child(file.name.clone()),
                        )
                        .when_some(file.file.as_ref().filter(|f| {
                            f.locator.relative_path.to_ascii_lowercase().ends_with(".tex")
                        }), |row, source| {
                            let id = source.id.clone();
                            let label = self.locale.text("fuzukue-client-show-in-pdf");
                            row.child(touch_button(self.pane.id("show-in-pdf"))
                                .ghost()
                                .child("PDF")
                                .accessibility_label(label)
                                .tooltip(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let _ = this.client.update(cx, |client, cx| {
                                        client.open_manuscript_pdf(id.clone(), window, cx)
                                    });
                                })))
                        })
                        .when(
                            matches!(preview, Preview::Reader(r) if r.read(cx).is_pdf()),
                            |row| {
                                row.child(
                                    touch_button(self.pane.id("paper"))
                                        .ghost()
                                        .child(self.locale.text("paper-tab"))
                                        .tooltip(self.locale.text("paper-title"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if let Some((_, Preview::Reader(reader))) =
                                                &this.preview
                                            {
                                                reader.update(cx, |reader, cx| {
                                                    reader.toggle_paper(window, cx)
                                                });
                                            }
                                        })),
                                )
                            },
                        )
                        .when(matches!(preview, Preview::Reader(_)), |row| {
                            row.child(
                                touch_button(self.pane.id("slides"))
                                    .ghost()
                                    .child(self.locale.text("fuzukue-client-slides"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some((_, Preview::Reader(reader))) = &this.preview {
                                            reader
                                                .update(cx, |reader, cx| reader.toggle_slides(cx));
                                        }
                                    })),
                            )
                            .child(
                                touch_button(self.pane.id("reading-toggle"))
                                    .ghost()
                                    .child(self.locale.text(if compact {
                                        "paper-notes"
                                    } else {
                                        "fuzukue-client-reading-toggle"
                                    }))
                                    .tooltip(self.locale.text("fuzukue-client-reading-toggle"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some((_, Preview::Reader(reader))) = &this.preview {
                                            reader.update(cx, |reader, cx| reader.toggle(cx));
                                        }
                                    })),
                            )
                        })
                        .child(
                            touch_button(self.pane.id("preview-other"))
                                .ghost()
                                .icon(IconName::ExternalLink)
                                .tooltip(label)
                                .accessibility_label(label)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_in_other_pane(window, cx)
                                })),
                        )
                        .child(
                            touch_button(self.pane.id("preview-close"))
                                .ghost()
                                .icon(IconName::Close)
                                .accessibility_label(self.locale.text("fuzukue-client-close"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.preview = None;
                                    this.preview_task = None;
                                    this.focus.focus(window, cx);
                                    cx.notify();
                                })),
                        ),
                )
                .child(div().relative().flex_1().min_h_0().w_full().child(body))
                .into_any_element(),
        )
    }
}

fn column_label(column: Column) -> &'static str {
    match column {
        Column::Name => "fuzukue-client-files-name",
        Column::Size => "fuzukue-client-files-size",
        Column::Modified => "fuzukue-client-files-modified",
        Column::Kind => "fuzukue-client-files-kind",
    }
}
