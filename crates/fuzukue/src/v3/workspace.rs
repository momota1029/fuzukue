//! One native window owns one live Desk per visited server. An editor and
//! its async replies never change endpoint. Only the rendered child changes.
use super::*;
use std::collections::BTreeMap;

pub(super) struct Workspace {
    pub(super) desks: BTreeMap<usize, Entity<Desk>>,
    active: usize,
    closed: Vec<(usize, String)>,
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.desks[&self.active].clone()
    }
}

impl Workspace {
    pub(super) fn new(config: Settings, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = cx.weak_entity();
        w.on_window_should_close(cx, move |w, cx| {
            workspace
                .update(cx, |s, cx| s.can_close(w, cx))
                .unwrap_or(true)
        });
        let mut ws = Self {
            desks: BTreeMap::new(),
            active: config.servers.current,
            closed: Vec::new(),
        };
        ws.add(config, w, cx);
        ws
    }

    fn add(&mut self, config: Settings, w: &mut Window, cx: &mut Context<Self>) {
        let id = config.servers.current;
        let parent = cx.weak_entity();
        let desk = cx.new(|cx| Desk::new(config, parent, w, cx));
        // Delayed saves can remove tabs even while a different desk is shown.
        cx.observe(&desk, move |s, _, cx| {
            if s.active != id {
                cx.notify();
            }
        })
        .detach();
        self.desks.insert(id, desk);
    }

    fn activate(&mut self, server: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.active == server {
            return;
        }
        w.blur(cx);
        let (layout, appearance) = self.desks[&self.active].update(cx, |old, _| {
            old.foreground = false;
            (old.layout.clone(), old.appearance.clone())
        });
        self.active = server;
        self.desks[&server].update(cx, |next, cx| {
            next.foreground = true;
            next.layout = layout;
            next.appearance = appearance;
            next.next_sync = Instant::now();
            w.set_window_title(&format!("fuzukue  /  {}", next.servers.name(server)));
            cx.notify();
        });
        cx.notify();
    }

    fn visit(
        &mut self,
        server: usize,
        file: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let new = !self.desks.contains_key(&server);
        if new {
            let from = self.desks[&self.active].read(cx);
            let mut config = from.config.clone();
            config.servers.current = server;
            config.endpoint = config.servers.items[server].1.clone();
            config.addr = config.endpoint.address();
            config.file = file.clone().unwrap_or_else(|| {
                if is_dialogue(&from.file) {
                    DIALOGUE.into()
                } else {
                    String::new()
                }
            });
            self.add(config, w, cx);
        }
        let returning = self.active != server;
        self.activate(server, w, cx);
        if let Some(key) = file.filter(|_| !new) {
            self.desks[&server].update(cx, |desk, cx| {
                // A cross-server round trip to the same tab preserves its
                // unsent composer, selection, editor undo stack and Inbox.
                if !returning || key != desk.file || desk.special() {
                    desk.reopen_tab(key, w, cx);
                } else {
                    desk.tabs.show_history = false;
                    desk.apps_open = false;
                    desk.new_open = false;
                }
            });
        }
    }

    fn can_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if w.has_marked_text(cx) || self.desks[&self.active].read(cx).paper.read(cx).composing() {
            return false;
        }
        let blocked = std::iter::once(self.active)
            .chain(self.desks.keys().copied().filter(|&i| i != self.active))
            .find(|i| !self.desks[i].update(cx, |s, cx| s.can_close(cx)));
        if let Some(id) = blocked {
            self.activate(id, w, cx);
            return false;
        }
        true
    }
}

impl Desk {
    // Release the calling Desk before updating any child of the same window.
    fn with_workspace(
        &self,
        w: &Window,
        cx: &mut Cx,
        action: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) {
        let workspace = self.workspace.clone();
        w.defer(cx, move |w, cx| {
            let _ = workspace.update(cx, |s, cx| action(s, w, cx));
        });
    }

    pub(super) fn visit(
        &mut self,
        server: usize,
        file: Option<String>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !self.foreground
            || self.exporting
            || w.has_marked_text(cx)
            || self.paper.read(cx).composing()
        {
            return;
        }
        self.with_workspace(w, cx, move |s, w, cx| s.visit(server, file, w, cx));
    }

    pub(super) fn close_at(&self, server: usize, key: String, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        self.with_workspace(w, cx, move |s, w, cx| {
            let blocked = s.desks[&server].update(cx, |d, cx| {
                d.close_tab(&key, w, cx);
                d.file == key && d.tabs.close_after_save.is_none()
            });
            if blocked {
                s.activate(server, w, cx);
            }
            cx.notify();
        });
    }

    pub(super) fn tab_closed(&self, key: String, current: bool, w: &Window, cx: &mut Cx) {
        let id = self.servers.current;
        self.with_workspace(w, cx, move |s, w, cx| {
            s.closed.retain(|(i, file)| *i != id || *file != key);
            let global = is_dialogue(&key);
            s.closed.push((id, key));
            if current && id == s.active && s.desks[&id].read(cx).edge_tab(global, true).is_none() {
                // Match the local close policy across server boundaries.
                let next = s
                    .desks
                    .range(id + 1..)
                    .find_map(|(&i, d)| d.read(cx).edge_tab(global, true).map(|f| (i, f.clone())))
                    .or_else(|| {
                        s.desks.range(..id).rev().find_map(|(&i, d)| {
                            d.read(cx).edge_tab(global, false).map(|f| (i, f.clone()))
                        })
                    });
                if let Some((i, file)) = next {
                    s.visit(i, Some(file), w, cx);
                }
            }
            cx.notify();
        });
    }

    pub(super) fn reopen_last(&self, w: &Window, cx: &mut Cx) {
        if self.exporting {
            return;
        }
        self.with_workspace(w, cx, |s, w, cx| {
            while let Some((i, key)) = s.closed.last().cloned() {
                if s.desks[&i].read(cx).tabs.closed.contains(&key) {
                    s.visit(i, Some(key), w, cx);
                    break;
                }
                s.closed.pop();
            }
        });
    }

    pub(super) fn close_workspace(&self, w: &Window, cx: &mut Cx) {
        self.with_workspace(w, cx, |s, w, cx| {
            if s.can_close(w, cx) {
                w.remove_window();
            }
        });
    }
}
