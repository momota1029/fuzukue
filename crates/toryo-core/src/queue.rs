//! Durable FIFO integration requests. The owner drives one queue step per call.
use crate::git_result::{checked, oid};
use crate::store::{JobEntry, WorkspaceEntry};
use crate::*;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueStatus {
    Pending,
    Conflict,
    Failed,
    Promoted,
    Repairing,
    Returned,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trial {
    pub base: CommitId,
    pub git: GitResult,
    pub log_directory: PathBuf,
    pub conflict: bool,
    pub test: Option<BuildReport>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueItem {
    pub id: String,
    pub workspace: WorkspaceId,
    pub target: String,
    pub job: JobId,
    pub candidate: CommitId,
    #[serde(default)]
    pub repair_job: Option<JobId>,
    #[serde(default)]
    pub resolution: Option<CommitId>,
    pub test: TestSpec,
    pub status: QueueStatus,
    pub attempts: Vec<Trial>,
    pub message: String,
}

impl QueueItem {
    pub(crate) fn can_repair(&self) -> bool {
        matches!(self.status, QueueStatus::Conflict | QueueStatus::Failed)
            && self.repair_job.is_none()
    }

    fn on_failure(&self, status: QueueStatus) -> QueueStatus {
        if self.repair_job.is_some() {
            QueueStatus::Returned
        } else {
            status
        }
    }
}

impl ToryoCore {
    pub fn enqueue(
        &self,
        actor: &ActorId,
        job: &JobId,
        target: String,
        test: TestSpec,
    ) -> Result<QueueItem, Error> {
        test.validate()?;
        let mut rt = self.inner.lock()?;
        let entry = rt.state.job(actor, job)?;
        let ws = rt.state.workspace(actor, &entry.job.ws)?;
        let root = &ws.workspace.root;
        git::verify(root, &ws.identity)?;
        let reference = format!("refs/heads/{target}");
        if !git::command(root)
            .args(["check-ref-format", &reference])
            .status()?
            .success()
        {
            return Err(Error::InvalidInput);
        }
        let _ = tip(root, &reference)?;
        if let Some(old) = rt
            .state
            .queue
            .values()
            .find(|q| q.job == *job && q.target == target)
        {
            return if old.test == test {
                Ok(old.clone())
            } else {
                Err(Error::RequestConflict)
            };
        }
        let git = self.inner.store.published(entry)?;
        let mut state = rt.state.clone();
        let item = QueueItem {
            id: state.allocate("integration"),
            job: job.clone(),
            workspace: entry.job.ws.clone(),
            target,
            candidate: git.commit.clone(),
            repair_job: None,
            resolution: None,
            test,
            status: QueueStatus::Pending,
            attempts: Vec::new(),
            message: String::new(),
        };
        state.queue.insert(item.id.clone(), item.clone());
        self.inner.commit(&mut rt, state)?;
        Ok(item)
    }

    pub fn queue(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        target: &str,
    ) -> Result<Vec<QueueItem>, Error> {
        let rt = self.inner.lock()?;
        rt.state.workspace(actor, workspace)?;
        Ok(rt
            .state
            .queue
            .values()
            .filter(|q| &q.workspace == workspace && q.target == target)
            .cloned()
            .collect())
    }

    pub fn integrate_next(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        target: &str,
    ) -> Result<Option<QueueItem>, Error> {
        let key = (workspace.clone(), target.to_owned());
        let stop = StopToken::default();
        let (ws, entry, mut item) = {
            let mut rt = self.inner.lock()?;
            let ws = rt.state.workspace(actor, workspace)?.clone();
            if rt.shutting_down || ws.workspace.state != WorkspaceState::Open {
                return Err(Error::WorkspaceClosed);
            }
            if rt.integrating.contains_key(&key) {
                return Err(Error::WorkspaceBusy);
            }
            let Some(item) = rt
                .state
                .queue
                .values()
                .find(|q| {
                    &q.workspace == workspace
                        && q.target == target
                        && !matches!(q.status, QueueStatus::Promoted | QueueStatus::Returned)
                })
                .cloned()
            else {
                return Ok(None);
            };
            if matches!(item.status, QueueStatus::Conflict | QueueStatus::Failed) {
                return Ok(Some(item));
            }
            let entry = rt.state.job(actor, &item.job)?.clone();
            rt.integrating.insert(key.clone(), stop.clone());
            (ws, entry, item)
        };
        let result = self.integrate(&ws, &entry, &mut item, &stop);
        let mut rt = self.inner.lock()?;
        rt.integrating.remove(&key);
        self.inner.notify_changed();
        result?;
        Ok(Some(item))
    }

    pub(crate) fn record_queue(&self, item: &QueueItem) -> Result<(), Error> {
        let mut rt = self.inner.lock()?;
        let mut state = rt.state.clone();
        state.queue.insert(item.id.clone(), item.clone());
        self.inner.commit(&mut rt, state)
    }

    fn integrate(
        &self,
        ws: &WorkspaceEntry,
        entry: &JobEntry,
        item: &mut QueueItem,
        stop: &StopToken,
    ) -> Result<(), Error> {
        let root = &ws.workspace.root;
        git::verify(root, &ws.identity)?;
        let reference = format!("refs/heads/{}", item.target);
        if item.status == QueueStatus::Repairing && !self.collect_repair(ws, item)? {
            return Ok(());
        }
        let candidate = item.resolution.as_ref().unwrap_or(&item.candidate);
        let base = tip(root, &reference)?;
        if let Some(trial) = item
            .attempts
            .last()
            .filter(|t| t.test.as_ref().is_some_and(|r| r.passed))
        {
            if trial.git.commit == base || trial.base == base {
                return self.promote(ws, item, &reference, stop);
            }
        }
        let logs = self
            .inner
            .store
            .job(entry)
            .join("integration")
            .join(&item.id);
        fs::create_dir_all(&logs)?;
        let directory = tempfile::Builder::new()
            .prefix("trial-")
            .tempdir_in(&logs)?
            .keep();
        let merge = git::command(root)
            .args([
                "merge-tree",
                "--write-tree",
                "--messages",
                &base.0,
                &candidate.0,
            ])
            .output()?;
        fs::write(directory.join("merge.stdout"), &merge.stdout)?;
        fs::write(directory.join("merge.stderr"), &merge.stderr)?;
        let conflict = merge.status.code() == Some(1);
        if !merge.status.success() && !conflict {
            item.message = format!("Git merge failed. See {}", directory.display());
            item.status = QueueStatus::Returned;
            return self.record_queue(item);
        }
        let tree = std::str::from_utf8(
            merge
                .stdout
                .split(|b| *b == b'\n')
                .next()
                .unwrap_or_default(),
        )
        .map_err(|_| Error::InvalidRoot)?;
        if tree.len() != base.0.len() || !tree.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::InvalidRoot);
        }
        let mut cmd = git::command(root);
        cmd.args([
            "-c",
            "user.name=Toryo",
            "-c",
            "user.email=toryo@localhost",
            "commit-tree",
            tree,
            "-p",
            &base.0,
        ]);
        if *candidate != base {
            cmd.args(["-p", &candidate.0]);
        }
        let commit = CommitId(oid(cmd
            .arg("-m")
            .arg(format!("Integrate {} into {}", item.job.0, item.target)))?);
        let trial_ref = format!(
            "refs/toryo/trials/{}/{}/{}",
            entry.directory,
            item.id,
            directory.file_name().unwrap().to_string_lossy()
        );
        checked(git::command(root).args(["update-ref", &trial_ref, &commit.0, ""]))?;
        item.attempts.push(Trial {
            base,
            git: GitResult {
                reference: trial_ref,
                commit: commit.clone(),
                changed_paths: Vec::new(),
                preexisting_paths: Vec::new(),
            },
            conflict,
            log_directory: directory.clone(),
            test: None,
        });
        item.message.clear();
        if conflict {
            item.status = item.on_failure(QueueStatus::Conflict);
            item.message = "Merge conflict. The trial contains Git's conflict result.".into();
        }
        self.record_queue(item)?;
        if conflict {
            return Ok(());
        }
        let stage = tempfile::tempdir_in(&directory)?;
        let source = stage.path().join("source");
        match materialize(ws, &commit, &source) {
            Ok(_) => {}
            Err(error @ (Error::InputRefused { .. } | Error::OutsideWorkspace)) => {
                item.status = QueueStatus::Returned;
                item.message = format!("Trial input refused. {error}");
                return self.record_queue(item);
            }
            Err(error) => return Err(error),
        }
        let (report, _copy) = self.inner.test_tree(
            entry,
            &source,
            &directory,
            &item.test,
            stop,
            ws.workspace.settings.allow_network,
        )?;
        let passed = report.passed;
        item.attempts.last_mut().unwrap().test = Some(report);
        if !passed {
            item.status = item.on_failure(QueueStatus::Failed);
            item.message = "Trial tests failed.".into();
        }
        self.record_queue(item)?;
        if passed {
            self.promote(ws, item, &reference, stop)?;
        }
        Ok(())
    }

    fn promote(
        &self,
        ws: &WorkspaceEntry,
        item: &mut QueueItem,
        reference: &str,
        stop: &StopToken,
    ) -> Result<(), Error> {
        let root = &ws.workspace.root;
        git::verify(root, &ws.identity)?;
        let trial = item.attempts.last().ok_or(Error::InvalidInput)?;
        let target = tip(root, reference)?;
        if target == trial.git.commit {
            item.status = QueueStatus::Promoted;
        } else if stop.reason().is_some()
            || self.get_workspace(&ws.owner, &ws.workspace.id)?.state != WorkspaceState::Open
        {
            item.message = "Workspace closed before promotion.".into();
        } else if target != trial.base {
            item.message = "Target moved. Run the queue again to rebuild on its new tip.".into();
        } else if checked_out(root, reference)? {
            item.message =
                "Target is checked out. Release the branch and run the queue again.".into();
        } else {
            checked(git::command(root).args([
                "merge-base",
                "--is-ancestor",
                &target.0,
                &trial.git.commit.0,
            ]))?;
            // Refuse promotion if another writer advanced the target since testing.
            let update = git::command(root)
                .args([
                    "update-ref",
                    "--no-deref",
                    reference,
                    &trial.git.commit.0,
                    &target.0,
                ])
                .output()?;
            if update.status.success() {
                item.status = QueueStatus::Promoted;
                item.message.clear();
            } else {
                item.message = "Target update failed. Inspect the target and retry.".into();
            }
        }
        self.record_queue(item)
    }
}

pub(crate) fn tip(root: &Path, reference: &str) -> Result<CommitId, Error> {
    if git::command(root)
        .args(["symbolic-ref", "-q", reference])
        .output()?
        .status
        .success()
    {
        return Err(Error::InvalidInput);
    }
    oid(git::command(root).args(["rev-parse", "--verify", reference])).map(CommitId)
}

pub(crate) fn checked_out(root: &Path, reference: &str) -> Result<bool, Error> {
    Ok(checkout_count(root, reference)? != 0)
}

pub(crate) fn checkout_count(root: &Path, reference: &str) -> Result<usize, Error> {
    let trees = checked(git::read_command(root).args(["worktree", "list", "--porcelain", "-z"]))?;
    let branch = format!("branch {reference}");
    Ok(trees
        .stdout
        .split(|b| *b == 0)
        .filter(|s| *s == branch.as_bytes())
        .count())
}

/// Inspect the immutable tree, never the checkout. In particular a gitlink's
/// object need not be present in the superproject's object database.
pub(crate) fn commit_inputs(
    ws: &WorkspaceEntry,
    commit: &CommitId,
) -> Result<git::SpecialInputs, Error> {
    let git = || {
        let mut command = git::read_command(&ws.workspace.root);
        command.env("GIT_NO_REPLACE_OBJECTS", "1");
        command
    };
    let names = checked(git().args(["ls-tree", "-rz", &commit.0]))?;
    let mut special = git::SpecialInputs::default();
    for record in names.stdout.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let (header, name) = git::split_record(record)?;
        let path = paths::git_path(name.to_vec())?;
        let kind = git::input_kind(header);
        if !paths::relative(&path) {
            return Err(git::refused(&path, kind));
        }
        if kind == InputKind::Gitlink || crate::build_copies::generated(&path) {
            special.excluded.insert(path, kind);
            continue;
        }
        if git::excluded_input(&ws.workspace.settings, &path) {
            return Err(git::refused(&path, kind));
        }
        special.record_parents(&path);
        if kind == InputKind::Symlink {
            let oid = header
                .strip_prefix(b"120000 blob ")
                .ok_or(Error::InvalidRoot)?;
            let oid = std::str::from_utf8(oid).map_err(|_| Error::InvalidRoot)?;
            let text = checked(git().args(["cat-file", "blob", oid]))
                .map_err(|_| git::refused(&path, kind))?
                .stdout;
            if text.is_empty() || text.contains(&0) {
                return Err(git::refused(&path, kind));
            }
            let target = paths::git_path(text).map_err(|_| git::refused(&path, kind))?;
            special.links.insert(
                path,
                git::Link {
                    target,
                    #[cfg(windows)]
                    directory: false,
                },
            );
        }
    }
    special.filter(&ws.workspace.settings);
    Ok(special)
}

/// Check out the tree with a disposable index. Git metadata stays outside the source.
pub(crate) fn materialize(
    ws: &WorkspaceEntry,
    commit: &CommitId,
    into: &Path,
) -> Result<Vec<ExcludedInput>, Error> {
    git::verify(&ws.workspace.root, &ws.identity)?;
    let special = commit_inputs(ws, commit)?;
    fs::create_dir(into)?;
    let private = tempfile::tempdir_in(into.parent().ok_or(Error::Unavailable)?)?;
    let index = private.path().join("index");
    let git = || {
        let mut command = git::command_with_index(into, &ws.identity.common, &index);
        command.env("GIT_NO_REPLACE_OBJECTS", "1");
        command
    };
    checked(git().args(["read-tree", &commit.0]))?;
    // Keep all links out of checkout-index. Write the checked link text only
    // after checkout, independently of Git's core.symlinks setting.
    let mut outputs = Vec::new();
    for path in special.excluded.keys().chain(special.links.keys()) {
        outputs.extend_from_slice(path.as_os_str().as_encoded_bytes());
        outputs.push(0);
    }
    if !outputs.is_empty() {
        use std::io::Write;
        use std::process::Stdio;
        let mut child = git().args(["update-index", "--force-remove", "-z", "--stdin"])
            .stdin(Stdio::piped()).spawn()?;
        let written = child.stdin.take().ok_or(Error::Unavailable)?.write_all(&outputs);
        let status = child.wait()?;
        written?;
        if !status.success() {
            return Err(Error::Unavailable);
        }
    }
    checked(git().args(["checkout-index", "--all"]))?;
    special.write_links(into)?;
    Ok(special.exclusions())
}
