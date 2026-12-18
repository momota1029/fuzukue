use super::*;
use crate::research::{Client, Context};

impl Client {
    pub(super) fn prepare_batch(&mut self, cx: &mut Context<Self>) {
        self.research.pins.reload(self.address);
        let s = self.research.plan.as_mut().unwrap();
        if s.plan.stale || !s.materials_pinned(&self.research.pins) {
            s.error = Some("plan-changed-help");
            return;
        }
        let Page::Configure(selection) = s.page.clone() else {
            return;
        };
        if self.fetching || !self.threads.iter().any(|t| t.id == selection.thread) {
            s.error = Some("run-choose");
            return;
        }
        let ranges = (0..s.inputs.len()).map(|i| s.value(i, cx)).collect();
        let plan = s.plan.clone();
        let address = self.address;
        let key = s.key.clone();
        s.busy = true;
        cx.spawn(async move |view, cx| {
            let batch = prepare(address, &plan, selection, ranges).await;
            let _ = view.update(cx, |this, cx| {
                if this.address != address {
                    return;
                }
                let dirty = plan.materials.iter().any(|m| {
                    m.resource
                        .tab(this)
                        .is_some_and(|t| t.has_unsaved_changes(cx) || t.is_saving(cx))
                });
                let Some(s) = this.research.plan.as_mut().filter(|s| s.key == key) else {
                    return;
                };
                s.busy = false;
                cx.notify();
                if dirty {
                    s.error = Some("research-source-dirty");
                    return;
                }
                this.research.pins.reload(address);
                if !s.materials_pinned(&this.research.pins)
                    || s.store.read().ok().as_ref() != Some(&plan)
                {
                    s.error = Some("plan-conflict");
                    return;
                }
                match batch {
                    Ok(batch) => {
                        s.page = Page::Dispatch(batch);
                        s.invalidate_reads();
                        s.scroll.set_offset(Default::default());
                    }
                    Err(error) => {
                        s.error =
                            Some(textbook::passage_error(&error).unwrap_or("run-prepare-error"))
                    }
                }
            });
        })
        .detach();
    }

    // Called only after the same edition and dirty-buffer checks as approval.
    pub(super) fn release_steps(&mut self, check: Check, cx: &mut Context<Self>) {
        let s = self.research.plan.as_mut().unwrap();
        let mut next = s.plan.clone();
        if !next.approved || next.stale {
            s.error = Some("plan-changed-help");
            return;
        }
        let wave = match (check, &s.page) {
            (Check::Dispatch, Page::Dispatch(batch)) => {
                if next.reserve(batch).is_err() {
                    s.error = Some("plan-conflict");
                    return;
                }
                next.start_wave()
            }
            (Check::Continue, Page::Summary) => next.start_wave(),
            (Check::Retry(i), Page::Summary) if next.ready(&next.steps[i]) => {
                let Some(a) = next.steps[i]
                    .attempt
                    .as_ref()
                    .filter(|a| a.phase == Phase::Sending)
                else {
                    return;
                };
                vec![a.clone()]
            }
            _ => return,
        };
        if wave.is_empty() {
            // Resume can be requested while both slots are still occupied.
            // The next successful poll checks the editions again before sending.
            if matches!(check, Check::Continue) && next.queued() {
                s.running = true;
            } else {
                s.error = Some("run-in-flight");
            }
            return;
        }
        // The revision CAS and membership check precede *every* transmission,
        // including a retry. No post occurs on a failed local write.
        if !s.save(next) {
            return;
        }
        if !matches!(check, Check::Retry(_)) {
            s.running = true;
        }
        s.page = Page::Summary;
        s.inputs.clear();
        s.scroll.set_offset(Default::default());
        self.update_steps(wave, true, cx);
    }

    pub(super) fn stop_step(&mut self, i: usize, cx: &mut Context<Self>) {
        let s = self.research.plan.as_mut().unwrap();
        s.running = false;
        let mut next = s.plan.clone();
        let Some(a) = next.steps.get_mut(i).and_then(|s| s.attempt.as_mut()) else {
            return;
        };
        if a.phase == Phase::Queued {
            a.phase = Phase::Cancelled;
            s.save(next);
        } else if a.phase.active() {
            a.phase = Phase::Stopping;
            let stop = a.clone();
            if s.save(next) {
                self.update_steps(vec![stop], true, cx);
            }
        }
    }

    pub(crate) fn poll_plan_jobs(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.research.plan.as_ref() else {
            return;
        };
        if s.busy || s.polling || !matches!(s.page, Page::Summary) || !s.plan.pending() {
            return;
        }
        let active: Vec<_> = s
            .plan
            .steps
            .iter()
            .filter_map(|s| s.attempt.as_ref())
            .filter(|a| a.phase.active())
            .cloned()
            .collect();
        if !active.is_empty() {
            self.update_steps(active, false, cx);
        }
    }

    fn update_steps(&mut self, attempts: Vec<Attempt>, send: bool, cx: &mut Context<Self>) {
        let s = self.research.plan.as_mut().unwrap();
        let address = self.address;
        let revision = s.plan.revision;
        if send {
            // Stop and Continue can now race an older read. Retire its
            // callback and release its slot even if the page stays open.
            s.invalidate_reads();
            s.busy = true;
            cx.notify();
        } else {
            // A passive read must not move the controls or disable Stop.
            s.polling = true;
        }
        let key = s.key.clone();
        cx.spawn(async move |view, cx| {
            let mut updates = Vec::new();
            let mut interrupted = false;
            // Admission is short and serialized per chat. The actual workers
            // run independently in the normal server scheduler.
            for mut a in attempts {
                // A lost admission receipt is resolved by the original post.
                // A lost stop receipt still needs confirmation or another stop.
                let unconfirmed = send && a.send(address).await.is_err();
                if unconfirmed && a.phase == Phase::Stopping {
                    interrupted = true;
                }
                if a.phase.active() {
                    let mut fresh = a.clone();
                    match fresh.refresh(address).await {
                        Ok(()) => a = fresh,
                        Err(_) => interrupted = true,
                    }
                }
                updates.push(a);
            }
            let _ = view.update(cx, |this, cx| {
                if this.address != address {
                    return;
                }
                let Some(s) = this.research.plan.as_mut().filter(|s| s.key == key) else {
                    return;
                };
                if send {
                    s.busy = false;
                    cx.notify();
                } else {
                    s.polling = false;
                    // A stop, retry or a new edition check supersedes this read.
                    if s.busy || s.plan.revision != revision {
                        return;
                    }
                }
                let previous = (s.error, s.running);
                if s.error == Some("run-disconnected") {
                    s.error = None;
                }
                let mut next = s.plan.clone();
                for mut a in updates {
                    let Some(step) = next.steps.iter_mut().find(|item| item.id == a.step) else {
                        return;
                    };
                    if step.attempt.as_ref().map(|old| &old.dispatch) != Some(&a.dispatch) {
                        return;
                    }
                    if matches!(
                        a.phase,
                        Phase::Missing | Phase::Failed | Phase::Cancelled | Phase::Waiting
                    ) {
                        s.running = false;
                    }
                    if a.phase == Phase::Missing {
                        next.approved = false;
                    }
                    if next.stale && !a.phase.active() {
                        a.phase = Phase::Missing;
                        a.artifact = None;
                    }
                    if a.phase == Phase::Complete {
                        if let Some(s) = &mut step.section {
                            s.draft.clear();
                        }
                    }
                    step.attempt = Some(a);
                }
                if !next.approved {
                    next.return_to_planning();
                }
                if next != s.plan {
                    cx.notify();
                    if !s.save(next) {
                        s.running = false;
                        return;
                    }
                }
                if interrupted {
                    s.running = false;
                    s.error = Some("run-disconnected");
                }
                if !s.plan.queued() {
                    s.running = false;
                }
                if previous != (s.error, s.running) {
                    cx.notify();
                }
                if s.running
                    && this.research.active
                    && !this.research.questions
                    && !this.research.breaks.open
                    && s.plan.approved
                    && !s.plan.clone().start_wave().is_empty()
                {
                    this.check_plan(Check::Continue, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn adopt_step(&mut self, i: usize, cx: &mut Context<Self>) {
        let s = self.research.plan.as_mut().unwrap();
        let step = &s.plan.steps[i];
        let Some(a) = step.attempt.clone() else {
            return;
        };
        if !matches!(s.page,Page::Artifact(n) if n==i)
            || !s.plan.approved
            || !step.accepted()
            || !s.plan.ready(step)
            || step.proof().as_ref() != Some(&step.evidence)
            || a.memo.is_some()
        {
            s.error = Some("plan-invalid");
            return;
        }
        let text = step.text().to_owned();
        if !s.save(s.plan.clone()) {
            return;
        }
        let key = s.key.clone();
        let address = self.address;
        s.busy = true;
        cx.spawn(async move |view, cx| {
            let memo = a.adopt(address, &text).await;
            let _ = view.update(cx, |this, cx| {
                if this.address != address {
                    return;
                }
                let Some(s) = this.research.plan.as_mut().filter(|s| s.key == key) else {
                    return;
                };
                s.busy = false;
                cx.notify();
                let Ok(id) = memo else {
                    s.error = Some("run-adopt-conflict");
                    return;
                };
                let mut next = s.plan.clone();
                next.steps[i].attempt.as_mut().unwrap().memo = Some(id);
                s.save(next);
            });
        })
        .detach();
    }
}
