//! Explicit import/export between a workspace memo deck and the home store.

use crate::l10n::{cli_format, cli_text};
use super::*;
use crate::workspace_layout::{directory, metadata, update_gitignore, migration::{
    archive_path, file_hash, lease, prepare_archive, publish_archive, tree_hash,
}};
use anyhow::bail;
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde::Deserialize;
use std::ffi::OsString;
use std::process::Command;

const JOURNAL: &str = ".fuzukue/memo-migration.json";

#[derive(Serialize, Deserialize)]
struct Record {
    name: String,
    digest: String,
}

#[derive(Serialize, Deserialize)]
struct Journal {
    export: bool,
    archive: PathBuf,
    sha256: Option<String>,
    records: Vec<Record>,
}

pub(crate) fn migration(action: &str, project: &Path, args: &[OsString]) -> Result<()> {
    let home = PathBuf::from(std::env::var_os("HOME").context(cli_text("layout-memo-home-unset"))?).canonicalize()?;
    match (action, args) {
        ("memo-plan", []) => preview(&home, project, false),
        ("memo-plan", [direction]) if direction == "rollback" => preview(&home, project, true),
        ("memo-apply", [backup]) => transfer(&home, project, Path::new(backup), false),
        ("memo-rollback", [backup]) => transfer(&home, project, Path::new(backup), true),
        ("memo-backup", [backup]) => backup_all(&home, project, Path::new(backup)),
        _ => bail!(cli_text("layout-memo-usage")),
    }
}

fn roots(home: &Path, project: &Path, export: bool) -> Result<(PathBuf, PathBuf)> {
    let local = directory(project, Path::new(DECK), false)?;
    let global = super::home::deck(home, &super::home::key(project), false)?;
    Ok(if export { (global, local) } else { (local, global) })
}

fn records(source: &Path, target: &Path) -> Result<Vec<Record>> {
    if !source.is_dir() {
        return Ok(Vec::new());
    }
    let mut records = Vec::new();
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name().into_string()
            .map_err(|_| anyhow::anyhow!(cli_text("layout-memo-filename-encoding")))?;
        // The deck config stays available to older binaries and can contain
        // workspace-specific presentation settings.
        if name == "deck.toml" || name == ".fuzukue" {
            continue;
        }
        ensure!(safe_name(&name), cli_format("layout-memo-filename", &[("name", format!("{name:?}"))]));
        if !valid_id(&name) || memo_in(source, &name).is_err() {
            println!("{}", cli_format("layout-memo-keep", &[("path", format!("{:?}", entry.path()))]));
            continue;
        }
        ensure!(metadata(&target.join(&name))?.is_none(), cli_format("layout-memo-destination-existing", &[("path", target.join(&name).display().to_string())]));
        records.push(Record { name, digest: tree_hash(&entry.path())? });
    }
    records.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(records)
}

fn safe_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

fn pending(project: &Path) -> Result<Option<Journal>> {
    directory(project, Path::new(".fuzukue"), false)?;
    let path = project.join(JOURNAL);
    let Some(meta) = metadata(&path)? else { return Ok(None) };
    ensure!(meta.is_file(), cli_text("layout-invalid-memo-journal"));
    let journal: Journal = serde_json::from_reader(fs::File::open(path)?)?;
    ensure!(journal.records.iter().all(|record| safe_name(&record.name)), cli_text("layout-invalid-memo-journal-entry"));
    Ok(Some(journal))
}

pub(crate) fn require_idle(project: &Path) -> Result<()> {
    ensure!(metadata(&project.join(JOURNAL))?.is_none(),
        cli_format("layout-memo-interrupted", &[("path", format!("{project:?}"))]));
    Ok(())
}

fn tracked(project: &Path) -> Result<()> {
    let output = Command::new("git").current_dir(project)
        .env_remove("GIT_DIR").env_remove("GIT_WORK_TREE").env_remove("GIT_INDEX_FILE")
        .args(["ls-files", "-z", "--", "memos"]).output()?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        ensure!(error.contains("not a git repository"), "git ls-files: {error}");
        return Ok(());
    }
    for path in output.stdout.split(|byte| *byte == 0).filter(|path| !path.is_empty()) {
        println!("{}", cli_format("layout-tracked", &[("path", format!("{:?}", String::from_utf8_lossy(path)))]));
    }
    Ok(())
}

fn preview(home: &Path, project: &Path, export: bool) -> Result<()> {
    tracked(project)?;
    let (source, target, records) = if let Some(journal) = pending(project)? {
        println!("{}", cli_format("layout-memo-pending", &[("path", format!("{:?}", journal.archive))]));
        let (source, target) = roots(home, project, journal.export)?;
        (source, target, journal.records)
    } else {
        let (source, target) = roots(home, project, export)?;
        let records = records(&source, &target)?;
        (source, target, records)
    };
    for record in records {
        println!("{:?} -> {:?}  {}", source.join(&record.name), target.join(&record.name), record.digest);
    }
    Ok(())
}

fn transfer(home: &Path, project: &Path, backup: &Path, export: bool) -> Result<()> {
    let _project = lease(project)?;
    crate::workspace_layout::require_idle(project)?;
    let _home = if project == home { None } else { Some(lease(home)?) };
    let archive = archive_path(project, backup)?;
    ensure!(!archive.starts_with(home.join(".fuzukue")), cli_text("layout-backup-outside-home-store"));
    tracked(project)?;
    let (source, target) = roots(home, project, export)?;
    let mut journal = match pending(project)? {
        Some(journal) => {
            ensure!(journal.export == export && journal.archive == archive,
                cli_format("layout-memo-resume", &[("path", format!("{:?}", journal.archive))]));
            journal
        }
        None => {
            let records = records(&source, &target)?;
            if records.is_empty() {
                return Ok(());
            }
            ensure!(metadata(&archive)?.is_none(), cli_format("layout-backup-existing", &[("path", archive.display().to_string())]));
            directory(project, Path::new(".fuzukue"), true)?;
            let journal = Journal { export, archive: archive.clone(), sha256: None, records };
            crate::durable::json(&project.join(JOURNAL), &journal)?;
            journal
        }
    };
    let digest = if metadata(&archive)?.is_some() {
        let digest = file_hash(&archive)?;
        ensure!(journal.sha256.as_ref() == Some(&digest), cli_text("layout-backup-checksum"));
        digest
    } else {
        for record in &journal.records {
            ensure!(tree_hash(&source.join(&record.name))? == record.digest, cli_format("layout-memo-changed", &[("path", record.name.clone())]));
        }
        let base = if export { home } else { project };
        let mut paths = vec![source.strip_prefix(base)?.to_owned()];
        if export {
            paths.push(source.parent().unwrap().join("source-workspace.json").strip_prefix(base)?.to_owned());
        }
        let (file, digest) = prepare_archive(base, &paths, &archive)?;
        for record in &journal.records {
            ensure!(tree_hash(&source.join(&record.name))? == record.digest, cli_format("layout-memo-changed", &[("path", record.name.clone())]));
        }
        journal.sha256 = Some(digest.clone());
        crate::durable::json(&project.join(JOURNAL), &journal)?;
        publish_archive(file, &archive)?;
        digest
    };
    println!("{}", cli_format("layout-memo-backup-verified", &[("path", archive.display().to_string()), ("digest", digest.clone())]));
    update_gitignore(project)?;
    if !export {
        super::home::deck(home, &super::home::key(project), true)?;
        super::home::ensure_source(&target, project)?;
    }
    ensure_deck(target.parent().unwrap())?;
    let parking = directory(&source, Path::new(".fuzukue"), true)?;
    for record in &journal.records {
        let from = source.join(&record.name);
        let to = target.join(&record.name);
        if metadata(&from)?.is_some() {
            ensure!(tree_hash(&from)? == record.digest, cli_format("layout-memo-changed", &[("path", from.display().to_string())]));
            if metadata(&to)?.is_none() {
                super::home::copy_publish(&from, &to)?;
            }
            ensure!(tree_hash(&to)? == record.digest, cli_format("layout-memo-conflict", &[("path", to.display().to_string())]));
            crate::durable::sync_dir(&target)?;
            let staging = tempfile::tempdir_in(&parking)?;
            renameat_with(CWD, &from, CWD, staging.path().join("data"), RenameFlags::NOREPLACE)?;
            crate::durable::sync_dir(staging.path())?;
            crate::durable::sync_dir(&source)?;
        }
        ensure!(tree_hash(&to)? == record.digest, cli_format("layout-memo-changed", &[("path", to.display().to_string())]));
    }
    fs::remove_file(project.join(JOURNAL))?;
    crate::durable::sync_dir(&project.join(".fuzukue"))?;
    Ok(())
}

fn backup_all(home: &Path, project: &Path, backup: &Path) -> Result<()> {
    let _lock = lease(home)?;
    let archive = archive_path(project, backup)?;
    ensure!(!archive.starts_with(home.join(".fuzukue")), cli_text("layout-backup-outside-home-store"));
    ensure!(metadata(&archive)?.is_none(), cli_format("layout-backup-existing", &[("path", archive.display().to_string())]));
    let store = directory(home, Path::new(super::home::STORE), false)?;
    ensure!(store.is_dir(), cli_text("layout-memo-store-missing"));
    let (file, digest) = prepare_archive(home, &[super::home::STORE.into()], &archive)?;
    publish_archive(file, &archive)?;
    println!("{}", cli_format("layout-memo-backup-verified", &[("path", archive.display().to_string()), ("digest", digest.clone())]));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_in_transfer_and_reverse_preserve_memo_and_provenance() -> Result<()> {
        let home = tempfile::tempdir()?;
        let workspace = tempfile::tempdir_in(home.path())?;
        let backups = tempfile::tempdir()?;
        let project = workspace.path();
        let legacy = add_at(project, chrono::NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
            "Synthetic legacy memo", None)?;
        let original = project.join(&legacy.path);
        let text = fs::read(&original)?;
        preview(home.path(), project, false)?;
        assert!(original.is_file());
        transfer(home.path(), project, &backups.path().join("import.tar"), false)?;
        assert!(!original.exists());
        let entries = super::super::home::entries(home.path())?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].3, project);
        assert_eq!(fs::read(entries[0].2.join("card.md"))?, text);
        super::super::home::add(home.path(), project, "New private memo", None, None)?;
        backup_all(home.path(), project, &backups.path().join("all.tar"))?;
        transfer(home.path(), project, &backups.path().join("export.tar"), true)?;
        assert_eq!(fs::read(&original)?, text);
        assert_eq!(fs::read_dir(project.join(DECK))?.filter_map(Result::ok)
            .filter(|entry| entry.path().join("card.md").is_file()).count(), 2);
        assert!(super::super::home::entries(home.path())?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn home_memo_search_and_editor_work_across_workspaces() -> Result<()> {
        use fuzukue_proto::{LibraryKind, LibraryLocation, SourceEdit, SourceSaveOutcome};

        let home = tempfile::tempdir()?;
        let source = tempfile::tempdir_in(home.path())?;
        let other = tempfile::tempdir_in(home.path())?;
        let states = tempfile::tempdir()?;
        fs::create_dir(home.path().join("diary"))?;
        fs::write(home.path().join("diary/entry.md"), "Private diary fixture")?;
        let workspace = |project: &Path, state: &str| {
            let mut app = Workspace::new(project.to_owned(), String::new(),
                states.path().join(state), Arc::new(crate::hub::Hub::new()));
            app.memo_home = home.path().to_owned();
            Arc::new(app)
        };
        let author = workspace(source.path(), "author");
        let reader = workspace(other.path(), "reader");
        let added = add(author, "cross-workspace hemlock".into(), Some("source note".into())).await?;
        let search = || crate::library::Search {
            query: "hemlock".into(), kinds: vec![LibraryKind::Memo], deck: None,
            sort: Default::default(), offset: 0, limit: 5, protocol: fuzukue_proto::PROTOCOL_VERSION,
        };
        assert!(crate::library::search_scoped(reader.clone(), reader.front.default_folder(), search(), false).await?.hits.is_empty());
        let hits = crate::library::search(reader.clone(), search()).await?.hits;
        let [hit] = hits.as_slice() else { bail!("Expected one memo") };
        assert!(matches!(&hit.location, LibraryLocation::Memo { card, path }
            if card == &added.id && path == &added.path));
        let file = super::super::home::resolve(home.path(), &added.path)?;
        let old = fs::read_to_string(&file)?;
        let new = old.replace("hemlock", "cedar");
        let outcome = crate::source_editor::save(&reader.project_dir, &reader.state_dir, SourceEdit {
            path: added.path, base_hash: format!("{:x}", Sha256::digest(&old)),
            text: new.clone(), range: None,
        }, Some(reader.clone())).await?;
        assert!(matches!(outcome, SourceSaveOutcome::Saved { .. }));
        assert_eq!(fs::read_to_string(file)?, new);
        assert!(crate::library::search(reader, search()).await?.hits.is_empty());
        assert!(!source.path().join("memos").exists() && !other.path().join("memos").exists());
        assert_eq!(fs::read_to_string(home.path().join("diary/entry.md"))?, "Private diary fixture");
        assert!(!home.path().join(".fuzukue/diary").exists());
        Ok(())
    }
}
