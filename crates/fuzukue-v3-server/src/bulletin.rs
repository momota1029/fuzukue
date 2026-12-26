//! Coordination is opt-in via explicit relative paths. No user messages,
//! host paths, conversation titles, prompts or reports cross chat boundaries.
use super::{store, Store};
use anyhow::Result;
use fuzukue_v3::office::{overlap, valid_area};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Running,
    Done,
    Interrupted,
    Decision,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Notice {
    paths: Vec<String>,
    state: State,
}

impl Store {
    fn notices(&self, roots: &[PathBuf]) -> Result<(PathBuf, Vec<Notice>)> {
        let file = self
            .home
            .join(format!("claims-{}.json", store::key(&roots)?));
        let mut entries = vec![];
        if file.try_exists()? {
            store::regular(&file, 256 * 1024)?;
            entries = serde_json::from_slice(&fs::read(&file)?)?;
            entries.retain(|notice: &Notice| {
                !notice.paths.is_empty()
                    && notice.paths.len() <= 16
                    && notice.paths.iter().all(|p| valid_area(p))
            });
        }
        Ok((file, entries))
    }

    pub(super) fn bulletin(&self, roots: &[PathBuf], paths: &[String]) -> String {
        if roots.is_empty() || paths.is_empty() {
            return String::new();
        }
        let mut entries = self
            .command_roots
            .values()
            .filter(|claim| claim.roots == roots && !claim.paths.is_empty())
            .map(|claim| Notice {
                paths: claim.paths.clone(),
                state: State::Running,
            })
            .collect::<Vec<_>>();
        entries.sort_by(|a, b| a.paths.cmp(&b.paths));
        if let Ok((_, history)) = self.notices(roots) {
            entries.extend(history.into_iter().take(8));
        }
        // Leave room for the actual assignment even on very large boards.
        let mut wire = Vec::new();
        let mut remaining = 8192;
        for notice in entries {
            let row = serde_json::to_string(&notice).unwrap_or_default();
            if row.len() <= remaining {
                remaining -= row.len();
                wire.push(row);
            }
        }
        format!("[{}]", wire.join(","))
    }

    pub(super) fn release_claim(&mut self, file: &str, turn: &str) -> Result<()> {
        let Some(claim) = self.command_roots.remove(file) else {
            return Ok(());
        };
        if claim.paths.is_empty() {
            return Ok(());
        }
        let state = match self
            .cached(file)?
            .room(file, "")
            .and_then(|r| r.turns.last())
        {
            Some(last) if last.id == turn && last.needs_input => State::Decision,
            Some(last)
                if last.id == turn && last.phase == fuzukue_v3::Phase::Done && !last.stopped =>
            {
                State::Done
            }
            _ => State::Interrupted,
        };
        let (path, mut entries) = self.notices(&claim.roots)?;
        entries.retain(|item| !overlap(&item.paths, &claim.paths));
        entries.truncate(15);
        entries.insert(
            0,
            Notice {
                paths: claim.paths,
                state,
            },
        );
        store::replace(&path, &serde_json::to_vec(&entries)?)
    }
}
