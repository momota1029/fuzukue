//! Server-driven integration of immutable worker results into a local branch.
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
    /// Use only this branch, checked out at the registered workspace root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_branch: Option<String>,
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

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ConflictResolution {
    pub version: Version,
    pub config: IntegrationConfig,
    pub bundle: ResultBundle,
    pub target: String,
    pub history: String,
    pub patch: AgentAttachment,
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
    /// Advisory only. Promotion always rechecks the worktrees and branch tips.
    pub fn integration_preflight(
        &self, actor: &ActorId, workspace: &WorkspaceId, config: &IntegrationConfig,
    ) -> Result<Option<String>, Error> {
        let ws = self.inner.lock()?.state.workspace(actor, workspace)?.clone();
        git::verify(&ws.workspace.root, &ws.identity)?;
        promotion_issue(&ws.workspace.root, config)
    }

    /// Enqueue once per job. Polling resumes the oldest pending item for the workspace.
    pub fn integration(
        &self,
        actor: &ActorId,
        job: &JobId,
        config: IntegrationConfig,
        after: u64,
    ) -> Result<IntegrationReport, Error> {
        self.integration_receipt(actor, job, Some(config), after)
    }

    /// Read and reconcile an existing receipt without starting another integration.
    pub fn integration_status(
        &self,
        actor: &ActorId,
        job: &JobId,
        after: u64,
    ) -> Result<IntegrationReport, Error> {
        self.integration_receipt(actor, job, None, after)
    }

    pub(crate) fn prepare_conflict_resolution(
        &self,
        actor: &ActorId,
        job: &JobId,
        attachment_id: &str,
    ) -> Result<ConflictResolution, Error> {
        let (item, ws) = {
            let rt = self.inner.lock()?;
            let entry = rt.state.job(actor, job)?;
            let ws = rt.state.workspace(actor, &entry.job.ws)?.clone();
            let item = rt.state.integrations.values()
                .find(|item| item.job == *job && item.report.state == IntegrationState::Conflict)
                .cloned().ok_or(Error::NotFound)?;
            (item, ws)
        };
        let root = &ws.workspace.root;
        git::verify(root, &ws.identity)?;
        let bundle = item.report.bundle.ok_or(Error::NotFound)?;
        if tip(root, &bundle.git.reference)? != bundle.git.commit {
            return Err(Error::StaleVersion);
        }
        let target = integration_target(&item.config);
        let head = tip(root, &target)?;
        let range = format!("{}..{}", bundle.base.0, head.0);
        let log = checked(git::read_command(root).args([
            "log", "--format=%H %s", "--max-count=257", &range, "--",
        ]))?;
        let history = String::from_utf8_lossy(&log.stdout);
        let mut end = history.split_inclusive('\n').take(256).map(str::len).sum::<usize>();
        if end > 64 * 1024 {
            end = history[..history.floor_char_boundary(64 * 1024)].rfind('\n').map_or(0, |i| i + 1);
        }
        let mut history = if end < history.len() {
            format!("{}[Remaining commits omitted from the instruction.]\n", &history[..end])
        } else {
            history.into_owned()
        };
        if history.is_empty() {
            history.push_str("(none)");
        }
        let version = self.observe_commit(actor, &item.workspace, &head)?;
        let mut diff = git::read_command(root);
        diff.args(["diff", "--binary", "--full-index", "--no-ext-diff", "--no-textconv",
            "--no-color", "--src-prefix=a/", "--dst-prefix=b/", &bundle.base.0, &bundle.git.commit.0, "--"]);
        let patch = self.stage_generated_attachment(attachment_id, "original-result.patch", diff)?;
        Ok(ConflictResolution { version, config: item.config, bundle, target, history, patch })
    }

    pub(crate) fn reconcile_conflict_resolution(
        &self,
        actor: &ActorId,
        original: &JobId,
        resolution: &JobId,
        after: u64,
    ) -> Result<IntegrationReport, Error> {
        {
            let rt = self.inner.lock()?;
            let original_job = rt.state.job(actor, original)?;
            let resolution_job = rt.state.job(actor, resolution)?;
            if original == resolution || original_job.job.ws != resolution_job.job.ws {
                return Err(Error::InvalidInput);
            }
            let ws = rt.state.workspace(actor, &original_job.job.ws)?;
            let item = |job: &JobId| rt.state.integrations.values()
                .find(|item| item.job == *job).ok_or(Error::NotFound);
            let original_item = item(original)?;
            let resolved = item(resolution)?;
            if original_item.report.state != IntegrationState::Promoted {
                if original_item.report.state == IntegrationState::Pending {
                    return Err(Error::Pending);
                }
                if original_item.config != resolved.config
                    || resolved.report.state != IntegrationState::Promoted
                    || !original_item.report.events.iter().any(|event| event.outcome.as_deref() == Some("conflict"))
                {
                    return Err(Error::InvalidInput);
                }
                let commit = &resolved.trial.as_ref().ok_or(Error::NotFound)?.candidate;
                let root = &ws.workspace.root;
                git::verify(root, &ws.identity)?;
                let head = tip(root, &integration_target(&original_item.config))?;
                let bundle = original_item.report.bundle.as_ref().ok_or(Error::NotFound)?;
                if !is_ancestor(root, commit, &head)? || is_ancestor(root, commit, &bundle.base)? {
                    return Err(Error::StaleVersion);
                }
                let marker = format!("refs/toryo/manual-integrations/{}", original.0);
                checked(git::command(root).args(["update-ref", "--no-deref", &marker, &commit.0]))?;
            }
        }
        self.integration_status(actor, original, after)
    }

    fn integration_receipt(
        &self,
        actor: &ActorId,
        job: &JobId,
        config: Option<IntegrationConfig>,
        after: u64,
    ) -> Result<IntegrationReport, Error> {
        let enqueue = config.is_some();
        let (item, ws, entry) = {
            let mut rt = self.inner.lock()?;
            let entry = rt.state.job(actor, job)?.clone();
            let ws = rt.state.workspace(actor, &entry.job.ws)?.clone();
            let mut item = if let Some(item) =
                rt.state.integrations.values().find(|item| item.job == *job)
            {
                if config.as_ref().is_some_and(|config| config != &item.config) {
                    return Err(Error::RequestConflict);
                }
                item.clone()
            } else {
                let config = config.ok_or(Error::NotFound)?;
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
            self.reconcile_integration(&mut rt, &ws, &mut item)?;
            (item, ws, entry)
        };
        if item.report.state == IntegrationState::Promoted {
            let _ = self.cleanup_bundle(&ws, &self.inner.store.job(&entry), &item);
        }
        if enqueue {
            self.kick_integration(actor, &item.workspace)?;
        }
        Ok(item.report_after(after))
    }

    /// Retry the stopped receipt at the supplied cursor. Replaying a request
    /// returns its events without scheduling another attempt.
    pub fn retry_integration(
        &self,
        actor: &ActorId,
        job: &JobId,
        stopped_at: u64,
        after: u64,
    ) -> Result<IntegrationReport, Error> {
        let (workspace, report) = {
            let mut rt = self.inner.lock()?;
            let entry = rt.state.job(actor, job)?.clone();
            let ws = rt.state.workspace(actor, &entry.job.ws)?.clone();
            let mut item = rt.state.integrations.values()
                .find(|item| item.job == *job)
                .cloned()
                .ok_or(Error::NotFound)?;
            let stopped = item.report.events.iter().any(|event| {
                event.cursor == stopped_at && matches!(
                    event.outcome.as_deref(), Some("needs_user" | "conflict" | "tests_failed")
                )
            });
            if !stopped {
                return Err(Error::RequestConflict);
            }
            self.reconcile_integration(&mut rt, &ws, &mut item)?;
            if item.report.events.last().is_some_and(|event| event.cursor == stopped_at) {
                if rt.shutting_down {
                    return Err(Error::Unavailable);
                }
                if item.report.bundle.is_none() {
                    item.report.bundle = git::verify(&ws.workspace.root, &ws.identity)
                        .and_then(|_| self.inner.store.published(&entry))
                        .and_then(|git| {
                            let base = entry.job.input.base_commit.clone().ok_or(Error::NotFound)?;
                            save_bundle(&ws.workspace.root, &self.inner.store.job(&entry), git, base)
                        }).ok();
                }
                // Failed tests also have a log, but their trial cannot be reused.
                if item.report.state == IntegrationState::TestsFailed {
                    item.trial = None;
                }
                item.report.state = IntegrationState::Pending;
                item.event("queued", None, "Result queued for another integration attempt.");
                if item.report.bundle.is_none() {
                    item.finish(
                        IntegrationState::NeedsUser, "needs_user",
                        "Result bundle, base, or job ref could not be verified.",
                    );
                } else if !valid_config(&ws.workspace.root, &item.config) {
                    item.finish(
                        IntegrationState::NeedsUser, "needs_user",
                        "An explicit test and valid integration settings are required.",
                    );
                }
                let mut state = rt.state.clone();
                state.integrations.insert(item.report.id.clone(), item.clone());
                self.inner.commit(&mut rt, state)?;
            }
            (item.workspace.clone(), item.report_after(after))
        };
        self.kick_integration(actor, &workspace)?;
        Ok(report)
    }

    fn reconcile_integration(
        &self,
        rt: &mut Runtime,
        ws: &WorkspaceEntry,
        item: &mut Integration,
    ) -> Result<(), Error> {
        if !matches!(item.report.state, IntegrationState::Conflict | IntegrationState::TestsFailed | IntegrationState::NeedsUser) {
            return Ok(());
        }
        let root = &ws.workspace.root;
        if git::verify(root, &ws.identity).is_err() {
            return Ok(());
        }
        let target = integration_target(&item.config);
        let Ok(head) = tip(root, &target) else {
            return Ok(());
        };
        // Check the marker even when the branch tip has not moved.
        let marker = format!("refs/toryo/manual-integrations/{}", item.job.0);
        let marked = tip(root, &marker).ok()
            .is_some_and(|commit| {
                is_ancestor(root, &commit, &head) == Ok(true)
                    && item.report.bundle.as_ref().is_none_or(|bundle| {
                        is_ancestor(root, &commit, &bundle.base) == Ok(false)
                    })
            });
        if !marked {
            let Some(bundle) = &item.report.bundle else {
                return Ok(());
            };
            if rt.integration_patch_misses.get(&item.job) == Some(&head) {
                return Ok(());
            }
            match result_contained(root, bundle, &head, &item.job) {
                Ok(true) => {}
                Ok(false) => {
                    rt.integration_patch_misses.insert(item.job.clone(), head);
                    return Ok(());
                }
                Err(_) => return Ok(()),
            }
        }

        item.trial = None;
        item.finish(IntegrationState::Promoted, "promoted", "Result is already integrated.");
        let mut state = rt.state.clone();
        state.integrations.insert(item.report.id.clone(), item.clone());
        self.inner.commit(rt, state)?;
        rt.integration_patch_misses.remove(&item.job);
        Ok(())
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
                        item.finish(IntegrationState::NeedsUser, "needs_user", &format!("Integration could not be completed: {error}."));
                        let _ = core.save_integration(&item);
                    }
                    _ => {}
                }
                break;
            }
            let terminal = if let Ok(mut rt) = core.inner.runtime.lock() {
                rt.integrating.remove(&worker_key);
                core.inner.notify_changed();
                item.report.state != IntegrationState::Pending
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
        let checkout = item.config.checkout_branch.as_ref().map(|branch| format!("refs/heads/{branch}"));
        let target = checkout.as_deref().unwrap_or(MAIN);
        if let Some(trial) = &item.trial {
            if trial.test_log.is_some() {
                // A tested candidate on the checkout branch also proves a fast-forward
                // completed if Toryo exited before saving the receipt.
                let promoted = if checkout.is_some() {
                    is_ancestor(root, &trial.candidate, &tip(root, target)?)?
                } else {
                    tip(root, &item.marker(entry)).ok().as_ref() == Some(&trial.candidate)
                };
                if promoted {
                    return self.finish_promotion(ws, &directory, item);
                }
            }
        }
        if checkout.is_some() {
            if let Some(reason) = checkout_issue(root, target)? {
                return self.stop_for_checkout(item, reason);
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
        let base = tip(root, target)?;
        if checkout.is_some() && !is_ancestor(root, &bundle.base, &base)? {
            item.finish(
                IntegrationState::NeedsUser,
                "needs_user",
                "The job base is not in the configured checkout branch's history.",
            );
            return self.save_integration(item);
        }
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
            let message = crate::git_result::job_commit_message(entry);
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
                    &message,
                    &trial_dir.join("staging.merge"),
                )?
            } else {
                Some(original)
            };
            let candidate = match candidate {
                Some(candidate) => merge(root, &base, &candidate, &message, &trial_dir.join("main.merge"))?,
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
                "Running the configured tests on the isolated integration candidate.",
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
        if let Some(reference) = checkout.as_deref() {
            if let Some(reason) = checkout_issue(root, reference)? {
                drop(rt);
                return self.stop_for_checkout(item, reason);
            }
            if tip(root, reference)? != trial.base {
                return Err(Error::StaleVersion);
            }
            let merge = git::command(root).args([
                "merge", "--ff-only", "--no-autostash", "--no-overwrite-ignore", "--no-edit", &trial.candidate.0,
            ]).output()?;
            if !merge.status.success() {
                drop(rt);
                item.finish(
                    IntegrationState::NeedsUser,
                    "needs_user",
                    "Git could not fast-forward the workspace checkout to the tested candidate.",
                );
                return self.save_integration(item);
            }
            if tip(root, reference)? != trial.candidate {
                return Err(Error::StaleVersion);
            }
            drop(rt);
            return self.finish_promotion(ws, &directory, item);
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
                    &format!("{reference} is checked out in a worktree. Release it before integrating."),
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

    fn stop_for_checkout(&self, item: &mut Integration, reason: &str) -> Result<(), Error> {
        item.finish(
            IntegrationState::NeedsUser,
            "needs_user",
            reason,
        );
        self.save_integration(item)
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
        let summary = match (&item.config.checkout_branch, &item.trial) {
            (Some(branch), Some(trial)) => format!(
                "Promoted tested commit {} to the workspace checkout ({branch}).",
                trial.candidate.0
            ),
            _ => "Promoted the tested commit to local main.".into(),
        };
        item.finish(IntegrationState::Promoted, "promoted", &summary);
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

fn integration_target(config: &IntegrationConfig) -> String {
    config.checkout_branch.as_ref()
        .map_or_else(|| MAIN.to_owned(), |branch| format!("refs/heads/{branch}"))
}

fn valid_config(root: &Path, config: &IntegrationConfig) -> bool {
    config
        .test
        .as_ref()
        .is_some_and(|test| test.validate().is_ok())
        && valid_target(root, config)
}

fn valid_target(root: &Path, config: &IntegrationConfig) -> bool {
    config.protected_paths.iter()
        .all(|path| !path.as_os_str().is_empty() && paths::relative(path))
        && config.branch.as_deref().is_none_or(|branch| {
            let reference = format!("refs/heads/{branch}");
            branch != "main"
                && checked(git::command(root).args(["check-ref-format", &reference])).is_ok()
        })
        && config.checkout_branch.as_deref().is_none_or(|branch| {
            let reference = format!("refs/heads/{branch}");
            config.branch.is_none()
                && checked(git::command(root).args(["check-ref-format", &reference])).is_ok()
        })
}

fn promotion_issue(root: &Path, config: &IntegrationConfig) -> Result<Option<String>, Error> {
    let target = integration_target(config);
    if !valid_target(root, config) {
        return Ok(Some(format!("Invalid integration settings for {target}.")));
    }
    let staging = config.branch.as_ref().map(|branch| format!("refs/heads/{branch}"));
    for reference in std::iter::once(&target).chain(staging.as_ref()) {
        if tip(root, reference).is_err() {
            return Ok(Some(format!("{reference} is missing or could not be verified.")));
        }
        if config.checkout_branch.is_some() {
            if let Some(reason) = checkout_issue(root, reference)? {
                return Ok(Some(format!("{reference}: {reason}")));
            }
        } else if checked_out(root, reference)? {
            // Ref-only promotion cannot update even a clean checked-out branch.
            let reason = checkout_issue(root, reference)?;
            let detail = if reason == Some(DIRTY_CHECKOUT) { DIRTY_CHECKOUT } else { "" };
            return Ok(Some(format!(
                "{reference} is checked out in a worktree. Ref-only promotion requires it to be released. {detail}"
            ).trim_end().to_owned()));
        }
    }
    Ok(None)
}

const DIRTY_CHECKOUT: &str = "The workspace checkout has uncommitted tracked changes.";

fn checkout_issue(root: &Path, target: &str) -> Result<Option<&'static str>, Error> {
    let head = git::command(root).args(["symbolic-ref", "--quiet", "HEAD"]).output()?;
    if !head.status.success() || String::from_utf8_lossy(&head.stdout).trim_end() != target {
        return Ok(Some("The configured promotion branch is not checked out at the workspace root."));
    }
    // Git can be told to check out the same branch more than once. Moving
    // its tip from this checkout would strand the other checkout's index.
    if crate::queue::checkout_count(root, target)? > 1 {
        return Ok(Some("The promotion branch is also checked out in another worktree."));
    }
    // Ignore untracked files, including inside submodules, while retaining
    // staged and unstaged tracked changes as a reason to stop.
    let status = checked(git::read_command(root).args([
        "status", "--porcelain", "--untracked-files=no", "--ignore-submodules=untracked",
    ]))?;
    if !status.stdout.is_empty() {
        return Ok(Some(DIRTY_CHECKOUT));
    }
    let directory = checked(git::read_command(root).args(["rev-parse", "--absolute-git-dir"]))?;
    let directory = paths::git_path(directory.stdout.strip_suffix(b"\n").unwrap_or(&directory.stdout).to_vec())?;
    for marker in ["MERGE_HEAD", "REBASE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD",
                   "rebase-apply", "rebase-merge", "sequencer", "index.lock"] {
        if directory.join(marker).try_exists()? {
            return Ok(Some("A Git operation or index lock is active in the workspace checkout."));
        }
    }
    Ok(None)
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
            .arg(git::command_path(&temp))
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
    let path = git::command_path(path);
    checked(git::command(root).args(["bundle", "verify"]).arg(&path))?;
    let heads = checked(git::command(root).args(["bundle", "list-heads"]).arg(&path))?;
    if heads.stdout != format!("{} {}\n", git.commit.0, git.reference).as_bytes() {
        return Err(Error::InvalidInput);
    }
    Ok(())
}

fn is_ancestor(root: &Path, base: &CommitId, commit: &CommitId) -> Result<bool, Error> {
    match git::command(root).args(["merge-base", "--is-ancestor", &base.0, &commit.0]).status()?.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(Error::Unavailable),
    }
}

fn result_contained(
    root: &Path,
    bundle: &ResultBundle,
    head: &CommitId,
    job: &JobId,
) -> Result<bool, Error> {
    let candidate = &bundle.git.commit;
    let changes = checked(git::command(root).args([
        "diff", "--name-only", "--no-renames", "-z", &bundle.base.0, &candidate.0, "--",
    ]))?;
    if changes.stdout.is_empty() {
        return Ok(false);
    }

    if !is_ancestor(root, candidate, head)? {
        let range = format!("{}...{}", head.0, candidate.0);
        let base = format!("^{}", bundle.base.0);
        let equivalent = checked(git::command(root).args([
            "log", "--left-only", "--cherry-mark", "--no-merges",
            "--format=%m%(trailers:key=Toryo-Job,valueonly,separator=%x2C)", &range, &base,
        ]))?;
        // An automatic promotion for another job must not waive this job's checks.
        if !equivalent.stdout.split(|byte| *byte == b'\n').any(|line| {
            line.strip_prefix(b"=").is_some_and(|trailer| {
                trailer.is_empty() || trailer == job.0.as_bytes()
            })
        }) {
            return Ok(false);
        }
    }

    // Patch IDs ignore whitespace and history may contain a reverted result.
    // Compare the affected paths at the current tip, including file modes.
    let mut diff = git::command(root);
    diff.args(["--literal-pathspecs", "diff", "--quiet", "--no-ext-diff", &candidate.0, &head.0, "--"]);
    for path in changes.stdout.split(|byte| *byte == 0).filter(|path| !path.is_empty()) {
        diff.arg(crate::paths::git_path(path.to_vec())?);
    }
    match diff.status()?.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(Error::Unavailable),
    }
}

fn merge(
    root: &Path,
    base: &CommitId,
    candidate: &CommitId,
    message: &str,
    log: &Path,
) -> Result<Option<CommitId>, Error> {
    if is_ancestor(root, base, candidate)? {
        return Ok(Some(candidate.clone()));
    }
    if is_ancestor(root, candidate, base)? {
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
        "commit-tree",
        tree,
        "-p",
        &base.0,
        "-p",
        &candidate.0,
        "-m",
        message,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_issue_ignores_local_files_but_detects_tracked_changes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Fixture"],
            &["config", "user.email", "fixture@example.test"],
        ] {
            checked(git::command(root).args(args)).unwrap();
        }
        fs::write(root.join(".gitignore"), "ignored\n").unwrap();
        checked(git::command(root).args(["add", ".gitignore"])).unwrap();
        checked(git::command(root).args(["commit", "-qm", "base"])).unwrap();
        fs::write(root.join("ignored"), "").unwrap();
        fs::write(root.join("untracked"), "").unwrap();
        assert_eq!(checkout_issue(root, MAIN).unwrap(), None);
        fs::write(root.join(".gitignore"), "").unwrap();
        assert_eq!(checkout_issue(root, MAIN).unwrap(), Some("The workspace checkout has uncommitted tracked changes."));
        checked(git::command(root).args(["add", ".gitignore"])).unwrap();
        assert_eq!(checkout_issue(root, MAIN).unwrap(), Some("The workspace checkout has uncommitted tracked changes."));
        assert_eq!(
            checkout_issue(root, "refs/heads/other").unwrap(),
            Some("The configured promotion branch is not checked out at the workspace root."),
        );
    }

    #[test]
    fn preflight_checks_staging_and_linked_worktrees_without_switching_branches() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("work");
        fs::create_dir(&root).unwrap();
        let run = |args: &[&str]| checked(git::command(&root).args(args)).unwrap();
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.name", "Fixture"]);
        run(&["config", "user.email", "fixture@example.test"]);
        run(&["commit", "--allow-empty", "-qm", "base"]);
        let checkout = IntegrationConfig { checkout_branch: Some("main".into()), ..Default::default() };
        let staging = IntegrationConfig { branch: Some("staging".into()), ..Default::default() };
        assert!(promotion_issue(&root, &checkout).unwrap().is_none());
        assert!(promotion_issue(&root, &staging).unwrap().unwrap().contains("refs/heads/main"));
        fs::write(root.join(".git/index.lock"), "").unwrap();
        assert!(promotion_issue(&root, &checkout).unwrap().unwrap().contains("index lock"));
        fs::remove_file(root.join(".git/index.lock")).unwrap();
        run(&["worktree", "add", "--force", "-q", "../duplicate", "main"]);
        assert!(promotion_issue(&root, &checkout).unwrap().unwrap().contains("another worktree"));
        run(&["switch", "-qc", "local"]);
        assert!(promotion_issue(&root, &checkout).unwrap().unwrap().contains("not checked out"));
        assert!(promotion_issue(&root, &staging).unwrap().unwrap().contains("refs/heads/main"));
        run(&["worktree", "remove", "../duplicate"]);
        assert!(promotion_issue(&root, &staging).unwrap().unwrap().contains("missing"));
        run(&["branch", "staging"]);
        assert!(promotion_issue(&root, &staging).unwrap().is_none());
        run(&["worktree", "add", "-q", "../linked", "staging"]);
        let reason = promotion_issue(&root, &staging).unwrap().unwrap();
        assert!(reason.contains("refs/heads/staging") && reason.contains("checked out"));
        assert_eq!(run(&["branch", "--show-current"]).stdout, b"local\n");
    }

    #[test]
    fn result_is_contained_by_ancestry_or_equivalent_cherry_pick() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let run = |args: &[&str]| checked(git::command(root).args(args)).unwrap();
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.name", "Fixture"]);
        run(&["config", "user.email", "fixture@example.test"]);
        run(&["commit", "--allow-empty", "-qm", "base"]);
        let base = tip(root, MAIN).unwrap();

        run(&["switch", "-qc", "result"]);
        fs::write(root.join("candidate.txt"), "worker change\n").unwrap();
        run(&["add", "candidate.txt"]);
        run(&["commit", "-qm", "worker result"]);
        let candidate = tip(root, "refs/heads/result").unwrap();
        let bundle = ResultBundle {
            id: String::new(),
            base: base.clone(),
            git: GitResult {
                commit: candidate.clone(),
                reference: "refs/heads/result".into(),
                changed_paths: vec!["candidate.txt".into()],
                preexisting_paths: vec![],
            },
        };
        let job = JobId("job-fixture".into());
        assert!(result_contained(root, &bundle, &candidate, &job).unwrap());
        assert!(!result_contained(root, &bundle, &base, &job).unwrap());

        run(&["switch", "-q", "main"]);
        run(&["commit", "--allow-empty", "-qm", "advance main"]);
        run(&["cherry-pick", &candidate.0]);
        let head = tip(root, MAIN).unwrap();
        assert!(!is_ancestor(root, &candidate, &head).unwrap());
        assert!(result_contained(root, &bundle, &head, &job).unwrap());
    }

    #[test]
    fn integration_merge_preserves_the_resolved_commit_message() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        checked(git::command(root).args(["init", "-q", "-b", "main"])).unwrap();
        checked(git::command(root).args(["config", "user.name", "Fixture"])).unwrap();
        checked(git::command(root).args(["config", "user.email", "fixture@example.test"])).unwrap();
        checked(git::command(root).args(["commit", "--allow-empty", "-qm", "base"])).unwrap();
        let base = tip(root, "refs/heads/main").unwrap();
        let tree = oid(git::command(root).args(["rev-parse", "HEAD^{tree}"])).unwrap();
        let child = |message: &str| {
            CommitId(oid(git::command(root).args([
                "commit-tree", &tree, "-p", &base.0, "-m", message,
            ])).unwrap())
        };
        let head = child("Advance main");
        let message = "作業結果を保存する\n\nResult details\n\nToryo-Job: job-fixture";
        let result = child(message);
        let merged = merge(root, &head, &result, message, &root.join("merge.log"))
            .unwrap()
            .unwrap();
        let output = checked(git::command(root).args(["show", "-s", "--format=%B", &merged.0])).unwrap();
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim_end(), message);
    }

    #[test]
    fn result_bundle_round_trips_from_a_canonical_job_directory() {
        let temp = tempfile::tempdir().unwrap();
        // Canonicalizing the directory produces an extended-length path on Windows.
        let directory = temp.path().canonicalize().unwrap();
        let root = directory.join("repo");
        fs::create_dir(&root).unwrap();
        checked(git::command(&root).args(["init", "-q", "-b", "dogfood"])).unwrap();
        let commit = |message: &str| {
            checked(git::command(&root).args([
                "-c", "user.name=Fixture", "-c", "user.email=fixture@example.test",
                "commit", "--allow-empty", "-qm", message,
            ])).unwrap();
            tip(&root, "refs/heads/dogfood").unwrap()
        };
        let base = commit("base");
        let result = commit("result");
        let reference = "refs/toryo/jobs/job-fixture/agent-fixture";
        checked(git::command(&root).args(["update-ref", reference, &result.0])).unwrap();
        let git = GitResult { commit: result, reference: reference.into(), changed_paths: vec![], preexisting_paths: vec![] };
        let mut bundle = save_bundle(&root, &directory, git, base).unwrap();
        let path = directory.join("result.bundle");
        verify_bundle(&root, &path, &bundle).unwrap();
        bundle.base = bundle.git.commit.clone();
        assert_eq!(verify_bundle(&root, &path, &bundle), Err(Error::InvalidInput));
    }
}
