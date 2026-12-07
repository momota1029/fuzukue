//! Server-driven integration of immutable worker results into local main.
use crate::git_result::{checked, oid};
use crate::queue::{checked_out, materialize, tip};
use crate::store::{JobEntry, WorkspaceEntry, sync_directory};
use crate::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

const MAIN: &str = "refs/heads/main";

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntegrationConfig {
    pub test: Option<TestSpec>,
    pub branch: Option<String>,
    #[serde(default, with = "crate::paths::many")]
    pub protected_paths: Vec<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResultBundle {
    pub id: String,
    pub git: GitResult,
    pub base: CommitId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationState {
    Pending,
    Promoted,
    Conflict,
    TestsFailed,
    NeedsUser,
}

use fuzukue_server_protocol::IntegrationEvent;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct IntegrationReport {
    pub id: String,
    pub state: IntegrationState,
    pub bundle: Option<ResultBundle>,
    pub events: Vec<IntegrationEvent>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Integration {
    pub(crate) workspace: WorkspaceId,
    pub(crate) job: JobId,
    config: IntegrationConfig,
    pub(crate) report: IntegrationReport,
    attempt: u64,
    trial: Option<Trial>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Trial {
    base: CommitId,
    staging_base: Option<CommitId>,
    candidate: CommitId,
    test_log: Option<String>,
}

impl Integration {
    fn event(&mut self, kind: &str, outcome: Option<&str>, summary: &str) {
        let cursor = self.report.events.len() as u64 + 1;
        let trial = self.trial.as_ref();
        self.report.events.push(IntegrationEvent {
            kind: format!("integration.{kind}"),
            event_id: format!("{}-{cursor}", self.report.id),
            cursor,
            integration_id: self.report.id.clone(),
            job_id: self.job.0.clone(),
            attempt: self.attempt,
            outcome: outcome.map(str::to_owned),
            summary: summary.into(),
            base: trial.map(|trial| trial.base.0.clone()),
            candidate: self
                .report
                .bundle
                .as_ref()
                .map(|bundle| bundle.git.commit.0.clone()),
            result: trial.map(|trial| trial.candidate.0.clone()),
            test_log: trial.and_then(|trial| trial.test_log.clone()),
            bundle_id: self.report.bundle.as_ref().map(|bundle| bundle.id.clone()),
        });
    }

    fn finish(&mut self, state: IntegrationState, outcome: &str, summary: &str) {
        self.report.state = state;
        self.event("outcome", Some(outcome), summary);
    }

    fn marker(&self, entry: &JobEntry) -> String {
        format!(
            "refs/toryo/promotions/{}/{}",
            entry.directory, self.report.id
        )
    }

    fn report_after(&self, cursor: u64) -> IntegrationReport {
        IntegrationReport {
            events: self
                .report
                .events
                .iter()
                .filter(|event| event.cursor > cursor)
                .take(64)
                .cloned()
                .collect(),
            ..self.report.clone()
        }
    }
}

impl ToryoCore {
    /// Enqueue once per job. Polling resumes the oldest pending item for the workspace.
    pub fn integration(
        &self,
        actor: &ActorId,
        job: &JobId,
        config: IntegrationConfig,
        after: u64,
    ) -> Result<IntegrationReport, Error> {
        let (item, ws, entry) = {
            let mut rt = self.inner.lock()?;
            let entry = rt.state.job(actor, job)?.clone();
            let ws = rt.state.workspace(actor, &entry.job.ws)?.clone();
            let item = if let Some(item) =
                rt.state.integrations.values().find(|item| item.job == *job)
            {
                if config != item.config {
                    return Err(Error::RequestConflict);
                }
                item.clone()
            } else {
                if rt.shutting_down {
                    return Err(Error::Unavailable);
                }
                let result = entry.result.as_ref().ok_or(Error::Pending)?;
                if result.end != JobEnd::Exit(0)
                    || result.changed != Some(true)
                    || !entry
                        .worker_reports()
                        .outcome
                        .is_some_and(|report| report.outcome == WorkerOutcomeKind::Succeeded)
                {
                    return Err(Error::InvalidInput);
                }
                let mut state = rt.state.clone();
                let id = state.allocate("promotion");
                let mut item = Integration {
                    workspace: entry.job.ws.clone(),
                    job: job.clone(),
                    config,
                    report: IntegrationReport {
                        id: id.clone(),
                        state: IntegrationState::Pending,
                        bundle: None,
                        events: Vec::new(),
                    },
                    attempt: 0,
                    trial: None,
                };
                let bundle = git::verify(&ws.workspace.root, &ws.identity)
                    .and_then(|_| self.inner.store.published(&entry))
                    .and_then(|git| {
                        let base = entry.job.input.base_commit.clone().ok_or(Error::NotFound)?;
                        save_bundle(&ws.workspace.root, &self.inner.store.job(&entry), git, base)
                    });
                item.report.bundle = bundle.ok();
                item.event("queued", None, "Result queued for local integration.");
                if item.report.bundle.is_none() {
                    item.finish(
                        IntegrationState::NeedsUser,
                        "needs_user",
                        "Result bundle, base, or job ref could not be verified.",
                    );
                } else if !valid_config(&ws.workspace.root, &item.config) {
                    item.finish(
                        IntegrationState::NeedsUser,
                        "needs_user",
                        "An explicit test and valid integration settings are required.",
                    );
                }
                state.integrations.insert(id, item.clone());
                self.inner.commit(&mut rt, state)?;
                item
            };
            (item, ws, entry)
        };
        if item.report.state == IntegrationState::Promoted {
            self.cleanup_bundle(&ws, &self.inner.store.job(&entry), &item)?;
        }
        self.kick_integration(actor, &item.workspace)?;
        Ok(item.report_after(after))
    }

    pub(crate) fn kick_integration(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
    ) -> Result<(), Error> {
        let key = (workspace.clone(), "main".into());
        let stop = StopToken::default();
        let mut rt = self.inner.lock()?;
        let ws = rt.state.workspace(actor, workspace)?.clone();
        if rt.shutting_down
            || ws.workspace.state != WorkspaceState::Open
            || rt.integrating.contains_key(&key)
        {
            return Ok(());
        }
        let Some(item) = rt
            .state
            .integrations
            .values()
            .find(|item| {
                &item.workspace == workspace && item.report.state == IntegrationState::Pending
            })
            .cloned()
        else {
            return Ok(());
        };
        let entry = rt.state.job(actor, &item.job)?.clone();
        let core = self.clone();
        rt.integrating.insert(key.clone(), stop.clone());
        let worker_key = key.clone();
        if let Err(error) = std::thread::Builder::new().name("toryo-integration".into()).spawn(move || {
            let mut item = item;
            loop {
                if stop.reason().is_some() {
                    break;
                }
                match core.integrate_result(&ws, &entry, &mut item, &stop) {
                    Err(Error::StaleVersion) => continue,
                    Err(error) if stop.reason().is_none() && error != Error::WorkspaceClosed
                        && item.report.state == IntegrationState::Pending =>
                    {
                        item.finish(IntegrationState::NeedsUser, "needs_user", "Integration could not be completed. Check the repository and trial logs.");
                        let _ = core.save_integration(&item);
                    }
                    _ => {}
                }
                break;
            }
            let terminal = if let Ok(mut rt) = core.inner.runtime.lock() {
                rt.integrating.remove(&worker_key);
                core.inner.notify_changed();
                rt.state.integrations[&item.report.id].report.state != IntegrationState::Pending
            } else {
                false
            };
            if terminal {
                let _ = core.kick_integration(&ws.owner, &ws.workspace.id);
            }
        }) {
            rt.integrating.remove(&key);
            return Err(error.into());
        }
        Ok(())
    }

    fn save_integration(&self, item: &Integration) -> Result<(), Error> {
        let mut rt = self.inner.lock()?;
        let mut state = rt.state.clone();
        state
            .integrations
            .insert(item.report.id.clone(), item.clone());
        self.inner.commit(&mut rt, state)
    }

    fn integrate_result(
        &self,
        ws: &WorkspaceEntry,
        entry: &JobEntry,
        item: &mut Integration,
        stop: &StopToken,
    ) -> Result<(), Error> {
        let root = &ws.workspace.root;
        let directory = self.inner.store.job(entry);
        git::verify(root, &ws.identity)?;
        if let Some(trial) = &item.trial {
            if tip(root, &item.marker(entry)).ok().as_ref() == Some(&trial.candidate)
                && trial.test_log.is_some()
            {
                return self.finish_promotion(ws, &directory, item);
            }
        }
        let bundle = item.report.bundle.as_ref().ok_or(Error::NotFound)?;
        verify_bundle(root, &directory.join("result.bundle"), bundle)?;
        if touches_protected(
            root,
            &bundle.base,
            &bundle.git.commit,
            &item.config.protected_paths,
        )? {
            item.finish(
                IntegrationState::NeedsUser,
                "needs_user",
                "Candidate changes a protected path.",
            );
            return self.save_integration(item);
        }
        let staging = item
            .config
            .branch
            .as_ref()
            .map(|branch| format!("refs/heads/{branch}"));
        let base = tip(root, MAIN)?;
        let staging_base = staging
            .as_ref()
            .map(|reference| tip(root, reference))
            .transpose()?;

        let mut test_copy = None;
        // A passing trial is reusable only against both exact heads.
        if !item.trial.as_ref().is_some_and(|trial| {
            trial.base == base && trial.staging_base == staging_base && trial.test_log.is_some()
        }) {
            let original = bundle.git.commit.clone();
            let logs = directory.join("integration").join(&item.report.id);
            fs::create_dir_all(&logs)?;
            let trial_dir = tempfile::Builder::new()
                .prefix("trial-")
                .tempdir_in(&logs)?
                .keep();
            item.attempt += 1;
            item.trial = Some(Trial {
                base: base.clone(),
                staging_base: staging_base.clone(),
                candidate: original.clone(),
                test_log: None,
            });
            item.event(
                "started",
                None,
                "Preparing a candidate against the current local heads.",
            );
            self.save_integration(item)?;

            let candidate = if let Some(staging_base) = &staging_base {
                merge(
                    root,
                    staging_base,
                    &original,
                    &trial_dir.join("staging.merge"),
                )?
            } else {
                Some(original)
            };
            let candidate = match candidate {
                Some(candidate) => merge(root, &base, &candidate, &trial_dir.join("main.merge"))?,
                None => None,
            };
            let Some(candidate) = candidate else {
                item.event("conflict", None, "Git reported a merge conflict.");
                item.finish(
                    IntegrationState::Conflict,
                    "conflict",
                    "Merge conflict requires resolution.",
                );
                return self.save_integration(item);
            };
            item.trial.as_mut().unwrap().candidate = candidate.clone();

            if touches_protected(root, &base, &candidate, &item.config.protected_paths)?
                || staging_base
                    .as_ref()
                    .map(|head| {
                        touches_protected(root, head, &candidate, &item.config.protected_paths)
                    })
                    .transpose()?
                    .unwrap_or(false)
            {
                item.finish(
                    IntegrationState::NeedsUser,
                    "needs_user",
                    "Candidate changes a protected path.",
                );
                return self.save_integration(item);
            }

            let stage = tempfile::tempdir_in(&trial_dir)?;
            let source = stage.path().join("source");
            materialize(ws, &candidate, &source)?;
            item.event(
                "test_started",
                None,
                "Running the configured tests on the isolated main candidate.",
            );
            self.save_integration(item)?;
            let (report, copy) = self.inner.test_tree(
                entry,
                &source,
                &trial_dir,
                item.config.test.as_ref().ok_or(Error::InvalidInput)?,
                stop,
                entry
                    .agent
                    .as_ref()
                    .is_some_and(|agent| agent.test_network()),
            )?;
            test_copy = Some(copy);
            if stop.reason().is_some() {
                return Ok(());
            }
            let log = report
                .log_directory
                .strip_prefix(&self.inner.store.root)
                .map_err(|_| Error::OutsideWorkspace)?;
            item.trial.as_mut().unwrap().test_log = Some(log.to_string_lossy().replace('\\', "/"));
            if !report.passed {
                item.finish(
                    IntegrationState::TestsFailed,
                    "tests_failed",
                    "Configured candidate tests failed.",
                );
                return self.save_integration(item);
            }
            // Pin the tested object across a restart and retain it with the evidence on failure.
            let reference = format!(
                "refs/toryo/integration-trials/{}/{}/{}",
                entry.directory, item.report.id, item.attempt
            );
            checked(git::command(root).args([
                "update-ref",
                "--no-deref",
                &reference,
                &candidate.0,
                "",
            ]))?;
            item.event(
                "outcome",
                Some("tests_passed"),
                "Configured candidate tests passed.",
            );
            self.save_integration(item)?;
        }

        let trial = item.trial.as_ref().ok_or(Error::InvalidInput)?;
        git::verify(root, &ws.identity)?;
        let rt = self.inner.lock()?;
        if rt.shutting_down
            || stop.reason().is_some()
            || rt
                .state
                .workspace(&ws.owner, &item.workspace)?
                .workspace
                .state
                != WorkspaceState::Open
        {
            return Ok(());
        }
        let mut refs = vec![(MAIN, &trial.base)];
        if let (Some(reference), Some(old)) = (staging.as_deref(), &trial.staging_base) {
            refs.push((reference, old));
        }
        for (reference, old) in &refs {
            if checked_out(root, reference)? {
                drop(rt);
                item.finish(
                    IntegrationState::NeedsUser,
                    "needs_user",
                    "A promotion branch is checked out. Release it before integrating.",
                );
                return self.save_integration(item);
            }
            checked(git::command(root).args([
                "merge-base",
                "--is-ancestor",
                &old.0,
                &trial.candidate.0,
            ]))?;
        }
        let updated = promote(root, &refs, &trial.candidate, &item.marker(entry))?;
        drop(rt);
        if updated {
            drop(test_copy.take());
            self.finish_promotion(ws, &directory, item)?;
        } else {
            for (reference, old) in refs {
                if tip(root, reference)? != *old {
                    // Drop the passing checkpoint for these heads and test the new candidate.
                    return Err(Error::StaleVersion);
                }
            }
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    fn finish_promotion(
        &self,
        ws: &WorkspaceEntry,
        directory: &Path,
        item: &mut Integration,
    ) -> Result<(), Error> {
        if item.config.branch.is_some() {
            item.event(
                "outcome",
                Some("integrated"),
                "Updated the configured integration branch.",
            );
        }
        item.finish(
            IntegrationState::Promoted,
            "promoted",
            "Promoted the tested commit to local main.",
        );
        self.save_integration(item)?;
        // A terminal checkpoint is authoritative even if cleanup needs a later retry.
        let _ = self.cleanup_bundle(ws, directory, item);
        Ok(())
    }

    fn cleanup_bundle(
        &self,
        ws: &WorkspaceEntry,
        directory: &Path,
        item: &Integration,
    ) -> Result<(), Error> {
        // Polling may observe the terminal checkpoint while the worker is cleaning up.
        let _runtime = self.inner.lock()?;
        cleanup(ws, directory, item)
    }
}

fn valid_config(root: &Path, config: &IntegrationConfig) -> bool {
    config
        .test
        .as_ref()
        .is_some_and(|test| test.validate().is_ok())
        && config
            .protected_paths
            .iter()
            .all(|path| !path.as_os_str().is_empty() && paths::relative(path))
        && config.branch.as_deref().is_none_or(|branch| {
            let reference = format!("refs/heads/{branch}");
            branch != "main"
                && checked(git::command(root).args(["check-ref-format", &reference])).is_ok()
        })
}

fn digest(path: &Path) -> Result<String, Error> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut bytes = [0; 32768];
    loop {
        let count = file.read(&mut bytes)?;
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
    }
    Ok(format!("sha256:{:x}", hash.finalize()))
}

fn save_bundle(
    root: &Path,
    directory: &Path,
    git: GitResult,
    base: CommitId,
) -> Result<ResultBundle, Error> {
    let temp = tempfile::NamedTempFile::new_in(directory)?.into_temp_path();
    checked(
        git::command(root)
            .args(["bundle", "create"])
            .arg(&temp)
            .arg(&git.reference),
    )?;
    let bundle = ResultBundle {
        id: digest(&temp)?,
        git,
        base,
    };
    verify_bundle(root, &temp, &bundle)?;
    crate::store::sync_file(&temp)?;
    temp.persist(directory.join("result.bundle"))
        .map_err(|error| error.error)?;
    sync_directory(directory)?;
    Ok(bundle)
}

fn verify_bundle(root: &Path, path: &Path, bundle: &ResultBundle) -> Result<(), Error> {
    let git = &bundle.git;
    if digest(path)? != bundle.id
        || tip(root, &git.reference)? != git.commit
        || oid(git::command(root).args(["rev-parse", "--verify", &format!("{}^", git.commit.0)]))?
            != bundle.base.0
    {
        return Err(Error::InvalidInput);
    }
    checked(git::command(root).args(["bundle", "verify"]).arg(path))?;
    let heads = checked(git::command(root).args(["bundle", "list-heads"]).arg(path))?;
    if heads.stdout != format!("{} {}\n", git.commit.0, git.reference).as_bytes() {
        return Err(Error::InvalidInput);
    }
    Ok(())
}

fn merge(
    root: &Path,
    base: &CommitId,
    candidate: &CommitId,
    log: &Path,
) -> Result<Option<CommitId>, Error> {
    let ancestor = |a: &CommitId, b: &CommitId| {
        git::command(root)
            .args(["merge-base", "--is-ancestor", &a.0, &b.0])
            .output()
            .map(|output| output.status.success())
    };
    if ancestor(base, candidate)? {
        return Ok(Some(candidate.clone()));
    }
    if ancestor(candidate, base)? {
        return Ok(Some(base.clone()));
    }
    let output = git::command(root)
        .args([
            "merge-tree",
            "--write-tree",
            "--messages",
            &base.0,
            &candidate.0,
        ])
        .output()?;
    let mut file = File::create(log)?;
    file.write_all(&output.stdout)?;
    file.write_all(&output.stderr)?;
    file.sync_all()?;
    if !output.status.success() {
        return if output.status.code() == Some(1) {
            Ok(None)
        } else {
            Err(Error::Unavailable)
        };
    }
    let bytes = output
        .stdout
        .split(|byte| *byte == b'\n')
        .next()
        .ok_or(Error::InvalidRoot)?;
    let tree = std::str::from_utf8(bytes).map_err(|_| Error::InvalidRoot)?;
    if tree.len() != base.0.len() || !tree.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::InvalidRoot);
    }
    oid(git::command(root).args([
        "-c",
        "user.name=Toryo",
        "-c",
        "user.email=toryo@localhost",
        "commit-tree",
        tree,
        "-p",
        &base.0,
        "-p",
        &candidate.0,
        "-m",
        "Integrate Toryo result",
    ]))
    .map(|commit| Some(CommitId(commit)))
}

fn touches_protected(
    root: &Path,
    base: &CommitId,
    candidate: &CommitId,
    paths: &[PathBuf],
) -> Result<bool, Error> {
    if paths.is_empty() {
        return Ok(false);
    }
    let changes = checked(git::command(root).args([
        "diff",
        "--name-only",
        "--no-renames",
        "-z",
        &base.0,
        &candidate.0,
        "--",
    ]))?;
    for name in changes
        .stdout
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
    {
        let name = crate::paths::git_path(name.to_vec())?;
        if paths
            .iter()
            .any(|path| name.starts_with(path) || path.starts_with(&name))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn promote(
    root: &Path,
    refs: &[(&str, &CommitId)],
    candidate: &CommitId,
    marker: &str,
) -> Result<bool, Error> {
    // The marker is committed in the same transaction as the branch updates. It proves
    // promotion during recovery even if a subsequent writer has advanced main again.
    let mut child = git::command(root)
        .args(["update-ref", "--no-deref", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().ok_or(Error::Unavailable)?;
    let written = (|| -> std::io::Result<()> {
        writeln!(input, "start")?;
        for (reference, old) in refs {
            writeln!(input, "update {reference} {} {}", candidate.0, old.0)?;
        }
        writeln!(input, "create {marker} {}", candidate.0)?;
        writeln!(input, "prepare\ncommit")
    })();
    drop(input);
    let status = child.wait()?;
    written?;
    Ok(status.success())
}

fn cleanup(ws: &WorkspaceEntry, directory: &Path, item: &Integration) -> Result<(), Error> {
    let root = &ws.workspace.root;
    git::verify(root, &ws.identity)?;
    let bundle = item.report.bundle.as_ref().ok_or(Error::NotFound)?;
    if tip(root, &bundle.git.reference).ok().as_ref() == Some(&bundle.git.commit) {
        checked(git::command(root).args([
            "update-ref",
            "--no-deref",
            "-d",
            &bundle.git.reference,
            &bundle.git.commit.0,
        ]))?;
    }
    match fs::remove_file(directory.join("result.bundle")) {
        Ok(()) => sync_directory(directory)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}
