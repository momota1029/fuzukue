//! A run-local board. Only the coordinator updates it. No file contents,
//! reports or model-generated commands are relayed to other providers.
use super::Assignment;
use anyhow::{ensure, Result};
use fuzukue_v3::{office::overlap, Worker};
use serde::Serialize;
use std::{
    fs::File,
    io::{Seek, Write},
    path::Path,
    sync::Mutex,
};

// Legacy dispatchers do not supply paths. Preserve their existing scheduling.
// When paths are available, collapse connected groups, including a later task
// that bridges two previously disjoint assignments.
pub(super) fn consolidate(tasks: &mut Vec<Assignment>) -> Result<()> {
    for job in tasks.iter_mut() {
        ensure!(job.paths.len() <= 32, "担当範囲が多すぎます");
        for path in &mut job.paths {
            *path = path.trim_end_matches('/').to_owned();
            ensure!(
                fuzukue_v3::office::valid_area(path),
                "担当範囲はリポジトリ内の相対パスで指定してください"
            );
        }
        job.paths.sort();
        job.paths.dedup();
    }
    let mut i = 0;
    while i < tasks.len() {
        if !tasks[i].paths.is_empty() {
            while let Some(j) = (i + 1..tasks.len())
                .find(|&j| !tasks[j].paths.is_empty() && overlap(&tasks[i].paths, &tasks[j].paths))
            {
                let other = tasks.remove(j);
                let job = &mut tasks[i];
                job.task.push('\n');
                job.task.push_str(&other.task);
                job.paths.extend(other.paths);
                job.paths.sort();
                job.paths.dedup();
            }
        }
        i += 1;
    }
    Ok(())
}

#[derive(Serialize)]
struct Card {
    id: usize,
    model: String,
    task: String,
    paths: Vec<String>,
    state: &'static str,
}

struct State {
    cards: Vec<Card>,
    files: Vec<File>,
}
pub(super) struct Board(Mutex<State>);

impl Board {
    pub(super) fn new(workers: &[Worker]) -> Self {
        let cards = workers
            .iter()
            .enumerate()
            .map(|(id, w)| Card {
                id,
                model: w.model.clone(),
                task: w.task.clone(),
                paths: w.paths.clone(),
                state: "queued",
            })
            .collect();
        Self(Mutex::new(State {
            cards,
            files: vec![],
        }))
    }

    pub(super) fn snapshot(&self) -> serde_json::Value {
        serde_json::json!(self.0.lock().unwrap().cards)
    }

    pub(super) fn replace(&self, index: usize, model: &str, root: Option<&Path>) -> Result<()> {
        self.0.lock().unwrap().cards[index].model = model.into();
        self.update(index, "assisting", root)
    }

    pub(super) fn update(
        &self,
        index: usize,
        status: &'static str,
        codex_root: Option<&Path>,
    ) -> Result<()> {
        // Create before the CLI has access. Never reopen through a path which
        // could since have been replaced by a symlink in the worker checkout.
        let file = codex_root
            .map(|root| File::create_new(root.join(".git/fuzukue-board.json")))
            .transpose()?;
        let mut state = self.0.lock().unwrap();
        if let Some(file) = file {
            state.files.push(file);
        }
        if state.cards[index].state == status {
            return Ok(());
        }
        state.cards[index].state = status;
        let snapshot = serde_json::to_vec(&state.cards)?;
        // A closed or discarded copy does not impede the other workers.
        state.files.retain_mut(|file| {
            file.rewind()
                .and_then(|_| file.write_all(&snapshot))
                .and_then(|_| file.set_len(snapshot.len() as u64))
                .is_ok()
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn task(name: &str, paths: &[&str]) -> Assignment {
        Assignment {
            task: name.to_owned(),
            choice: 0,
            paths: paths.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn connected_areas_go_to_one_worker() {
        let mut jobs = vec![
            task("code", &["src/code.rs"]),
            task("docs", &["doc"]),
            task("both", &["src/", "doc/note.md"]),
            task("unrelated", &["docs"]),
            task("legacy", &[]),
        ];
        consolidate(&mut jobs).unwrap();
        assert_eq!(jobs.len(), 3);
        assert!(jobs[0].task.contains("docs") && jobs[0].task.contains("both"));
        assert_eq!(jobs[1].task, "unrelated");
        for bad in ["../file", "/etc", "C:/path", ".git/data", "src/*"] {
            assert!(consolidate(&mut vec![task("bad", &[bad])]).is_err());
        }
    }

    #[test]
    fn live_updates_use_the_original_handle() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join(".git");
        std::fs::create_dir(&dir)?;
        let board = Board::new(&[Worker::default(), Worker::default()]);
        board.update(0, "running", Some(root.path()))?;
        let path = dir.join("fuzukue-board.json");
        board.update(1, "failed", None)?;
        let snapshot: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert_eq!(snapshot[1]["state"], "failed");
        std::fs::rename(&path, dir.join("old"))?;
        std::fs::write(&path, "untouched")?;
        board.update(0, "done", None)?;
        assert_eq!(std::fs::read_to_string(&path)?, "untouched");
        Ok(())
    }
}
