//! A tab is a window-local view of a server document, never its lifetime.
use super::*;

use std::time::SystemTime;

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Session {
    #[serde(skip)]
    path: PathBuf,
    active: Option<String>,
    rails: HashMap<String, Rail>,
}

impl Session {
    // The launcher may assign a different port at every startup.
    pub(super) fn load(
        profile: PathBuf,
        remote: &mut fuzukue_v3::wire::Remote,
        files: Vec<String>,
        drafts: &[String],
    ) -> Result<Self> {
        let Reply::MemorySpace { key } = remote.call(Request::MemorySpace)? else {
            bail!("missing memory space")
        };
        anyhow::ensure!(
            key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid memory space"
        );
        let path = profile.join(format!("tabs-{key}.json"));
        let mut session = Self::read(path)?;
        // List only includes the primary folder. Browse each other parent once.
        let mut available: std::collections::HashSet<_> =
            files.into_iter().chain(drafts.iter().cloned()).collect();
        let parents: std::collections::HashSet<_> = session
            .rails
            .values()
            .flat_map(|rail| &rail.open)
            .filter(|k| !is_draft(k) && k.ends_with(".yu"))
            .filter_map(|k| k.rsplit_once('/').map(|(parent, _)| parent))
            .collect();
        for parent in parents {
            if let Ok(Reply::Entries { entries }) = remote.call(Request::Browse {
                path: parent.into(),
            }) {
                available.extend(
                    entries
                        .into_iter()
                        .filter(|e| !e.folder)
                        .map(|e| format!("{parent}/{}", e.name)),
                );
            }
        }
        session.retain_available(&available);
        Ok(session)
    }

    fn read(path: PathBuf) -> Result<Self> {
        let mut session: Self = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e.into()),
        };
        session.path = path;
        Ok(session)
    }

    fn retain_available(&mut self, available: &std::collections::HashSet<String>) {
        self.rails.retain(|_, rail| {
            let mut seen = std::collections::HashSet::new();
            rail.open
                .retain(|k| available.contains(k) && k.ends_with(".yu") && seen.insert(k.clone()));
            if !rail
                .last
                .as_ref()
                .is_some_and(|(_, key)| rail.open.contains(key))
            {
                rail.last = rail
                    .open
                    .last()
                    .map(|key| (SystemTime::UNIX_EPOCH, key.clone()));
            }
            !rail.open.is_empty()
        });
    }

    fn write(&self) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(self.path.parent().context("tab profile")?)?;
        serde_json::to_writer(&mut tmp, self)?;
        tmp.persist(&self.path)?;
        Ok(())
    }
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
struct Rail {
    open: Vec<String>,
    #[serde(skip)]
    closed: Vec<String>,
    last: Option<(SystemTime, String)>,
}

pub(super) struct TabEntry {
    pub server: usize,
    pub key: String,
    pub title: String,
    pub running: bool,
    pub completed_at: u64,
    pub closed_at: u64,
    // Some(0) means manual archiving, None means no pending action.
    pub archive_at: Option<u64>,
}

impl TabEntry {
    // Sort the combined display only. Tab identity, keyboard navigation and
    // the selected document keep their server and key. Stable ties preserve
    // the existing order for older servers and undated manuscripts.
    fn order(rows: &mut [Self], history: bool) {
        use std::cmp::Reverse;
        if history {
            rows.sort_by_key(|row| (is_dialogue(&row.key), Reverse(row.closed_at)));
        } else {
            rows.sort_by_key(|row| {
                (
                    !row.running,
                    row.archive_at.is_some(),
                    Reverse(row.completed_at),
                )
            });
        }
    }

    fn new(server: usize, key: &str, title: String, thread: Option<&Thread>) -> Self {
        Self {
            server,
            key: key.to_owned(),
            title,
            running: thread.is_some_and(|t| t.running),
            completed_at: thread.map_or(0, |t| t.completed_at),
            closed_at: thread.map_or(0, |t| t.closed_at),
            archive_at: thread
                .filter(|t| t.closed_at != 0 && !t.archived)
                .map(|t| t.archive_at),
        }
    }
}

#[derive(Default)]
pub(super) struct Tabs {
    pub initialized: bool,
    path: Option<PathBuf>,
    active: Option<String>,
    pub workspaces: Vec<String>,
    pub desktop_projects: Option<Vec<String>>,
    pub roots_version: usize,
    pub thread_settings: bool,
    pub thread_archive: bool,
    pub chat_permissions: Option<bool>,
    pub agents: bool,
    pub max_workers: Option<u8>,
    pub supports_read_workers: bool,
    /// Window-local opt-ins, keyed by manuscript and app or dialogue ID.
    pub read_workers: HashMap<String, u8>,
    pub agent_default: Option<fuzukue_v3::AgentRun>,
    pub agent_choices: HashMap<String, fuzukue_v3::AgentRun>,
    pub dialogue_commands: bool,
    pub app_skills: bool,
    rails: HashMap<String, Rail>,
    pub tools: HashMap<(String, String), (fuzukue_v3::TabTools, String)>,
    drafts: Vec<String>,
    owners: std::collections::BTreeMap<String, String>,
    pub show_history: bool,
    pub office_pinned: bool,
    pub close_after_save: Option<Instant>,
}

impl Tabs {
    fn restore(&mut self, session: Session) {
        self.office_pinned = Self::read_settings(session.path.with_extension("office.json"))
            .unwrap_or_else(|e| {
                eprintln!("loading the front desk pin: {e:#}");
                false
            });
        self.path = Some(session.path);
        self.active = session.active;
        for (app, saved) in session.rails {
            let rail = self.rails.entry(app).or_default();
            rail.open = saved.open;
            rail.last = saved.last;
        }
    }

    fn default_path(path: &std::path::Path, local: bool) -> PathBuf {
        if local {
            path.with_file_name("chat-agent-defaults.json")
        } else {
            path.with_extension("agent-defaults.json")
        }
    }

    fn read_settings<T: serde::de::DeserializeOwned + Default>(path: PathBuf) -> Result<T> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
            Err(e) => Err(e.into()),
        }
    }

    fn write_settings(path: &std::path::Path, value: &impl serde::Serialize) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("tab profile")?)?;
        serde_json::to_writer(&mut tmp, value)?;
        tmp.persist(path)?;
        Ok(())
    }

    // Keep old and new identifiers on this device, scoped to this server's
    // stable memory space. Never resume a CLI process from this record.
    pub fn record_import(&self, file: &str, origin: imports::Origin) -> Result<()> {
        anyhow::ensure!(fuzukue_v3::is_dialogue(file), "invalid chat key");
        let path = self
            .path
            .as_ref()
            .context("tab profile")?
            .with_extension("claude-imports.json");
        let mut records: std::collections::BTreeMap<String, imports::Origin> =
            Self::read_settings(path.clone())?;
        records.insert(file.to_owned(), origin);
        Self::write_settings(&path, &records)
    }

    // Read the pair together. A broken override must never silently route a
    // conversation to a different provider through an inherited default.
    pub fn reload_agents(&mut self, local: bool) -> Result<()> {
        let path = self.path.as_deref().context(tr!("v3-agent-profile"))?;
        let choices: HashMap<String, fuzukue_v3::AgentRun> =
            Self::read_settings(path.with_extension("agents.json"))?;
        let common: Option<fuzukue_v3::AgentRun> =
            Self::read_settings(Self::default_path(path, local))?;
        anyhow::ensure!(
            choices
                .values()
                .chain(common.iter())
                .all(|r| !r.autonomous && !r.cooperate),
            tr!("v3-team-only")
        );
        self.agent_choices = choices;
        self.agent_default = common;
        Ok(())
    }

    pub fn agent_choice(&self, file: &str) -> Option<&fuzukue_v3::AgentRun> {
        self.agent_choices.get(file).or(self.agent_default.as_ref())
    }

    // None for the file edits the common settings. For a thread, an explicit
    // all-default value pins plain Codex, while None restores inheritance.
    pub fn save_agents(
        &mut self,
        local: bool,
        file: Option<&str>,
        run: Option<fuzukue_v3::AgentRun>,
    ) -> Result<()> {
        if let Some(run) = &run {
            anyhow::ensure!(!run.autonomous && !run.cooperate, tr!("v3-team-only"));
            run.validate()?;
        }
        let previous = file
            .map_or(self.agent_default.as_ref(), |key| self.agent_choice(key))
            .cloned();
        self.reload_agents(local)?;
        let current = file.map_or(self.agent_default.as_ref(), |key| self.agent_choice(key));
        anyhow::ensure!(previous.as_ref() == current, tr!("v3-agent-changed"));
        let path = self.path.as_deref().context(tr!("v3-agent-profile"))?;
        if let Some(key) = file {
            let mut choices = self.agent_choices.clone();
            if let Some(run) = run {
                choices.insert(key.to_owned(), run);
            } else {
                choices.remove(key);
            }
            Self::write_settings(&path.with_extension("agents.json"), &choices)?;
            self.agent_choices = choices;
        } else {
            Self::write_settings(&Self::default_path(path, local), &run)?;
            self.agent_default = run;
        }
        Ok(())
    }

    // Only explicit changes to the pin write it. A second window may have
    // changed the open manuscripts or the pin since this window started.
    pub fn pin_office(&mut self, pinned: bool) {
        self.office_pinned = pinned;
        let Some(path) = &self.path else { return };
        if let Err(e) = Self::write_settings(&path.with_extension("office.json"), &pinned) {
            eprintln!("saving the front desk pin: {e:#}");
        }
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let session = Session {
            path: path.clone(),
            active: self.active.clone(),
            rails: self
                .rails
                .iter()
                .filter(|(_, r)| !r.open.is_empty())
                .map(|(app, r)| (app.clone(), r.clone()))
                .collect(),
        };
        if let Err(e) = session.write() {
            eprintln!("saving tabs: {e:#}");
        }
    }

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
    pub fn sync_archives(&mut self, threads: &[Thread]) {
        for app in ["", "research"] {
            let rail = self.rails.entry(app.into()).or_default();
            rail.closed.retain(|key| !is_dialogue(key));
            for thread in threads
                .iter()
                .rev()
                .filter(|t| t.closed() && t.app() == app)
            {
                rail.closed.push(thread.key.clone());
            }
            if rail.last.as_ref().is_some_and(|(_, k)| {
                rail.closed.contains(k) || threads.iter().any(|t| &t.key == k && t.app() != app)
            }) {
                rail.last = None;
            }
        }
    }
    pub fn activate(&mut self, app: &str, file: &str) {
        self.close_after_save = None;
        self.show_history = false;
        if file.is_empty() || is_dialogue(file) {
            if self.active.take().is_some() {
                self.save();
            }
            if file.is_empty() {
                return;
            }
        } else {
            self.active = Some(app.to_owned());
        }
        let rail = self.rails.entry(app.into()).or_default();
        rail.closed.retain(|key| key != file);
        if !is_dialogue(file) && !rail.open.iter().any(|key| key == file) {
            rail.open.push(file.into());
        }
        rail.last = Some((SystemTime::now(), file.into()));
        if !is_dialogue(file) {
            self.save();
        }
    }
    fn close(&mut self, app: &str, file: &str) {
        self.tools.remove(&(app.into(), file.into()));
        let rail = self.rails.entry(app.into()).or_default();
        rail.open.retain(|k| k != file);
        rail.closed.push(file.into());
        if rail.last.as_ref().is_some_and(|(_, k)| k == file) {
            rail.last = rail.open.last().map(|k| (SystemTime::now(), k.clone()));
        }
        if !is_dialogue(file) {
            self.save();
        }
    }
    pub fn last(&self, app: &str) -> Option<&(SystemTime, String)> {
        self.rails.get(app)?.last.as_ref()
    }
    pub(crate) fn open(&self, app: &str) -> &[String] {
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
    pub(super) fn restore_tabs(&mut self, session: Session, w: &mut Window, cx: &mut Cx) {
        if self.file.is_empty() && self.config.app.is_none() && !self.special() {
            if let Some(app) = &session.active {
                let index = self.apps.iter().position(|a| &a.key == app);
                let last = session.rails.get(app).and_then(|rail| rail.last.as_ref());
                if let (Some(index), Some((_, file))) = (index, last) {
                    self.switch(file.clone(), index, w, cx);
                }
            }
        }
        // Apply saved timestamps after switching so background desks don't
        // become the most recently used connection just by loading last.
        if let Some(name) = session.path.file_name() {
            let path = session
                .path
                .with_file_name(format!("navigation-{}", name.to_string_lossy()));
            if let Err(e) = self.navigator.bind(path) {
                self.status = e.to_string();
            }
        }
        self.tabs.restore(session);
        self.reload_agent_choices();
    }

    pub(super) fn legacy_development(&self) -> bool {
        !self.tabs.dialogue_commands
            && self.development().is_some_and(|roots| !roots.is_empty())
            && self.chat_permission().is_some_and(|p| p.commands())
    }
    pub fn development(&self) -> Option<&Vec<String>> {
        if !self.tab_app().is_empty() {
            return None;
        }
        self.threads
            .iter()
            .find(|t| t.key == self.file)?
            .development
            .as_ref()
    }
    pub fn research_thread(&self) -> bool {
        is_dialogue(&self.file) && self.apps[self.active].key == "research"
    }
    pub fn open_dialogue(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.tabs.initialized || w.has_marked_text(cx) {
            return;
        }
        self.office.leave_rail();
        // A closed final conversation must only be restored from the archive.
        let open = self
            .threads
            .iter()
            .filter(|t| t.app().is_empty() && !self.tabs.closed("", &t.key));
        if let Some(t) = open
            .clone()
            .find(|t| t.key == self.last_thread)
            .or_else(|| open.into_iter().next())
        {
            self.switch(t.key.clone(), 0, w, cx)
        } else if self.can_leave_tab(cx) {
            self.schedule(sync::Operation::CreateThread, cx)
        }
    }
    pub fn tab_app(&self) -> &str {
        if is_dialogue(&self.file) && !self.research_thread() {
            ""
        } else {
            &self.apps[self.active].key
        }
    }
    // Within one app a tab is identified by server and document, never title.
    pub(super) fn entries(&self, global: bool, history: bool, cx: &Cx) -> Vec<TabEntry> {
        let mut rows = Vec::new();
        // A pinned front desk can be selected from another connection while a
        // manuscript is still open behind it. Always list the requested rail.
        let app = if global { "" } else { self.tab_app() };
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
                for key in desk.tabs.archived(app) {
                    let thread = desk.threads.iter().find(|t| t.key == *key);
                    let text = if is_dialogue(key) {
                        title(thread.map_or("", |t| t.title.as_str()))
                    } else {
                        key.clone()
                    };
                    rows.push(TabEntry::new(server, key, text, thread));
                }
            } else {
                if global || app == "research" {
                    for t in &desk.threads {
                        if t.app() == app
                            && (!desk.tabs.closed(app, &t.key) || (t.closed_at != 0 && !t.archived))
                        {
                            rows.push(TabEntry::new(server, &t.key, title(&t.title), Some(t)));
                        }
                    }
                }
                if global {
                    continue;
                }
                rows.extend(
                    desk.tabs
                        .open(app)
                        .iter()
                        .map(|key| TabEntry::new(server, key, key.clone(), None)),
                );
            }
        }
        TabEntry::order(&mut rows, history);
        rows
    }
    pub(super) fn edge_tab(&self, app: &str, first: bool) -> Option<&String> {
        if app.is_empty() {
            let mut open = self
                .threads
                .iter()
                .filter(|t| t.app().is_empty())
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
        if global && self.busy() {
            self.status = tr!("v3-busy").into();
            cx.notify();
            return;
        }
        if self.parked_edit(key, cx) {
            self.status = tr!("rail-unsaved", file = fuzukue_v3::leaf(key).to_owned());
            cx.notify();
            return;
        }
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
                        .filter(|t| t.app() == app)
                        .map(|t| &t.key)
                        .filter(|k| !self.tabs.closed(app, k))
                        .map(String::as_str),
                    key,
                )
            } else {
                neighbor(self.tabs.open(app).iter().map(String::as_str), key)
            };
            if global && next.is_none() {
                if !app.is_empty() {
                    self.switch(String::new(), self.active, w, cx);
                } else {
                    self.select_app(self.last_app, w, cx);
                }
            } else {
                self.switch(next.unwrap_or_default(), self.active, w, cx);
            }
            if key == self.file {
                return;
            }
        }
        self.forget_tab(app, key);
        self.tabs.close(app, key);
        if global && self.tabs.thread_settings {
            // A row on another connection can be closed without switching desks.
            let policy = if !self.tabs.thread_archive {
                view::AutoArchive::Immediate
            } else if self.foreground {
                self.editor_options.auto_archive
            } else {
                view::EditorOptions::load(&self.config.profile).auto_archive
            };
            let op = match policy {
                view::AutoArchive::Immediate => sync::Operation::Archive(key.to_owned(), true),
                view::AutoArchive::FiveMinutes => {
                    sync::Operation::CloseThread(key.to_owned(), Some(5))
                }
                view::AutoArchive::ThirtyMinutes => {
                    sync::Operation::CloseThread(key.to_owned(), Some(30))
                }
                view::AutoArchive::Off => sync::Operation::CloseThread(key.to_owned(), None),
            };
            self.schedule(op, cx);
        }
        self.tab_closed(app.to_owned(), key.to_owned(), current, w, cx);
        if key == self.last_thread {
            self.last_thread = self
                .threads
                .iter()
                .find(|t| t.app().is_empty() && !self.tabs.closed("", &t.key))
                .map(|t| t.key.clone())
                .unwrap_or_default();
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn active_across_servers_then_latest_completion_without_moving_history() {
        let mut rows = [0, 100, 200, 20, 0, 300]
            .into_iter()
            .enumerate()
            .map(|(server, time)| {
                let mut row = TabEntry::new(server, DIALOGUE, "same title".into(), None);
                row.completed_at = time;
                row.running = matches!(server, 1 | 3);
                row.closed_at = server as u64;
                if server == 5 {
                    row.archive_at = Some(1)
                }
                row
            })
            .collect::<Vec<_>>();
        let ids = |rows: &[TabEntry]| rows.iter().map(|r| r.server).collect::<Vec<_>>();
        TabEntry::order(&mut rows, false);
        assert_eq!(ids(&rows), [1, 3, 2, 0, 4, 5]);
        rows[1].running = false;
        rows[1].completed_at = 400;
        TabEntry::order(&mut rows, false);
        assert_eq!(ids(&rows), [1, 3, 2, 0, 4, 5]);
        rows[2].running = true;
        TabEntry::order(&mut rows, false);
        assert_eq!(ids(&rows), [2, 1, 3, 0, 4, 5]);
        TabEntry::order(&mut rows, true);
        assert_eq!(ids(&rows), [5, 4, 3, 2, 1, 0]);
    }

    #[test]
    fn pinning_an_office_survives_restart_without_creating_or_archiving_a_thread() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let path = profile.path().join("tabs.json");
        std::fs::write(&path, br#"{"active":null,"rails":{}}"#)?;
        let mut tabs = Tabs::default();
        tabs.restore(Session::read(path.clone())?);
        assert!(!tabs.office_pinned);
        tabs.pin_office(true);
        tabs.pin_office(true);
        let mut restored = Tabs::default();
        restored.restore(Session::read(path.clone())?);
        assert!(restored.office_pinned);
        assert!(restored.open("").is_empty() && restored.archived("").is_empty());
        let mut other = Tabs::default();
        other.restore(Session::read(profile.path().join("other.json"))?);
        assert!(!other.office_pinned);
        restored.pin_office(false);
        restored.restore(Session::read(path)?);
        assert!(!restored.office_pinned && restored.rails.is_empty());
        Ok(())
    }

    #[test]
    fn pinning_an_office_and_saving_manuscripts_in_other_windows_are_independent() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let path = profile.path().join("tabs.json");
        let open_window = || -> Result<Tabs> {
            let mut tabs = Tabs::default();
            tabs.restore(Session::read(path.clone())?);
            Ok(tabs)
        };

        let mut first = open_window()?;
        let mut second = open_window()?;
        first.pin_office(true);
        second.activate("writing", "a.yu");
        let mut third = open_window()?;
        assert!(third.office_pinned);
        first.pin_office(false);
        assert_eq!(open_window()?.open("writing"), &["a.yu"]);
        third.activate("writing", "b.yu");
        let restored = open_window()?;
        assert!(!restored.office_pinned);
        assert_eq!(restored.open("writing"), &["a.yu", "b.yu"]);
        Ok(())
    }

    #[test]
    fn agent_choices_follow_the_local_server_and_thread_and_reset_individually() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let path = profile.path().join("first.json");
        let read = |path| -> Result<Tabs> {
            let mut tabs = Tabs::default();
            tabs.restore(Session::read(path)?);
            tabs.reload_agents(true)?;
            Ok(tabs)
        };
        let mut tabs = read(path.clone())?;
        let mut other_window = read(path.clone())?;
        let team = fuzukue_v3::AgentRun {
            front: "claude:opus".into(),
            front_effort: "low".into(),
            guidance: "State assumptions first.\nCheck related tests.".into(),
            model: "claude:sonnet".into(),
            workers: 3,
            candidates: vec!["openrouter:provider/model".into()],
            effort: "high".into(),
            reviewer: "claude:haiku".into(),
            verify: true,
            economy: true,
            ..Default::default()
        };
        let other = ":dialogue:0123456789abcdef0123456789abcdef";
        tabs.save_agents(true, Some(DIALOGUE), Some(team.clone()))?;
        other_window.save_agents(true, Some(other), Some(team.clone()))?;
        assert!(read(profile.path().join("second.json"))?
            .agent_choices
            .is_empty());
        let restored = read(path.clone())?;
        assert_eq!(restored.agent_choices[DIALOGUE], team);
        assert_eq!(restored.agent_choices[other], team);
        tabs.reload_agents(true)?;
        tabs.save_agents(true, Some(other), None)?;
        assert!(!read(path.clone())?.agent_choices.contains_key(other));
        assert_eq!(read(path)?.agent_choices[DIALOGUE], team);
        Ok(())
    }

    #[test]
    fn reservation_grants_are_rejected_in_saved_roles() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let path = profile.path().join("chat.json");
        let mut tabs = Tabs::default();
        tabs.restore(Session::read(path.clone())?);
        let grant = fuzukue_v3::AgentRun {
            workers: 1,
            autonomous: true,
            cooperate: true,
            ..Default::default()
        };
        assert!(tabs.save_agents(true, None, Some(grant.clone())).is_err());
        assert!(tabs
            .save_agents(true, Some(DIALOGUE), Some(grant.clone()))
            .is_err());
        Tabs::write_settings(&Tabs::default_path(&path, true), &Some(grant))?;
        assert!(tabs.reload_agents(true).is_err());
        assert!(tabs.agent_choice(DIALOGUE).is_none());
        Ok(())
    }

    #[test]
    fn default_roles_apply_to_unpinned_chats_and_keep_remote_servers_separate() -> Result<()> {
        use fuzukue_v3::AgentRun;
        let profile = tempfile::tempdir()?;
        let open = |name: &str, local| -> Result<Tabs> {
            let mut tabs = Tabs::default();
            tabs.restore(Session::read(profile.path().join(name))?);
            tabs.reload_agents(local)?;
            Ok(tabs)
        };
        let team = AgentRun {
            front: "claude:sonnet".into(),
            guidance: "Explain the tests, include nearby problems".into(),
            model: "codex-worker".into(),
            effort: "high".into(),
            workers: 2,
            candidates: vec!["claude:haiku".into()],
            ..Default::default()
        };
        let other = ":dialogue:0123456789abcdef0123456789abcdef";
        let standard = AgentRun::default();
        let mut local = open("local.json", true)?;
        local.save_agents(true, None, Some(team.clone()))?;
        local.save_agents(true, Some(DIALOGUE), Some(standard.clone()))?;
        let mut local = open("local.json", true)?;
        assert_eq!(local.agent_choice(DIALOGUE), Some(&standard));
        assert_eq!(local.agent_choice(other), Some(&team));
        assert_eq!(
            open("local-two.json", true)?.agent_choice(DIALOGUE),
            Some(&team)
        );
        let mut remote = open("server.json", false)?;
        assert!(remote.agent_choice(DIALOGUE).is_none());
        let chat = AgentRun {
            model: "openrouter:org/model".into(),
            ..Default::default()
        };
        remote.save_agents(false, None, Some(chat.clone()))?;
        assert_eq!(open("server.json", false)?.agent_choice(other), Some(&chat));
        assert!(open("different.json", false)?.agent_choice(other).is_none());
        let mut other_window = open("local.json", true)?;
        local.save_agents(true, None, Some(chat.clone()))?;
        assert!(other_window.save_agents(true, None, None).is_err());
        assert_eq!(other_window.agent_choice(DIALOGUE), Some(&standard));
        assert_eq!(other_window.agent_choice(other), Some(&chat));
        local.save_agents(true, Some(DIALOGUE), None)?;
        assert_eq!(
            open("local.json", true)?.agent_choice(DIALOGUE),
            Some(&chat)
        );
        local.save_agents(true, None, None)?;
        assert!(open("local.json", true)?.agent_choice(other).is_none());
        assert_eq!(open("server.json", false)?.agent_choice(other), Some(&chat));
        Ok(())
    }

    #[test]
    fn broken_thread_overrides_cannot_load_or_overwrite_a_new_provider() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let mut tabs = Tabs::default();
        let path = profile.path().join("test.json");
        tabs.restore(Session::read(path.clone())?);
        let team = fuzukue_v3::AgentRun {
            model: "claude:sonnet".into(),
            ..Default::default()
        };
        tabs.save_agents(true, None, Some(team))?;
        tabs.save_agents(true, Some(DIALOGUE), Some(Default::default()))?;
        let broken = path.with_extension("agents.json");
        std::fs::write(&broken, b"{")?;
        assert!(tabs.reload_agents(true).is_err());
        assert_eq!(tabs.agent_choice(DIALOGUE), Some(&Default::default()));
        assert!(tabs.save_agents(true, Some(DIALOGUE), None).is_err());
        assert_eq!(std::fs::read(broken)?, b"{");
        Ok(())
    }

    #[test]
    fn restart_preserves_document_order_selection_and_server_boundaries() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let path = profile.path().join("first.json");
        let mut tabs = Tabs::default();
        tabs.restore(Session::read(path.clone())?);
        let draft = ":draft/無題 1.yu";
        tabs.activate("studio", "one.yu");
        tabs.activate("studio", draft);
        tabs.activate("studio", "one.yu");
        tabs.activate("reading", "one.yu");
        tabs.activate("reading", "other/sub/two.yu");
        tabs.close("reading", "one.yu");
        tabs.activate("book", draft);
        tabs.rename(draft, "named.yu");
        tabs.activate("book", "named.yu");
        tabs.activate("book", "deleted.yu");
        let mut saved = Session::read(path)?;
        saved.retain_available(
            &["one.yu", "other/sub/two.yu", "named.yu"]
                .map(String::from)
                .into(),
        );
        let mut reopened = Tabs::default();
        reopened.restore(saved);
        assert_eq!(reopened.active.as_deref(), Some("book"));
        assert_eq!(reopened.open("studio"), ["one.yu", "named.yu"]);
        assert_eq!(reopened.last("studio"), tabs.last("studio"));
        assert_eq!(reopened.open("reading"), ["other/sub/two.yu"]);
        assert_eq!(reopened.last("book").unwrap().1, "named.yu");
        reopened.refresh("studio", "launch.yu", vec![], Default::default());
        assert_eq!(reopened.last("studio").unwrap().1, "launch.yu");
        assert_eq!(reopened.open("studio"), ["one.yu", "named.yu", "launch.yu"]);
        assert!(Session::read(profile.path().join("second.json"))?
            .rails
            .is_empty());
        Ok(())
    }

    #[test]
    fn restart_after_closing_last_tab_keeps_it_closed() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let path = profile.path().join("tabs.json");
        let mut tabs = Tabs::default();
        tabs.restore(Session::read(path.clone())?);
        tabs.activate("studio", "one.yu");
        tabs.activate("studio", "");
        tabs.close("studio", "one.yu");
        let saved = Session::read(path)?;
        assert!(saved.rails.is_empty());
        assert!(saved.active.is_none());
        Ok(())
    }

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
