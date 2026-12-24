//! Skip reparsing large migration maps while an open editor is idle.
//! Watch results are hints only. Follow and Sync bypass the cache and
//! validate the full read set again immediately before writing.
use super::super::{files, Project, Request, Result, TexReport, Value};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

#[derive(PartialEq, Eq)]
struct Key {
    root: PathBuf,
    private: PathBuf,
    library: Option<PathBuf>,
    path: String,
    base: String,
}

#[derive(PartialEq, Eq)]
struct Info {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, i64, i64),
}

fn inspect(project: &Project, name: &str) -> Option<Info> {
    let m = files::dependency(project, name)
        .ok()?
        .symlink_metadata()
        .ok()?;
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Some(Info {
        len: m.len(),
        modified: m.modified().ok()?,
        #[cfg(unix)]
        identity: (m.ino(), m.ctime(), m.ctime_nsec()),
    })
}

struct Watch {
    key: Key,
    files: Vec<(String, Option<Info>)>,
    report: TexReport,
    checked: Instant,
    stable: bool,
}

static RECENT: Mutex<VecDeque<Arc<Watch>>> = Mutex::new(VecDeque::new());
const RECHECK: Duration = Duration::from_secs(30);

pub(in super::super) fn tracked(
    project: &Project,
    request: Request,
    base: &str,
) -> Result<TexReport> {
    let key = Key {
        root: project.root.clone(),
        private: project.private.clone(),
        library: project.library.clone(),
        path: request.path.clone(),
        base: base.into(),
    };
    let old = RECENT
        .lock()
        .unwrap()
        .iter()
        .find(|w| w.key == key)
        .cloned();
    // No disk activity while the process-wide cache is locked.
    if let Some(w) = &old {
        if w.stable
            && w.checked.elapsed() < RECHECK
            && w.files
                .iter()
                .all(|(name, before)| inspect(project, name) == *before)
        {
            return Ok(w.report.clone());
        }
    }
    let data = super::super::synchronize(project, request, Some(base), || ())?;
    let inputs = data["inputs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    if inputs.is_empty() || inputs.iter().map(|s| s.len()).sum::<usize>() > 256 * 1024 {
        return Ok(serde_json::from_value(data)?);
    }
    let files = inputs
        .into_iter()
        .map(|path| (path.to_owned(), inspect(project, path)))
        .collect();
    let report = serde_json::from_value(data)?;
    // A replacement may land between the first content read and the first
    // metadata sample. Require two matching observations before taking hits.
    let stable = old.is_some_and(|w| {
        w.files == files
            && matches!((&w.report, &report),
            (TexReport::Tracked {version:a,..}, TexReport::Tracked {version:b,..}) if a == b)
    });
    let entry = Arc::new(Watch {
        key,
        files,
        report,
        checked: Instant::now(),
        stable,
    });
    let mut recent = RECENT.lock().unwrap();
    recent.retain(|w| w.key.root != project.root || w.key.path != entry.key.path);
    if recent.len() >= 16 {
        recent.pop_front();
    }
    recent.push_back(entry.clone());
    Ok(entry.report.clone())
}
