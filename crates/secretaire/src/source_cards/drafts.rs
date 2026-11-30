use std::{collections::{HashMap, HashSet}, fs, io::{ErrorKind, Read}, path::{Path, PathBuf}, sync::Arc};

use sha2::{Digest, Sha256};

use fuzukue_proto::{
    ClientMsg, MAX_SOURCE_CARD_QUOTE_BYTES, ServerEvent, SourceCardAnchor,
    SourceCardAnchorStatus as Status, SourceCardDraft, SourceCardDraftIssue as Issue,
    SourceCardDraftOp as Op, SourceCardStatus,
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
        spans: bool,
        reply: Reply,
    ) {
        let result = self.update_source_card_drafts(&root, thread, op, spans, &reply).await;
        let _ = reply.send(ServerEvent::SourceCardDrafts { request, root, result });
    }

    async fn update_source_card_drafts(
        self: &Arc<Self>, root: &str, thread: String, op: Op, spans: bool, reply: &Reply,
    ) -> Result<Vec<SourceCardDraft>, Issue> {
        if thread.len() > 256 {
            return Err(Issue::Invalid);
        }
        let proposed = match &op {
            Op::Add { anchor, .. } | Op::Reanchor { anchor, .. } => Some(anchor),
            _ => None,
        };
        if let Some(anchor) = proposed {
            if !spans && anchor.spans_units() {
                return Err(Issue::Unavailable);
            }
            if !valid_shape(anchor) {
                return Err(Issue::Invalid);
            }
        }
        let visible = |item: &SourceCardDraft| spans || !item.anchor.spans_units();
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
            let units = items.iter().filter(|item| visible(item)).map(|item| &item.anchor)
                .chain(proposed)
                .flat_map(SourceCardAnchor::parts)
                .map(|part| part.unit.clone()).collect();
            tokio::task::spawn_blocking(move || changed_sources(&path, &snapshot, &units))
                .await.map_err(|_| Issue::Unavailable)?
        } else {
            HashSet::new()
        };
        match op {
            Op::Load => return Ok(with_status(items.iter().filter(|item| visible(item)), snapshot.as_deref(), fresh, &validation)),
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
                let item = items.iter_mut().find(|item| visible(item) && item.id == id && item.text == previous)
                    .ok_or(Issue::Conflict)?;
                item.text = checked_text(text)?;
            }
            Op::Delete { id, previous } => {
                let index = items.iter().position(|item| visible(item) && item.id == id && item.text == previous)
                    .ok_or(Issue::Conflict)?;
                items.remove(index);
            }
            Op::Reanchor { id, previous, generation, anchor } => {
                check_anchor(&anchor, generation, snapshot.as_deref(), fresh, &validation)?;
                let item = items.iter_mut().find(|item| visible(item) && item.id == id && item.anchor == previous)
                    .ok_or(Issue::Conflict)?;
                item.anchor = anchor;
            }
            Op::Send { expected } => {
                if thread.is_empty() || !self.hub.has_thread(&thread) {
                    return Err(Issue::NoThread);
                }
                let verified = with_status(items.iter().filter(|item| visible(item)), snapshot.as_deref(), fresh, &validation);
                if verified.is_empty() || verified != expected {
                    return Err(Issue::Conflict);
                }
                let text = compose(root, &verified);
                items.retain(|item| !visible(item));
                drafts.retain(|_, items| !items.is_empty());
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
        let result = with_status(items.iter().filter(|item| visible(item)), snapshot.as_deref(), fresh, &validation);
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

fn valid_shape(anchor: &SourceCardAnchor) -> bool {
    let parts = anchor.parts();
    anchor.quote.len() <= MAX_SOURCE_CARD_QUOTE_BYTES
        && !anchor.quote.trim().is_empty()
        && (!anchor.spans_units() || parts.len() >= 2)
        && parts.len() <= (anchor.quote.len() + 2) / 3
        && parts.iter().all(|part| part.range.start < part.range.end)
}

fn check_anchor(
    anchor: &SourceCardAnchor, generation: u64, snapshot: Option<&Snapshot>, fresh: bool, changed: &HashSet<String>,
) -> Result<(), Issue> {
    if !fresh || snapshot.is_none_or(|snapshot| snapshot.summary.generation != generation) {
        return Err(Issue::Stale);
    }
    if anchor_status(anchor, snapshot, fresh, changed) != Status::Current {
        return Err(Issue::Invalid);
    }
    Ok(())
}

fn anchor_status(
    anchor: &SourceCardAnchor, snapshot: Option<&Snapshot>, fresh: bool, changed: &HashSet<String>,
) -> Status {
    let Some(snapshot) = snapshot.filter(|_| fresh && valid_shape(anchor)) else { return Status::NeedsCheck };
    let parts = anchor.parts();
    let Some(start) = snapshot.view.units.iter().position(|unit| {
        unit.index.id.as_deref() == Some(parts[0].unit.as_str())
    }) else { return Status::Orphan };
    let Some(units) = snapshot.view.units.get(start..start + parts.len()) else { return Status::NeedsCheck };

    // A saved span covers a suffix, all intervening units, and a prefix.
    // Check their order and revisions before comparing the complete quote.
    let mut quote = anchor.quote.as_str();
    for (index, (unit, part)) in units.iter().zip(parts).enumerate() {
        if unit.index.id.as_deref() != Some(part.unit.as_str())
            || unit.index.revision != part.revision
            || unit.body.spans.iter().any(|span| changed.contains(&span.path))
            || unit.index.statuses.contains(&SourceCardStatus::Blocked)
            || (index > 0 && part.range.start != 0)
            || (index + 1 < parts.len() && part.range.end != unit.body.text.len())
        {
            return Status::NeedsCheck;
        }
        let Some(text) = unit.body.text.get(part.range.start..part.range.end) else { return Status::NeedsCheck };
        let rest = if index == 0 { Some(quote) } else { quote.strip_prefix("\n\n") };
        let Some(rest) = rest.and_then(|rest| rest.strip_prefix(text)) else { return Status::NeedsCheck };
        quote = rest;
    }
    if quote.is_empty() { Status::Current } else { Status::NeedsCheck }
}

fn with_status<'a>(
    items: impl Iterator<Item = &'a SourceCardDraft>, snapshot: Option<&Snapshot>, fresh: bool, changed: &HashSet<String>,
) -> Vec<SourceCardDraft> {
    items.cloned().map(|mut item| {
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
    crate::workspace_layout::ensure_private_gitignore(dir)?;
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
        let _ = writeln!(message);
        for part in item.anchor.parts() {
            match item.status {
                Status::Current => {
                    let _ = writeln!(message, "unit {}, UTF-8 bytes {}..{}", part.unit, part.range.start, part.range.end);
                }
                Status::NeedsCheck => {
                    let _ = writeln!(message, "unit {}, location needs checking", part.unit);
                }
                Status::Orphan => {
                    let _ = writeln!(message, "unit {}, location unresolved", part.unit);
                }
            }
        }
        for line in item.anchor.quote.lines() {
            let _ = writeln!(message, "> {line}");
        }
        let _ = writeln!(message, "\n{}", item.text);
    }
    message
}
