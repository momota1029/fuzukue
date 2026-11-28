//! User-global memo decks, partitioned by the provenance of each memo.

use crate::l10n::cli_text;
use super::*;
use crate::workspace_layout::{directory, metadata};
use rustix::fs::{CWD, RenameFlags, renameat_with};

pub(super) const STORE: &str = ".fuzukue/memos";
const VIRTUAL: &str = ".fuzukue/home-memos";
const SOURCE: &str = "source-workspace.json";

pub(super) fn key(project: &Path) -> String {
    crate::workspaces::id_for(project)
}

fn valid_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(super) fn deck(home: &Path, key: &str, create: bool) -> Result<PathBuf> {
    ensure!(valid_key(key), cli_text("layout-memo-workspace-key"));
    directory(home, &Path::new(STORE).join(key).join(DECK), create)
}

fn source(deck: &Path) -> Result<PathBuf> {
    let path = deck.parent().unwrap().join(SOURCE);
    ensure!(fs::symlink_metadata(&path)?.is_file(), cli_text("layout-memo-source-record"));
    Ok(serde_json::from_reader(fs::File::open(path)?)?)
}

pub(super) fn ensure_source(deck: &Path, project: &Path) -> Result<()> {
    let path = deck.parent().unwrap().join(SOURCE);
    if metadata(&path)?.is_none() {
        crate::durable::json(&path, &project)?;
    }
    ensure!(source(deck)? == project, cli_text("layout-memo-source-mismatch"));
    Ok(())
}

pub(crate) fn id(key: &str, id: &str) -> String {
    format!("{key}:{id}")
}

pub(crate) fn virtual_path(key: &str, id: &str, name: &str) -> String {
    format!("{VIRTUAL}/{key}/{id}/{name}")
}

pub(crate) fn is_virtual(path: &str) -> bool {
    Path::new(path).starts_with(VIRTUAL)
}

pub(crate) fn resolve(home: &Path, path: &str) -> Result<PathBuf> {
    let parts: Vec<_> = path.strip_prefix(VIRTUAL).and_then(|tail| tail.strip_prefix('/'))
        .context(cli_text("layout-memo-path"))?.split('/').collect();
    let [key, id, tail @ ..] = parts.as_slice() else { anyhow::bail!(cli_text("layout-memo-path")) };
    ensure!(!tail.is_empty() && tail.iter().all(|part| ordinary_name(part)), cli_text("layout-memo-path"));
    let deck = deck(home, key, false)?;
    require_source_idle(&deck)?;
    let folder = memo_in(&deck, id)?;
    let directories: PathBuf = tail[..tail.len() - 1].iter().collect();
    let path = directory(&folder, &directories, false)?.join(tail.last().unwrap());
    ensure!(fs::symlink_metadata(&path)?.is_file(), cli_text("layout-memo-file"));
    Ok(path)
}

fn ordinary_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

fn require_source_idle(deck: &Path) -> Result<PathBuf> {
    let workspace = source(deck)?;
    crate::workspace_layout::directory(&workspace, Path::new(".fuzukue"), false)?;
    super::require_idle(&workspace)?;
    Ok(workspace)
}

/// The global ID identifies an entry across all workspaces. Old local IDs still
/// work, including paper manifests that refer to a migrated memo by its old ID.
pub(crate) fn folder(home: &Path, project: &Path, id: &str) -> Result<PathBuf> {
    if let Some((key, id)) = id.split_once(':') {
        let deck = deck(home, key, false)?;
        require_source_idle(&deck)?;
        return memo_in(&deck, id);
    }
    let local = project.join(DECK).join(id);
    if valid_id(id) && metadata(&local)?.is_some() {
        return memo_folder(project, id);
    }
    let deck = deck(home, &key(project), false)?;
    require_source_idle(&deck)?;
    memo_in(&deck, id)
}

pub(crate) fn extension_root(home: &Path, project: &Path) -> Option<PathBuf> {
    let deck = deck(home, &key(project), false).ok()?;
    (require_source_idle(&deck).ok()? == project)
        .then(|| deck.parent().unwrap().to_owned())
}

pub(crate) fn entries(home: &Path) -> Result<Vec<(String, String, PathBuf, PathBuf)>> {
    let store = directory(home, Path::new(STORE), false)?;
    let mut entries = Vec::new();
    if !store.is_dir() {
        return Ok(entries);
    }
    for group in fs::read_dir(&store)? {
        let group = group?;
        let Some(key) = group.file_name().into_string().ok().filter(|key| valid_key(key)) else { continue };
        let Ok(deck) = deck(home, &key, false) else { continue };
        let Ok(workspace) = require_source_idle(&deck) else { continue };
        let Ok(cards) = fs::read_dir(&deck) else { continue };
        for card in cards {
            let card = card?;
            let Some(id) = card.file_name().into_string().ok().filter(|id| valid_id(id)) else { continue };
            if let Ok(folder) = memo_in(&deck, &id) {
                entries.push((key.clone(), id, folder, workspace.clone()));
            }
        }
    }
    Ok(entries)
}

pub(super) fn add(home: &Path, project: &Path, text: &str, from: Option<&str>, image: Option<&[u8]>) -> Result<Added> {
    let _lock = lock(home)?;
    let key = key(project);
    let deck = deck(home, &key, true)?;
    ensure_source(&deck, project)?;
    require_source_idle(&deck)?;
    let mut added = add_with_image_at(deck.parent().unwrap(), chrono::Local::now().date_naive(), text, from, image)?;
    added.path = virtual_path(&key, &added.id, "card.md");
    added.id = id(&key, &added.id);
    Ok(added)
}

pub(crate) fn lock(home: &Path) -> Result<crate::workspace_layout::Lease> {
    crate::workspace_layout::Lease::acquire(home, rustix::fs::FlockOperation::LockExclusive)
}

/// Publish a verified tree across filesystems before atomically detaching its
/// original. The caller owns both source and destination locks.
pub(crate) fn copy_publish(source: &Path, target: &Path) -> Result<()> {
    let parent = target.parent().context(cli_text("layout-memo-destination-parent"))?;
    let staging = tempfile::tempdir_in(parent)?;
    let staged = staging.path().join("data");
    crate::workspace_layout::migration::copy_verified(source, &staged)?;
    renameat_with(CWD, &staged, CWD, target, RenameFlags::NOREPLACE)?;
    crate::durable::sync_dir(parent)?;
    Ok(())
}

pub(crate) fn restore_target(home: &Path, path: &str) -> Result<PathBuf> {
    let parts: Vec<_> = path.strip_prefix(VIRTUAL).and_then(|tail| tail.strip_prefix('/'))
        .context(cli_text("layout-memo-path"))?.split('/').collect();
    let [key, id, "card.md"] = parts.as_slice() else { anyhow::bail!(cli_text("layout-memo-path")) };
    ensure!(valid_id(id), cli_text("layout-memo-id"));
    let deck = deck(home, key, false)?;
    ensure!(deck.is_dir(), cli_text("layout-memo-deck"));
    require_source_idle(&deck)?;
    Ok(deck.join(id))
}

pub(crate) fn trash_locator(home: &Path, folder: &Path) -> Option<String> {
    let mut parts = folder.strip_prefix(home.join(STORE)).ok()?.iter();
    let key = parts.next()?.to_str()?;
    if parts.next()? != DECK {
        return None;
    }
    let id = parts.next()?.to_str()?;
    (parts.next().is_none() && valid_key(key) && valid_id(id))
        .then(|| virtual_path(key, id, "card.md"))
}

pub(super) fn move_out(source: &Path, target: &Path) -> Result<()> {
    let parent = source.parent().context(cli_text("layout-memo-source-parent"))?;
    let staging = tempfile::tempdir_in(parent)?;
    copy_publish(source, target)?;
    renameat_with(CWD, source, CWD, staging.path().join("data"), RenameFlags::NOREPLACE)?;
    crate::durable::sync_dir(parent)?;
    Ok(())
}
