pub(crate) mod rows;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use fuzukue_proto::{
    ApprovalState, ApprovalSummary, GoalProgress, Plan, PlanStatus, ServerEvent, SidebarThreadActivity,
    SIDEBAR_ATTENTION_PROTOCOL,
};
use tokio::{sync::{broadcast, mpsc}, task::JoinHandle};

use crate::{App, Workspace};

pub(crate) struct Update {
    id: String,
    generation: u64,
    pub event: ServerEvent,
}

#[derive(Default)]
pub(crate) struct Subscriptions {
    tasks: HashMap<String, (u64, JoinHandle<()>)>,
    generation: u64,
}

impl Subscriptions {
    pub fn replace(
        &mut self, registry: &Arc<App>, active: &str, ids: Vec<String>, protocol: u32,
        out: &mpsc::Sender<Update>,
    ) {
        let attention = protocol >= SIDEBAR_ATTENTION_PROTOCOL;
        let mut ids: HashSet<_> = ids.into_iter().filter(|id| attention || id != active).collect();
        self.tasks.retain(|id, (_, task)| {
            if ids.remove(id) {
                true
            } else {
                task.abort();
                false
            }
        });
        for id in ids {
            self.generation += 1;
            let generation = self.generation;
            let task = tokio::spawn(watch(registry.clone(), id.clone(), generation, attention, out.clone()));
            self.tasks.insert(id, (generation, task));
        }
    }

    pub fn accepts(&self, update: &Update) -> bool {
        self.tasks.get(&update.id).is_some_and(|(generation, _)| *generation == update.generation)
    }
}

impl Drop for Subscriptions {
    fn drop(&mut self) {
        for (_, task) in self.tasks.values() {
            task.abort();
        }
    }
}

async fn watch(registry: Arc<App>, id: String, generation: u64, attention: bool, out: mpsc::Sender<Update>) {
    let send = |event| out.send(Update { id: id.clone(), generation, event });
    let load_id = id.clone();
    let loaded = tokio::task::spawn_blocking(move || {
        let _work = registry.self_update.get().map(|update| update.admit("Load workspace sidebar")).transpose()?;
        // Loading for a sidebar leaves the selected workspace and recency alone.
        registry.load(&load_id)
    }).await;
    let app = match loaded.map_err(anyhow::Error::from).and_then(|result| result) {
        Ok(app) => app,
        Err(error) => {
            let _ = send(ServerEvent::WorkspaceSidebarError { id: id.clone(), message: error.to_string() }).await;
            return;
        }
    };

    let (threads, mut live, mut revision) = app.hub.subscribe_sidebar();
    let mut threads = Some(threads);
    let (mut plans, mut plan_attention) = sidebar_plans(app.clone(), attention).await;
    let mut queue = if attention { approval_queue(app.clone()).await } else { None };
    let mut previous_attention = None;
    let mut feed = crate::chat_waiting::Feed::default();
    let mut waiting = Default::default();
    let mut previous = BTreeMap::new();
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        if let Some(next) = feed.latest(&app, None) {
            waiting = next;
        }
        let mut activity = activity(&app, &waiting, &plans);
        if attention {
            let mut pending = app.hub.sidebar_pending_input();
            for (thread, actions) in &plan_attention {
                pending.entry(thread.clone()).or_default().extend(actions.clone());
            }
            if let Some((approvals, _)) = &queue {
                for approval in approvals.values() {
                    pending.entry(approval.owner.thread.clone()).or_default()
                        .insert(format!("queue:{}", approval.approval_id), approval.created_at);
                }
            }
            for thread in pending.keys() {
                activity.entry(thread.clone()).or_default().needs_input = true;
            }
            if previous_attention.as_ref() != Some(&pending) {
                previous_attention = Some(pending.clone());
                if send(ServerEvent::WorkspaceSidebarAttention { id: id.clone(), pending }).await.is_err() {
                    return;
                }
            }
        }
        if threads.is_some() || activity != previous {
            previous = activity.clone();
            if send(ServerEvent::WorkspaceSidebar { id: id.clone(), threads: threads.take(), activity, revision }).await.is_err() {
                return;
            }
        }
        loop {
            tokio::select! {
                event = live.recv() => match event {
                    Ok(envelope) => match envelope.event {
                        ServerEvent::Threads { threads: list, revision: next } => {
                            revision = next;
                            threads = Some(list);
                            break;
                        }
                        ServerEvent::PlanChanged { session, plan, progress, .. } => {
                            if attention {
                                update_plan_attention(&mut plan_attention, &app, &session);
                            }
                            plans.insert(session, plan_activity(&plan, progress));
                            break;
                        }
                        ServerEvent::TurnActivity { .. } | ServerEvent::TurnEnded { .. }
                        | ServerEvent::QuestionAsked { .. } | ServerEvent::QuestionResolved { .. }
                        | ServerEvent::ApprovalRequested { .. } | ServerEvent::ApprovalResolved { .. }
                        | ServerEvent::Paused { .. } | ServerEvent::Resumed { .. } => break,
                        _ => {}
                    },
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let (list, current, next) = app.hub.subscribe_sidebar();
                        revision = next;
                        threads = Some(list);
                        live = current;
                        (plans, plan_attention) = sidebar_plans(app.clone(), attention).await;
                        break;
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                },
                update = async { queue.as_mut().unwrap().1.recv().await }, if queue.is_some() => {
                    match update {
                        Ok(approval) => {
                            let approvals = &mut queue.as_mut().unwrap().0;
                            if approval.state == ApprovalState::Pending {
                                approvals.insert(approval.approval_id.clone(), approval);
                            } else {
                                approvals.remove(&approval.approval_id);
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => queue = approval_queue(app.clone()).await,
                        Err(broadcast::error::RecvError::Closed) => queue = None,
                    }
                    break;
                }
                _ = tick.tick() => break,
            }
        }
    }
}

type PendingAttention = BTreeMap<String, BTreeMap<String, i64>>;

fn update_plan_attention(pending: &mut PendingAttention, app: &Workspace, session: &str) {
    let actions = crate::planner::sidebar_attention(app, session);
    if actions.is_empty() {
        pending.remove(session);
    } else {
        pending.insert(session.to_owned(), actions);
    }
}

async fn sidebar_plans(app: Arc<Workspace>, attention: bool) -> (BTreeMap<String, SidebarThreadActivity>, PendingAttention) {
    tokio::task::spawn_blocking(move || {
        let mut activity = BTreeMap::new();
        let mut pending = BTreeMap::new();
        for event in crate::planner::snapshots(&app) {
            if let ServerEvent::PlanChanged { session, plan, progress, .. } = event {
                if attention {
                    update_plan_attention(&mut pending, &app, &session);
                }
                activity.insert(session, plan_activity(&plan, progress));
            }
        }
        (activity, pending)
    }).await.unwrap_or_default()
}

async fn approval_queue(
    app: Arc<Workspace>,
) -> Option<(BTreeMap<String, ApprovalSummary>, broadcast::Receiver<ApprovalSummary>)> {
    let (pending, updates) = tokio::task::spawn_blocking(move || app.hub.pending_approvals()).await.ok()?.ok()?;
    Some((pending.into_iter().map(|approval| (approval.approval_id.clone(), approval)).collect(), updates))
}

fn plan_activity(plan: &Plan, progress: Option<GoalProgress>) -> SidebarThreadActivity {
    SidebarThreadActivity {
        has_plan: true,
        needs_input: !plan.paused_by_user && (plan.status == PlanStatus::WaitingForUser
            || plan.status != PlanStatus::Done && plan.verification.is_some()),
        waiting: !plan.paused_by_user && matches!(progress, Some(GoalProgress::Paused { .. })),
        ..Default::default()
    }
}

fn activity(
    app: &Workspace, waiting: &fuzukue_proto::ChatWaiting, plans: &BTreeMap<String, SidebarThreadActivity>,
) -> BTreeMap<String, SidebarThreadActivity> {
    let mut activity = plans.clone();
    let (running, paused) = app.hub.chat_activity();
    for id in running.into_iter().chain(app.delegates.running_sessions()) {
        activity.entry(id).or_default().running = true;
    }
    for id in paused.into_keys().chain(waiting.threads.iter().filter_map(|(id, reason)| {
        reason.is_some().then(|| id.clone())
    })) {
        activity.entry(id).or_default().waiting = true;
    }
    for id in app.hub.live_approval_threads() {
        activity.entry(id).or_default().needs_input = true;
    }
    for (id, status) in &waiting.goal_status {
        if !plans.contains_key(id) && matches!(status, fuzukue_proto::GoalTail::PendingVerification { .. }) {
            let state = activity.entry(id.clone()).or_default();
            state.needs_input = true;
            state.waiting = true;
        }
    }
    if let Some(only) = &waiting.background_wait_only {
        for (id, state) in &mut activity {
            state.background_wait_only = !state.running && !state.needs_input
                && only.for_thread(id);
        }
    }
    activity
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_preserves_background_only_wait_state() {
        let fixture = crate::test_support::TestDir::new();
        let app = Workspace::new(fixture.path().to_owned(), String::new(), fixture.path().join("state"), Arc::new(crate::Hub::new()));
        let mut waiting = fuzukue_proto::ChatWaiting::default();
        waiting.threads.insert("waiting".into(), Some(fuzukue_proto::ChatWaitReason::BackgroundTest));
        waiting.threads.insert("mixed".into(), Some(fuzukue_proto::ChatWaitReason::BackgroundBuild));
        waiting.background_wait_only = Some(fuzukue_proto::BackgroundWaitOnly {
            workspace: true,
            threads: BTreeMap::from([("mixed".into(), false)]),
        });
        let states = activity(&app, &waiting, &BTreeMap::new());
        assert!(states["waiting"].background_wait_only);
        assert!(!states["mixed"].background_wait_only);
    }

    #[test]
    fn finished_verification_is_idle_but_questions_and_pauses_are_not() {
        let mut plan = Plan {
            goal: String::new(), done_condition: String::new(), status: PlanStatus::Done,
            pace: None, done: vec![], next: vec![], rejected: vec![], question: None,
            verification: Some("Check the result".into()), paused_by_user: false,
        };
        let done = plan_activity(&plan, None);
        assert!(!done.needs_input && !done.waiting);
        let fixture = crate::test_support::TestDir::new();
        let app = Workspace::new(fixture.path().to_owned(), String::new(), fixture.path().join("state"), Arc::new(crate::Hub::new()));
        let mut waiting = fuzukue_proto::ChatWaiting::default();
        waiting.goal_status.insert("thread".into(), fuzukue_proto::GoalTail::PendingVerification { reason: "Check the result".into() });
        let plans = BTreeMap::from([("thread".into(), done)]);
        let state = activity(&app, &waiting, &plans)["thread"];
        assert!(!state.needs_input && !state.waiting);
        waiting.threads.insert("thread".into(), Some(fuzukue_proto::ChatWaitReason::QueuedTurn));
        assert!(activity(&app, &waiting, &plans)["thread"].waiting);
        assert!(plan_activity(&plan, Some(GoalProgress::Paused { resume_at: None })).waiting);
        plan.status = PlanStatus::WaitingForUser;
        assert!(plan_activity(&plan, None).needs_input);
        plan.status = PlanStatus::Active;
        assert!(plan_activity(&plan, None).needs_input);
    }
}
