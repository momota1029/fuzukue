//! Local-only reader. Never attach to a running CLI, copy a session file,
//! or import hidden prompts, tools, reasoning, images or partial output.
use anyhow::{ensure, Context, Result};
use fuzukue_v3::office::Exchange;
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};

const MAX_LINE: u64 = 1024 * 1024;
const MAX_LOG: u64 = 128 * 1024 * 1024;
const MAX_SESSIONS: usize = 80;

#[derive(Clone, Debug)]
pub(super) struct Session {
    pub title: String,
    pub path: PathBuf,
    root: PathBuf,
}

fn collect(folder: &Path, depth: u8, files: &mut Vec<(SystemTime, PathBuf)>) -> Result<()> {
    // Codex keeps rollouts in YYYY/MM/DD. Restrict traversal to that tree.
    for item in fs::read_dir(folder)? {
        let item = item?;
        let kind = item.file_type()?;
        let name = item.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if kind.is_dir()
            && depth < 3
            && name.len() == if depth == 0 { 4 } else { 2 }
            && name.bytes().all(|b| b.is_ascii_digit())
        {
            collect(&item.path(), depth + 1, files)?;
        } else if kind.is_file() && name.starts_with("rollout-") && name.ends_with(".jsonl") {
            files.push((item.metadata()?.modified()?, item.path()));
        }
    }
    Ok(())
}

fn scan(path: &Path, max: u64, mut emit: impl FnMut(&str, &str) -> bool) -> Result<()> {
    let mut reader = BufReader::new(File::open(path)?.take(max));
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        if buf.last() != Some(&b'\n') {
            if buf.len() as u64 == MAX_LINE {
                reader.skip_until(b'\n')?;
            }
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Value>(&buf) else {
            continue;
        };
        if record["type"] != "event_msg" {
            continue;
        }
        let event = &record["payload"];
        let Some(kind) = event["type"].as_str() else {
            continue;
        };
        if !matches!(kind, "user_message" | "agent_message")
            || (kind == "agent_message"
                && !event["phase"].is_null()
                && event["phase"] != "final_answer")
        {
            continue;
        }
        let Some(text) = event["message"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.contains('\0'))
        else {
            continue;
        };
        if !emit(kind, text) {
            break;
        }
    }
    Ok(())
}

fn discover(root: &Path) -> Result<Vec<Session>> {
    if !root.try_exists()? {
        return Ok(vec![]);
    }
    let root = root.canonicalize()?;
    let mut files = vec![];
    collect(&root, 0, &mut files)?;
    files.sort_unstable_by(|a, b| b.cmp(a));
    let mut sessions = vec![];
    for (_, path) in files.into_iter().take(MAX_SESSIONS) {
        let mut title = String::new();
        if scan(&path, 512 * 1024, |kind, text| {
            if kind == "user_message" {
                title = text
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(64)
                    .collect();
                return false;
            }
            true
        })
        .is_err()
        {
            continue;
        }
        if title.is_empty() {
            title = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
        }
        sessions.push(Session {
            title,
            path,
            root: root.clone(),
        });
    }
    Ok(sessions)
}

pub(super) fn recent() -> Result<Vec<Session>> {
    let home = std::env::var_os("CODEX_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|dir| dir.join(".codex")))
        .context("Codex home")?;
    discover(&home.join("sessions"))
}

pub(super) fn load(session: &Session) -> Result<Vec<Exchange>> {
    let path = &session.path;
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && path.canonicalize()? == *path && path.starts_with(&session.root),
        "Codex session moved"
    );
    ensure!(meta.len() <= MAX_LOG, "Codex session exceeds 128 MiB");
    let mut pairs: Vec<Exchange> = vec![];
    let mut size = 0;
    scan(path, MAX_LOG, |kind, text| {
        if kind == "user_message" {
            pairs.push(Exchange {
                message: text.to_string(),
                reply: String::new(),
            });
        } else if let Some(last) = pairs.last_mut() {
            if !last.reply.is_empty() {
                last.reply.push_str("\n\n");
            }
            last.reply.push_str(text);
        } else {
            return true;
        }
        size += text.len();
        size <= 2 * 1024 * 1024 && pairs.len() <= 2048
    })?;
    ensure!(!pairs.is_empty(), "No visible Codex messages");
    ensure!(
        pairs.len() <= 2048 && serde_json::to_vec(&pairs)?.len() <= 2 * 1024 * 1024,
        "Codex transcript exceeds 2048 turns or 2 MiB"
    );
    Ok(pairs)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_visible_codex_text_and_no_partial_tail() -> Result<()> {
        let d = tempfile::tempdir()?;
        let dir = d.path().join("2026/10/14");
        fs::create_dir_all(&dir)?;
        fs::write(
            dir.join("rollout-session.jsonl"),
            r#"{"type":"session_meta","payload":{"key":"none"}}
{"type":"response_item","payload":{"type":"message","role":"user","content":"injected instructions"}}
{"type":"event_msg","payload":{"type":"user_message","message":"Visible request","images":["private"]}}
{"type":"event_msg","payload":{"type":"agent_message","phase":"commentary","message":"intermediate"}}
{"type":"event_msg","payload":{"type":"agent_reasoning","message":"never copy"}}
{"type":"event_msg","payload":{"type":"agent_message","phase":"final_answer","message":"Result"}}
{"type":"event_msg","payload":{"type":"user_message","message":"Next"}}
{"type":"event_msg","payload":{"type":"agent_message","message":"partial"#,
        )?;
        fs::write(dir.join("other.jsonl"), "")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("other.jsonl"), dir.join("rollout-link.jsonl"))?;
        let sessions = discover(d.path())?;
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title, "Visible request");
        let turns = load(&sessions[0])?;
        assert_eq!(
            turns,
            vec![
                Exchange {
                    message: "Visible request".into(),
                    reply: "Result".into()
                },
                Exchange {
                    message: "Next".into(),
                    reply: String::new()
                }
            ]
        );
        Ok(())
    }
}
