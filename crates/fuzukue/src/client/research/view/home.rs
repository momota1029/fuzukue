use super::*;
use crate::{document_browser::DocumentBrowser, files_tab::Pane};
use unicode_segmentation::UnicodeSegmentation as _;

const FILE: &[u8] = include_bytes!("../../../../assets/icons/file-text.svg");
const MEMO: &[u8] = include_bytes!("../../../../assets/icons/file-pen-line.svg");
const FOLDER: &[u8] = include_bytes!("../../../../assets/icons/folder.svg");
const PIN: &[u8] = include_bytes!("../../../../assets/icons/pin.svg");
const REMOVE: &[u8] = include_bytes!("../../../../assets/icons/minus.svg");
const BOOK: &[u8] = include_bytes!("../../../../assets/icons/book-open.svg");

struct Row {
    item: Resource,
    title: String,
    kind: String,
    parents: Vec<String>,
    context_depth: usize,
    status: Option<&'static str>,
    icon: &'static [u8],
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
    fn hints(rows: &[Self]) -> Vec<String> {
        let contexts: Vec<_> = rows.iter().map(|row| row.context(rows)).collect();
        rows.iter()
            .enumerate()
            .map(|(i, row)| {
                let mut hint = row.kind.clone();
                let mut ordinal = 1;
                let mut duplicate = false;
                for (j, other) in rows.iter().enumerate() {
                    if i != j
                        && row.title.eq_ignore_ascii_case(&other.title)
                        && row.kind == other.kind
                        && contexts[i] == contexts[j]
                    {
                        duplicate = true;
                        ordinal += usize::from(j < i);
                    }
                }
                if duplicate {
                    hint.push_str(&format!(" #{ordinal}"));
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
        let mut rows: Vec<_> = self
            .tabs
            .iter()
            .filter_map(Resource::from_tab)
            .filter(|item| !pins.items.iter().any(|pin| pin.same(item)))
            .map(|item| Row::new(self, item, cx))
            .collect();
        let work = rows.len();
        rows.extend(
            pins.items
                .iter()
                .cloned()
                .map(|item| Row::new(self, item, cx)),
        );
        let hints = Row::hints(&rows);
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
            .child(header);
        if pins.disk_error {
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(l.text("desk-disk")),
            );
        }
        for (pinned, range) in [(false, 0..work), (true, work..rows.len())] {
            let title = if pinned {
                "desk-resources"
            } else {
                "desk-work"
            };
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
            } else {
                heading = heading.child(
                    touch_button("desk-files")
                        .ghost()
                        .text_color(accent)
                        .icon(Icon::default().data(FOLDER))
                        .label(l.text("fuzukue-client-files"))
                        .on_click(cx.listener(|this, _, w, cx| this.open_files(Pane::Main, w, cx))),
                );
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
                list = list.child(self.desk_row(&rows[i], &hints[i], index, pinned, cx));
            }
            panel = panel.child(v_flex().w_full().gap_2().child(heading).child(list).when(
                pinned,
                |section| {
                    section.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .whitespace_normal()
                            .line_height(relative(1.55))
                            .child(l.text("desk-local")),
                    )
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
        pinned: bool,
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
        let (group, action, icon) = if pinned {
            ("pin", "desk-remove", REMOVE)
        } else {
            ("work", "desk-add", PIN)
        };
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
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(hint.to_owned()),
                                    ),
                            ),
                    )
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.open_resource(open.clone(), w, cx)),
                    ),
            )
            .child(
                touch_button(format!("{action}-{index}"))
                    .ghost()
                    .flex_none()
                    .icon(Icon::default().data(icon))
                    .tooltip(l.text(action))
                    .accessibility_label(format!("{} · {label}", l.text(action)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.set_desk_pin(item.clone(), !pinned, w, cx)
                    })),
            );
        v_flex()
            .w_full()
            .when(index > 0, |r| {
                r.border_t_1().border_color(cx.theme().border)
            })
            .child(line)
            .when(missing, |r| {
                r.child(
                    div()
                        .id("desk-missing")
                        .px_4()
                        .pb_2()
                        .text_sm()
                        .whitespace_normal()
                        .text_color(cx.theme().danger)
                        .child(l.text("desk-missing")),
                )
            })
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
            Row::hints(&rows),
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
        let hints = Row::hints(&rows);
        assert!(hints[0].ends_with(" / spec"));
        assert!(hints[1].ends_with(" / tests"));
        assert!(hints.iter().all(|h| h.contains('…')));
    }

    #[test]
    fn nested_siblings_take_precedence_over_a_shared_project() {
        let rows = [
            file("repo/alpha/crate/src/lib.rs", 4),
            file("repo/beta/crate/src/lib.rs", 4),
        ];
        assert_eq!(
            Row::hints(&rows),
            ["Rust  ·  alpha / … / src", "Rust  ·  beta / … / src",]
        );
        let rows = [file("src/lib.rs", 1), file("src/lib.rs", 1)];
        assert_eq!(Row::hints(&rows), ["Rust #1  ·  src", "Rust #2  ·  src"]);
    }
}
