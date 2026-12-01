use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    time::{Duration, SystemTime},
};

use fuzukue_proto::{
    ServerEvent, SourceCardsIssue, SourceCardsIssueKind as Issue, SourceCardsList, SourceCardsPage,
    SourceCardsPreviewRequest, SourceCardsSummary,
};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc::{UnboundedSender, WeakUnboundedSender};

use crate::Workspace;

mod drafts;
mod manuscript_macros;
mod numbers;
mod resources;
mod snapshot;
mod tojihimo_state;
use snapshot::Snapshot;

pub(crate) const PAGE_ROWS: usize = 128;
use tojihimo_state::{Failure, Scan};

type Reply = UnboundedSender<ServerEvent>;

#[derive(Default)]
pub(crate) struct Jobs(
    Mutex<HashMap<PathBuf, Manuscript>>,
    Mutex<HashMap<PathBuf, Manuscript>>,
);

struct Manuscript {
    build_bbl: Option<PathBuf>,
    running: bool,
    speculative: bool,
    saves: HashSet<PathBuf>,
    macro_candidates: HashSet<PathBuf>,
    watched_dirs: HashSet<PathBuf>,
    owned_writes: HashMap<PathBuf, (SystemTime, u64)>,
    watcher: Option<RecommendedWatcher>,
    sources: HashSet<PathBuf>,
    snapshot: Option<Arc<Snapshot>>,
    has_pair: bool,
    issue: Option<SourceCardsIssue>,
    publish_changes: Option<Arc<dyn Fn(&HashSet<PathBuf>) + Send + Sync>>,
    subscribers: Vec<Subscriber>,
}

struct Subscriber {
    reply: WeakUnboundedSender<ServerEvent>,
    root: String,
    requests: Vec<OpenRequest>,
}

#[derive(Clone)]
struct OpenRequest {
    id: u64,
    preview: Option<SourceCardsPreviewRequest>,
    started: std::time::Instant,
}

const RECENT_MANUSCRIPT: &str = "recent-source-cards.json";
const RECENT_LIMIT: u64 = 4096;

impl Workspace {
    fn recent_manuscript(state_dir: &Path) -> Option<(String, PathBuf)> {
        let path = state_dir.join(RECENT_MANUSCRIPT);
        if !std::fs::symlink_metadata(&path).ok()?.is_file() {
            return None;
        }
        let file = std::fs::File::open(path).ok()?;
        let mut bytes = Vec::new();
        file.take(RECENT_LIMIT + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > RECENT_LIMIT {
            return None;
        }
        serde_json::from_slice(&bytes).ok()
    }

    fn remember_manuscript(&self, name: &str, pdf: &Path) {
        if Self::recent_manuscript(&self.state_dir).is_some_and(|(old, build)| old == name && build == pdf) {
            return;
        }
        if let Ok(bytes) = serde_json::to_vec(&(name, pdf)) {
            if bytes.len() as u64 <= RECENT_LIMIT {
                let _ = crate::references::write_atomic(&self.state_dir, RECENT_MANUSCRIPT, &bytes);
            }
        }
    }

    fn source_card_changes(&self) -> Arc<dyn Fn(&HashSet<PathBuf>) + Send + Sync> {
        let project = self.project_dir.canonicalize().ok();
        let hub = self.hub.clone();
        Arc::new(move |paths| {
            let Some(project) = &project else { return };
            for path in paths {
                if let Ok(path) = path.strip_prefix(project) {
                    if !protected_path(path) {
                        hub.publish_snapshot(ServerEvent::FileChanged { path: wire_path(path) });
                    }
                }
            }
        })
    }

    pub(crate) async fn open_source_cards(
        self: &Arc<Self>, request: u64, path: String, selected: Option<String>,
        preview: Option<SourceCardsPreviewRequest>, reply: Reply,
    ) {
        let open = OpenRequest { id: request, preview, started: std::time::Instant::now() };
        if selected.as_deref().is_none_or(|selected| selected == path) {
            let opened = crate::safe_join(&self.project_dir, &path).ok()
                .and_then(|root| self.source_cards.reopen(&root, &path, &open, &reply));
            if let Some(bbl) = opened {
                if let Ok(relative) = bbl.strip_prefix(&self.project_dir) {
                    self.remember_manuscript(&path, &relative.with_extension("pdf"));
                }
                return;
            }
        }
        let documents = match self.tex_documents(path, selected).await {
            Ok(documents) => documents,
            Err(error) => {
                tracing::debug!(%error, "source cards root resolution");
                return open_error(request, &reply, Issue::Resolve, Vec::new());
            }
        };
        let [document] = documents.as_slice() else {
            let candidates: Vec<_> = documents.iter().map(|doc| wire_path(&doc.root)).collect();
            let issue = if candidates.is_empty() { Issue::NoRoot } else { Issue::SelectRoot };
            return open_error(request, &reply, issue, candidates);
        };
        let name = wire_path(&document.root);
        match crate::safe_join(&self.project_dir, &name) {
            Ok(root) => {
                let build_bbl = self.project_dir.join(&document.pdf).with_extension("bbl");
                self.remember_manuscript(&name, &document.pdf);
                self.source_cards.open_with(root, name, open, &reply, Some(build_bbl), Some(self.source_card_changes()));
            }
            Err(error) => {
                tracing::debug!(%error, "source cards manuscript path");
                open_error(request, &reply, Issue::Resolve, Vec::new());
            }
        }
    }
}

pub(crate) fn issue(kind: Issue) -> SourceCardsIssue {
    SourceCardsIssue { kind, message: String::new(), diagnostics: Vec::new() }
}

fn open_error(request: u64, reply: &Reply, kind: Issue, candidates: Vec<String>) {
    let _ = reply.send(ServerEvent::SourceCards {
        request: Some(request), root: None, candidates, summary: None, page: None,
        issue: Some(issue(kind)),
    });
}

fn wire_path(path: &Path) -> String {
    path.iter().map(|part| part.to_string_lossy()).collect::<Vec<_>>().join("/")
}

fn protected_path(path: &Path) -> bool {
    path.iter().any(|part| [".git", ".fuzukue", ".tojihimo", "threads", ".local"].iter()
        .any(|reserved| part == *reserved))
        || fuzukue_proto::is_thread_save_artifact(path)
}

fn dependency_candidate(repository: &Path, requested: &Path) -> Option<PathBuf> {
    let allowed = |path: &Path| {
        path.strip_prefix(repository).is_ok_and(|relative| !protected_path(relative))
    };
    let mut lexical = PathBuf::new();
    for part in requested.components() {
        if part == Component::ParentDir {
            lexical.pop();
        } else {
            lexical.push(part.as_os_str());
        }
    }
    if !allowed(&lexical) {
        return None;
    }
    let parent = requested.parent()?;
    if let Ok(directory) = parent.canonicalize() {
        let candidate = directory.join(requested.file_name()?);
        return allowed(&candidate).then_some(candidate);
    }

    // Register missing dependencies against the nearest existing directory.
    let ancestor = lexical.parent()?.ancestors().find_map(|path| path.canonicalize().ok())?;
    allowed(&ancestor).then_some(lexical)
}

impl Jobs {
    pub(crate) fn prewarm_recent(self: &Arc<Self>, project_dir: &Path, state_dir: &Path) {
        let Some((name, pdf)) = Workspace::recent_manuscript(state_dir) else { return };
        if !pdf.components().all(|component| matches!(component, Component::Normal(_))) {
            return;
        }
        let Ok(root) = crate::safe_join(project_dir, &name) else { return };
        self.prewarm(root, project_dir.join(pdf).with_extension("bbl"));
    }

    #[cfg(test)]
    fn open(
        self: &Arc<Self>, root: PathBuf, name: String, request: u64, reply: &Reply,
        build_bbl: Option<PathBuf>,
    ) {
        self.open_with(root, name, OpenRequest { id: request, preview: None, started: std::time::Instant::now() }, reply, build_bbl, None);
    }

    fn reopen(
        self: &Arc<Self>, root: &Path, name: &str, request: &OpenRequest, reply: &Reply,
    ) -> Option<PathBuf> {
        let started = std::time::Instant::now();
        let mut manuscripts = self.0.lock().unwrap();
        crate::workspace_switch::phase("source_cards_jobs_lock", started);
        let job = manuscripts.get_mut(root).filter(|job| {
            job.subscribers.iter().any(|subscriber| subscriber.root == name)
        })?;
        let bbl = job.build_bbl.clone()?;
        self.subscribe(root, job, name.to_owned(), request.clone(), reply);
        Some(bbl)
    }

    fn open_with(
        self: &Arc<Self>, root: PathBuf, name: String, request: OpenRequest, reply: &Reply,
        build_bbl: Option<PathBuf>,
        publish_changes: Option<Arc<dyn Fn(&HashSet<PathBuf>) + Send + Sync>>,
    ) {
        let mut manuscripts = self.0.lock().unwrap();
        let job = manuscripts.entry(root.clone()).or_insert_with(|| {
            self.manuscript(&root, build_bbl.clone(), None)
        });
        if job.publish_changes.is_none() {
            job.publish_changes = publish_changes;
        }
        if job.build_bbl != build_bbl {
            job.build_bbl = build_bbl;
            if !job.running {
                job.running = true;
                self.start(root.clone());
            }
        }
        self.subscribe(&root, job, name, request, reply);
    }

    fn manuscript(
        self: &Arc<Self>, root: &Path, build_bbl: Option<PathBuf>,
        promoted: Option<Arc<AtomicBool>>,
    ) -> Manuscript {
        let mut job = Manuscript {
            build_bbl,
            running: false,
            speculative: false,
            saves: HashSet::new(),
            macro_candidates: HashSet::new(),
            watched_dirs: HashSet::new(),
            owned_writes: HashMap::new(),
            watcher: self.dependency_watcher(root, promoted),
            sources: HashSet::from([root.to_owned()]),
            snapshot: None,
            has_pair: false,
            issue: None,
            publish_changes: None,
            subscribers: Vec::new(),
        };
        job.watch_path(root);
        job
    }

    fn prewarm(self: &Arc<Self>, root: PathBuf, build_bbl: PathBuf) {
        self.prewarm_with(root, build_bbl, |jobs, root| jobs.pass(root, true));
    }

    fn prewarm_with(
        self: &Arc<Self>, root: PathBuf, build_bbl: PathBuf, scan: impl FnOnce(&Self, &Path) -> bool,
    ) {
        let started = std::time::Instant::now();
        if self.0.lock().unwrap().contains_key(&root) {
            return;
        }
        let promoted = Arc::new(AtomicBool::new(false));
        {
            let mut warming = self.1.lock().unwrap();
            let std::collections::hash_map::Entry::Vacant(entry) = warming.entry(root.clone())
                else { return };
            let mut job = self.manuscript(&root, Some(build_bbl), Some(promoted.clone()));
            if job.watcher.is_none() {
                return;
            }
            job.speculative = true;
            job.running = true;
            entry.insert(job);
        }
        let retry = scan(self, &root);
        let mut warming = self.1.lock().unwrap();
        let job = warming.remove(&root).unwrap();
        let mut cached = false;
        if !retry && job.snapshot.is_some() && job.saves.is_empty() {
            // Keep the watch active across publication. An open that raced the scan owns the live job.
            if let Ok(mut manuscripts) = self.0.try_lock() {
                if let std::collections::hash_map::Entry::Vacant(entry) = manuscripts.entry(root) {
                    entry.insert(job);
                    promoted.store(true, Ordering::Release);
                    cached = true;
                }
            }
        }
        tracing::info!(target: "workspace_switch", phase = "source_cards_prewarm", cached,
            elapsed_us = started.elapsed().as_micros() as u64);
    }

    fn subscribe(
        self: &Arc<Self>, root: &Path, job: &mut Manuscript, name: String, request: OpenRequest, reply: &Reply,
    ) {
        job.speculative = false;
        job.subscribers.retain(|subscriber| subscriber.reply.strong_count() > 0);
        match job.subscribers.iter_mut().find(|subscriber| subscriber.matches(&name, reply)) {
            Some(subscriber) => subscriber.requests.push(request),
            None => job.subscribers.push(Subscriber {
                reply: reply.downgrade(), root: name, requests: vec![request],
            }),
        }
        if !job.running {
            if job.snapshot.is_some() && job.issue.is_none() && job.saves.is_empty() {
                job.notify(false, None);
            } else {
                job.running = true;
                self.start(root.to_owned());
            }
        }
    }

    pub(crate) async fn read(
        &self, request: u64, root: String, generation: u64, list: SourceCardsList,
        offset: usize, limit: usize, reply: &Reply,
    ) {
        let snapshot = self.0.lock().unwrap().values()
            .find(|job| job.subscribers.iter().any(|subscriber| subscriber.matches(&root, reply)))
            .and_then(|job| job.snapshot.clone());
        let (page, kind) = match &snapshot {
            None => (None, Some(Issue::NotOpen)),
            Some(snapshot) if snapshot.summary.generation != generation => (None, Some(Issue::Stale)),
            Some(snapshot) => {
                let snapshot = snapshot.clone();
                match tokio::task::spawn_blocking(move || snapshot.page(list, offset, limit)).await {
                    Ok(Ok(page)) => (Some(Arc::new(page)), None),
                    Ok(Err(kind)) => (None, Some(kind)),
                    Err(error) => {
                        tracing::warn!(%error, "source cards page");
                        (None, Some(Issue::Scan))
                    }
                }
            }
        };
        let _ = reply.send(ServerEvent::SourceCards {
            request: Some(request), root: Some(root), candidates: Vec::new(),
            summary: snapshot.map(|snapshot| SourceCardsSummary {
                math_macros: None,
                resources: None,
                ..snapshot.summary.clone()
            }),
            page, issue: kind.map(issue),
        });
    }

    pub(crate) fn saved(self: &Arc<Self>, path: &Path) {
        for (root, job) in self.0.lock().unwrap().iter_mut() {
            // The scan can discover a new input before it becomes a known dependency.
            if job.running {
                job.saves.insert(path.to_owned());
            } else if job.sources.contains(path) || job.macro_candidates.contains(path) {
                job.saves.insert(path.to_owned());
                if !job.speculative {
                    job.running = true;
                    self.start(root.clone());
                }
            }
        }
    }

    fn dependency_watcher(
        self: &Arc<Self>, root: &Path, promoted: Option<Arc<AtomicBool>>,
    ) -> Option<RecommendedWatcher> {
        let jobs = Arc::downgrade(self);
        let root = root.to_owned();
        let runtime = tokio::runtime::Handle::current();
        notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let Ok(event) = event else { return };
            if !matches!(event.kind, notify::EventKind::Create(_) | notify::EventKind::Modify(_)
                | notify::EventKind::Remove(_))
            {
                return;
            }
            let Some(jobs) = jobs.upgrade() else { return };
            let root = root.clone();
            let promoted = promoted.clone();
            runtime.spawn(async move {
                if let Some(promoted) = promoted {
                    if !promoted.load(Ordering::Acquire) {
                        let mut warming = jobs.1.lock().unwrap();
                        if !promoted.load(Ordering::Acquire) {
                            if let Some(job) = warming.get_mut(&root) {
                                job.record_change(event);
                            }
                            return;
                        }
                    }
                }
                let mut manuscripts = jobs.0.lock().unwrap();
                let Some(job) = manuscripts.get_mut(&root) else { return };
                if job.record_change(event) && !job.running && !job.speculative {
                    job.running = true;
                    jobs.start(root);
                }
            });
        }).map_err(|error| tracing::warn!(%error, "source cards dependency watcher")).ok()
    }

    fn start(self: &Arc<Self>, root: PathBuf) {
        let jobs = self.clone();
        tokio::spawn(async move {
            loop {
                // Fold a burst into one pass. Only saves during the pass need another one.
                tokio::time::sleep(Duration::from_millis(40)).await;
                let path = root.clone();
                let running = jobs.clone();
                match tokio::task::spawn_blocking(move || running.pass(&path, false)).await {
                    Ok(true) => continue,
                    Ok(false) => break,
                    Err(error) => {
                        tracing::warn!(path = %root.display(), %error, "source cards refresh task");
                        let mut manuscripts = jobs.0.lock().unwrap();
                        let job = manuscripts.get_mut(&root).unwrap();
                        job.running = false;
                        job.notify(false, Some(issue(Issue::Scan)));
                        break;
                    }
                }
            }
        });
    }

    // Returns true when a save superseded this pass.
    fn pass(&self, root: &Path, speculative: bool) -> bool {
        let jobs = if speculative { &self.1 } else { &self.0 };
        let (has_pair, previous, build_bbl, changed, publish) = {
            let mut manuscripts = jobs.lock().unwrap();
            let job = manuscripts.get_mut(root).unwrap();
            let publish = (!job.speculative).then(|| job.publish_changes.clone()).flatten();
            (job.has_pair, job.snapshot.clone(), job.build_bbl.clone(),
                std::mem::take(&mut job.saves), publish)
        };
        if let Some(publish) = publish {
            publish(&changed);
        }
        let started = std::time::Instant::now();
        let result = tojihimo_state::refresh(
            root,
            build_bbl.as_deref(),
            has_pair,
            speculative,
            |path| jobs.lock().unwrap().get_mut(root).unwrap().watch_path(path),
            |sources| {
                let manuscripts = jobs.lock().unwrap();
                let job = &manuscripts[root];
                job.build_bbl != build_bbl || job.superseded(sources)
            },
            |path| {
                if let Some(stamp) = file_stamp(path) {
                    let mut manuscripts = jobs.lock().unwrap();
                    let job = manuscripts.get_mut(root).unwrap();
                    job.owned_writes.insert(path.to_owned(), stamp);
                    job.saves.remove(path);
                }
            },
        );
        tracing::info!(target: "workspace_switch", phase = "source_cards_refresh", cached = previous.is_some(),
            elapsed_us = started.elapsed().as_micros() as u64);
        if speculative && result.is_err() {
            return true;
        }
        let result = match result {
            Ok(None) => return true,
            Ok(Some(Scan { view, sources, macro_paths })) => {
                let started = std::time::Instant::now();
                let snapshot = Snapshot::advance(previous.as_deref(), view);
                tracing::debug!(patch_delta_ms = started.elapsed().as_secs_f64() * 1000.0, "source cards index and delta timings");
                Ok((sources, macro_paths, snapshot))
            }
            Err(error) => Err(error),
        };

        let mut manuscripts = jobs.lock().unwrap();
        let job = manuscripts.get_mut(root).unwrap();
        if job.build_bbl != build_bbl {
            return true;
        }
        let (updated, issue) = match result {
            Ok((mut sources, macro_paths, snapshot)) => {
                let retry = job.superseded(&sources);
                sources.insert(root.to_owned());
                job.sources = sources;
                job.retain_macro_paths(macro_paths);
                job.has_pair = true;
                if retry {
                    return true;
                }
                let updated = snapshot.is_some();
                if let Some(snapshot) = snapshot {
                    job.snapshot = Some(Arc::new(snapshot));
                }
                (updated, None)
            }
            Err(Failure { issue }) => {
                if !job.saves.is_empty() {
                    return true;
                }
                tracing::debug!(path = %root.display(), detail = %issue.message, "source card refresh");
                (false, Some(issue))
            }
        };
        job.running = false;
        job.notify(updated, issue);
        false
    }
}

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let info = std::fs::metadata(path).ok()?;
    Some((info.modified().ok()?, info.len()))
}

impl Subscriber {
    fn matches(&self, root: &str, reply: &Reply) -> bool {
        self.root == root && self.reply.upgrade().is_some_and(|tx| tx.same_channel(reply))
    }
}

impl Manuscript {
    fn record_change(&mut self, event: notify::Event) -> bool {
        if matches!(event.kind, notify::EventKind::Remove(_)
            | notify::EventKind::Modify(notify::event::ModifyKind::Name(_)))
        {
            for path in &event.paths {
                if self.watched_dirs.remove(path) {
                    if let Some(watcher) = &mut self.watcher {
                        let _ = watcher.unwatch(path);
                    }
                }
            }
        }
        let changed: HashSet<_> = event.paths.into_iter()
            .filter(|path| {
                self.macro_candidates.iter().any(|candidate| candidate.starts_with(path))
                    && !self.owned_writes.get(path).is_some_and(|stamp| file_stamp(path) == Some(*stamp))
            })
            .collect();
        let any = !changed.is_empty();
        self.saves.extend(changed);
        any
    }

    fn watch_path(&mut self, path: &Path) {
        self.macro_candidates.insert(path.to_owned());
        let Some(directory) = path.ancestors().skip(1).find(|parent| parent.is_dir()) else { return };
        if let Some(watcher) = &mut self.watcher {
            if !self.watched_dirs.contains(directory) {
                match watcher.watch(directory, RecursiveMode::NonRecursive) {
                    Ok(()) => { self.watched_dirs.insert(directory.to_owned()); }
                    Err(error) => tracing::debug!(%error, "source cards dependency directory"),
                }
            }
        }
    }

    fn retain_macro_paths(&mut self, paths: HashSet<PathBuf>) {
        let directories: HashSet<_> = paths.iter().filter_map(|path| {
            path.ancestors().skip(1).find(|parent| parent.is_dir())
        }).collect();
        if let Some(watcher) = &mut self.watcher {
            self.watched_dirs.retain(|path| {
                if directories.contains(path.as_path()) {
                    return true;
                }
                let _ = watcher.unwatch(path);
                false
            });
        }
        self.macro_candidates = paths;
    }

    fn superseded(&self, sources: &HashSet<PathBuf>) -> bool {
        self.saves.iter().any(|path| self.sources.contains(path) || sources.contains(path)
            || self.macro_candidates.iter().any(|candidate| candidate.starts_with(path)))
    }

    fn notify(&mut self, updated: bool, issue: Option<SourceCardsIssue>) {
        let issue_changed = self.issue != issue;
        self.issue = issue.clone();
        let snapshot = self.snapshot.as_deref();
        let make_page = |list| {
            snapshot.map(|snapshot| snapshot.page(list, 0, PAGE_ROWS).map(Arc::new)).transpose()
        };
        let index = std::cell::OnceCell::new();
        let preview = std::cell::OnceCell::new();
        let delta = std::cell::OnceCell::new();
        let summary = snapshot.map(|snapshot| &snapshot.summary);
        self.subscribers.retain_mut(|subscriber| {
            let Some(reply) = subscriber.reply.upgrade() else { return false };
            let send = |request, unchanged, page: Option<&Result<Option<Arc<SourceCardsPage>>, Issue>>| {
                let summary = summary.cloned().map(|mut summary| {
                    if unchanged {
                        summary.math_macros = None;
                        summary.resources = None;
                    }
                    summary
                });
                let _ = reply.send(ServerEvent::SourceCards {
                    request, root: Some(subscriber.root.clone()), candidates: Vec::new(), summary,
                    page: page.and_then(|page| page.as_ref().ok()).cloned().flatten(),
                    issue: issue.clone().or_else(|| page.and_then(|page| page.as_ref().err()).copied().map(self::issue)),
                });
            };
            if subscriber.requests.is_empty() && (updated || issue_changed) {
                let page = updated.then(|| delta.get_or_init(|| make_page(SourceCardsList::Changes)));
                send(None, false, page);
            }
            for open in subscriber.requests.drain(..) {
                crate::workspace_switch::request("source_cards_open_to_snapshot", open.id, open.started);
                let known = open.preview.as_ref().and_then(|preview| preview.generation);
                let unchanged = known.is_some() && known == summary.map(|summary| summary.generation);
                let page = if issue.is_some() || unchanged {
                    None
                } else if known.is_some() && known == summary.and_then(|summary| summary.delta_from)
                    && !open.preview.as_ref().is_some_and(|preview| preview.include_bodies)
                {
                    Some(delta.get_or_init(|| make_page(SourceCardsList::Changes)))
                } else if let Some(requested) = open.preview.filter(|preview| preview.include_bodies) {
                    let make_preview = || snapshot.map(|snapshot| snapshot.preview(requested.bookmark.as_ref()).map(Arc::new)).transpose();
                    if requested.bookmark.is_some() {
                        send(Some(open.id), unchanged, Some(&make_preview()));
                        continue;
                    }
                    Some(preview.get_or_init(make_preview))
                } else {
                    Some(index.get_or_init(|| make_page(SourceCardsList::Index)))
                };
                send(Some(open.id), unchanged, page);
            }
            true
        });
    }
}

#[cfg(test)]
mod tests;
