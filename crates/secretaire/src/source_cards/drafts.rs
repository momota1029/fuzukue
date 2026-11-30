use std::{collections::{HashMap, HashSet}, fs, io::{ErrorKind, Read}, path::{Path, PathBuf}, sync::Arc};

use sha2::{Digest, Sha256};

use fuzukue_proto::{
    ClientMsg, ServerEvent, SourceCardAnchor, SourceCardAnchorStatus as Status, SourceCardDraft,
    SourceCardDraftIssue as Issue, SourceCardDraftOp as Op, SourceCardStatus,
};

use super::{Reply, Snapshot};
use crate::Workspace;

const MAX_DRAFTS: usize = 32;
const MAX_TEXT: usize = 8 * 1024;

type Drafts = HashMap<String, Vec<SourceCardDraft>>;

impl Workspace {
    pub(crate) async fn source_card_drafts(
        self: &Arc<Self>,
        request: u64,
        root: String,
        thread: String,
        op: Op,
        reply: Reply,
    ) {
        let result = self.update_source_card_drafts(&root, thread, op, &reply).await;
        let _ = reply.send(ServerEvent::SourceCardDrafts { request, root, result });
    }

    async fn update_source_card_drafts(
        self: &Arc<Self>, root: &str, thread: String, op: Op, reply: &Reply,
    ) -> Result<Vec<SourceCardDraft>, Issue> {
        if thread.len() > 256 {
            return Err(Issue::Invalid);
        }
        let _edit = self.comment_edit.lock().await;
        // A successful editor save marks the snapshot stale before releasing this lock.
        let source = self.file_save.lock().await;
        let (path, snapshot, fresh) = {
            let jobs = self.source_cards.0.lock().unwrap();
            let (path, job) = jobs.iter().find(|(_, job)| {
                job.subscribers.iter().any(|subscriber| subscriber.matches(root, reply))
            }).ok_or(Issue::Unavailable)?;
            (path.clone(), job.snapshot.clone(), !job.running && job.issue.is_none())
        };
        let storage = storage_path(&path).map_err(storage_error)?;
        let mut drafts = read(&storage).map_err(storage_error)?;
        let items = drafts.entry(thread.clone()).or_default();
        let validation = if let Some(snapshot) = snapshot.clone().filter(|_| fresh) {
            let mut units: HashSet<_> = items.iter().map(|item| item.anchor.unit.clone()).collect();
            if let Op::Add { anchor, .. } | Op::Reanchor { anchor, .. } = &op {
                units.insert(anchor.unit.clone());
            }
            tokio::task::spawn_blocking(move || changed_sources(&path, &snapshot, &units))
                .await.map_err(|_| Issue::Unavailable)?
        } else {
            HashSet::new()
        };
        match op {
            Op::Load => return Ok(with_status(items, snapshot.as_deref(), fresh, &validation)),
            Op::Add { generation, anchor, text } => {
                check_anchor(&anchor, generation, snapshot.as_deref(), fresh, &validation)?;
                let text = checked_text(text)?;
                if items.len() >= MAX_DRAFTS {
                    return Err(Issue::Invalid);
                }
                items.push(SourceCardDraft {
                    id: format!("{:032x}", rand::random::<u128>()),
                    anchor,
                    text,
                    status: Status::NeedsCheck,
                });
            }
            Op::Edit { id, previous, text } => {
                let item = items.iter_mut().find(|item| item.id == id && item.text == previous)
                    .ok_or(Issue::Conflict)?;
                item.text = checked_text(text)?;
            }
            Op::Delete { id, previous } => {
                let index = items.iter().position(|item| item.id == id && item.text == previous)
                    .ok_or(Issue::Conflict)?;
                items.remove(index);
            }
            Op::Reanchor { id, previous, generation, anchor } => {
                check_anchor(&anchor, generation, snapshot.as_deref(), fresh, &validation)?;
                let item = items.iter_mut().find(|item| item.id == id && item.anchor == previous)
                    .ok_or(Issue::Conflict)?;
                item.anchor = anchor;
            }
            Op::Send { expected } => {
                if thread.is_empty() || !self.hub.has_thread(&thread) {
                    return Err(Issue::NoThread);
                }
                let verified = with_status(items, snapshot.as_deref(), fresh, &validation);
                if items.is_empty() || verified != expected {
                    return Err(Issue::Conflict);
                }
                let text = compose(root, &verified);
                drafts.remove(&thread);
                let staged = stage(&storage, &drafts).map_err(storage_error)?;
                drop(source);
                Box::pin(crate::handle(self, ClientMsg::Prompt { session: thread, text })).await
                    .map_err(|error| {
                        tracing::debug!(%error, "source card comment delivery");
                        Issue::Send
                    })?;
                crate::durable::persist(staged, &storage).map_err(storage_error)?;
                return Ok(Vec::new());
            }
        }
        let result = with_status(items, snapshot.as_deref(), fresh, &validation);
        drafts.retain(|_, items| !items.is_empty());
        let staged = stage(&storage, &drafts).map_err(storage_error)?;
        crate::durable::persist(staged, &storage).map_err(storage_error)?;
        Ok(result)
    }
}

fn checked_text(text: String) -> Result<String, Issue> {
    if text.trim().is_empty() || text.len() > MAX_TEXT {
        return Err(Issue::Invalid);
    }
    Ok(text)
}

fn check_anchor(
    anchor: &SourceCardAnchor, generation: u64, snapshot: Option<&Snapshot>, fresh: bool, changed: &HashSet<String>,
) -> Result<(), Issue>
{
    if !fresh || snapshot.is_none_or(|snapshot| snapshot.summary.generation != generation) {
        return Err(Issue::Stale);
    }
    if anchor.quote.len() > MAX_TEXT || anchor_status(anchor, snapshot, fresh, changed) != Status::Current {
        return Err(Issue::Invalid);
    }
    Ok(())
}

fn anchor_status(
    anchor: &SourceCardAnchor, snapshot: Option<&Snapshot>, fresh: bool, changed: &HashSet<String>,
) -> Status {
    let Some(snapshot) = snapshot.filter(|_| fresh) else { return Status::NeedsCheck };
    let Some(unit) = snapshot.view.units.iter().find(|unit| {
        unit.index.id.as_deref() == Some(anchor.unit.as_str())
    }) else { return Status::Orphan };
    if unit.index.revision != anchor.revision
        || unit.body.spans.iter().any(|span| changed.contains(&span.path))
        || unit.index.statuses.contains(&SourceCardStatus::Blocked)
        || anchor.quote.trim().is_empty()
        || unit.body.text.get(anchor.range.start..anchor.range.end) != Some(anchor.quote.as_str())
    {
        return Status::NeedsCheck;
    }
    Status::Current
}

fn with_status(
    items: &[SourceCardDraft], snapshot: Option<&Snapshot>, fresh: bool, changed: &HashSet<String>,
) -> Vec<SourceCardDraft> {
    items.iter().cloned().map(|mut item| {
        item.status = anchor_status(&item.anchor, snapshot, fresh, changed);
        item
    }).collect()
}

fn changed_sources(root: &Path, snapshot: &Snapshot, units: &HashSet<String>) -> HashSet<String> {
    if units.is_empty() {
        return HashSet::new();
    }
    let paths: HashSet<_> = snapshot.view.units.iter().filter(|unit| {
        unit.index.id.as_ref().is_some_and(|id| units.contains(id))
    }).flat_map(|unit| unit.body.spans.iter().map(|span| &span.path)).collect();
    paths.into_iter().filter(|relative| {
        let expected = snapshot.view.source_revisions.get(relative.as_str());
        let matches = expected.is_some_and(|expected| {
            let repository = &snapshot.view.repository;
            let requested = root.parent().unwrap().join(relative);
            let Some(requested) = requested.strip_prefix(repository).ok().and_then(Path::to_str) else { return false };
            let Ok(path) = crate::safe_join(repository, requested) else { return false };
            if path.strip_prefix(repository).map_or(true, super::protected_path) {
                return false;
            }
            let Ok(file) = fs::File::open(path) else { return false };
            if !file.metadata().is_ok_and(|info| info.is_file() && info.len() == expected.bytes as u64) {
                return false;
            }
            let mut hash = Sha256::new();
            let read = std::io::copy(&mut file.take(expected.bytes as u64 + 1), &mut hash);
            let actual: [u8; 32] = hash.finalize().into();
            read.is_ok_and(|bytes| bytes == expected.bytes as u64) && actual == expected.hash
        });
        !matches
    }).cloned().collect()
}

fn storage_path(root: &Path) -> anyhow::Result<PathBuf> {
    let name = root.file_name().and_then(|name| name.to_str()).ok_or_else(|| {
        anyhow::anyhow!("Invalid manuscript name")
    })?;
    crate::comments::checked_file(root.with_file_name(".fuzukue").join(format!("{name}.source-comments.json")))
}

fn read(path: &Path) -> anyhow::Result<Drafts> {
    match fs::read(path) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(HashMap::new()),
        Err(error) => Err(error.into()),
    }
}

fn stage(path: &Path, drafts: &Drafts) -> anyhow::Result<tempfile::NamedTempFile> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let ignore = dir.join(".gitignore");
    match fs::OpenOptions::new().write(true).create_new(true).open(ignore) {
        Ok(mut file) => std::io::Write::write_all(&mut file, b"*\n")?,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(file.as_file(), drafts)?;
    file.as_file().sync_all()?;
    Ok(file)
}

fn storage_error(error: impl std::fmt::Display) -> Issue {
    tracing::debug!(%error, "source card comment storage");
    Issue::Storage
}

fn compose(root: &str, items: &[SourceCardDraft]) -> String {
    use std::fmt::Write;
    let mut message = format!("Manuscript comments for {root}\n");
    for item in items {
        let anchor = &item.anchor;
        let location = match item.status {
            Status::Current => format!("unit {}, UTF-8 bytes {}..{}", anchor.unit, anchor.range.start, anchor.range.end),
            Status::NeedsCheck => format!("unit {}, location needs checking", anchor.unit),
            Status::Orphan => format!("unit {} no longer in source", anchor.unit),
        };
        let _ = write!(message, "\n{location}\n");
        for line in anchor.quote.lines() {
            let _ = writeln!(message, "> {line}");
        }
        let _ = writeln!(message, "\n{}", item.text);
    }
    message
}
