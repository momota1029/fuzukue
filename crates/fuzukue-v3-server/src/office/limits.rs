//! Read usage only on an explicit opt-in. No dialogue, file or workspace is
//! sent to the CLI. A reset time schedules a recheck, never an authorization.
use super::*;
use fuzukue_v3::{office::CodexLimits, AgentRun};
use std::time::Duration;

impl Entry {
    fn uses_codex(&self) -> bool {
        if self.demo {
            return false;
        }
        let Some(run) = &self.request.agents else {
            return true;
        };
        run.verify
            || !AgentRun::external(self.resume.selected.as_ref().unwrap_or(&run.model))
            || [&run.front, &run.reviewer]
                .iter()
                .any(|id| !id.is_empty() && !AgentRun::external(id))
            || (self.resume.selected.is_none()
                && run.candidates.iter().any(|id| !AgentRun::external(id)))
    }
}

impl Queue {
    fn waiting_for_codex(&self) -> bool {
        self.entries
            .iter()
            .any(|e| self.ready(&e.job) && e.uses_codex())
    }

    pub(super) fn codex_wait(&self, entry: &Entry) -> bool {
        let limits = &self.team.limits;
        limits.enabled
            && entry.uses_codex()
            && (limits.blocked || self.team.next_poll <= team::now())
    }

    pub(super) fn codex_low(&self, entry: &Entry) -> bool {
        let limits = &self.team.limits;
        limits.enabled
            && !limits.unavailable
            && limits.remaining.is_some_and(|n| n <= 25)
            && entry.uses_codex()
    }

    pub(super) fn another_codex_job(&self) -> bool {
        self.entries
            .iter()
            .any(|e| e.job.status == Status::Running && e.uses_codex())
    }

    pub(super) fn next_wake(&self) -> Option<Duration> {
        let budget = self.budget_wake();
        if self.team.limits.enabled
            && (self.team.next_poll == 0 || (budget.is_none() && self.waiting_for_codex()))
        {
            let poll = Duration::from_secs(
                self.team
                    .next_poll
                    .saturating_sub(team::now())
                    .clamp(1, 300),
            );
            Some(budget.map_or(poll, |b| b.min(poll)))
        } else {
            budget
        }
    }

    fn should_poll(&self) -> bool {
        self.team.limits.enabled
            && (self.team.next_poll == 0
                || (self.team.next_poll <= team::now()
                    && self.waiting_for_codex()
                    && !self.capacity().exhausted))
    }

    fn record_limits(&mut self, result: Result<CodexLimits>, at: u64) {
        let limits = &mut self.team.limits;
        if let Ok(snapshot) = result {
            *limits = snapshot;
            limits.enabled = true;
            limits.checked_at = at;
            limits.unavailable = false;
        } else {
            // Preserve a known denial. A missing CLI alone should not stop
            // a queue that only knows about the owner's local budget.
            limits.unavailable = true;
        }
        let interval = if limits.unavailable { 60 } else { 300 };
        self.team.next_poll = if limits.resets_at > at {
            limits.resets_at.min(at.saturating_add(interval))
        } else {
            at.saturating_add(interval)
        };
    }
}

impl Server {
    pub(super) async fn poll_codex(&self) {
        if self.demo
            || !self
                .office
                .queue
                .lock()
                .unwrap()
                .as_ref()
                .is_ok_and(Queue::should_poll)
        {
            return;
        }
        let result = self.chat.codex_limits().await;
        let mut guard = self.office.queue.lock().unwrap();
        if let Ok(queue) = guard.as_mut() {
            if queue.team.limits.enabled {
                queue.record_limits(result, team::now());
                if let Err(e) = queue.save(&self.home) {
                    eprintln!("office limits: {e:#}");
                }
            }
        }
    }
}
