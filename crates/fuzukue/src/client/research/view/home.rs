use super::*;
use crate::{document_browser::DocumentBrowser, files_tab::Pane};
use unicode_segmentation::UnicodeSegmentation as _;

const FILE: &[u8] = include_bytes!("../../../../assets/icons/file-text.svg");
const MEMO: &[u8] = include_bytes!("../../../../assets/icons/file-pen-line.svg");
const FOLDER: &[u8] = include_bytes!("../../../../assets/icons/folder.svg");
const PIN: &[u8] = include_bytes!("../../../../assets/icons/pin.svg");
const REMOVE: &[u8] = include_bytes!("../../../../assets/icons/minus.svg");
const DISMISS: &[u8] = include_bytes!("../../../../assets/icons/x.svg");
const BOOK: &[u8] = include_bytes!("../../../../assets/icons/book-open.svg");

struct Row {
    item: Resource,
    title: String,
    kind: String,
    parents: Vec<String>,
    context_depth: usize,
    status: Option<&'static str>,
    location: Option<String>,
    icon: &'static [u8],
}

// Saved metadata only. Never load a preview to fill a label, and suppress
// the old hint as soon as an open editor sees a different edition.
fn last_location(
    client: &Client,
    entry: &recent::Entry,
    narrow: bool,
    cx: &Context<Client>,
) -> Option<String> {
    use recent::Spot;
    let place = entry.place.as_ref()?;
    if client.research.pins.unavailable.as_ref() == Some(&entry.resource) {
        return None;
    }
    if let Some(tab) = entry.resource.tab(client) {
        if tab.has_unsaved_changes(cx)
            || tab.is_saving(cx)
            || tab.viewer.as_ref()?.read(cx).desk_revision()? != place.version
        {
            return None;
        }
    }
    let (key, number) = match &place.spot {
        Spot::Text { line: Some(n), .. } => (
            if narrow {
                "desk-line-short"
            } else {
                "desk-last-line"
            },
            *n,
        ),
        Spot::Pdf { anchor }
        | Spot::Reader {
            anchor: Some(anchor),
            ..
        } => (
            if narrow {
                "desk-page-short"
            } else {
                "desk-last-page"
            },
            anchor.position().page + 1,
        ),
        _ => return None,
    };
    let mut args = fuzukue_i18n::FluentArgs::new();
    args.set("number", number);
    Some(client.locale.format(key, &args))
}

// Use the editor's filename-only classification. Building a row must not read the file.
fn file_kind(title: &str) -> Option<String> {
    match fuzukue_view::source_language(title) {
        "rust" => Some("Rust".into()),
        "lean" => Some("Lean".into()),
        "yulang" => Some("Yulang".into()),
        "tex" => Some("TeX".into()),
        "markdown" => Some("Markdown".into()),
        _ => title
            .rsplit_once('.')
            .map(|(_, ext)| ext)
            .filter(|ext| !ext.is_empty() && ext.len() <= 6)
            .map(str::to_uppercase),
    }
}

impl Row {
    fn new(client: &Client, item: Resource, cx: &Context<Client>) -> Self {
        let l = client.locale;
        let tab = item.tab(client);
        let status = tab.map(|tab| {
            if tab.has_unsaved_changes(cx) {
                "editor-unsaved"
            } else {
                "desk-opened"
            }
        });
        let mut parents = Vec::new();
        let mut context_depth = 0;
        let (title, kind, icon) = match &item {
            Resource::Memo { .. } => {
                let name = tab
                    .map(|t| client.tab_label(t, cx))
                    .unwrap_or_else(|| l.text("desk-memo").into());
                (name, l.text("desk-memo").to_owned(), MEMO)
            }
            Resource::Folder { root, path } => {
                let mut parts = crate::files_tab::breadcrumbs(path);
                let title = parts.pop().map_or_else(|| root.name.clone(), |(n, _)| n);
                parents.extend(parts.into_iter().rev().map(|(name, _)| name));
                (title, l.text("desk-folder").to_owned(), FOLDER)
            }
            Resource::File { file } => {
                let loc = &file.locator;
                let mut parts = crate::files_tab::breadcrumbs(&loc.relative_path);
                let title = parts
                    .pop()
                    .map_or_else(|| loc.relative_path.clone(), |(n, _)| n);
                // Anchor the short path at the closest pinned project folder, if any.
                // Scope and host spelling rules are identical to pin deduplication.
                parts.reverse();
                context_depth = parts
                    .iter()
                    .position(|(_, path)| {
                        client
                            .research
                            .pins
                            .items
                            .iter()
                            .any(|p| p.is_folder_at(loc, path))
                    })
                    .unwrap_or(0)
                    + 1;
                parents.extend(parts.into_iter().map(|(name, _)| name));
                let kind = file_kind(&title).unwrap_or_else(|| l.text("desk-file").into());
                (title, kind, FILE)
            }
        };
        Self {
            item,
            title,
            kind,
            parents,
            context_depth,
            status,
            location: None,
            icon,
        }
    }

    // Prefer the distinguishing ancestor over a shared project name. For
    // instance, two crates inside one pinned repo can both have src/lib.rs.
    fn context(&self, rows: &[Self]) -> String {
        let shared = rows
            .iter()
            .filter(|other| {
                self.title.eq_ignore_ascii_case(&other.title)
                    && self.kind == other.kind
                    && self.parents != other.parents
            })
            .map(|other| {
                self.parents
                    .iter()
                    .zip(&other.parents)
                    .take_while(|(a, b)| a == b)
                    .count()
            })
            .max();
        let depth = match shared {
            None => self.context_depth,
            Some(0) => self.context_depth.max(1),
            Some(n) => n + 1,
        };
        let context = match &self.parents[..depth.min(self.parents.len())] {
            [] => String::new(),
            [parent] => parent.clone(),
            [parent, project] => format!("{project} / {parent}"),
            [parent, .., project] => format!("{project} / … / {parent}"),
        };
        // Preserve both ends on narrow desks, especially a shared project
        // prefix followed by different test or specification subfolders.
        let mut clusters = context.grapheme_indices(true);
        if let (Some((left, _)), Some((right, _))) = (clusters.nth(9), clusters.nth_back(8)) {
            format!("{}…{}", &context[..left], &context[right..])
        } else {
            context
        }
    }

    // Number remaining collisions across work and pins without exposing host
    // or root IDs. A label is never used to identify the item being opened.
    fn hints(rows: &[Self], narrow: bool) -> Vec<String> {
        let contexts: Vec<_> = rows.iter().map(|row| row.context(rows)).collect();
        rows.iter()
            .enumerate()
            .map(|(i, row)| {
                let mut hint = row.kind.clone();
                let mut ordinal = 1;
                let mut same_name = false;
                let mut same_context = false;
                for (j, other) in rows.iter().enumerate() {
                    if i != j
                        && row.title.eq_ignore_ascii_case(&other.title)
                        && row.kind == other.kind
                    {
                        same_name = true;
                        if contexts[i] == contexts[j] {
                            same_context = true;
                            ordinal += usize::from(j < i);
                        }
                    }
                }
                if same_context {
                    hint.push_str(&format!(" #{ordinal}"));
                } else if narrow
                    && same_name
                    && !contexts[i].is_empty()
                    && matches!(row.item, Resource::File { .. })
                {
                    // The filename already includes the extension. Reserve the
                    // limited space beside the line number for the folder that
                    // distinguishes this file, even across different sections.
                    return contexts[i].clone();
                }
                if !contexts[i].is_empty() {
                    hint.push_str("  ·  ");
                    hint.push_str(&contexts[i]);
                }
                hint
            })
            .collect()
    }
}

impl Client {
    pub(super) fn research_home(&self, narrow: bool, cx: &Context<Self>) -> AnyElement {
        let l = self.locale;
        let pins = &self.research.pins;
        let history = &self.research.history;
        // One label namespace across all four sections. Pins win, then live
        // tabs (including restored tabs with no recorded user activity).
        let mut rows: Vec<Row> = Vec::new();
        for item in self.tabs.iter().filter_map(Resource::from_tab) {
            if !pins.items.iter().any(|p| p.same(&item)) && !rows.iter().any(|r| r.item.same(&item))
            {
                rows.push(Row::new(self, item, cx));
            }
        }
        let work = rows.len();
        let mut sections = vec![("work", "desk-work", 0..work)];
        for (writing, group, title) in [
            (true, "writing", "desk-writing"),
            (false, "reading", "desk-reading"),
        ] {
            let start = rows.len();
            for entry in history.items.iter().filter(|e| e.writing == writing) {
                let item = &entry.resource;
                if !pins.items.iter().any(|p| p.same(item))
                    && !rows.iter().any(|r| r.item.same(item))
                {
                    rows.push(Row::new(self, item.clone(), cx));
                }
            }
            if rows.len() > start {
                sections.push((group, title, start..rows.len()));
            }
        }
        let pinned_start = rows.len();
        rows.extend(
            pins.items
                .iter()
                .cloned()
                .map(|item| Row::new(self, item, cx)),
        );
        sections.push(("pin", "desk-resources", pinned_start..rows.len()));
        let mut hints = Row::hints(&rows, narrow);
        for (i, row) in rows.iter_mut().enumerate() {
            let Some(entry) = history
                .items
                .iter()
                .find(|entry| entry.resource == row.item)
            else {
                continue;
            };
            row.location = last_location(self, entry, narrow, cx);
            if i >= pinned_start || (i < work && narrow && row.location.is_some()) {
                continue;
            }
            if i < work {
                let activity = l.text(if entry.writing {
                    "desk-writing"
                } else {
                    "desk-reading"
                });
                hints[i].push_str(&format!("  ·  {activity}"));
                continue;
            }
            if let Some(time) = chrono::DateTime::from_timestamp(entry.visited, 0) {
                let stamp = time
                    .with_timezone(&chrono::Local)
                    .format("%m/%d %H:%M")
                    .to_string();
                // A closed memo's heading is part of its private body.
                if matches!(row.item, Resource::Memo { .. }) && hints[i] == row.kind {
                    hints[i] = stamp;
                } else if !narrow || matches!(row.item, Resource::Memo { .. }) {
                    hints[i].push_str(&format!("  ·  {stamp}"));
                }
            }
        }
        let muted = cx.theme().muted_foreground;
        let accent = ink(cx);
        let actions = h_flex()
            .gap_2()
            .flex_wrap()
            .child(
                touch_button("desk-questions")
                    .ghost()
                    .label(l.text("desk-questions"))
                    .on_click(cx.listener(|this, _, w, cx| this.show_questions(false, w, cx))),
            )
            .child(
                touch_button("desk-resume")
                    .ghost()
                    .label(l.text("research-resume"))
                    .on_click(cx.listener(|this, _, w, cx| this.show_questions(true, w, cx))),
            );
        let header = h_flex()
            .w_full()
            .justify_between()
            .gap_2()
            .flex_wrap()
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        Icon::default()
                            .data(BOOK)
                            .with_size(px(26.))
                            .text_color(accent),
                    )
                    .child(
                        div()
                            .id("desk-heading")
                            .text_2xl()
                            .font_semibold()
                            .child(l.text("research-title")),
                    ),
            )
            .child(actions);
        let mut panel = v_flex()
            .w_full()
            .max_w(px(816.))
            .mx_auto()
            .flex_none()
            .px(px(if narrow { 16. } else { 32. }))
            .py(px(if narrow { 20. } else { 40. }))
            .gap_6()
            .child(header)
            .child(self.home_overview(narrow,cx));
        if pins.disk_error {
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(l.text("desk-disk")),
            );
        }
        if history.disk_error {
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(l.text("desk-history-error")),
            );
        }
        let clear_at = sections
            .iter()
            .find(|(g, _, _)| matches!(*g, "reading" | "writing"))
            .map_or("pin", |s| s.0);
        for (group, title, range) in sections {
            let pinned = group == "pin";
            let mut heading = h_flex()
                .w_full()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .child(
                    div()
                        .id(title)
                        .font_semibold()
                        .text_lg()
                        .child(l.text(title)),
                );
            if pinned {
                heading = heading.child(
                    touch_button("desk-add")
                        .ghost()
                        .text_color(accent)
                        .icon(IconName::Plus)
                        .label(l.text("desk-add"))
                        .on_click(cx.listener(|this, _, w, cx| {
                            let client = cx.weak_entity();
                            DocumentBrowser::open_picker(
                                this.address,
                                this.locale,
                                "desk-add",
                                w,
                                cx,
                                Some(client.clone()),
                                move |file, w, cx| {
                                    let _ = client.update(cx, |this, cx| {
                                        this.set_desk_pin(Resource::File { file }, true, w, cx)
                                    });
                                },
                            );
                        })),
                );
            } else if group == "work" {
                heading = heading.child(
                    touch_button("desk-files")
                        .ghost()
                        .text_color(accent)
                        .icon(Icon::default().data(FOLDER))
                        .label(l.text("fuzukue-client-files"))
                        .on_click(cx.listener(|this, _, w, cx| this.open_files(Pane::Main, w, cx))),
                );
            }
            let clear = group == clear_at && !history.items.is_empty();
            let clear_button = || {
                touch_button("desk-clear-history")
                    .ghost()
                    .text_color(muted)
                    .label(l.text("desk-clear-history"))
                    .tooltip(l.text("desk-clear-hint"))
                    .on_click(cx.listener(|this, _, _, cx| this.forget_recent(None, cx)))
            };
            if clear && !pinned {
                heading = heading.child(clear_button());
            }
            let mut list = v_flex()
                .w_full()
                .border_1()
                .rounded_lg()
                .border_color(cx.theme().border)
                .bg(accent.opacity(if cx.theme().is_dark() { 0.035 } else { 0.022 }));
            if range.is_empty() {
                let key = if pinned {
                    "desk-empty-pins"
                } else {
                    "desk-empty-work"
                };
                list = list
                    .p_4()
                    .gap_3()
                    .child(
                        div()
                            .whitespace_normal()
                            .line_height(relative(1.55))
                            .text_sm()
                            .text_color(muted)
                            .child(l.text(key)),
                    )
                    .when(!pinned, |list| {
                        list.child(
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    touch_button("desk-open-file")
                                        .primary()
                                        .label(l.text("fuzukue-client-open-file"))
                                        .on_click(cx.listener(|this, _, w, cx| {
                                            this.pick_document_path(w, cx)
                                        })),
                                )
                                .child(
                                    touch_button("desk-memo")
                                        .ghost()
                                        .label(l.text("fuzukue-client-new-memo"))
                                        .disabled(!self.tabs_available())
                                        .on_click(
                                            cx.listener(|this, _, w, cx| this.create_memo(w, cx)),
                                        ),
                                ),
                        )
                    });
            }
            for (index, i) in range.enumerate() {
                list = list.child(self.desk_row(&rows[i], &hints[i], index, group, cx));
            }
            panel = panel.child(v_flex().w_full().gap_2().child(heading).child(list).when(
                pinned,
                |section| {
                    section
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .whitespace_normal()
                                .line_height(relative(1.55))
                                .child(l.text("desk-local")),
                        )
                        .when(clear, |s| s.child(clear_button()))
                },
            ));
        }
        v_flex()
            .size_full()
            .min_h_0()
            .id("desk-home")
            .overflow_y_scrollbar()
            .id("desk-home")
            .child(panel)
            .into_any_element()
    }

    fn desk_row(
        &self,
        row: &Row,
        hint: &str,
        index: usize,
        group: &'static str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let accent = ink(cx);
        let pins = &self.research.pins;
        let item = row.item.clone();
        let open = item.clone();
        let missing = pins.unavailable.as_ref() == Some(&item);
        let status = if pins.opening.as_ref() == Some(&item) {
            Some("desk-opening")
        } else {
            row.status
        };
        let mut label = format!("{} · {hint}", row.title);
        // Truncate the folder context before the line or page number.
        let mut detail = h_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().min_w_0().truncate().child(hint.to_owned()));
        if let Some(location) = &row.location {
            label.push_str(&format!(" · {location}"));
            detail = detail.child(div().flex_none().child(format!("· {location}")));
        }
        // Keep the failure in the clicked row, even at the bottom of a long list.
        let detail = if missing {
            label.push_str(&format!(" · {}", l.text("desk-missing")));
            div()
                .id("desk-missing")
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(l.text("desk-missing"))
                .into_any_element()
        } else {
            detail.into_any_element()
        };
        let mut heading = h_flex().w_full().min_w_0().gap_2().child(
            div()
                .min_w_0()
                .truncate()
                .font_semibold()
                .child(row.title.clone()),
        );
        if let Some(key) = status {
            let text = l.text(key);
            label.push_str(&format!(" · {text}"));
            heading = heading.child(div().flex_none().text_xs().text_color(accent).child(text));
        }
        let pinned = group == "pin";
        let recent = matches!(group, "writing" | "reading");
        let (action, icon) = if pinned {
            ("desk-remove", REMOVE)
        } else {
            ("desk-add", PIN)
        };
        let action_id = if recent {
            format!("{action}-{group}-{index}")
        } else {
            format!("{action}-{index}")
        };
        let dismiss = item.clone();
        let line = h_flex()
            .w_full()
            .min_w_0()
            .px_2()
            .gap_1()
            .py_1()
            .child(
                touch_button(format!("desk-open-{group}-{index}"))
                    .ghost()
                    .h(px(58.))
                    .flex_1()
                    .min_w_0()
                    .justify_start()
                    .disabled(!self.tabs_available())
                    .tooltip(label.clone())
                    .accessibility_label(label.clone())
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_3()
                            .child(
                                Icon::default()
                                    .data(row.icon)
                                    .with_size(px(20.))
                                    .text_color(accent)
                                    .flex_none(),
                            )
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .text_left()
                                    .line_height(px(21.))
                                    .child(heading)
                                    .child(detail),
                            ),
                    )
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.open_resource(open.clone(), w, cx)),
                    ),
            )
            .child(
                touch_button(action_id)
                    .ghost()
                    .flex_none()
                    .icon(Icon::default().data(icon))
                    .tooltip(l.text(action))
                    .accessibility_label(format!("{} · {label}", l.text(action)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.set_desk_pin(item.clone(), !pinned, w, cx)
                    })),
            )
            .when(recent, |line| {
                line.child(
                    touch_button(format!("desk-dismiss-{group}-{index}"))
                        .ghost()
                        .flex_none()
                        .icon(Icon::default().data(DISMISS))
                        .tooltip(l.text("desk-dismiss"))
                        .accessibility_label(format!("{} · {label}", l.text("desk-dismiss")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.forget_recent(Some(&dismiss), cx)
                        })),
                )
            });
        v_flex()
            .w_full()
            .when(index > 0, |r| {
                r.border_t_1().border_color(cx.theme().border)
            })
            .child(line)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document_content::DocumentFile;
    use fuzukue_server_protocol::DocumentLocator;

    fn file(path: &str, context_depth: usize) -> Row {
        let mut parts = crate::files_tab::breadcrumbs(path);
        let title = parts.pop().unwrap().0;
        Row {
            item: Resource::File {
                file: DocumentFile {
                    id: "example".into(),
                    locator: DocumentLocator {
                        toryo_id: "hidden-host".into(),
                        root_id: "hidden-root".into(),
                        relative_path: path.into(),
                    },
                },
            },
            kind: file_kind(&title).unwrap(),
            title,
            parents: parts.into_iter().rev().map(|(part, _)| part).collect(),
            context_depth,
            status: None,
            location: None,
            icon: FILE,
        }
    }

    #[test]
    fn source_and_paper_labels_use_the_editor_language_and_short_context() {
        let rows = [
            file("project/src/lookup.rs", 2),
            file("project/proofs/Lookup.lean", 2),
            file("project/spec/Scope.md", 2),
            file("project/tests/Notes.md", 2),
            file("notebook/Notes.md", 1),
            file("paper/Means.tex", 1),
            file("paper/Means.PDF", 1),
        ];
        assert_eq!(
            Row::hints(&rows, false),
            [
                "Rust  ·  project / src",
                "Lean  ·  project / proofs",
                "Markdown  ·  project / spec",
                "Markdown  ·  project / tests",
                "Markdown  ·  notebook",
                "TeX  ·  paper",
                "PDF  ·  paper",
            ]
        );
    }

    #[test]
    fn a_long_project_name_keeps_the_distinguishing_end() {
        let rows = [
            file("example-compiler-workspace/spec/Notes.md", 2),
            file("example-compiler-workspace/tests/Notes.md", 2),
        ];
        let hints = Row::hints(&rows, false);
        assert!(hints[0].ends_with(" / spec"));
        assert!(hints[1].ends_with(" / tests"));
        assert!(hints.iter().all(|h| h.contains('…')));
    }

    #[test]
    fn narrow_rows_keep_the_distinguishing_folder_when_chapters_change_order() {
        let mut rows = [
            file("book/Part 01/Drafts/Chapter.md", 3),
            file("book/Part 02/Drafts/Chapter.md", 3),
        ];
        assert_eq!(
            Row::hints(&rows, false),
            [
                "Markdown  ·  Part 01 / Drafts",
                "Markdown  ·  Part 02 / Drafts"
            ]
        );
        assert_eq!(
            Row::hints(&rows, true),
            ["Part 01 / Drafts", "Part 02 / Drafts"]
        );
        rows.reverse();
        assert_eq!(
            Row::hints(&rows, true),
            ["Part 02 / Drafts", "Part 01 / Drafts"]
        );
    }

    #[test]
    fn nested_siblings_take_precedence_over_a_shared_project() {
        let rows = [
            file("repo/alpha/crate/src/lib.rs", 4),
            file("repo/beta/crate/src/lib.rs", 4),
        ];
        assert_eq!(
            Row::hints(&rows, false),
            ["Rust  ·  alpha / … / src", "Rust  ·  beta / … / src",]
        );
        let rows = [file("src/lib.rs", 1), file("src/lib.rs", 1)];
        for narrow in [false, true] {
            assert_eq!(
                Row::hints(&rows, narrow),
                ["Rust #1  ·  src", "Rust #2  ·  src"]
            );
        }
    }
}
