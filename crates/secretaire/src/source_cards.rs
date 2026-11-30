use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use fuzukue_proto::{
    ServerEvent, SourceCardsIssue, SourceCardsIssueKind as Issue, SourceCardsList, SourceCardsPage,
};
use tokio::sync::mpsc::{UnboundedSender, WeakUnboundedSender};

use crate::Workspace;

mod drafts;
mod snapshot;
mod tojihimo_state;
use snapshot::{PAGE_ROWS, Snapshot};
use tojihimo_state::{Failure, Scan};

type Reply = UnboundedSender<ServerEvent>;

#[derive(Default)]
pub(crate) struct Jobs(Mutex<HashMap<PathBuf, Manuscript>>);

struct Manuscript {
    running: bool,
    saves: HashSet<PathBuf>,
    sources: HashSet<PathBuf>,
    snapshot: Option<Arc<Snapshot>>,
    has_pair: bool,
    had_issue: bool,
    subscribers: Vec<Subscriber>,
}

struct Subscriber {
    reply: WeakUnboundedSender<ServerEvent>,
    root: String,
    requests: Vec<u64>,
}

impl Workspace {
    pub(crate) async fn open_source_cards(
        self: &Arc<Self>, request: u64, path: String, selected: Option<String>, reply: Reply,
    ) {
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
            Ok(root) => self.source_cards.open(root, name, request, &reply),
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

impl Jobs {
    fn open(self: &Arc<Self>, root: PathBuf, name: String, request: u64, reply: &Reply) {
        let mut manuscripts = self.0.lock().unwrap();
        let job = manuscripts.entry(root.clone()).or_insert_with(|| Manuscript {
            running: false,
            saves: HashSet::new(),
            sources: HashSet::from([root.clone()]),
            snapshot: None,
            has_pair: false,
            had_issue: false,
            subscribers: Vec::new(),
        });
        job.subscribers.retain(|subscriber| subscriber.reply.strong_count() > 0);
        match job.subscribers.iter_mut().find(|subscriber| subscriber.matches(&name, reply)) {
            Some(subscriber) => subscriber.requests.push(request),
            None => job.subscribers.push(Subscriber {
                reply: reply.downgrade(), root: name, requests: vec![request],
            }),
        }
        if !job.running {
            job.running = true;
            self.start(root);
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
            summary: snapshot.map(|snapshot| snapshot.summary.clone()), page, issue: kind.map(issue),
        });
    }

    pub(crate) fn saved(self: &Arc<Self>, path: &Path) {
        for (root, job) in self.0.lock().unwrap().iter_mut() {
            // The scan can discover a new input before it becomes a known dependency.
            if job.running {
                if root.parent().is_some_and(|parent| path.starts_with(parent)) {
                    job.saves.insert(path.to_owned());
                }
            } else if job.sources.contains(path) {
                job.running = true;
                self.start(root.clone());
            }
        }
    }

    fn start(self: &Arc<Self>, root: PathBuf) {
        let jobs = self.clone();
        tokio::spawn(async move {
            loop {
                // Fold a burst into one pass. Only saves during the pass need another one.
                tokio::time::sleep(Duration::from_millis(40)).await;
                let path = root.clone();
                let running = jobs.clone();
                match tokio::task::spawn_blocking(move || running.pass(&path)).await {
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
    fn pass(&self, root: &Path) -> bool {
        let (has_pair, previous) = {
            let mut manuscripts = self.0.lock().unwrap();
            let job = manuscripts.get_mut(root).unwrap();
            job.saves.clear();
            (job.has_pair, job.snapshot.clone())
        };
        let result = tojihimo_state::refresh(root, has_pair, |sources| {
            self.0.lock().unwrap()[root].superseded(sources)
        });
        let result = match result {
            Ok(None) => return true,
            Ok(Some(Scan { view, sources })) => {
                let started = std::time::Instant::now();
                let snapshot = Snapshot::advance(previous.as_deref(), view);
                tracing::debug!(patch_delta_ms = started.elapsed().as_secs_f64() * 1000.0, "source cards index and delta timings");
                Ok((sources, snapshot))
            }
            Err(error) => Err(error),
        };

        let mut manuscripts = self.0.lock().unwrap();
        let job = manuscripts.get_mut(root).unwrap();
        let (updated, issue) = match result {
            Ok((mut sources, snapshot)) => {
                let retry = job.superseded(&sources);
                sources.insert(root.to_owned());
                job.sources = sources;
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

impl Subscriber {
    fn matches(&self, root: &str, reply: &Reply) -> bool {
        self.root == root && self.reply.upgrade().is_some_and(|tx| tx.same_channel(reply))
    }
}

impl Manuscript {
    fn superseded(&self, sources: &HashSet<PathBuf>) -> bool {
        self.saves.iter().any(|path| self.sources.contains(path) || sources.contains(path))
    }

    fn notify(&mut self, updated: bool, issue: Option<SourceCardsIssue>) {
        let issue_cleared = self.had_issue && issue.is_none();
        self.had_issue = issue.is_some();
        let make_page = |list| {
            self.snapshot.as_ref().map(|snapshot| snapshot.page(list, 0, PAGE_ROWS).map(Arc::new)).transpose()
        };
        let needs_index = self.subscribers.iter().any(|subscriber| !subscriber.requests.is_empty());
        let index = needs_index.then(|| make_page(SourceCardsList::Index));
        let needs_delta = updated && self.subscribers.iter().any(|subscriber| subscriber.requests.is_empty());
        let delta = needs_delta.then(|| make_page(SourceCardsList::Changes));
        let summary = self.snapshot.as_ref().map(|snapshot| snapshot.summary.clone());
        self.subscribers.retain_mut(|subscriber| {
            let Some(reply) = subscriber.reply.upgrade() else { return false };
            let send = |request, page: Option<&Result<Option<Arc<SourceCardsPage>>, Issue>>| {
                let _ = reply.send(ServerEvent::SourceCards {
                    request, root: Some(subscriber.root.clone()), candidates: Vec::new(), summary: summary.clone(),
                    page: page.and_then(|page| page.as_ref().ok()).cloned().flatten(),
                    issue: issue.clone().or_else(|| page.and_then(|page| page.as_ref().err()).copied().map(self::issue)),
                });
            };
            if subscriber.requests.is_empty() && (updated || issue.is_some() || issue_cleared) {
                send(None, delta.as_ref());
            }
            for request in subscriber.requests.drain(..) {
                send(Some(request), index.as_ref());
            }
            true
        });
    }
}

#[cfg(test)]
mod tests;
