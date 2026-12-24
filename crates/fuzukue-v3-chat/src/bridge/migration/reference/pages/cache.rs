//! A plan, an apply and another open chapter can arrive in different
//! editor processes. Share only folio numbers in the order of the
//! manuscript's destinations. Store no label names, file paths or text.
use super::{stamp, Index};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const LIMIT: u64 = 2 << 20;
const ENTRIES: usize = 16;

fn directory() -> Option<PathBuf> {
    let root = if cfg!(windows) {
        PathBuf::from(env::var_os("LOCALAPPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(env::var_os("HOME")?).join("Library/Caches")
    } else {
        env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".cache")))?
    };
    root.is_absolute()
        .then(|| root.join("fuzukue/tex-pages-v1"))
}

// In-place application and font updates can keep the same name. Include
// the file revisions along with the serialized compiler inputs.
pub(super) fn engine(canvas: &str, fonts: &str) -> Option<String> {
    let mut files = vec![PathBuf::from(canvas)];
    for item in fs::read_dir(fonts).ok()? {
        let path = item.ok()?.path();
        if path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    let mut revisions = vec![];
    for path in files {
        let meta = path.metadata().ok()?;
        let time = meta
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos();
        revisions.push((path, meta.len(), time));
    }
    Some(stamp(serde_json::to_vec(&revisions).ok()?))
}

fn load(path: &Path, key: &str, labels: &[&str]) -> Option<Index> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let (hash, values): (String, Vec<String>) = serde_json::from_slice(&bytes).ok()?;
    if values.len() != labels.len() || hash != stamp(serde_json::to_vec(&(key, &values)).ok()?) {
        return None;
    }
    let mut result = Index::new();
    for (&name, page) in labels.iter().zip(values) {
        if page.is_empty() {
            continue;
        }
        if !super::folio(&page) {
            return None;
        }
        result.insert(name.to_owned(), page);
    }
    Some(result)
}

fn save(dir: &Path, path: &Path, key: &str, labels: &[&str], pages: &Index) -> Option<()> {
    let rows = labels
        .iter()
        .map(|name| pages.get(*name).map(String::as_str).unwrap_or(""))
        .collect::<Vec<_>>();
    let hash = stamp(serde_json::to_vec(&(key, &rows)).ok()?);
    let bytes = serde_json::to_vec(&(hash, rows)).ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    let mut temp = tempfile::NamedTempFile::new_in(dir).ok()?;
    temp.write_all(&bytes).ok()?;
    temp.persist(path).ok()?;
    let mut files = vec![];
    for item in fs::read_dir(dir).ok()?.flatten() {
        let name = item.file_name();
        let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".pages")) else {
            continue;
        };
        if id.len() == 64
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && item.path() != path
            && item.file_type().is_ok_and(|t| t.is_file())
        {
            files.push((item.metadata().and_then(|m| m.modified()).ok(), item.path()));
        }
    }
    files.sort_unstable();
    for (_, old) in files.iter().take(files.len().saturating_sub(ENTRIES - 1)) {
        let _ = fs::remove_file(old);
    }
    Some(())
}

fn exclusive(dir: &Path) -> Option<fs::File> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir).ok()?;
    if !dir.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let path = dir.join(".lock");
    if path.symlink_metadata().is_ok_and(|meta| !meta.is_file()) {
        return None;
    }
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .ok()?;
    file.lock().ok()?;
    Some(file)
}

fn in_directory(
    dir: &Path,
    key: &str,
    labels: &[&str],
    build: impl FnOnce() -> Option<Index>,
) -> Option<Index> {
    let path = dir.join(format!("{key}.pages"));
    if let Some(found) = load(&path, key, labels) {
        return Some(found);
    }
    // Two chapter watchers must never start two copies of a full book
    // concurrently. The OS releases the lock if an editor is closed.
    let Some(_lock) = exclusive(dir) else {
        return build();
    };
    if let Some(found) = load(&path, key, labels) {
        return Some(found);
    }
    let pages = build()?;
    save(dir, &path, key, labels, &pages);
    Some(pages)
}

pub(super) fn reuse(
    key: &str,
    labels: &[&str],
    build: impl FnOnce() -> Option<Index>,
) -> Option<Index> {
    match directory() {
        Some(dir) => in_directory(&dir, key, labels, build),
        None => build(),
    }
}

#[test]
fn two_plans_share_folios_and_ignore_corrupt_or_changed_indexes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let key = stamp("original");
    let labels = ["unpublished-heading", "another-label"];
    let expected = Index::from([(labels[0].into(), "iv".to_owned())]);
    let build = || Some(expected.clone());
    let calls = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                let result = in_directory(dir, &key, &labels, || {
                    calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    build()
                });
                assert_eq!(result.as_ref(), Some(&expected));
            });
        }
    });
    assert_eq!(calls.into_inner(), 1);
    let path = dir.join(format!("{key}.pages"));
    let data = fs::read_to_string(&path).unwrap();
    assert!(labels.iter().all(|s| !data.contains(s)));
    fs::write(&path, data.replace("iv", "xi")).unwrap();
    assert!(load(&path, &key, &labels).is_none());
    assert_eq!(in_directory(dir, &key, &labels, build), Some(expected));
    assert!(in_directory(dir, &stamp("new"), &labels, || None).is_none());
}
