//! In-memory admission checks for operator-requested shutdowns and updates.

use anyhow::{bail, ensure, Context, Result};
use fuzukue_proto::{DrainReason, SelfUpdateBlockerKind as Kind};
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

impl Update {
    pub(super) fn check_planned(
        &self,
        app: &App,
        requester: Option<&RequestingTurn>,
    ) -> Result<()> {
        let gate = self.gate.try_write().ok();
        self.check_planned_activity(app, requester, gate.is_none())
    }

    fn check_planned_activity(
        &self,
        app: &App,
        requester: Option<&RequestingTurn>,
        gate_held: bool,
    ) -> Result<()> {
        planned_activity(app, requester, gate_held, self.admitted_operations(), false)?;
        ensure!(
            matches!(*self.wait_control.lock().unwrap(), WaitControl::Closed)
                && !*self.swapping.borrow()
                && !self.trial_pending(),
            "The server is already draining or switching builds"
        );
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", test))]
    pub(super) async fn shutdown_for_package(&self, app: &App) -> bool {
        let Ok(_run) = self.run.try_lock() else { return false };
        let Ok(_gate) = self.gate.try_write() else { return false };
        let id = {
            let mut control = self.wait_control.lock().unwrap();
            if !matches!(*control, WaitControl::Closed) || self.trial_pending() || *self.swapping.borrow() {
                return false;
            }
            let id = self.next_wait_id();
            *control = WaitControl::PackageShutdown(id);
            id
        };
        let _wait = WaitGuard { control: &self.wait_control, id, reason: DrainReason::Shutdown };
        let idle = || matches!(planned_activity(app, None, false, self.admitted_operations(), true), Ok((_, false)));
        if !idle() {
            return false;
        }
        if !matches!(
            tokio::time::timeout(std::time::Duration::from_secs(10), app.flush_dirty_transcripts()).await,
            Ok(Ok(()))
        ) || !idle() {
            return false;
        }
        // The gate and cutoff span the final scan. Only the normal clean exit
        // follows. Neither wait-control requests nor the installer can force it.
        *self.wait_control.lock().unwrap() = WaitControl::Ready(id, DrainReason::Shutdown);
        self.shutdown_ready.send_replace(true);
        true
    }

    pub(super) fn begin_planned_wait(
        &self,
        app: &App,
        reason: DrainReason,
        requester: Option<&RequestingTurn>,
    ) -> Result<i64> {
        // Hold the write gate through cutoff when idle. Otherwise close admission
        // with the readers in place and require a fresh write gate before readiness.
        let gate = self.gate.try_write().ok();
        self.check_planned_activity(app, requester, gate.is_none())?;
        self.begin_wait_inner(reason, false, true)?
            .context("planned drain did not start")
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
            let (mut reason, mut waiting) =
                planned_activity(app, requester, gate.is_none(), self.admitted_operations(), true)?;
            if !waiting {
                tokio::time::timeout_at(deadline, app.flush_dirty_transcripts())
                    .await
                    .context("Planned operation aborted: timed out saving dirty transcripts")??;
                // The write gate spans the last inventory check and readiness.
                (reason, waiting) = planned_activity(app, requester, false, Vec::new(), true)?;
            }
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
    wait_for_requester_state: bool,
) -> Result<(SelfUpdateWaitReason, bool)> {
    let workspaces = app
        .try_loaded_workspaces()
        .context("Planned operation refused: workspace registry is busy, activity unknown")?;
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
        wait_for_requester_state && thread.checking
            && requester.is_some_and(|turn| turn.workspace == thread.workspace && turn.session == thread.id)
    };
    use crate::workspaces::BlockerScan;
    let scan = if wait_for_requester_state { BlockerScan::Cutoff } else { BlockerScan::Preflight };
    let mut reason = App::workspace_blockers(&workspaces, scan);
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
    let mut unknown =
        reason.checking_sessions || reason.threads.iter().any(|thread| thread.checking && !checking_requester(thread));
    for workspace in &workspaces {
        match crate::background_commands::current(workspace) {
            Some(threads) => commands += threads.values().map(Vec::len).sum::<usize>(),
            None => unknown = true,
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
        || unknown
        || !errors.is_empty()
    {
        bail!(
            "Planned operation refused: {turns} active turns, {workers} worker threads, {pending} queued work items or paused threads, \
             {approvals} approvals, {questions} questions, {mutations} mutations, {commands} background commands, \
             {recipes} recipes, {operations} other operations; admitted operations: [{}]; activity unknown: {unknown}, save/read errors: {}",
            reason.admitted_operations.join(", "),
            errors.len(),
        );
    }
    Ok((reason, waiting))
}
