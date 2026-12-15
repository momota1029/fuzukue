use chrono::{DateTime, Local};
use filer_core::{project_columns, Column, EntryKind, RowColumns, ROW_PADDING_X};
use fuzukue_i18n::FluentArgs;
use fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT;
use gpui_kit::{
    assets::IconName,
    base::{Selectable as _, StyledExt as _},
    canvas,
    component::{
        button::ButtonVariants as _, h_flex, input::Input, popover::Popover, v_flex,
        ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
    },
    div, img,
    prelude::*,
    px, uniform_list, Anchor, AnyElement, ClickEvent, Context, KeyDownEvent, ObjectFit, Window,
};

use crate::{
    fonts,
    sizes::{dialog_title, touch_button, ICON_SIZE, TOUCH_TARGET},
};

use super::{
    location::{breadcrumbs, Folder, Row},
    FilesTab, Listing, Pane, Preview,
};

const FILE_ICON: &[u8] = include_bytes!("../../../assets/icons/file-text.svg");
const FOLDER_ICON: &[u8] = include_bytes!("../../../assets/icons/folder.svg");

impl gpui_kit::Render for FilesTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.reference_only {
            return v_flex().id("literature-reference").size_full().min_h_0()
                .children(self.preview(cx)).into_any_element();
        }
        let bounds = self.measure_width(cx);
        let toolbar = self.toolbar(cx);
        let breadcrumbs = self.breadcrumb_bar(cx);
        let preview = self.preview(cx);
        let content = match &self.listing {
            Listing::Loading => self.status("fuzukue-client-files-loading-folder", cx),
            Listing::Unavailable => self.status("fuzukue-client-files-folder-unavailable", cx),
            Listing::Roots(roots) if roots.is_empty() => {
                self.status("fuzukue-client-no-toryos", cx)
            }
            Listing::Roots(roots) => {
                let roots = roots.clone();
                v_flex()
                    .id(self.pane.id("environments"))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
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
                        touch_button(self.pane.id(&format!("root-{index}")))
                            .ghost()
                            .w_full()
                            .justify_start()
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_2()
                                    .child(entry_icon(EntryKind::Folder))
                                    .child(
                                        self.font()
                                            .styled(div())
                                            .min_w_0()
                                            .flex_1()
                                            .truncate()
                                            .text_left()
                                            .child(label.clone()),
                                    )
                                    .child(
                                        self.font()
                                            .styled(div().text_sm())
                                            .flex_shrink_0()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(route),
                                    ),
                            )
                            .accessibility_label(format!("{label} ({route})"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.navigate(
                                    Some(Folder {
                                        root: root.clone(),
                                        path: String::new(),
                                    }),
                                    window,
                                    cx,
                                );
                            }))
                    }))
                    .into_any_element()
            }
            Listing::Rows(rows) => self.file_rows(rows.len(), cx),
        };
        v_flex()
            .id(self.pane.id("tab"))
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
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::row_key))
                    .child(content),
            )
            .children(preview)
            .into_any_element()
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
        h_flex()
            .w_full()
            .flex_none()
            .min_h(TOUCH_TARGET)
            .pl_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .child(label("fuzukue-client-files")),
            )
            .child(self.view_menu(cx))
            .child(
                touch_button(pane.id("refresh"))
                    .ghost()
                    .icon(IconName::Redo)
                    .tooltip(refresh)
                    .accessibility_label(refresh)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(
                touch_button(pane.id("close"))
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip(close)
                    .accessibility_label(close)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let _ = this
                            .client
                            .update(cx, |client, cx| client.close_files(pane, window, cx));
                    })),
            )
    }

    fn view_menu(&self, cx: &Context<Self>) -> Popover {
        let label = self.locale.text("fuzukue-client-files-view");
        let font_label = self.locale.text("fuzukue-client-files-font");
        let weak = cx.weak_entity();
        let prefs = self.view.columns();
        let has_folder = self.folder.is_some();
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
                                window.open_dialog(cx, move |dialog, _, cx| {
                                    dialog
                                        .close_button(false)
                                        .title(dialog_title(
                                            font_label,
                                            locale.text("fuzukue-client-close"),
                                        ))
                                        .child(fonts::controls(target.clone(), locale, cx))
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
        let folder = self.folder.as_ref()?;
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
                .max_w(px(168.))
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
                    div()
                        .px_2()
                        .py_1()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(self.locale.text("fuzukue-client-files-invalid-path"))
                }))
                .into_any_element(),
        )
    }

    fn row_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.number_of_modifiers() != 0 {
            return;
        }
        let Listing::Rows(rows) = &self.listing else {
            return;
        };
        let Some(last) = rows.len().checked_sub(1) else {
            return;
        };
        let selected = self.selected_index(rows);
        let index = match event.keystroke.key.as_str() {
            "down" => selected.map_or(0, |index| (index + 1).min(last)),
            "up" => selected.map_or(last, |index| index.saturating_sub(1)),
            "home" => 0,
            "end" => last,
            "enter" => {
                if let Some(index) = selected {
                    self.activate_row(index, window, cx);
                    cx.stop_propagation();
                }
                return;
            }
            _ => return,
        };
        self.select_row(index, cx);
        cx.stop_propagation();
    }

    fn file_rows(&self, count: usize, cx: &Context<Self>) -> AnyElement {
        let prefs = self.view.columns();
        let columns = project_columns(self.width, prefs, false);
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
                            .truncate()
                            .child(format!("{label}{marker}")),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_sort(column, cx)))
            }));
        let body = if count == 0 {
            self.status("fuzukue-client-files-empty", cx)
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
        h_flex()
            .id(pane.id(&format!("row-{}", row.name)))
            .role(gpui_kit::Role::Button)
            .aria_label(label.clone())
            .h(TOUCH_TARGET)
            .w_full()
            .px(px(ROW_PADDING_X))
            .overflow_hidden()
            .cursor_pointer()
            .border_b_1()
            .border_color(cx.theme().border)
            .hover(move |style| style.bg(hover))
            .when(selected, |row| {
                row.bg(cx.theme().accent)
                    .text_color(cx.theme().accent_foreground)
            })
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
                        .child(entry_icon(row.kind))
                        .children(crate::literature::is_index(&row.name).then(|| div().flex_none().text_xs()
                            .child(self.locale.text("literature-title"))))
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
            }))
            .into_any_element()
    }

    fn status(&self, key: &'static str, cx: &Context<Self>) -> AnyElement {
        div()
            .px_4()
            .py_3()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(self.locale.text(key))
            .into_any_element()
    }

    fn preview(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (file, preview) = self.preview.as_ref()?;
        let label = self.locale.text(match self.pane.other() {
            Pane::Main => "fuzukue-client-files-preview-main",
            Pane::Right => "fuzukue-client-files-preview-right",
        });
        let body = match preview {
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
            Preview::Pdf(viewer) => viewer.clone().into_any_element(),
            Preview::Image(data) => img(data.clone())
                .id(self.pane.id("preview-image"))
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Preview::Loading => self.status("fuzukue-client-files-loading-preview", cx),
            Preview::Unsupported => self.status("fuzukue-client-files-preview-unsupported", cx),
            Preview::TooLarge => self.status("fuzukue-client-files-preview-too-large", cx),
            Preview::Unavailable => self.status("fuzukue-client-files-preview-unavailable", cx),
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
                        .children(file.file.as_ref()
                            .filter(|file| super::super::method::is_source(&file.locator.relative_path))
                            .map(|file| {
                                let id = file.id.clone();
                                let label = if self.locale == fuzukue_i18n::Locale::JAPANESE {
                                    "タブで開く"
                                } else {
                                    "Open in tab"
                                };
                                touch_button(self.pane.id("preview-source-tab"))
                                    .ghost()
                                    .label(label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let _ = this.client.update(cx, |client, cx| {
                                            client.open_document_id(id.clone(), window, cx);
                                        });
                                    }))
                            }))
                        .when(!self.reference_only, |header| header.child(
                            touch_button(self.pane.id("preview-other"))
                                .ghost()
                                .icon(IconName::ExternalLink)
                                .tooltip(label)
                                .accessibility_label(label)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_in_other_pane(window, cx)
                                })),
                        ))
                        .child(
                            touch_button(self.pane.id("preview-close"))
                                .ghost()
                                .icon(IconName::Close)
                                .accessibility_label(self.locale.text("fuzukue-client-close"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.reference_only {
                                        this.reference_only = false;
                                        let _ = this.client.update(cx, |client, cx| client.close_files(this.pane, window, cx));
                                    }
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

fn entry_icon(kind: EntryKind) -> Icon {
    Icon::default()
        .data(match kind {
            EntryKind::Folder => FOLDER_ICON,
            EntryKind::File => FILE_ICON,
        })
        .with_size(ICON_SIZE)
        .flex_none()
}
