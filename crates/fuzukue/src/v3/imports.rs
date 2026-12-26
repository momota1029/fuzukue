//! Local session discovery and provenance. Only Preview::action crosses the wire.
use super::{claude_import, codex_import};
use anyhow::{ensure, Context, Result};
use fuzukue_v3::office::{Action, Exchange};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const PER_PAGE: usize = 40;
const MAX_INDEX: u64 = 8 * 1024 * 1024;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    #[default]
    Codex,
    Claude,
}

#[derive(Default)]
pub(super) struct Page {
    pub source: Source,
    pub start: usize,
    pub total: usize,
    pub items: Vec<Session>,
}

#[derive(Clone)]
pub(super) enum Session {
    Codex(codex_import::Session),
    Claude {
        path: PathBuf,
        title: String,
        origin: Origin,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Origin {
    session_id: String,
    legacy_threads: BTreeSet<String>,
}

pub(super) struct Preview {
    pub title: String,
    pub turns: Vec<Exchange>,
    pub origin: Option<Origin>,
}

impl Preview {
    pub fn action(&self) -> Action {
        let title = self.title.clone();
        let turns = self.turns.clone();
        if self.origin.is_some() {
            Action::ImportClaude { title, turns }
        } else {
            Action::Import { title, turns }
        }
    }
}

impl Session {
    pub fn label(&self) -> (&str, String) {
        match self {
            Self::Codex(s) => (&s.title, s.path.to_string_lossy().into_owned()),
            Self::Claude { title, origin, .. } => {
                let mut ids = origin.legacy_threads.iter().cloned().collect::<Vec<_>>();
                ids.push(origin.session_id.clone());
                (title, ids.join("  ·  "))
            }
        }
    }

    pub fn preview(self) -> Result<Preview> {
        match self {
            Self::Codex(s) => Ok(Preview {
                turns: codex_import::load(&s)?,
                title: s.title,
                origin: None,
            }),
            Self::Claude { path, origin, .. } => {
                ensure!(
                    path.symlink_metadata()?.is_file() && path.canonicalize()? == path,
                    "Claude session moved"
                );
                let turns = claude_import::load(&path, &origin.session_id)?;
                // Derive the title from the actual preview, never a filename or
                // a possibly stale snippet from discovery.
                let title = turns
                    .first()
                    .context("No Claude messages")?
                    .message
                    .trim()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(64)
                    .collect();
                Ok(Preview {
                    title,
                    turns,
                    origin: Some(origin),
                })
            }
        }
    }
}

fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

type ThreadIndex = BTreeMap<String, BTreeSet<String>>;

#[derive(Deserialize)]
struct Record {
    claude_session_id: Option<String>,
    #[serde(default)]
    previous_sessions: Vec<Previous>,
}

#[derive(Deserialize)]
struct Previous {
    backend: String,
    id: String,
}

fn records(path: &Path) -> Option<BTreeMap<String, Record>> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_INDEX {
        return None;
    }
    serde_json::from_reader(fs::File::open(path).ok()?.take(MAX_INDEX)).ok()
}

// Only the two known index names and the workspace layout from the old
// server. Nothing in the index is interpreted as a path or a CLI argument.
fn index_folder(folder: &Path, index: &mut ThreadIndex) {
    let mut by_thread = records(&folder.join("sessions.json")).unwrap_or_default();
    if let Some(new) = records(&folder.join("thread-sessions.json")) {
        by_thread.extend(new);
    }
    for (thread, record) in by_thread {
        if !thread.starts_with("thread-")
            || thread.len() > 160
            || thread.chars().any(char::is_control)
        {
            continue;
        }
        let previous = record
            .previous_sessions
            .into_iter()
            .filter(|s| s.backend == "claude")
            .map(|s| s.id);
        for id in record
            .claude_session_id
            .into_iter()
            .chain(previous)
            .filter(|s| uuid(s))
        {
            index.entry(id).or_default().insert(thread.clone());
        }
    }
}

fn directories(root: &Path) -> impl Iterator<Item = PathBuf> {
    root.symlink_metadata()
        .ok()
        .filter(|m| m.is_dir())
        .and_then(|_| fs::read_dir(root).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
}

fn thread_index(state: &Path) -> ThreadIndex {
    let mut index = ThreadIndex::new();
    for project in directories(state) {
        index_folder(&project, &mut index);
        for workspace in directories(&project.join("workspaces")) {
            index_folder(&workspace, &mut index);
        }
    }
    index
}

impl Page {
    pub fn read(source: Source, start: usize) -> Result<Self> {
        if source == Source::Codex {
            let items: Vec<_> = codex_import::recent()?
                .into_iter()
                .map(Session::Codex)
                .collect();
            return Ok(Self {
                total: items.len(),
                items,
                ..Default::default()
            });
        }
        let home = dirs::home_dir().context("Home directory")?;
        let root = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".claude"));
        let state = std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/state"));
        Self::claude(&root.join("projects"), &state.join("fuzukue"), start)
    }

    pub fn next(&self) -> usize {
        self.start + self.items.len()
    }

    pub fn previous(&self) -> usize {
        self.start.saturating_sub(PER_PAGE)
    }

    fn claude(root: &Path, state: &Path, start: usize) -> Result<Self> {
        let mut page = Self {
            source: Source::Claude,
            ..Default::default()
        };
        if !root.try_exists()? || !root.symlink_metadata()?.is_dir() {
            return Ok(page);
        }
        let index = thread_index(state);
        let mut files = vec![];
        // Never recurse into subagents/ or follow symlinked projects/logs.
        for project in directories(&root.canonicalize()?) {
            let Ok(entries) = fs::read_dir(project) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(id) = path
                    .file_name()
                    .and_then(|p| p.to_str())
                    .and_then(|n| n.strip_suffix(".jsonl"))
                    .filter(|id| uuid(id))
                else {
                    continue;
                };
                let Ok(meta) = entry.metadata() else { continue };
                if meta.is_file() {
                    files.push((
                        index.contains_key(id),
                        meta.modified().ok(),
                        id.to_owned(),
                        path,
                    ));
                }
            }
        }
        files.sort_unstable_by(|a, b| b.cmp(a));
        page.total = files.len();
        page.start = start.min(page.total.saturating_sub(1) / PER_PAGE * PER_PAGE);
        for (_, _, session_id, path) in files.into_iter().skip(page.start).take(PER_PAGE) {
            let title = claude_import::title(&path, &session_id)
                .ok()
                .flatten()
                .unwrap_or_else(|| "Claude Code".to_owned());
            let legacy_threads = index.get(&session_id).cloned().unwrap_or_default();
            page.items.push(Session::Claude {
                path,
                title,
                origin: Origin {
                    session_id,
                    legacy_threads,
                },
            });
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SESSION: &str = "01234567-89ab-cdef-0123-456789abcdef";
    const OTHER: &str = "11234567-89ab-cdef-0123-456789abcdef";

    #[test]
    fn copied_text_does_not_contain_legacy_context_or_local_ids() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("projects");
        let folder = root.join("-project");
        let state = temp.path().join("state");
        let workspace = state.join("project/workspaces/extra");
        fs::create_dir_all(&folder)?;
        fs::create_dir_all(&workspace)?;
        fs::write(
            workspace.join("sessions.json"),
            json!({
                "thread-example": {"claude_session_id": OTHER},
                "thread-original": {"claude_session_id": SESSION}
            })
            .to_string(),
        )?;
        fs::write(
            workspace.join("thread-sessions.json"),
            json!({
                "thread-example": {"claude_session_id": null, "previous_sessions": [
                    {"backend":"codex", "id": OTHER},
                    {"backend":"claude", "id": SESSION}
                ]}
            })
            .to_string(),
        )?;
        let input = "(secretaire) Current thread attachments\nprivate\n\nTurn input:\nThe previous session could not be resumed. Previous summary.\n\nNew message:\nVisible question";
        let ask = json!({"sessionId": SESSION, "type":"user", "message": {"role":"user", "content":[
            {"type":"text","text":"[secretaire usage note] internal"},
            {"type":"text","text":input},
            {"type":"text","text":"App-attached guidance (not user text):private"},
            {"type":"text","text":"private memory"}
        ]}});
        let reply = json!({"sessionId": SESSION, "type":"assistant", "message":{"role":"assistant","content":"Visible reply","stop_reason":"end_turn"}});
        let path = folder.join(format!("{SESSION}.jsonl"));
        fs::write(&path, format!("{ask}\n{reply}\n"))?;
        fs::write(folder.join(format!("{OTHER}.jsonl")), "")?;
        let page = Page::claude(&root, &state, 0)?;
        assert_eq!(page.total, 2);
        let (title, ids) = page.items[0].label();
        assert_eq!(title, "Visible question");
        assert!(ids.contains("thread-original") && ids.contains("thread-example"));
        assert_eq!(page.items[1].label().1, OTHER);
        let preview = page.items[0].clone().preview()?;
        fs::write(&path, "replaced after preview\n")?;
        assert_eq!(
            serde_json::to_value(preview.action())?,
            json!({
                "kind":"import_claude", "title":"Visible question",
                "turns":[{"message":"Visible question","reply":"Visible reply"}]
            })
        );
        assert!(page.items[0].clone().preview().is_err());
        Ok(())
    }

    #[test]
    fn unmapped_sessions_are_paged_and_nested_or_linked_logs_are_ignored() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("projects");
        let folder = root.join("-demo");
        let state = temp.path().join("missing");
        fs::create_dir_all(folder.join("subagents"))?;
        fs::write(folder.join("other.jsonl"), "")?;
        fs::write(folder.join(format!("subagents/{SESSION}.jsonl")), "")?;
        for i in 0..=PER_PAGE {
            fs::write(
                folder.join(format!("00000000-0000-0000-0000-{i:012x}.jsonl")),
                "",
            )?;
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                folder.join("other.jsonl"),
                folder.join(format!("{OTHER}.jsonl")),
            )?;
            std::os::unix::fs::symlink(folder.join("subagents"), root.join("link"))?;
        }
        let first = Page::claude(&root, &state, 0)?;
        assert_eq!(first.total, PER_PAGE + 1);
        let last = Page::claude(&root, &state, first.next())?;
        assert_eq!(last.previous(), 0);
        assert_eq!(last.next(), first.total);
        assert_eq!(last.items.len(), 1);
        assert!(first
            .items
            .iter()
            .all(|s| s.label().1 != last.items[0].label().1));
        Ok(())
    }
}
