//! A tab is a window-local view of a server document, never its lifetime.
use super::*;

#[derive(Default)]
struct Rail {
    open: Vec<String>,
    closed: Vec<String>,
    last: Option<(Instant, String)>,
}

#[derive(Default)]
pub(super) struct Tabs {
    pub initialized: bool,
    rails: HashMap<String, Rail>,
    pub tools: HashMap<(String, String), (fuzukue_v3::TabTools, String)>,
    drafts: Vec<String>,
    owners: std::collections::BTreeMap<String, String>,
    pub show_history: bool,
    pub close_after_save: Option<Instant>,
}

impl Tabs {
    pub fn refresh(
        &mut self,
        app: &str,
        current: &str,
        drafts: Vec<String>,
        owners: std::collections::BTreeMap<String, String>,
    ) {
        if !self.initialized {
            self.initialized = true;
            // Only an explicit launch target belongs to this app. The server's
            // directory listing conveys no information about open windows.
            if !current.is_empty() {
                self.activate(app, current);
            }
        }
        for rail in self.rails.values_mut() {
            rail.closed.retain(|k| !is_draft(k) || drafts.contains(k));
        }
        self.drafts = drafts;
        self.owners = owners;
    }
    pub fn draft(&mut self, app: &str, key: &str) {
        self.drafts.insert(0, key.into());
        self.owners.insert(key.into(), app.into());
    }
    pub fn rename(&mut self, old: &str, new: &str) {
        self.tools.retain(|(_, key), _| key != old);
        self.drafts.retain(|k| k != old);
        self.owners.remove(old);
        for rail in self.rails.values_mut() {
            rail.closed.retain(|k| k != old);
            if rail.open.iter().any(|k| k == old) {
                rail.open.retain(|k| k != new);
                for key in &mut rail.open {
                    if key == old {
                        *key = new.into()
                    }
                }
                if let Some((_, key)) = &mut rail.last {
                    if key == old {
                        *key = new.into()
                    }
                }
            }
        }
    }
    pub fn activate(&mut self, app: &str, file: &str) {
        self.close_after_save = None;
        self.show_history = false;
        if file.is_empty() {
            return;
        }
        let rail = self.rails.entry(app.into()).or_default();
        rail.closed.retain(|key| key != file);
        if !is_dialogue(file) && !rail.open.iter().any(|key| key == file) {
            rail.open.push(file.into());
        }
        rail.last = Some((Instant::now(), file.into()));
    }
    fn close(&mut self, app: &str, file: &str) {
        self.tools.remove(&(app.into(), file.into()));
        let rail = self.rails.entry(app.into()).or_default();
        rail.open.retain(|k| k != file);
        rail.closed.push(file.into());
        if rail.last.as_ref().is_some_and(|(_, k)| k == file) {
            rail.last = rail.open.last().map(|k| (Instant::now(), k.clone()));
        }
    }
    pub fn last(&self, app: &str) -> Option<&(Instant, String)> {
        self.rails.get(app)?.last.as_ref()
    }
    fn open(&self, app: &str) -> &[String] {
        self.rails.get(app).map_or(&[], |r| &r.open)
    }
    pub fn closed(&self, app: &str, key: &str) -> bool {
        self.rails
            .get(app)
            .is_some_and(|r| r.closed.iter().any(|k| k == key))
    }
    fn archived(&self, app: &str) -> Vec<&String> {
        self.drafts
            .iter()
            .filter(|k| !app.is_empty() && self.owners.get(*k).is_none_or(|owner| owner == app))
            .chain(
                self.rails
                    .get(app)
                    .into_iter()
                    .flat_map(|r| r.closed.iter().rev().filter(|k| !is_draft(k))),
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
    pub fn tab_app(&self) -> &str {
        if is_dialogue(&self.file) {
            ""
        } else {
            &self.apps[self.active].key
        }
    }
    // Within one app a tab is identified by server and document, never title.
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
                for key in desk.tabs.archived(self.tab_app()) {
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
                    if !desk.tabs.closed("", &t.key) {
                        rows.push((server, t.key.clone(), title(&t.title)));
                    }
                }
            } else {
                rows.extend(
                    desk.tabs
                        .open(self.tab_app())
                        .iter()
                        .map(|key| (server, key.clone(), key.clone())),
                );
            }
        }
        rows
    }
    pub(super) fn edge_tab(&self, app: &str, first: bool) -> Option<&String> {
        if app.is_empty() {
            let mut open = self
                .threads
                .iter()
                .map(|t| &t.key)
                .filter(|k| !self.tabs.closed("", k));
            if first {
                open.next()
            } else {
                open.next_back()
            }
        } else if first {
            self.tabs.open(app).first()
        } else {
            self.tabs.open(app).last()
        }
    }
    pub fn close_tab(&mut self, key: &str, w: &mut Window, cx: &mut Cx) {
        let app = self.tab_app().to_owned();
        self.close_in(&app, key, w, cx);
    }
    pub fn close_in(&mut self, app: &str, key: &str, w: &mut Window, cx: &mut Cx) {
        if key.is_empty() || self.tabs.closed(app, key) {
            return;
        }
        let global = is_dialogue(key);
        let current = key == self.file && app == self.tab_app();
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
                        .filter(|k| !self.tabs.closed("", k))
                        .map(String::as_str),
                    key,
                )
            } else {
                neighbor(self.tabs.open(app).iter().map(String::as_str), key)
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
        self.tabs.close(app, key);
        self.tab_closed(app.to_owned(), key.to_owned(), current, w, cx);
        if key == self.last_thread {
            self.last_thread = self
                .threads
                .iter()
                .find(|t| !self.tabs.closed("", &t.key))
                .map(|t| t.key.clone())
                .unwrap_or_else(|| key.to_owned());
        }
        cx.notify();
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
    fn opening_a_file_only_affects_the_selected_app() {
        let mut tabs = Tabs::default();
        let draft = ":draft/無題の文書 1.yu";
        let refresh = |tabs: &mut Tabs| {
            tabs.refresh(
                "book",
                "a.yu",
                vec![draft.into()],
                [(draft.to_owned(), "book".to_string())].into(),
            )
        };
        refresh(&mut tabs);
        assert_eq!(tabs.open("book"), ["a.yu"]);
        assert!(tabs.open("studio").is_empty());
        tabs.activate("book", draft);
        tabs.activate("reading", "a.yu");
        tabs.close("reading", "a.yu");
        tabs.close("", DIALOGUE);
        refresh(&mut tabs);
        assert!(tabs.open("reading").is_empty());
        assert_eq!(tabs.open("book"), ["a.yu", draft]);
        assert_eq!(tabs.archived("reading"), vec!["a.yu"]);
        assert_eq!(tabs.archived("book"), vec![draft]);
        assert_eq!(tabs.archived(""), vec![DIALOGUE]);
        tabs.rename(draft, "b.yu");
        assert_eq!(tabs.last("book").unwrap().1, "b.yu");
        assert!(tabs.archived("book").is_empty());
        tabs.activate("reading", "a.yu");
        assert!(!tabs.closed("reading", "a.yu"));
    }
}
