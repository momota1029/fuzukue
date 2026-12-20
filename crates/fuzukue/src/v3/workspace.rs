//! One native window owns one live Desk per configured server. An editor and
//! its async replies never change endpoint. Only the rendered child changes.
use super::*;

pub(super) struct Workspace {
    pub(super) desks: Vec<Entity<Desk>>,
    active: usize,
    closed: Vec<(usize, String)>,
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.desks[self.active].clone()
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
        let active = config.servers.current;
        let appearance = appearance::Style::load(&config.profile, w, cx);
        let mut desks = Vec::with_capacity(config.servers.items.len());
        for (id, (_, endpoint)) in config.servers.items.iter().enumerate() {
            let mut settings = config.clone();
            settings.servers.current = id;
            settings.endpoint = endpoint.clone();
            settings.addr = endpoint.address();
            if id != active {
                settings.file.clear();
            }
            let parent = cx.weak_entity();
            let desk =
                cx.new(|cx| Desk::new(settings, parent, id == active, appearance.clone(), w, cx));
            // The initial listing and delayed saves can change hidden tabs.
            cx.observe(&desk, move |s, _, cx| {
                if s.active != id {
                    cx.notify();
                }
            })
            .detach();
            desks.push(desk);
        }
        Self {
            desks,
            active,
            closed: Vec::new(),
        }
    }

    fn activate(&mut self, server: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.active == server {
            return;
        }
        w.blur(cx);
        let (layout, appearance) = self.desks[self.active].update(cx, |old, _| {
            old.foreground = false;
            (old.layout.clone(), old.appearance.clone())
        });
        self.active = server;
        self.desks[server].update(cx, |next, cx| {
            next.foreground = true;
            next.layout = layout;
            next.appearance = appearance;
            next.next_sync = Instant::now();
            w.set_window_title(&format!("fuzukue  /  {}", next.servers.name(server)));
            cx.notify();
        });
        cx.notify();
    }

    fn visit(&mut self, server: usize, key: String, w: &mut Window, cx: &mut Context<Self>) {
        let returning = self.active != server;
        self.activate(server, w, cx);
        self.desks[server].update(cx, |desk, cx| {
            // Preserve unsent text, selection, undo and Inbox on a round trip.
            if !returning || key != desk.file || desk.special() {
                desk.reopen_tab(key, w, cx);
            } else {
                desk.tabs.show_history = false;
                desk.apps_open = false;
            }
        });
    }

    fn can_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if w.has_marked_text(cx) || self.desks[self.active].read(cx).paper.read(cx).composing() {
            return false;
        }
        let blocked = std::iter::once(self.active)
            .chain((0..self.desks.len()).filter(|&i| i != self.active))
            .find(|i| !self.desks[*i].update(cx, |s, cx| s.can_close(cx)));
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

    pub(super) fn visit(&mut self, server: usize, file: String, w: &mut Window, cx: &mut Cx) {
        if !self.foreground
            || self.exporting
            || w.has_marked_text(cx)
            || self.paper.read(cx).composing()
        {
            return;
        }
        self.with_workspace(w, cx, move |s, w, cx| s.visit(server, file, w, cx));
    }

    pub(super) fn visit_copy(&mut self, server: usize, file: String, w: &mut Window, cx: &mut Cx) {
        self.with_workspace(w, cx, move |workspace, w, cx| {
            workspace.visit(server, file.clone(), w, cx);
            workspace.desks[server].update(cx, |d, cx| {
                if d.file == file {
                    d.select_panel("@tree", cx);
                    d.reveal_inbox(cx);
                    cx.notify()
                }
            });
        })
    }
    pub(super) fn create_at(
        &mut self,
        server: usize,
        op: sync::Operation,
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
        self.with_workspace(w, cx, move |s, w, cx| {
            s.activate(server, w, cx);
            s.desks[server].update(cx, |desk, cx| {
                if desk.can_close(cx) {
                    desk.schedule(op, cx);
                }
            });
        });
    }

    pub(super) fn close_at(&self, server: usize, key: String, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        self.with_workspace(w, cx, move |s, w, cx| {
            let blocked = s.desks[server].update(cx, |d, cx| {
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
            if current && id == s.active && s.desks[id].read(cx).edge_tab(global, true).is_none() {
                // Match the local close policy across server boundaries.
                let next = s
                    .desks
                    .iter()
                    .enumerate()
                    .skip(id + 1)
                    .find_map(|(i, d)| d.read(cx).edge_tab(global, true).map(|f| (i, f.clone())))
                    .or_else(|| {
                        s.desks[..id].iter().enumerate().rev().find_map(|(i, d)| {
                            d.read(cx).edge_tab(global, false).map(|f| (i, f.clone()))
                        })
                    });
                if let Some((i, file)) = next {
                    s.visit(i, file, w, cx);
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
                if s.desks[i].read(cx).tabs.closed.contains(&key) {
                    s.visit(i, key, w, cx);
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
