//! A view over the desk and a text-only conversation, scoped to one destination.
//! A refresh may replace observations, never a draft or a selected excerpt.
use super::*;
use fuzukue_server_protocol::{research_desk::BreakPost, EventBody as E, Thread};
use gpui_kit::ScrollHandle;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Topic {
    Question(String, u64),
    Job(String),
    Step(String, String),
    Personal,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Draft {
    pub message: String,
    pub context: String,
    pub pending: Option<String>,
    pub topic: Option<Topic>,
    pub copied: Option<(Topic, String)>,
}

impl Draft {
    pub fn post(&self) -> BreakPost {
        BreakPost {
            id: self.pending.clone().unwrap_or_else(new_id),
            message: self.message.clone(),
            context: self.context.clone(),
        }
    }

    fn confirmed(&self, thread: &Thread) -> bool {
        if self.pending.is_none() {
            return false;
        }
        let post = self.post();
        thread.events.iter().any(|e| matches!(&e.body,
            E::UserMessage {client_request_id, text, attachments, regenerates: None}
            if client_request_id == &post.request() && text == &post.text() && attachments.is_empty()))
    }
}

#[derive(Default)]
pub(super) struct Space {
    pub open: bool,
    pub current: Option<String>,
    pub rooms: HashMap<String, Room>,
    pub plans: Vec<PlanItem>,
    watch: Option<Task<()>>,
    unassigned_topic: Option<Topic>,
}

pub(super) struct PlanItem {
    pub topic: Topic,
    pub title: String,
    pub status: &'static str,
    pub worker: Option<&'static str>,
    pub handoff: Option<String>,
    pub evidence: String,
}

pub(super) struct Room {
    pub message: Entity<TextareaState>,
    pub context: Entity<TextareaState>,
    pub history: Option<Thread>,
    pub scroll: ScrollHandle,
    pub progress_scroll: ScrollHandle,
    pub sending: bool,
    pub disk_error: bool,
    pub error: Option<&'static str>,
    pub checked: Option<(Instant, String)>,
    pub connection: Connection,
    storage: Storage,
    local: Local,
    _subscriptions: Vec<Subscription>,
}

impl Space {
    pub fn room(&self) -> Option<&Room> {
        self.rooms.get(self.current.as_ref()?)
    }

    fn room_mut(&mut self) -> Option<&mut Room> {
        self.rooms.get_mut(self.current.as_ref()?)
    }
}

impl Room {
    pub fn draft(&self) -> &Draft {
        self.local.conversation.as_ref().unwrap()
    }
    fn edit(&mut self) -> &mut Draft {
        self.local.conversation.as_mut().unwrap()
    }
    fn persist(&mut self) -> bool {
        self.disk_error = self.storage.save(&self.local).is_err();
        !self.disk_error
    }
    pub fn status(&self) -> Connection {
        self.connection.at(self.checked.as_ref().map(|c| c.0))
    }
    pub fn can_send(&self) -> bool {
        self.status() == Connection::Ready
            && !self.sending
            && !self.disk_error
            && self.history.as_ref().is_some_and(|t| !t.active)
            && BreakPost::valid_content(&self.draft().message, &self.draft().context)
    }
    fn accepted(&mut self, w: &mut Window, cx: &mut Context<Client>) {
        self.edit().pending = None;
        self.edit().message.clear();
        self.edit().context.clear();
        self.edit().copied = None;
        self.message
            .update(cx, |input, cx| input.set_value("", w, cx));
        self.context
            .update(cx, |input, cx| input.set_value("", w, cx));
        self.error = None;
        self.persist();
    }
    fn install(&mut self, history: Thread, w: &mut Window, cx: &mut Context<Client>) {
        if self.draft().confirmed(&history) {
            self.accepted(w, cx);
        }
        self.history = Some(history);
        self.checked = Some((
            Instant::now(),
            chrono::Local::now().format("%H:%M:%S").to_string(),
        ));
        self.connection = Connection::Ready;
    }
}

// Never infer a destination from a group or a material. A step with two
// different chat links is visible only on its plan.
fn visible_step(step: &plan::Step, thread: &str) -> bool {
    step.thread().is_none_or(|t| t == thread)
        && step.todo_thread.as_deref().is_none_or(|t| t == thread)
        && step.attempt.as_ref().is_none_or(|a| a.thread == thread)
}

fn plans(address: SocketAddr, groups: &[layout::Group], thread: &str) -> Vec<PlanItem> {
    use plan::Review;
    let mut items = Vec::new();
    for group in groups {
        let store = plan::Store::new(&client_state_dir(), address, &group.id);
        if !store.exists() {
            continue;
        }
        let Ok(plan) = store.read() else { continue };
        for step in plan.steps.iter().filter(|s| visible_step(s, thread)) {
            let status = match &step.review {
                _ if plan.stale => "plan-changed",
                Review::Submitted => "plan-submitted",
                Review::Returned(_) => "plan-returned",
                Review::Accepted(_) => "plan-accepted",
                Review::Outdated => "plan-outdated",
                Review::Open if !plan.approved => "plan-draft",
                Review::Open if !plan.ready(step) => "plan-blocked",
                Review::Open => "plan-open",
            };
            items.push(PlanItem {
                topic: Topic::Step(group.id.clone(), step.id.clone()),
                title: format!("{} · {}", group.name, step.title),
                status,
                worker: step.attempt.as_ref().map(|a| a.phase.label()),
                handoff: step.attempt.as_ref().map(|a| a.dispatch.request_id.clone()),
                evidence: step.evidence.clone(),
            });
        }
    }
    items
}

impl Client {
    pub(super) fn open_break(
        &mut self,
        thread: Option<String>,
        topic: Option<Topic>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if w.has_marked_text(cx) {
            return;
        }
        use gpui_kit::component::WindowExt as _;
        w.remove_notification::<pins::PinAdded>(cx);
        let chat = thread
            .or_else(|| self.research.breaks.current.clone())
            .or_else(|| self.research.thread.clone())
            .or_else(|| self.threads.first().map(|t| t.id.clone()));
        self.research.breaks.unassigned_topic = None;
        self.research.breaks.open = true;
        self.research.breaks.current = chat;
        self.load_threads(None, w, cx);
        self.resume_break(w, cx);
        if let Some(topic) = topic {
            if self.research.breaks.current.is_some() {
                self.select_break_topic(topic, cx);
            } else {
                self.research.breaks.unassigned_topic = Some(topic);
            }
        }
    }

    pub(super) fn resume_break(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(thread) = self.research.breaks.current.clone() {
            self.choose_break_chat(thread, w, cx);
        } else {
            self.local_selection_version += 1;
            cx.notify();
        }
    }

    pub(super) fn leave_break(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_marked_text(cx) {
            return;
        }
        self.local_selection_version += 1;
        self.research.breaks.open = false;
        self.research.breaks.watch = None;
        self.research.identity = None;
        self.poll_research(cx);
        self.tab_focus.focus(w, cx);
        cx.notify();
    }

    pub(crate) fn choose_break_chat(
        &mut self,
        thread: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if w.has_marked_text(cx) || !self.research.breaks.open {
            return;
        }
        self.local_selection_version += 1;
        self.research.identity = None;
        let space = &mut self.research.breaks;
        space.current = Some(thread.clone());
        space.plans.clear();
        let r = space.rooms.entry(thread.clone()).or_insert_with(|| {
            let (storage, mut local) =
                Storage::break_chat(&client_state_dir(), self.address, &thread);
            let draft = local.conversation.get_or_insert_default();
            let message = cx.new(|cx| {
                let mut state = crate::chat_input::new(3, w, cx)
                    .placeholder(self.locale.text("break-placeholder"));
                state.set_value(draft.message.clone(), w, cx);
                state
            });
            let context = cx.new(|cx| {
                let mut state = TextareaState::new(w, cx).auto_grow(1, 4);
                state.set_value(draft.context.clone(), w, cx);
                state
            });
            let mut subscriptions = Vec::new();
            for (is_message, field) in [(true, &message), (false, &context)] {
                let chat = thread.clone();
                subscriptions.push(cx.subscribe(field, move |this, field, event, cx| {
                    if !matches!(event, InputEvent::Change) {
                        return;
                    }
                    let Some(r) = this.research.breaks.rooms.get_mut(&chat) else {
                        return;
                    };
                    if r.draft().pending.is_some() {
                        return;
                    }
                    let value = field.read(cx).value().to_string();
                    if is_message {
                        r.edit().message = value;
                    } else {
                        if value.is_empty() {
                            r.edit().copied = None;
                        }
                        r.edit().context = value;
                    }
                    r.error = None;
                    r.persist();
                    cx.notify();
                }));
            }
            Room {
                message,
                context,
                local,
                disk_error: storage.unreadable(),
                storage,
                history: None,
                sending: false,
                error: None,
                checked: None,
                connection: Connection::Unknown,
                scroll: Default::default(),
                progress_scroll: Default::default(),
                _subscriptions: subscriptions,
            }
        });
        if r.draft().pending.is_none() {
            r.message.read(cx).focus_handle(cx).focus(w, cx);
        }
        if let Some(topic) = space.unassigned_topic.take() {
            self.select_break_topic(topic, cx);
        }
        self.watch_break(w, cx);
    }

    pub(crate) fn watch_break(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.research.breaks.current.clone() else {
            return;
        };
        let address = self.address;
        self.refresh_linked_questions(thread.clone(), cx);
        let mut groups = self.research.pins.layout.groups.clone();
        self.research.breaks.watch = Some(cx.spawn_in(w, async move |view, cx| loop {
            let destination = thread.clone();
            let (items, result) = smol::future::zip(
                smol::unblock(move || plans(address, &groups, &destination)),
                transport::write(address, &thread, ResearchAction::BreakHistory),
            )
            .await;
            let Ok(Some(delay)) = view.update_in(cx, |this, w, cx| {
                let desk = &mut this.research;
                if this.address != address
                    || !desk.active
                    || !desk.breaks.open
                    || desk.breaks.current.as_ref() != Some(&thread)
                {
                    return None;
                }
                desk.breaks.plans = items;
                let room = desk.breaks.rooms.get_mut(&thread)?;
                match result {
                    Ok(Response::Thread { thread: t }) if t.id == thread => room.install(t, w, cx),
                    Err(status) => room.connection = status,
                    _ => room.connection = Connection::Unknown,
                }
                let waiting = room.history.as_ref().is_some_and(|t| t.active)
                    || room.draft().pending.is_some();
                cx.notify();
                Some(if waiting && room.status() == Connection::Ready {
                    1
                } else {
                    5
                })
            }) else {
                break;
            };
            smol::Timer::after(Duration::from_secs(delay)).await;
            let Ok(Some(next)) = view.update(cx, |this, cx| {
                let desk = &mut this.research;
                if this.address != address
                    || !desk.active
                    || !desk.breaks.open
                    || desk.breaks.current.as_ref() != Some(&thread)
                {
                    return None;
                }
                this.refresh_linked_questions(thread.clone(), cx);
                Some(this.research.pins.layout.groups.clone())
            }) else {
                break;
            };
            groups = next;
        }));
        cx.notify();
    }

    pub(super) fn select_break_topic(&mut self, topic: Topic, cx: &mut Context<Self>) {
        if let Some(room) = self.research.breaks.room_mut() {
            room.edit().topic = Some(topic);
            room.progress_scroll.set_offset(Default::default());
            room.persist();
            cx.notify();
        }
    }

    pub(super) fn set_break_context(
        &mut self,
        source: Option<Topic>,
        text: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(room) = self.research.breaks.room_mut() else {
            return;
        };
        if room.draft().pending.is_some() || w.has_marked_text(cx) {
            return;
        }
        room.context
            .update(cx, |input, cx| input.set_value(text.clone(), w, cx));
        if let Some(topic) = &source {
            room.edit().topic = Some(topic.clone());
        }
        room.edit().copied = source.map(|t| (t, text.clone()));
        room.edit().context = text;
        room.persist();
        cx.notify();
    }

    pub(super) fn restore_break(&mut self, text: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(room) = self.research.breaks.room_mut() else {
            return;
        };
        if room.draft().pending.is_some()
            || !room.draft().message.is_empty()
            || !room.draft().context.is_empty()
            || w.has_marked_text(cx)
        {
            return;
        }
        let (message, context) = BreakPost::split(text);
        room.message
            .update(cx, |input, cx| input.set_value(message.to_owned(), w, cx));
        room.edit().message = message.to_owned();
        self.set_break_context(None, context.to_owned(), w, cx);
    }

    pub(crate) fn send_break(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let desk = &mut self.research;
        if !desk.active || !desk.breaks.open || w.has_marked_text(cx) {
            return;
        }
        let Some(thread) = desk.breaks.current.clone() else {
            return;
        };
        let Some(room) = desk.breaks.room_mut() else {
            return;
        };
        if !room.can_send() {
            return;
        }
        let post = room.draft().post();
        if room.message.read(cx).value().to_string() != post.message
            || room.context.read(cx).value().to_string() != post.context
        {
            return;
        }
        room.edit().pending = Some(post.id.clone());
        if !room.persist() {
            room.edit().pending = None;
            cx.notify();
            return;
        }
        room.sending = true;
        room.scroll.scroll_to_bottom();
        room.error = None;
        let address = self.address;
        cx.spawn_in(w, async move |view, cx| {
            let id = post.id.clone();
            let result =
                transport::write(address, &thread, ResearchAction::TakeBreak { post }).await;
            let _ = view.update_in(cx, |this, w, cx| {
                if this.address != address {
                    return;
                }
                let space = &mut this.research.breaks;
                let Some(room) = space.rooms.get_mut(&thread) else {
                    return;
                };
                room.sending = false;
                if room.draft().pending.as_ref() == Some(&id) {
                    match result {
                        Ok(Response::Accepted { thread_id, .. }) if thread_id == thread => {
                            room.accepted(w, cx);
                            room.connection = Connection::Unknown;
                        }
                        Ok(Response::Error { code, .. }) => {
                            room.edit().pending = None;
                            room.error = Some(if code == "busy" {
                                "research-busy"
                            } else {
                                "research-rejected"
                            });
                            room.persist();
                        }
                        _ => room.connection = Connection::Disconnected,
                    }
                }
                if this.research.active && space.open && space.current.as_ref() == Some(&thread) {
                    this.watch_break(w, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
impl Desk {
    pub(crate) fn break_milestone(&self, id: &str, cursor: u64) -> Option<&str> {
        let b = self.boards.get(self.breaks.current.as_ref()?)?;
        b.entry(id)?
            .history
            .posts
            .get(&cursor)?
            .milestones
            .last()
            .map(String::as_str)
    }

    pub(crate) fn break_inputs(&self) -> [Entity<TextareaState>; 2] {
        let r = self.breaks.room().unwrap();
        [r.message.clone(), r.context.clone()]
    }
    pub(crate) fn break_reply_cursor(&self) -> Option<u64> {
        self.breaks
            .room()?
            .history
            .as_ref()?
            .events
            .iter()
            .rev()
            .find(|e| matches!(e.body, E::ReplyDelta { .. }))
            .map(|e| e.cursor)
    }
    pub(crate) fn break_snapshot(&self) -> Option<(usize, Option<String>, Instant)> {
        let r = self.breaks.room()?;
        let t = r.history.as_ref()?;
        if !self.breaks.open || r.sending || r.status() != Connection::Ready || t.active {
            return None;
        }
        Some((
            t.events
                .iter()
                .filter(|e| matches!(e.body, E::ReplyDelta { .. }))
                .count(),
            r.draft().pending.clone(),
            r.checked.as_ref()?.0,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_and_endpoint_own_their_draft_and_frozen_retry() {
        let root = tempfile::tempdir().unwrap();
        let address = "127.0.0.1:2034".parse().unwrap();
        let (mut store, mut local) = Storage::break_chat(root.path(), address, "Yulang");
        let draft = Draft {
            message: "I isolated the inner scope.".into(),
            context: "Worker testing · verification pending".into(),
            pending: Some(new_id()),
            ..Default::default()
        };
        let frozen = draft.post();
        local.conversation = Some(draft);
        store.save(&local).unwrap();
        for (endpoint, chat) in [
            (address, "mm-CLT"),
            ("127.0.0.1:2035".parse().unwrap(), "Yulang"),
        ] {
            assert!(Storage::break_chat(root.path(), endpoint, chat)
                .1
                .conversation
                .is_none());
        }
        assert!(Storage::open(root.path(), address, "Yulang")
            .1
            .conversation
            .is_none());
        let restored = Storage::break_chat(root.path(), address, "Yulang")
            .1
            .conversation
            .unwrap();
        assert_eq!(restored.post(), frozen);
        let mut thread = Thread {
            id: "Yulang".into(),
            title: String::new(),
            active: false,
            pending: None,
            permission_mode: Default::default(),
            events: vec![fuzukue_server_protocol::Event {
                cursor: 1,
                body: E::UserMessage {
                    client_request_id: frozen.request(),
                    text: frozen.message.clone(),
                    attachments: vec![],
                    regenerates: None,
                },
            }],
        };
        assert!(!restored.confirmed(&thread));
        if let E::UserMessage { text, .. } = &mut thread.events[0].body {
            *text = frozen.text();
        }
        assert!(restored.confirmed(&thread));
    }

    #[test]
    fn linked_steps_never_follow_a_destination_switch() {
        let mut step = plan::Step::new("Lemma 3".into(), "bound".into(), "review".into(), vec![]);
        step.todo_thread = Some("mm-CLT".into());
        step.todo = Some(3);
        assert!(visible_step(&step, "mm-CLT"));
        assert!(!visible_step(&step, "Yulang"));
    }
}
