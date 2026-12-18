use super::*;
use crate::research::{
    client_state_dir, model::State, Board, Client, Connection, Context, Draft, Entity, Request,
    Response, TextareaState, Window,
};
use gpui_kit::{AppContext as _, Focusable as _};

pub(in crate::research) struct Session {
    pub store: Store,
    pub plan: Plan,
    pub key: String,
    pub page: Page,
    pub inputs: Vec<Entity<TextareaState>>,
    pub busy: bool,
    pub error: Option<&'static str>,
    pub todos: Vec<TodoOption>,
    pub observed: Vec<Material>,
    pub scroll: gpui_kit::ScrollHandle,
}

#[derive(Clone)]
pub(in crate::research) enum Page {
    Summary,
    Goal(Vec<Resource>),
    Step(usize, Step),
    Delete(usize),
    Submit(usize),
    Review(usize),
    Ask,
    Chats,
    Todos(String),
    Import(String),
    Preview(Vec<Step>, String),
}

#[derive(Clone)]
pub(in crate::research) enum Action {
    Back,
    Reload,
    Show(Page),
    Toggle(Resource),
    Dependency(String),
    Link(Card),
    Todo(i64),
    Move(usize, usize),
    Reopen(usize),
    Save,
    Check(Check),
    Parse,
    Request(String),
    Visit(Card),
    VisitChat(String),
}

#[derive(Clone, Copy)]
pub(in crate::research) enum Check {
    Resume,
    Goal,
    Approve,
    Submit(usize),
    Review(usize, bool),
}

impl Session {
    pub fn editing(&self) -> bool {
        !matches!(
            self.page,
            Page::Summary | Page::Ask | Page::Chats | Page::Todos(_)
        )
    }

    pub fn goal(&self) -> Page {
        Page::Goal(
            self.plan
                .materials
                .iter()
                .map(|m| m.resource.clone())
                .collect(),
        )
    }

    pub fn value(&self, i: usize, cx: &Context<Client>) -> String {
        self.inputs[i]
            .read(cx)
            .value()
            .to_string()
            .trim()
            .to_owned()
    }

    fn save(&mut self, next: Plan) -> bool {
        if next.validate().is_err() {
            self.error = Some("plan-invalid");
            return false;
        }
        match self.store.save(next) {
            Ok(saved) => {
                self.plan = saved;
                self.error = None;
                true
            }
            Err(_) => {
                self.error = Some("plan-conflict");
                false
            }
        }
    }

    pub fn prompt(&self, instruction: &str) -> String {
        let names: Vec<_> = self
            .plan
            .materials
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let name = match &m.resource {
                    Resource::File { file } => file
                        .locator
                        .relative_path
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or_default()
                        .to_string(),
                    _ => format!("#{}", i + 1),
                };
                format!("{name} @ {}", m.version)
            })
            .collect();
        let brief = serde_json::json!({"artifact": self.plan.artifact, "materials": names});
        format!("{instruction}\n{brief}\n\n[{{\"title\":\"…\",\"output\":\"…\",\"criteria\":\"…\",\"after\":[]}},{{\"title\":\"…\",\"output\":\"…\",\"criteria\":\"…\",\"after\":[1]}}]")
    }

    fn change(&self, action: Action, cx: &Context<Client>) -> Result<Plan> {
        let mut next = self.plan.clone();
        match (action, &self.page) {
            (Action::Reopen(i), _) => next.reopen(i)?,
            (Action::Move(a, b), _) => {
                ensure!(next.can_swap(a, b));
                next.steps.swap(a, b);
                next.approved = false;
            }
            (Action::Save, Page::Step(i, step)) => {
                let mut step = step.clone();
                step.title = self.value(0, cx);
                step.output = self.value(1, cx);
                step.criteria = self.value(2, cx);
                next.edit(*i, step)?;
            }
            (Action::Save, Page::Delete(i)) => next.remove(*i)?,
            (Action::Save, Page::Preview(items, _)) => {
                next.steps.extend(items.clone());
                next.approved = false;
            }
            _ => anyhow::bail!("invalid plan action"),
        }
        Ok(next)
    }
}

pub(in crate::research) struct TodoOption {
    pub id: i64,
    pub title: String,
    pub spec: String,
}

impl TodoOption {
    pub fn step(&self, thread: &str) -> Step {
        let mut step = Step::new(self.title.clone(), String::new(), self.spec.clone(), vec![]);
        step.todo_thread = Some(thread.to_owned());
        step.todo = Some(self.id);
        step
    }
}

fn todo_options(thread: &str, response: Response) -> Option<Vec<TodoOption>> {
    let Response::OpenWork { thread_id, work } = response else {
        return None;
    };
    if thread_id != thread {
        return None;
    }
    Some(
        work["todos"]
            .as_array()?
            .iter()
            .filter_map(|t| {
                let id = t["id"].as_i64()?;
                let title = t["text"].as_str()?;
                let spec = t["spec"].as_str().unwrap_or_default();
                (id > 0 && valid(title) && spec.len() <= MAX_TEXT && t["state"] != "done").then(
                    || TodoOption {
                        id,
                        title: title.to_owned(),
                        spec: spec.to_owned(),
                    },
                )
            })
            .collect(),
    )
}

impl Client {
    pub(in crate::research) fn open_plan(
        &mut self,
        group: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use gpui_kit::component::{notification::Notification, WindowExt as _};
        self.research.pins.reload(self.address);
        let store = Store::new(&client_state_dir(), self.address, group);
        let Ok(plan) = store.read().and_then(|plan| {
            ensure!(self
                .research
                .pins
                .layout
                .groups
                .iter()
                .any(|g| g.id == group));
            Ok(plan)
        }) else {
            w.push_notification(
                Notification::warning(self.locale.text("plan-conflict")).id::<Session>(),
                cx,
            );
            return;
        };
        self.local_selection_version += 1;
        let new = plan.revision == 0;
        let request = plan.request.clone();
        self.research.plan = Some(Session {
            store,
            plan,
            page: Page::Summary,
            key: new_id(),
            inputs: vec![],
            busy: false,
            todos: vec![],
            observed: vec![],
            error: None,
            scroll: Default::default(),
        });
        if new {
            self.plan_page(Page::Goal(vec![]), w, cx);
        } else {
            self.check_plan(Check::Resume, cx);
        }
        if let Some(q) = request {
            self.refresh_linked_questions(q.thread, cx);
        }
        cx.notify();
    }

    fn plan_page(&mut self, page: Page, w: &mut Window, cx: &mut Context<Self>) {
        let s = self.research.plan.as_mut().unwrap();
        let values = match &page {
            Page::Goal(_) => vec![&s.plan.artifact],
            Page::Step(_, step) => vec![&step.title, &step.output, &step.criteria],
            Page::Submit(i) => vec![&s.plan.steps[*i].evidence],
            Page::Import(text) => vec![text],
            _ => vec![],
        };
        s.inputs = values
            .into_iter()
            .enumerate()
            .map(|(i, value)| {
                // A copied specification may wrap before the editor has measured it.
                let rows = if i == 2 && matches!(page, Page::Step(..)) {
                    3
                } else {
                    1
                };
                cx.new(|cx| {
                    let mut input = TextareaState::new(w, cx).auto_grow(rows, 7);
                    input.set_value(value.clone(), w, cx);
                    input
                })
            })
            .collect();
        if matches!(page, Page::Review(_)) {
            s.inputs
                .push(cx.new(|cx| TextareaState::new(w, cx).auto_grow(2, 7)));
        }
        let focus = match &page {
            Page::Step(_, step) if step.todo.is_some() && step.output.is_empty() => 1,
            _ => 0,
        };
        if let Some(input) = s.inputs.get(focus) {
            input.read(cx).focus_handle(cx).focus(w, cx);
        } else {
            self.tab_focus.focus(w, cx);
        }
        s.error = None;
        s.key = new_id();
        s.busy = false;
        s.page = page;
        s.scroll.set_offset(Default::default());
        s.todos.clear();
        if matches!(s.page, Page::Ask | Page::Chats) {
            self.load_threads(None, w, cx);
        } else {
            self.load_plan_todos(cx);
        }
        cx.notify();
    }

    fn load_plan_todos(&mut self, cx: &mut Context<Self>) {
        let s = self.research.plan.as_mut().unwrap();
        s.todos.clear();
        let thread = match &s.page {
            Page::Todos(thread) if self.threads.iter().any(|t| t.id == *thread) => {
                s.busy = true;
                thread.clone()
            }
            Page::Step(_, step)
                if self.research.pins.layout.groups.iter().any(|g| {
                    g.id == s.store.group
                        && step
                            .link
                            .as_ref()
                            .is_some_and(|card| g.cards.contains(card))
                }) =>
            {
                let Some(thread) = step.thread() else { return };
                thread.to_owned()
            }
            _ => return,
        };
        let address = self.address;
        let key = s.key.clone();
        cx.spawn(async move |view, cx| {
            // Take only the initial work snapshot, on its own bounded connection.
            let todos = crate::wire::command(
                address,
                &Request::WatchOpenWork {
                    thread_id: thread.clone(),
                },
            )
            .await
            .ok()
            .and_then(|response| todo_options(&thread, response));
            let _ = view.update(cx, |this, cx| {
                let Some(s) = this.research.plan.as_mut() else {
                    return;
                };
                if s.key != key || this.address != address {
                    return;
                }
                match &s.page {
                    Page::Todos(id) if id == &thread => {
                        s.busy = false;
                        if todos.is_none() {
                            s.error = Some("plan-todo-unavailable");
                        }
                    }
                    Page::Step(_, step) if step.thread() == Some(&thread) => {}
                    _ => return,
                }
                s.todos = todos.unwrap_or_default();
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::research) fn plan_action(
        &mut self,
        key: &str,
        action: Action,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = self.research.plan.as_mut() else {
            return;
        };
        if s.key != key || w.has_marked_text(cx) || !self.research.active || self.research.questions
        {
            return;
        }
        cx.notify();
        if matches!(action, Action::Back) {
            if s.plan.revision == 0 || matches!(s.page, Page::Summary) {
                self.research.plan = None;
                self.desk_home(w, cx);
            } else if matches!(s.page, Page::Todos(_)) {
                self.plan_page(Page::Chats, w, cx);
            } else if let Page::Preview(_, raw) = &s.page {
                let page = Page::Import(raw.clone());
                self.plan_page(page, w, cx);
            } else {
                self.plan_page(Page::Summary, w, cx);
            }
            return;
        }
        if s.busy {
            return;
        }
        s.error = None;
        match action {
            Action::Show(page) => self.plan_page(page, w, cx),
            Action::Reload => {
                let group = s.store.group.clone();
                self.open_plan(&group, w, cx);
            }
            Action::Toggle(item) => {
                if let Page::Goal(items) = &mut s.page {
                    if items.contains(&item) {
                        items.retain(|r| r != &item);
                    } else {
                        items.push(item);
                    }
                }
            }
            Action::Dependency(id) => {
                if let Page::Step(_, step) = &mut s.page {
                    if step.after.contains(&id) {
                        step.after.retain(|d| d != &id);
                    } else {
                        step.after.push(id);
                    }
                }
            }
            Action::Link(card) => {
                if let Page::Step(_, step) = &mut s.page {
                    step.link = (step.link.as_ref() != Some(&card)).then_some(card);
                    step.todo = None;
                    step.todo_thread = None;
                    s.key = new_id();
                    self.load_plan_todos(cx);
                }
            }
            Action::Todo(id) => {
                if let Page::Step(_, step) = &mut s.page {
                    if step.todo == Some(id) {
                        step.todo = None;
                        step.todo_thread = None;
                    } else if let Some(todo) = s.todos.iter().find(|t| t.id == id) {
                        step.todo = Some(id);
                        for (input, value) in [(0, &todo.title), (2, &todo.spec)] {
                            if !value.is_empty()
                                && s.inputs[input].read(cx).value().trim().is_empty()
                            {
                                s.inputs[input]
                                    .update(cx, |i, cx| i.set_value(value.clone(), w, cx));
                            }
                        }
                    }
                }
            }
            Action::Parse => match parse_proposal(&s.value(0, cx)) {
                Ok(items) if items.len() + s.plan.steps.len() <= MAX_STEPS => {
                    let raw = s.value(0, cx);
                    self.plan_page(Page::Preview(items, raw), w, cx)
                }
                _ => s.error = Some("plan-import-invalid"),
            },
            Action::VisitChat(thread_id) => {
                self.research.plan = None;
                self.open_conversation(thread_id, w, cx);
            }
            Action::Visit(card) => {
                self.research.plan = None;
                self.open_desk_card(&card, w, cx);
            }
            Action::Request(thread) => self.prepare_plan_request(thread, w, cx),
            Action::Check(check) => self.check_plan(check, cx),
            _ => match s.change(action, cx) {
                Ok(next) => {
                    if s.save(next) {
                        self.plan_page(Page::Summary, w, cx);
                    }
                }
                Err(_) => s.error = Some("plan-invalid"),
            },
        }
    }

    fn check_plan(&mut self, check: Check, cx: &mut Context<Self>) {
        let s = self.research.plan.as_mut().unwrap();
        if s.plan.stale && matches!(check, Check::Submit(_) | Check::Review(..)) {
            s.error = Some("plan-changed-help");
            return;
        }
        let selected = match (&s.page, check) {
            (Page::Goal(items), Check::Goal) => items.clone(),
            _ => s
                .plan
                .materials
                .iter()
                .map(|m| m.resource.clone())
                .collect(),
        };
        let address = self.address;
        let key = s.key.clone();
        // Do not follow addresses moved out of this group, even for a check.
        let pins = self
            .research
            .pins
            .layout
            .groups
            .iter()
            .find(|g| g.id == s.store.group);
        if !pins.is_some_and(|g| selected.iter().all(|r| g.cards.contains(&r.clone().into()))) {
            if matches!(check, Check::Goal) {
                s.error = Some("plan-conflict");
            } else if !s.plan.stale {
                let mut next = s.plan.clone();
                next.mark_stale();
                s.save(next);
            }
            cx.notify();
            return;
        }
        s.busy = true;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let mut current = Vec::new();
            for resource in selected {
                let Some(version) = resource.check(address).await else {
                    break;
                };
                current.push(Material { resource, version });
            }
            let _ =
                view.update(cx, |this, cx| {
                    if this.address != address {
                        return;
                    }
                    let dirty = current.iter().any(|m| {
                        m.resource
                            .tab(this)
                            .is_some_and(|t| t.has_unsaved_changes(cx) || t.is_saving(cx))
                    });
                    let Some(s) = this.research.plan.as_mut().filter(|p| p.key == key) else {
                        return;
                    };
                    s.busy = false;
                    cx.notify();
                    let mut next = s.plan.clone();
                    let pins = this
                        .research
                        .pins
                        .layout
                        .groups
                        .iter()
                        .find(|g| g.id == s.store.group);
                    s.observed = current.clone();
                    let mut summary = true;
                    if let (Page::Goal(items), Check::Goal) = (&s.page, check) {
                        if dirty || items.len() != current.len() {
                            s.error = Some(if dirty {
                                "research-source-dirty"
                            } else {
                                "research-source-unavailable"
                            });
                            return;
                        }
                        next.set_goal(s.value(0, cx), current);
                    } else if next.materials.iter().any(|m| {
                        !pins.is_some_and(|g| g.cards.contains(&m.resource.clone().into()))
                    }) || current.iter().zip(&next.materials).any(|(a, b)| a != b)
                    {
                        next.mark_stale();
                    } else if dirty || current.len() != next.materials.len() {
                        s.error = Some(if dirty {
                            "research-source-dirty"
                        } else {
                            "research-source-unavailable"
                        });
                        return;
                    } else {
                        let result = match check {
                            Check::Approve => next.approve(),
                            Check::Submit(i) => next.submit(i, s.value(0, cx)),
                            Check::Review(i, accept) => next.review(i, s.value(0, cx), accept),
                            _ => {
                                summary = false;
                                Ok(())
                            }
                        };
                        if result.is_err() {
                            s.error = Some("plan-invalid");
                            return;
                        }
                    }
                    if next != s.plan && !s.save(next) {
                        return;
                    }
                    if s.plan.stale && matches!(check, Check::Submit(_) | Check::Review(..)) {
                        // Preserve an in-progress review or evidence for copying.
                        s.error = Some("plan-changed-help");
                        return;
                    }
                    if summary {
                        s.inputs.clear();
                        s.page = Page::Summary;
                        s.key = new_id();
                        s.scroll.set_offset(Default::default());
                    }
                });
        })
        .detach();
    }

    fn prepare_plan_request(&mut self, thread: String, w: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs_available() || self.research.supported == Some(false) {
            return;
        }
        let s = self.research.plan.as_mut().unwrap();
        if !matches!(s.page, Page::Ask)
            || s.plan.stale
            || !self.threads.iter().any(|t| t.id == thread)
        {
            return;
        }
        let board = self
            .research
            .boards
            .entry(thread.clone())
            .or_insert_with(|| Board::new(self.address, &thread));
        if board.local.draft.is_some()
            || board.preview.is_some()
            || board.writing.is_some()
            || board.disk_error
        {
            s.error = Some("desk-finish-draft");
            return;
        }
        let text = s.prompt(self.locale.text("plan-prompt"));
        let id = new_id();
        // Reserve the link before creating a draft. Even a crash or a failed
        // second write cannot send a message or replace another draft.
        let mut next = s.plan.clone();
        next.request = Some(Question {
            thread: thread.clone(),
            id: id.clone(),
        });
        if !s.save(next) {
            return;
        }
        board.local.draft = Some(Draft {
            id: id.clone(),
            text,
            revision: 0,
            points: String::new(),
            sources: Some(vec![]),
            reviews: vec![],
        });
        if !board.persist() {
            board.local.draft = None;
            s.error = Some("research-disk");
            return;
        }
        self.research.plan = None;
        self.open_linked_question(&thread, &id, w, cx);
    }

    pub(in crate::research) fn plan_reply(&self, q: &Question) -> Option<&str> {
        let board = self.research.boards.get(&q.thread)?;
        let (_, post) = board.entry(&q.id)?.history.posts.last_key_value()?;
        (board.status() == Connection::Ready
            && post.state() == State::Complete
            && !post.reply().is_empty()
            && post.reply().len() <= MAX_IMPORT)
            .then(|| post.reply())
    }
}

#[test]
fn todos_are_scoped_to_the_linked_chat_even_when_ids_collide() {
    let snapshot = || Response::OpenWork {
        thread_id: "one".into(),
        work: serde_json::json!({"todos":[{"id":4,"text":"Read the table"},{"id":5}]}),
    };
    assert!(todo_options("two", snapshot()).is_none());
    let items = todo_options("one", snapshot()).unwrap();
    assert_eq!(items.len(), 1);
    let step = items[0].step("one");
    assert_eq!(step.thread(), Some("one"));
    assert_eq!(step.todo, Some(4));
    assert_eq!(step.title, "Read the table");
    assert!(step.criteria.is_empty());
    assert!(step.link.is_none());
    assert!(todo_options(
        "one",
        Response::OpenWork {
            thread_id: "one".into(),
            work: serde_json::json!({}),
        }
    )
    .is_none());
}
