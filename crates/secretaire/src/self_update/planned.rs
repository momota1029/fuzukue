//! In-memory admission checks for operator-requested shutdowns and updates.

use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use fuzukue_proto::{DrainReason, SelfUpdateBlockerKind as Kind};
use tokio::sync::RwLockWriteGuard;
use tokio::time::Instant;

use super::{
    SelfUpdateWait, SelfUpdateWaitReason, State, Step, Update, WaitAction, WaitControl, WaitGuard,
    WaitOutcome,
};
use crate::{App, Workspace};

#[cfg(test)]
#[path = "planned_tests.rs"]
mod tests;

/// Identifies a single authenticated front-desk turn in this server process.
#[derive(Clone)]
pub(crate) struct RequestingTurn {
    workspace: String,
    session: String,
    generation: u64,
}

impl RequestingTurn {
    pub(crate) fn capture(workspace: &Workspace, session: &str, proof: &str) -> Option<Self> {
        Some(Self {
            workspace: workspace.id.clone(),
            session: session.into(),
            generation: workspace.hub.update_request_generation(session, proof)?,
        })
    }

    // The backend receives this proof in its turn input, never through the
    // session's MCP connection. A delayed call retains the proof of its origin.
    pub(crate) fn proof_instruction(proof: &str) -> String {
        harness_format!(
            "(secretaire) For self_update start, canary, or promote in this turn, pass turn_proof: {proof}. Use it only as a tool argument.",
            "（secretaire）このターンで self_update の start、canary、promote を呼ぶときは turn_proof に {proof} を渡す。道具の引数にだけ使う。"
        )
    }
}

const ACTIVITY_RETRY_LIMIT: Duration = Duration::from_secs(2);
const ACTIVITY_RETRY_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Debug)]
pub(super) struct ActivityUnknown(String);

impl std::fmt::Display for ActivityUnknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Planned operation refused: activity unknown: {}", self.0)
    }
}

impl std::error::Error for ActivityUnknown {}

impl ActivityUnknown {
    fn workspace_registry() -> Self {
        Self("workspace registry".into())
    }
}

async fn retry_unknown_until(error: anyhow::Error, deadline: Instant) -> Result<()> {
    let now = Instant::now();
    if !error.is::<ActivityUnknown>() || now >= deadline {
        return Err(error);
    }
    tokio::time::sleep_until(deadline.min(now + ACTIVITY_RETRY_INTERVAL)).await;
    Ok(())
}

impl Update {
    pub(super) async fn check_planned(
        &self,
        app: &App,
        requester: Option<&RequestingTurn>,
    ) -> Result<()> {
        self.planned_preflight(app, requester).await.map(drop)
    }

    async fn planned_preflight(
        &self,
        app: &App,
        requester: Option<&RequestingTurn>,
    ) -> Result<Option<RwLockWriteGuard<'_, ()>>> {
        let deadline = Instant::now() + ACTIVITY_RETRY_LIMIT;
        loop {
            let gate = self.gate.try_write().ok();
            match planned_activity(app, requester, gate.is_none(), self.admitted_operations(), false) {
                Ok(_) => {
                    ensure!(self.admission_open(), "The server is already draining or switching builds");
                    return Ok(gate);
                }
                Err(error) if error.is::<ActivityUnknown>() && self.admission_open() => {
                    drop(gate);
                    retry_unknown_until(error, deadline).await?;
                }
                Err(error) => return Err(error),
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos", test))]
    pub(super) async fn shutdown_for_package(&self, app: &App) -> Result<()> {
        let _run = self.run.try_lock().context("A server update is active")?;
        let mut gate = self.gate.try_write().context("Work is admitted")?;
        let id = {
            let mut control = self.wait_control.lock().unwrap();
            ensure!(
                matches!(*control, WaitControl::Closed) && !self.trial_pending() && !*self.swapping.borrow(),
                "The server is already draining or switching builds"
            );
            let id = self.next_wait_id();
            *control = WaitControl::PackageShutdown(id);
            id
        };
        let _wait = WaitGuard { control: &self.wait_control, id, reason: DrainReason::Shutdown };
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut unknown_deadline = None;
        loop {
            match self.planned_checkpoint(app, None, false, deadline).await {
                Ok((_, waiting)) => {
                    ensure!(!waiting, "Work is active");
                    break;
                }
                Err(error) => {
                    // The cutoff still denies admission during the retry.
                    drop(gate);
                    let retry_by = *unknown_deadline.get_or_insert_with(|| deadline.min(Instant::now() + ACTIVITY_RETRY_LIMIT));
                    retry_unknown_until(error, retry_by).await?;
                    gate = self.gate.try_write().context("Work is admitted")?;
                }
            }
        }
        // The gate and cutoff span the final scan. Only the normal clean exit
        // follows. Neither wait-control requests nor the installer can force it.
        let mut control = self.wait_control.lock().unwrap();
        ensure!(matches!(*control, WaitControl::PackageShutdown(current) if current == id),
            "Package shutdown was superseded");
        *control = WaitControl::Ready(id, DrainReason::Shutdown);
        self.shutdown_ready.send_replace(true);
        Ok(())
    }

    pub(super) async fn begin_planned_wait(
        &self,
        app: &App,
        reason: DrainReason,
        requester: Option<&RequestingTurn>,
    ) -> Result<i64> {
        // Hold the write gate through cutoff when idle. Otherwise close admission
        // with the readers in place and require a fresh write gate before readiness.
        let _gate = self.planned_preflight(app, requester).await?;
        self.begin_wait_inner(reason, false, true)?
            .context("planned drain did not start")
    }

    async fn planned_checkpoint(
        &self,
        app: &App,
        requester: Option<&RequestingTurn>,
        gate_held: bool,
        deadline: Instant,
    ) -> Result<(SelfUpdateWaitReason, bool)> {
        let (reason, waiting) =
            planned_activity(app, requester, gate_held, self.admitted_operations(), true)?;
        if waiting {
            return Ok((reason, waiting));
        }

        let workspaces = app.try_loaded_workspaces().ok_or_else(ActivityUnknown::workspace_registry)?;
        tokio::time::timeout_at(deadline, App::flush_workspace_transcripts(workspaces))
            .await
            .context("Planned operation aborted: timed out saving dirty transcripts")??;
        // The caller holds the write gate across the checkpoint and final scan.
        planned_activity(app, requester, false, Vec::new(), true)
    }

    pub(super) async fn wait_for_planned<'a>(
        &'a self,
        app: &App,
        wait: &WaitGuard<'_>,
        requester: Option<&RequestingTurn>,
        deadline: Instant,
    ) -> Result<WaitOutcome<'a>> {
        if wait.reason == DrainReason::Update {
            self.step(Step::Wait, State::Running);
        }
        let mut unknown_deadline = None;
        loop {
            let changed = self.wait_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let gate = self.gate.try_write().ok();
            let action = {
                let mut control = self.wait_control.lock().unwrap();
                let WaitControl::Planned(id, reason, action) = *control else {
                    return Ok(WaitOutcome::Cancelled);
                };
                if (id, reason) != (wait.id, wait.reason) {
                    return Ok(WaitOutcome::Cancelled);
                }
                if action == Some(WaitAction::Force) {
                    *control = WaitControl::Requested(id, reason, WaitAction::Force);
                }
                action
            };
            match action {
                Some(WaitAction::Cancel) => return self.finish_cancelled_wait(wait),
                Some(WaitAction::Force) => {
                    drop(gate);
                    let idle = self.wait_for_idle(app, wait, None).await;
                    if idle.is_err() {
                        app.notify_drain_cancelled(wait.id, wait.reason).await;
                    }
                    return idle;
                }
                None => {}
            }
            let (reason, waiting) = match self.planned_checkpoint(app, requester, gate.is_none(), deadline).await {
                Ok(activity) => {
                    unknown_deadline = None;
                    activity
                }
                Err(error) if error.is::<ActivityUnknown>() => {
                    drop(gate);
                    let retry_by = *unknown_deadline.get_or_insert_with(|| deadline.min(Instant::now() + ACTIVITY_RETRY_LIMIT));
                    tokio::select! {
                        biased;
                        result = retry_unknown_until(error, retry_by) => result?,
                        _ = &mut changed => {}
                    }
                    continue;
                }
                Err(error) => return Err(error),
            };
            if !waiting {
                let mut control = self.wait_control.lock().unwrap();
                match *control {
                    WaitControl::Planned(id, reason, None)
                        if (id, reason) == (wait.id, wait.reason) =>
                    {
                        *control = WaitControl::Ready(id, reason);
                        if reason == DrainReason::Update {
                            fuzukue_proto::update_timing::record(
                                fuzukue_proto::update_timing::Phase::DurableAdmissionStop, Some(id),
                            );
                        }
                        return Ok(WaitOutcome::Ready(gate.expect("readiness requires the write gate")));
                    }
                    WaitControl::Planned(id, reason, Some(_))
                        if (id, reason) == (wait.id, wait.reason) =>
                    {
                        continue
                    }
                    _ => return Ok(WaitOutcome::Cancelled),
                }
            }

            let now = Instant::now();
            let operations = reason.admitted_operations.join(", ");
            ensure!(
                now < deadline,
                "Planned operation timed out waiting for {}",
                if !operations.is_empty() {
                    operations.as_str()
                } else if reason.blockers.iter().any(|blocker| blocker.kind == Kind::Review) {
                    "background reviews"
                } else if reason.gate_held {
                    "admission to clear"
                } else {
                    "the requesting front-desk turn to finish"
                }
            );
            let jobs_running = reason.admitted_operations.len().max(1);
            self.drain_status.send_if_modified(|current| {
                let Some(status) = current
                    .as_mut()
                    .filter(|status| status.started_at == wait.id)
                else {
                    return false;
                };
                if status.blocking == reason && status.jobs_running == jobs_running {
                    return false;
                }
                status.jobs_running = jobs_running;
                status.blocking = reason.clone();
                true
            });
            if self.status.send_if_modified(|status| {
                if status
                    .wait
                    .as_ref()
                    .is_some_and(|current| current.reason == reason)
                {
                    return false;
                }
                status.wait = Some(SelfUpdateWait {
                    started_at: wait.id,
                    elapsed_secs: super::elapsed_wait(wait.id),
                    reason,
                    forcing: false,
                });
                true
            }) {
                self.save_status()?;
            }
            drop(gate);
            tokio::select! {
                _ = tokio::time::sleep_until(deadline.min(now + std::time::Duration::from_millis(250))) => {}
                _ = &mut changed => {}
            }
        }
    }
}

fn planned_activity(
    app: &App,
    requester: Option<&RequestingTurn>,
    gate_held: bool,
    admitted_operations: Vec<String>,
    cutoff: bool,
) -> Result<(SelfUpdateWaitReason, bool)> {
    let workspaces = app.try_loaded_workspaces().ok_or_else(ActivityUnknown::workspace_registry)?;
    // The gate excludes new turns. Resolve the exemption before collecting
    // activity so completion during the scan cannot turn it into a blocker.
    let active_requester = requester.filter(|requester| {
        workspaces.iter().any(|workspace| {
            workspace.id == requester.workspace
                && workspace
                    .hub
                    .partner_is_only_turn(&requester.session, requester.generation)
        })
    });
    let is_requester = |workspace: &str, session: &str| {
        active_requester.is_some_and(|turn| turn.workspace == workspace && turn.session == session)
    };
    // During cutoff, let Claude release its state lock after turn cleanup.
    // Admission stays closed and readiness still requires an inspected state.
    let checking_requester = |thread: &fuzukue_proto::SelfUpdateBlockingThread| {
        cutoff && thread.checking
            && requester.is_some_and(|turn| turn.workspace == thread.workspace && turn.session == thread.id)
    };
    use crate::workspaces::BlockerScan;
    let scan = if cutoff { BlockerScan::Cutoff } else { BlockerScan::Preflight };
    let mut reason = App::workspace_blockers(&workspaces, scan);
    let mut unknown = Vec::new();
    if reason.checking_sessions {
        unknown.push("Claude sessions registry".into());
    }
    for thread in reason.threads.iter().filter(|thread| thread.checking && !checking_requester(thread)) {
        unknown.push(format!("Claude session state ({} / {})", thread.workspace, thread.id));
    }
    let errors = App::workspace_drain_errors(&workspaces, &mut reason);
    reason.gate_held = gate_held;
    reason.admitted_operations = admitted_operations;
    let waiting = reason.gate_held
        || !reason.admitted_operations.is_empty()
        || reason.blockers.iter().any(|blocker| blocker.kind == Kind::Review)
        || reason.threads
        .iter()
        .any(|thread| checking_requester(thread) || thread.running && is_requester(&thread.workspace, &thread.id));
    let turns = reason
        .threads
        .iter()
        .filter(|thread| thread.running && !is_requester(&thread.workspace, &thread.id))
        .count();
    let workers = reason
        .blockers
        .iter()
        .filter(|blocker| blocker.kind == Kind::Worker)
        .count()
        .max(reason.threads.iter().filter(|thread| thread.worker).count());
    let pending = reason
        .threads
        .iter()
        .filter(|thread| thread.queued || thread.paused)
        .count();
    let approvals = reason
        .blockers
        .iter()
        .filter(|blocker| blocker.kind == Kind::Approval)
        .count();
    let questions = reason
        .blockers
        .iter()
        .filter(|blocker| blocker.kind == Kind::Question)
        .count();
    let mutations = app.mutations.count();
    let jobs: usize = workspaces
        .iter()
        .map(|workspace| workspace.running_test_count() + usize::from(workspace.active_build().is_some()))
        .sum();
    let mut commands = 0;
    for workspace in &workspaces {
        match crate::background_commands::current(workspace) {
            Ok(threads) => commands += threads.values().map(Vec::len).sum::<usize>(),
            Err(source) => unknown.push(format!("{source} ({})", workspace.id)),
        }
    }
    let recipes = crate::recipes::active_count();
    let operations = reason
        .blockers
        .iter()
        .filter(|blocker| {
            !matches!(
                blocker.kind,
                Kind::Turn | Kind::Worker | Kind::Approval | Kind::Question | Kind::Review
            )
        })
        .count()
        .max(jobs);
    if turns
        + workers
        + pending
        + approvals
        + questions
        + mutations
        + commands
        + recipes
        + operations
        > 0
        || !errors.is_empty()
    {
        bail!(
            "Planned operation refused: {turns} active turns, {workers} worker threads, {pending} queued work items or paused threads, \
             {approvals} approvals, {questions} questions, {mutations} mutations, {commands} background commands, \
             {recipes} recipes, {operations} other operations; admitted operations: [{}]; activity unknown: [{}], save/read errors: {}",
            reason.admitted_operations.join(", "),
            unknown.join(", "),
            errors.len(),
        );
    }
    if !unknown.is_empty() {
        return Err(ActivityUnknown(unknown.join(", ")).into());
    }
    Ok((reason, waiting))
}
