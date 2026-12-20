//! A tab is a window-local view of a server document, never its lifetime.
use super::*;

#[derive(Default)]
pub(super) struct Tabs {
    pub initialized: bool,
    pub saved: Vec<String>,
    pub closed: Vec<String>,
    pub show_history: bool,
    /// Only close on the acknowledgement for this edit. A new keystroke,
    /// conflict, or disconnect leaves the tab in place.
    pub close_after_save: Option<Instant>,
}

impl Tabs {
    pub fn refresh(
        &mut self,
        open: &mut Vec<String>,
        current: &str,
        files: Vec<String>,
        drafts: Vec<String>,
    ) -> bool {
        let first = !self.initialized;
        if first {
            self.initialized = true;
            // Preserve the original startup order for published files. A
            // directory listing must not turn into a recurring "open all".
            if open.is_empty() {
                *open = files;
            }
            self.activate(current, open);
        }
        self.closed
            .retain(|key| !is_draft(key) || drafts.contains(key));
        self.saved = drafts;
        first
    }
    pub fn activate(&mut self, file: &str, files: &mut Vec<String>) {
        self.close_after_save = None;
        self.show_history = false;
        self.closed.retain(|f| f != file);
        if !file.is_empty() && !is_dialogue(file) && !files.iter().any(|f| f == file) {
            files.push(file.to_owned());
        }
    }
    pub fn archived(&self, global: bool) -> Vec<&String> {
        self.saved
            .iter()
            .filter(|_| !global)
            .chain(
                self.closed
                    .iter()
                    .rev()
                    .filter(|f| is_dialogue(f) == global && !is_draft(f)),
            )
            .collect()
    }
}

fn neighbor<'a>(mut available: impl Iterator<Item = &'a str>, file: &str) -> Option<String> {
    let mut previous = None;
    while let Some(item) = available.next() {
        if item == file {
            return available.next().or(previous).map(str::to_owned);
        }
        previous = Some(item);
    }
    None
}

impl Desk {
    // A rail entry's identity is the pair (server index, server-local
    // document key). A title is for display only, including in history.
    pub(super) fn entries(
        &self,
        global: bool,
        history: bool,
        cx: &Cx,
    ) -> Vec<(usize, String, String)> {
        let mut rows = Vec::new();
        let Some(host) = self.workspace.upgrade() else {
            return rows;
        };
        for (server, entity) in host.read(cx).desks.iter().enumerate() {
            let desk = if server == self.servers.current {
                self
            } else {
                entity.read(cx)
            };
            let title = |name: &str| {
                if name.is_empty() {
                    tr!("v3-new-chat").to_owned()
                } else {
                    name.to_owned()
                }
            };
            if history {
                for key in desk.tabs.archived(global) {
                    let text = if global {
                        title(
                            desk.threads
                                .iter()
                                .find(|t| t.key == *key)
                                .map_or("", |t| t.title.as_str()),
                        )
                    } else {
                        key.clone()
                    };
                    rows.push((server, key.clone(), text));
                }
            } else if global {
                for t in &desk.threads {
                    if !desk.tabs.closed.contains(&t.key) {
                        rows.push((server, t.key.clone(), title(&t.title)));
                    }
                }
            } else {
                rows.extend(
                    desk.files
                        .iter()
                        .map(|key| (server, key.clone(), key.clone())),
                );
            }
        }
        rows
    }
    pub(super) fn edge_tab(&self, global: bool, first: bool) -> Option<&String> {
        if global {
            let mut open = self
                .threads
                .iter()
                .map(|t| &t.key)
                .filter(|k| !self.tabs.closed.contains(k));
            if first {
                open.next()
            } else {
                open.next_back()
            }
        } else if first {
            self.files.first()
        } else {
            self.files.last()
        }
    }
    pub fn close_tab(&mut self, key: &str, w: &mut Window, cx: &mut Cx) {
        if key.is_empty() || self.tabs.closed.iter().any(|k| k == key) {
            return;
        }
        let global = is_dialogue(key);
        let current = key == self.file;
        if current {
            if self.paper.read(cx).composing() || w.has_marked_text(cx) {
                return;
            }
            if !global
                && self.online
                && self.dirty(cx)
                && self.conflicts.is_empty()
                && self.pending.is_none()
                && !self.exporting
                && self.app_dirty(cx).is_none()
                && self.app_event.is_none()
                && self.submission.is_none()
            {
                self.tabs.close_after_save = Some(self.editing);
                self.status = tr!("v3-close-saving").into();
                self.next_sync = Instant::now();
                cx.notify();
                return;
            }
            if !self.can_close(cx) {
                return;
            }
            let next = if global {
                neighbor(
                    self.threads
                        .iter()
                        .map(|t| &t.key)
                        .filter(|k| !self.tabs.closed.contains(k))
                        .map(String::as_str),
                    key,
                )
            } else {
                neighbor(self.files.iter().map(String::as_str), key)
            };
            if global && next.is_none() {
                self.select_app(self.last_app, w, cx);
            } else {
                self.switch(next.unwrap_or_default(), self.active, w, cx);
            }
            if key == self.file {
                return;
            }
        }
        self.files.retain(|f| f != key);
        self.tabs.closed.push(key.to_owned());
        self.tab_closed(key.to_owned(), current, w, cx);
        if key == self.last_thread {
            self.last_thread = self
                .threads
                .iter()
                .find(|t| !self.tabs.closed.contains(&t.key))
                .map(|t| t.key.clone())
                .unwrap_or_else(|| key.to_owned());
        }
        cx.notify();
    }
    pub fn reopen_tab(&mut self, file: String, w: &mut Window, cx: &mut Cx) {
        let app = if is_dialogue(&file) {
            0
        } else if is_dialogue(&self.file) {
            self.last_app
        } else {
            self.active
        };
        self.switch(file, app, w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn close_selects_right_then_left_then_empty() {
        assert_eq!(
            neighbor(["a", "b", "c"].into_iter(), "b").as_deref(),
            Some("c")
        );
        assert_eq!(neighbor(["a", "b"].into_iter(), "b").as_deref(), Some("a"));
        assert_eq!(neighbor(["a"].into_iter(), "a"), None);
    }
    #[test]
    fn polling_does_not_reopen_closed_tabs_or_mix_threads_and_drafts() {
        let mut tabs = Tabs::default();
        let mut open = vec![];
        let list = vec!["main.yu".to_owned()];
        let drafts = vec![":draft/無題の文書 1.yu".to_owned()];
        assert!(tabs.refresh(&mut open, "", list.clone(), drafts.clone()));
        assert_eq!(open, list);
        tabs.closed.push(open.pop().unwrap());
        tabs.closed.push(DIALOGUE.into());
        tabs.closed.push(drafts[0].clone());
        assert!(!tabs.refresh(&mut open, "", list.clone(), drafts.clone()));
        assert!(open.is_empty());
        assert_eq!(tabs.archived(false), vec![&drafts[0], &list[0]]);
        assert_eq!(tabs.archived(true).len(), 1);
        tabs.activate("main.yu", &mut open);
        assert_eq!(open, list);
        assert!(!tabs.refresh(&mut open, "main.yu", list.clone(), vec![]));
        assert!(tabs.archived(false).is_empty());
    }
}
