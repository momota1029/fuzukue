//! Server-side paths only. A Desk belongs to a single endpoint. Browse one
//! directory on demand and virtualize the expanded rows, even for large decks.
use super::*;
use fuzukue_v3::{document_key, leaf, Entry, PRIMARY};
use gpui_kit::{
    component::button::{Button, ButtonVariants as _},
    uniform_list, ScrollStrategy, UniformListScrollHandle,
};
use std::{collections::HashSet, rc::Rc};

pub(super) fn directory(file: &str) -> Option<&str> {
    if file.is_empty() || is_dialogue(file) || is_draft(file) {
        return None;
    }
    Some(file.rsplit_once('/').map_or(PRIMARY, |(path, _)| path))
}

#[derive(Default)]
pub(crate) struct Tree {
    top: String,
    expanded: HashSet<String>,
    loaded: HashMap<String, Vec<Entry>>,
    pending: HashSet<String>,
    rows: Rc<Vec<Row>>,
    scroll: UniformListScrollHandle,
    generation: u64,
    error: String,
}

struct Row {
    path: String,
    depth: usize,
    folder: bool,
    open: bool,
}
impl Tree {
    fn rebuild(&mut self, focus: Option<&str>) {
        let mut rows = Vec::new();
        let mut todo = vec![(self.top.clone(), 0, true)];
        while let Some((path, depth, folder)) = todo.pop() {
            let open = folder && self.expanded.contains(&path);
            if open {
                if let Some(entries) = self.loaded.get(&path) {
                    todo.extend(
                        entries
                            .iter()
                            .rev()
                            .map(|e| (format!("{path}/{}", e.name), depth + 1, e.folder)),
                    );
                }
            }
            if focus == Some(&path) {
                self.scroll.scroll_to_item(rows.len(), ScrollStrategy::Top);
            }
            rows.push(Row {
                path,
                depth,
                folder,
                open,
            });
        }
        self.rows = Rc::new(rows);
    }
}

impl Desk {
    pub(crate) fn select_panel(&mut self, name: &str, cx: &mut Cx) {
        self.uploads.close_preview();
        self.inbox = name.to_owned();
        self.more_panels = false;
        if name == "@tree" {
            let Some(dir) = directory(&self.file).map(str::to_owned) else {
                return;
            };
            self.tree = Tree {
                generation: self.tree.generation + 1,
                top: dir.clone(),
                ..Default::default()
            };
            self.expand_dir(dir, None, cx);
        }
    }
    fn expand_dir(&mut self, path: String, focus: Option<String>, cx: &mut Cx) {
        self.tree.error.clear();
        self.tree.expanded.insert(path.clone());
        self.tree.rebuild(None);
        if self.tree.loaded.contains_key(&path) || !self.tree.pending.insert(path.clone()) {
            return;
        }
        let generation = self.tree.generation;
        let mut remote = self.config.endpoint.connection();
        cx.spawn(async move |desk, cx| {
            let request = Request::Browse { path: path.clone() };
            let result = smol::unblock(move || remote.call(request)).await;
            let _ = desk.update(cx, |s, cx| {
                let tree = &mut s.tree;
                if tree.generation != generation {
                    return;
                }
                tree.pending.remove(&path);
                match result {
                    Ok(Reply::Entries { entries }) => {
                        tree.loaded.insert(path, entries);
                    }
                    bad => {
                        tree.expanded.remove(&path);
                        tree.error = bad
                            .err()
                            .map(|e| e.to_string())
                            .unwrap_or_else(|| tr!("v3-folder-error").to_owned());
                    }
                }
                tree.rebuild(focus.as_deref());
                cx.notify()
            });
        })
        .detach();
    }
    pub(crate) fn reveal_inbox(&mut self, cx: &mut Cx) {
        self.expand_dir(format!("{}/inbox", self.tree.top), None, cx);
    }
    fn tree_parent(&mut self, cx: &mut Cx) {
        let old = self.tree.top.clone();
        if let Some((parent, _)) = old.rsplit_once('/') {
            self.tree.top = parent.to_owned();
            self.expand_dir(parent.to_owned(), Some(old), cx);
        }
    }

    pub(super) fn file_tree(&self, cx: &Cx) -> AnyElement {
        if self.uploads.preview.is_some() {
            return self.preview_panel(cx);
        }
        let current = self.file.clone();
        let owner = cx.weak_entity();
        let rows = self.tree.rows.clone();
        let list = uniform_list("working-files", rows.len(), move |range, _, _| {
            range
                .map(|i| {
                    let row = &rows[i];
                    let path = row.path.clone();
                    let manuscript = !row.folder && path.ends_with(".yu");
                    let selected = !row.folder && document_key(&path) == current;
                    let action = owner.clone();
                    let items = rows.clone();
                    let mut line = h_flex()
                        .id(("tree-line", i))
                        .w_full()
                        .min_w_0()
                        .h(px(31.))
                        .rounded_md()
                        .pl(px(3. + row.depth.min(7) as f32 * 12.))
                        .when(selected, |d| d.bg(rgb(SOFT)))
                        .hover(|d| d.bg(rgb(0xedf3f0)));
                    let folder = row.folder;
                    let key = path.clone();
                    line = line.child(
                        h_flex()
                            .id(("tree-entry", i))
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .gap_1()
                            .text_size(px(13.))
                            .cursor_pointer()
                            .when(folder, |d| {
                                d.child(if row.open {
                                    icon!("chevron-down")
                                } else {
                                    icon!("chevron-right")
                                })
                            })
                            .when(!folder, |d| d.pl(px(20.)))
                            .child(
                                (if folder {
                                    icon!("folder")
                                } else {
                                    icon!("file-text")
                                })
                                .text_color(rgb(if selected || folder { GREEN } else { MUTED })),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .when(selected, |d| d.font_semibold().text_color(rgb(GREEN)))
                                    .child(leaf(&path).to_owned()),
                            )
                            .on_click(move |_, w, cx| {
                                let _ = action.update(cx, |s, cx| {
                                    if !Rc::ptr_eq(&items, &s.tree.rows) {
                                        return;
                                    }
                                    if folder {
                                        if s.tree.expanded.remove(&key) {
                                            s.tree.rebuild(None)
                                        } else {
                                            s.expand_dir(key.clone(), None, cx)
                                        }
                                    } else if manuscript {
                                        s.open_from_tree(key.clone(), w, cx)
                                    } else {
                                        s.preview_tree_file(key.clone(), cx)
                                    }
                                    cx.notify();
                                });
                            }),
                    );
                    if !folder {
                        let action = owner.clone();
                        let items = rows.clone();
                        line = line.child(
                            Button::new(("tree-attach", i))
                                .ghost()
                                .size(px(26.))
                                .icon(icon!("plus"))
                                .tooltip(tr!("v3-attach"))
                                .accessibility_label(tr!("v3-attach"))
                                .on_click(move |_, w, cx| {
                                    let _ = action.update(cx, |s, cx| {
                                        if Rc::ptr_eq(&items, &s.tree.rows) {
                                            s.attach_from_tree(path.clone(), w, cx)
                                        }
                                    });
                                }),
                        );
                    }
                    line
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.tree.scroll)
        .h_full()
        .flex_1()
        .min_h_0();
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .p_2()
            .gap_1()
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .when(self.tree.top.contains('/'), |r| {
                        r.child(
                            Button::new("tree-up")
                                .ghost()
                                .size(px(28.))
                                .icon(icon!("chevron-up"))
                                .tooltip(tr!("v3-tree-parent"))
                                .accessibility_label(tr!("v3-tree-parent"))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.tree_parent(cx);
                                    cx.notify()
                                })),
                        )
                    })
                    .child(
                        label(self.servers.items[self.servers.current].0.clone())
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(btn(
                        "tree-refresh",
                        tr!("v3-tree-refresh"),
                        false,
                        cx,
                        |s, _, cx| s.select_panel("@tree", cx),
                    )),
            )
            .child(label(self.tree.top.clone()).whitespace_normal().px_2())
            .child(line())
            .when(!self.tree.error.is_empty(), |d| {
                d.child(
                    label(self.tree.error.clone())
                        .text_color(rgb(0xa2372b))
                        .whitespace_normal(),
                )
            })
            .when(!self.tree.pending.is_empty(), |d| {
                d.child(label(tr!("v3-loading")))
            })
            .child(list)
            .child(label(tr!("v3-tree-hint")).whitespace_normal().px_2().py_1())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_named_documents_have_a_directory() {
        for file in ["", ":dialogue", ":draft/slides.yu"] {
            assert_eq!(directory(file), None);
        }
        assert_eq!(directory("draft.yu"), Some(PRIMARY));
        assert_eq!(
            directory("lab/papers/intro/main.yu"),
            Some("lab/papers/intro")
        );
    }
    #[test]
    fn expanding_parent_keeps_children_and_shows_siblings() {
        let mut tree = Tree {
            top: "lab".into(),
            ..Default::default()
        };
        for (p, items) in [
            ("lab", vec![("paper", true), ("research", true)]),
            ("lab/paper", vec![("main.yu", false)]),
        ] {
            tree.expanded.insert(p.into());
            tree.loaded.insert(
                p.into(),
                items
                    .into_iter()
                    .map(|(n, folder)| Entry {
                        name: n.into(),
                        folder,
                    })
                    .collect(),
            );
        }
        tree.rebuild(None);
        assert_eq!(
            tree.rows
                .iter()
                .map(|r| r.path.as_str())
                .collect::<Vec<_>>(),
            ["lab", "lab/paper", "lab/paper/main.yu", "lab/research"]
        );
        tree.expanded.remove("lab/paper");
        tree.rebuild(None);
        assert_eq!(tree.rows.len(), 3);
    }
}
