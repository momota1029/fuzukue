use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use fuzukue_proto::{GoalProgress, Plan, PlanStatus, ServerEvent, SidebarThreadActivity};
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
    pub fn replace(&mut self, registry: &Arc<App>, active: &str, ids: Vec<String>, out: &mpsc::Sender<Update>) {
        let mut ids: HashSet<_> = ids.into_iter().filter(|id| id != active).collect();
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
            let task = tokio::spawn(watch(registry.clone(), id.clone(), generation, out.clone()));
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

async fn watch(registry: Arc<App>, id: String, generation: u64, out: mpsc::Sender<Update>) {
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

    let (threads, mut live) = app.hub.subscribe_sidebar();
    let mut threads = Some(threads);
    let mut plans = sidebar_plans(app.clone()).await;
    let mut feed = crate::chat_waiting::Feed::default();
    let mut waiting = Default::default();
    let mut previous = BTreeMap::new();
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        if let Some(next) = feed.latest(&app, None) {
            waiting = next;
        }
        let activity = activity(&app, &waiting, &plans);
        if threads.is_some() || activity != previous {
            previous = activity.clone();
            if send(ServerEvent::WorkspaceSidebar { id: id.clone(), threads: threads.take(), activity }).await.is_err() {
                return;
            }
        }
        loop {
            tokio::select! {
                event = live.recv() => match event {
                    Ok(envelope) => match envelope.event {
                        ServerEvent::Threads { threads: list } => {
                            threads = Some(list);
                            break;
                        }
                        ServerEvent::PlanChanged { session, plan, progress, .. } => {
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
                        let (list, current) = app.hub.subscribe_sidebar();
                        threads = Some(list);
                        live = current;
                        plans = sidebar_plans(app.clone()).await;
                        break;
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                },
                _ = tick.tick() => break,
            }
        }
    }
}

async fn sidebar_plans(app: Arc<Workspace>) -> BTreeMap<String, SidebarThreadActivity> {
    tokio::task::spawn_blocking(move || {
        crate::planner::snapshots(&app).into_iter().filter_map(|event| {
            match event {
                ServerEvent::PlanChanged { session, plan, progress, .. } => Some((session, plan_activity(&plan, progress))),
                _ => None,
            }
        }).collect()
    }).await.unwrap_or_default()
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
    activity
}

#[cfg(test)]
mod tests {
    use super::*;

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
