//! One native window owns one live Desk per configured server. An editor and
//! its async replies never change endpoint. Only the rendered child changes.
use super::*;

pub(super) struct Workspace {
    pub(super) desks: Vec<Entity<Desk>>,
    pub(super) active: usize,
    pub(super) links: connections::State,
    pub(super) updates: update::State,
    closed: Vec<(usize, String, String)>,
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
            desks.push(Self::spawn_desk(
                settings,
                id == active,
                appearance.clone(),
                w,
                cx,
            ));
        }
        let mut host = Self {
            desks,
            active,
            closed: Vec::new(),
            updates: update::State::new(&config.profile),
            links: connections::State::new(&config),
        };
        host.register_update_window(w, cx);
        host.check_release(cx);
        host.restore_sites(w, cx);
        host
    }

    fn spawn_desk(
        settings: Settings,
        active: bool,
        appearance: appearance::Style,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Desk> {
        let parent = cx.weak_entity();
        let desk = cx.new(|cx| Desk::new(settings, parent, active, appearance, w, cx));
        // Indices can shift when a connection is removed.
        cx.observe(&desk, |s, changed, cx| {
            if s.desks[s.active] != changed {
                cx.notify();
            }
        })
        .detach();
        desk
    }

    pub(super) fn add_endpoint(
        &mut self,
        name: String,
        endpoint: Endpoint,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.desks[self.active].read(cx);
        let mut settings = active.config.clone();
        let appearance = active.appearance.clone();
        settings.servers.current = self.desks.len();
        settings.servers.items.push((name, endpoint.clone()));
        settings.addr = endpoint.address();
        settings.endpoint = endpoint;
        settings.file.clear();
        self.refresh_servers(&settings.servers, cx);
        self.desks
            .push(Self::spawn_desk(settings, false, appearance, w, cx));
        cx.notify();
    }

    pub(super) fn remove_endpoint(&mut self, id: usize, w: &mut Window, cx: &mut Context<Self>) {
        if id == self.active {
            self.activate(0, w, cx);
        }
        let mut servers = self.desks[0].read(cx).servers.clone();
        self.desks.remove(id);
        servers.items.remove(id);
        if self.active > id {
            self.active -= 1;
        }
        self.closed.retain_mut(|(i, _, _)| {
            if *i == id {
                return false;
            }
            if *i > id {
                *i -= 1
            }
            true
        });
        self.refresh_servers(&servers, cx);
        cx.notify();
    }

    fn refresh_servers(&self, servers: &file_dialog::Servers, cx: &mut Context<Self>) {
        for (i, desk) in self.desks.iter().enumerate() {
            desk.update(cx, |s, cx| {
                s.servers = servers.clone();
                s.servers.current = i;
                s.config.servers = s.servers.clone();
                for list in std::iter::once(&s.materials).chain(s.attachments.values()) {
                    list.update(cx, |m, _| m.update_servers(s.servers.clone()));
                }
                cx.notify();
            });
        }
    }

    pub(super) fn activate(&mut self, server: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.active == server {
            return;
        }
        w.blur(cx);
        let (layout, appearance) = self.desks[self.active].update(cx, |old, _| {
            old.foreground = false;
            old.office.leave_rail();
            (old.layout.clone(), old.appearance.clone())
        });
        self.active = server;
        self.desks[server].update(cx, |next, cx| {
            next.foreground = true;
            next.permissions = permissions::load(&next.config.profile);
            next.reload_agent_choices();
            next.editor_options = view::EditorOptions::load(&next.config.profile);
            next.layout = layout;
            next.appearance = appearance;
            next.next_sync = Instant::now();
            w.set_window_title(&format!("fuzukue  /  {}", next.servers.name(server)));
            cx.notify();
        });
        cx.notify();
    }

    fn visit(&mut self, server: usize, key: String, w: &mut Window, cx: &mut Context<Self>) {
        let app = if is_dialogue(&key)
            && !self.desks[server]
                .read(cx)
                .threads
                .iter()
                .any(|t| t.key == key && !t.app().is_empty())
        {
            String::new()
        } else {
            self.desks[self.active].read(cx).tab_app().to_owned()
        };
        self.visit_as(server, app, key, w, cx)
    }

    fn visit_as(
        &mut self,
        server: usize,
        app: String,
        key: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let returning = self.active != server;
        let target = self.desks[server].read(cx);
        let index = if is_dialogue(&key) && app.is_empty() {
            0
        } else if let Some(i) = target.apps.iter().position(|a| a.key == app) {
            i
        } else {
            self.desks[self.active].update(cx, |desk, cx| {
                desk.status = tr!("v3-app-unavailable").into();
                cx.notify()
            });
            return;
        };
        self.activate(server, w, cx);
        self.desks[server].update(cx, |desk, cx| {
            desk.office.leave_rail();
            let restore =
                is_dialogue(&key) && desk.tabs.closed(&app, &key) && desk.tabs.thread_settings;
            let same_tab = key == desk.file && index == desk.active;
            if !returning || !same_tab || desk.special() {
                desk.switch(key.clone(), index, w, cx);
            } else {
                desk.tabs.show_history = false;
                desk.apps_open = false;
            }
            if key == desk.file && index == desk.active {
                // Switching to a different tab already recorded the selection.
                if same_tab {
                    desk.tabs.activate(&app, &key);
                }
                if restore {
                    desk.schedule(sync::Operation::Archive(key.clone(), false), cx);
                }
            }
        });
    }

    fn can_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.saved(w, cx) {
            return false;
        }
        self.desks[self.active].update(cx, |s, cx| s.remember_reading(cx));
        self.update_on_close(w, cx)
    }
    pub(super) fn saved(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if w.has_marked_text(cx) || self.desks[self.active].read(cx).paper.read(cx).composing() {
            return false;
        }
        let blocked = std::iter::once(self.active)
            .chain((0..self.desks.len()).filter(|&i| i != self.active))
            .find(|i| {
                !self.desks[*i].update(cx, |s, cx| {
                    if let Some((file, app)) = s.unsaved_tab(cx) {
                        s.switch(file.clone(), app, w, cx);
                        s.status = tr!("rail-unsaved", file = fuzukue_v3::leaf(&file).to_owned());
                        cx.notify();
                        return false;
                    }
                    s.can_close(cx)
                })
            });
        if let Some(id) = blocked {
            self.activate(id, w, cx);
            return false;
        }
        true
    }
}

impl Desk {
    // Release the calling Desk before updating any child of the same window.
    pub(super) fn with_workspace(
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

    pub(super) fn choose_app(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        if self.exporting || w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        self.office.leave_rail();
        let app = self.apps[index].key.clone();
        let server = self.servers.current;
        self.with_workspace(w, cx, move |s, w, cx| {
            let last = s
                .desks
                .iter()
                .enumerate()
                .filter_map(|(i, d)| {
                    d.read(cx)
                        .tabs
                        .last(&app)
                        .map(|(time, key)| (*time, i, key.clone()))
                })
                .max_by_key(|(time, _, _)| *time);
            if app == "research" && last.is_none() {
                let thread = s.desks.iter().enumerate().find_map(|(id, d)| {
                    let d = d.read(cx);
                    d.threads
                        .iter()
                        .find(|t| t.app() == app && !d.tabs.closed(&app, &t.key))
                        .map(|t| (id, t.key.clone()))
                });
                if let Some((id, key)) = thread {
                    s.visit_as(id, app, key, w, cx);
                    return;
                }
                if s.desks[server].read(cx).tabs.thread_settings {
                    s.desks[server].update(cx, |d, cx| {
                        if d.can_leave_tab(cx) {
                            d.schedule(sync::Operation::CreateResearch, cx);
                        }
                    });
                    return;
                }
            }
            let (_, id, key) =
                last.unwrap_or_else(|| (std::time::SystemTime::now(), server, String::new()));
            s.visit_as(id, app, key, w, cx)
        });
    }

    pub(super) fn open_as(
        &self,
        server: usize,
        app: String,
        file: String,
        w: &Window,
        cx: &mut Cx,
    ) {
        self.with_workspace(w, cx, move |workspace, w, cx| {
            workspace.visit_as(server, app, file, w, cx)
        })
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
                if desk.can_leave_tab(cx) {
                    desk.office.leave_rail();
                    desk.schedule(op, cx);
                }
            });
        });
    }

    pub(super) fn archive_now(
        &self,
        server: usize,
        key: String,
        closed_at: u64,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if w.has_marked_text(cx) {
            return;
        }
        self.with_workspace(w, cx, move |s, _, cx| {
            s.desks[server].update(cx, |desk, cx| {
                if desk.threads.iter().any(|t| {
                    t.key == key
                        && !t.archived
                        && t.closed_at == closed_at
                        && desk.tabs.closed(t.app(), &key)
                }) {
                    desk.schedule(sync::Operation::Archive(key, true), cx);
                }
            });
        });
    }

    pub(super) fn close_at(&self, server: usize, key: String, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let app = if self.office.in_rail() {
            String::new()
        } else {
            self.tab_app().to_owned()
        };
        self.with_workspace(w, cx, move |s, w, cx| {
            let blocked = s.desks[server].update(cx, |d, cx| {
                d.close_in(&app, &key, w, cx);
                d.file == key && d.tab_app() == app && d.tabs.close_after_save.is_none()
            });
            if blocked {
                s.activate(server, w, cx);
            }
            cx.notify();
        });
    }

    pub(super) fn tab_closed(
        &self,
        app: String,
        key: String,
        current: bool,
        w: &Window,
        cx: &mut Cx,
    ) {
        let id = self.servers.current;
        self.with_workspace(w, cx, move |s, w, cx| {
            s.closed
                .retain(|(i, a, file)| *i != id || *file != key || *a != app);
            s.closed.push((id, app.clone(), key));
            if current && id == s.active && s.desks[id].read(cx).edge_tab(&app, true).is_none() {
                // Match the local close policy across server boundaries.
                let next = s
                    .desks
                    .iter()
                    .enumerate()
                    .skip(id + 1)
                    .find_map(|(i, d)| d.read(cx).edge_tab(&app, true).map(|f| (i, f.clone())))
                    .or_else(|| {
                        s.desks[..id].iter().enumerate().rev().find_map(|(i, d)| {
                            d.read(cx).edge_tab(&app, false).map(|f| (i, f.clone()))
                        })
                    });
                if let Some((i, file)) = next {
                    s.visit_as(i, app, file, w, cx);
                }
            }
            cx.notify();
        });
    }

    pub(super) fn reopen_last(&self, w: &Window, cx: &mut Cx) {
        if self.exporting {
            return;
        }
        let app = self.tab_app().to_owned();
        self.with_workspace(w, cx, move |s, w, cx| {
            if let Some((i, _, key)) = s
                .closed
                .iter()
                .rev()
                .find(|(i, a, key)| *a == app && s.desks[*i].read(cx).tabs.closed(a, key))
                .cloned()
            {
                s.visit_as(i, app, key, w, cx);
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
