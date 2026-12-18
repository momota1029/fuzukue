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
    pub search: SearchStatus,
    pub pdf_source: Option<usize>,
    pub choosing_pdf: bool,
    pub supplements: Option<Vec<(PdfPage, String)>>,
    pub polling: bool,
    pub return_input: usize,
    // Permission to release additional queued steps lasts only in this view.
    pub running: bool,
    pub error: Option<&'static str>,
    pub todos: Vec<TodoOption>,
    pub observed: Vec<Material>,
    pub scroll: gpui_kit::ScrollHandle,
}

#[derive(Clone)]
pub(in crate::research) enum Page {
    Summary,
    Book(Book),
    Draft(usize, Vec<Passage>),
    Configure(Selection),
    Dispatch(Vec<(usize, Attempt)>),
    Artifact(usize),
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
    PickStep(usize),
    BookRole(bool, fuzukue_server_protocol::WorkRole),
    Search(Option<usize>),
    ContinueSearch,
    CancelSearch,
    ChoosePdf(usize),
    PdfList,
    ReadPage(bool),
    Supplements,
    SelectSupplement(usize, bool),
    OpenPage(Passage),
    AddPdfs,
    Cite(usize),
    Exclude(usize),
    PickRole(fuzukue_server_protocol::WorkRole),
    PickChat(String),
    Prepare,
    Pause,
    Stop(usize),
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
    Dispatch,
    Continue,
    Retry(usize),
    Adopt(usize),
    Goal,
    Approve,
    Submit(usize),
    Review(usize, bool),
}

impl Session {
    // Callbacks from the previous page or operation no longer own this
    // session, including the slot for the next passive progress check.
    pub(super) fn materials_pinned(&self, pins: &pins::Pins) -> bool {
        pins.layout.groups.iter().any(|g| {
            g.id == self.store.group
                && self
                    .plan
                    .materials
                    .iter()
                    .all(|m| g.cards.contains(&m.resource.clone().into()))
        })
    }

    pub(super) fn invalidate_reads(&mut self) {
        self.key = new_id();
        self.polling = false;
    }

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

    pub(super) fn save(&mut self, next: Plan) -> bool {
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
        // The optional planning question includes names and editions only.
        // Bound this independently of the number of PDFs pinned to the group.
        let mut left: usize = 3 * 1024;
        let names: Vec<_> = self
            .plan
            .materials
            .iter()
            .enumerate()
            .map_while(|(i, m)| {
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
                let label = match m.pdf() {
                    Some(file) => format!("#{} {name} · {} @ {}", i + 1, file.id, m.version),
                    None => format!("{name} @ {}", m.version),
                };
                left = left.checked_sub(serde_json::to_string(&label).ok()?.len() + 1)?;
                Some(label)
            })
            .collect();
        let mut brief = serde_json::json!({"artifact": self.plan.artifact, "materials": names});
        if names.len() < self.plan.materials.len() {
            brief["omitted_materials"] = (self.plan.materials.len() - names.len()).into();
        }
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
            (Action::Save, Page::Book(roles)) => {
                let b = Book {
                    audience: self.value(0, cx),
                    goals: self.value(1, cx),
                    prior: self.value(2, cx),
                    notation: self.value(3, cx),
                    style: self.value(4, cx),
                    ..roles.clone()
                };
                if next.book.as_ref() != Some(&b) {
                    next.approved = false;
                    for i in 0..next.steps.len() {
                        if next.steps[i].section.is_some() {
                            next.reopen(i)?;
                        }
                    }
                    next.book = Some(b);
                }
            }
            (Action::Save, Page::Draft(i, passages)) => next.save_draft(
                *i,
                self.inputs[0].read(cx).value().to_string(),
                passages.clone(),
            )?,
            (Action::Save, Page::Step(i, step)) => {
                let mut step = step.clone();
                step.title = self.value(0, cx);
                step.output = self.value(1, cx);
                step.criteria = self.value(2, cx);
                if let Some(s) = &mut step.section {
                    s.requires = self.value(3, cx);
                    s.teaches = self.value(4, cx);
                    s.cards = self.value(5, cx);
                    if next.steps.get(*i).is_some_and(|old| old.link != step.link) {
                        s.passages.clear();
                    }
                }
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
            search: SearchStatus::default(),
            pdf_source: None,
            choosing_pdf: false,
            supplements: None,
            polling: false,
            return_input: 0,
            running: false,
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
        let empty = String::new();
        let initial;
        let values = match &page {
            Page::Book(b) => vec![&b.audience, &b.goals, &b.prior, &b.notation, &b.style],
            Page::Draft(i, _) => {
                initial = s.plan.steps[*i].text().to_string();
                vec![&initial, &empty, &empty]
            }
            Page::Configure(_) => vec![&empty; s.plan.materials.len()],
            Page::Goal(_) => vec![&s.plan.artifact],
            Page::Step(_, step) => {
                let mut fields = vec![&step.title, &step.output, &step.criteria];
                if let Some(unit) = &step.section {
                    fields.extend([&unit.requires, &unit.teaches, &unit.cards]);
                }
                fields
            }
            Page::Submit(i) => vec![&s.plan.steps[*i].evidence],
            Page::Import(text) => vec![text],
            _ => vec![],
        };
        s.search = SearchStatus::default();
        s.supplements = None;
        s.choosing_pdf = false;
        s.pdf_source = s
            .plan
            .materials
            .iter()
            .position(|m| m.pdf().is_some())
            .map(|i| i + 1);
        s.inputs = values
            .into_iter()
            .enumerate()
            .map(|(i, value)| {
                // A copied specification may wrap before the editor has measured it.
                let rows = if i == 0 && matches!(page, Page::Draft(..)) {
                    5
                } else if i == 2 && matches!(page, Page::Step(..)) {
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
            Page::Configure(_) => usize::MAX,
            Page::Step(_, step) if step.todo.is_some() && step.output.is_empty() => 1,
            _ => 0,
        };
        if let Some(input) = s.inputs.get(focus) {
            input.read(cx).focus_handle(cx).focus(w, cx);
        } else {
            self.tab_focus.focus(w, cx);
        }
        s.error = None;
        s.invalidate_reads();
        s.busy = false;
        s.return_input = 0;
        s.page = page;
        s.scroll.set_offset(Default::default());
        s.todos.clear();
        if matches!(s.page, Page::Ask | Page::Chats | Page::Configure(_)) {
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
                let page = if raw.is_empty() {
                    Page::Summary
                } else {
                    Page::Import(raw.clone())
                };
                self.plan_page(page, w, cx);
            } else {
                self.plan_page(Page::Summary, w, cx);
            }
            return;
        }
        if matches!(action, Action::CancelSearch) && s.search.progress.is_some() {
            s.invalidate_reads();
            s.busy = false;
            s.search = SearchStatus::default();
            return;
        }
        if s.busy {
            return;
        }
        s.error = None;
        if s.plan.pending()
            && !matches!(
                action,
                Action::Pause
                    | Action::Stop(_)
                    | Action::Reload
                    | Action::Check(Check::Continue | Check::Retry(_))
                    | Action::Visit(_)
                    | Action::VisitChat(_)
                    | Action::Show(Page::Artifact(_))
            )
        {
            s.error = Some("run-in-flight");
            return;
        }
        match action {
            Action::BookRole(planner, role) => {
                if let Page::Book(b) = &mut s.page {
                    if planner {
                        b.planner = role;
                    } else {
                        b.writer = role;
                    }
                }
            }
            Action::Search(structure) => self.search_book(structure, SearchMode::All, cx),
            Action::ContinueSearch => self.search_book(None, SearchMode::Continue, cx),
            Action::PdfList => s.choosing_pdf = !s.choosing_pdf,
            Action::ChoosePdf(source) => {
                s.pdf_source = Some(source);
                s.supplements = None;
                s.choosing_pdf = false;
            }
            Action::Supplements => {
                let Some(source) = s.pdf_source else { return };
                if s.supplements.take().is_none() {
                    match s.plan.materials[source - 1].supplements(&client_state_dir()) {
                        Ok(rows) => s.supplements = Some(rows),
                        Err(_) => s.error = Some("paper-storage"),
                    }
                }
            }
            Action::SelectSupplement(i, quote) => {
                let Some(source) = s.pdf_source else { return };
                let Some((location, _)) =
                    s.supplements.as_ref().and_then(|list| list.get(i)).cloned()
                else {
                    return;
                };
                self.search_book(
                    None,
                    SearchMode::Supplement {
                        source,
                        location,
                        quote,
                    },
                    cx,
                );
            }
            Action::ReadPage(visual) => {
                let Some(source) = s.pdf_source else { return };
                let Some(page) = s
                    .value(2, cx)
                    .parse::<std::num::NonZeroU32>()
                    .ok()
                    .filter(|page| page.get() <= i32::MAX as u32)
                else {
                    s.error = Some("book-pdf-invalid");
                    return;
                };
                self.search_book(
                    None,
                    SearchMode::Page {
                        source,
                        page,
                        visual,
                    },
                    cx,
                );
            }
            Action::OpenPage(p) => self.open_book_pdf(p, w, cx),
            Action::AddPdfs => {
                if let Page::Goal(items) = &mut s.page {
                    if let Some(group) = self
                        .research
                        .pins
                        .layout
                        .groups
                        .iter()
                        .find(|g| g.id == s.store.group)
                    {
                        for card in &group.cards {
                            if let Card::Resource {
                                resource: r @ Resource::File { file },
                            } = card
                            {
                                if matches!(file.media(), crate::document_content::Media::Pdf)
                                    && !items.iter().any(|item| item.same(r))
                                {
                                    items.push(r.clone());
                                }
                            }
                        }
                    }
                }
            }
            Action::Exclude(n) => {
                if let Page::Draft(_, passages) = &mut s.page {
                    let removed = passages.remove(n);
                    s.search.exclude(&removed.tag);
                    s.invalidate_reads();
                }
            }
            Action::Cite(n) => {
                if let Page::Draft(_, passages) = &s.page {
                    if let Some(p) = passages.get(n) {
                        let mut text = s.inputs[0].read(cx).value().to_string();
                        if p.text.is_empty()
                            && text
                                .rsplit('\n')
                                .next()
                                .unwrap_or_default()
                                .trim()
                                .is_empty()
                        {
                            s.error = Some("book-pdf-claim");
                        } else if p.cite(&mut text) {
                            s.inputs[0].update(cx, |input, cx| input.replace_all(text, w, cx));
                        }
                    }
                }
            }
            Action::PickStep(i) => {
                if let Page::Configure(selection) = &mut s.page {
                    if selection.steps.contains(&i) {
                        selection.steps.retain(|n| *n != i);
                    } else if selection.steps.len() < MAX_BATCH && s.plan.can_send(i) {
                        selection.steps.push(i);
                    } else {
                        s.error = Some("run-limit");
                    }
                }
            }
            Action::PickRole(role) => {
                if let Page::Configure(selection) = &mut s.page {
                    selection.role = role;
                }
            }
            Action::PickChat(thread) => {
                if let Page::Configure(selection) = &mut s.page {
                    selection.thread = thread;
                }
            }
            Action::Prepare => self.prepare_batch(cx),
            Action::Pause => s.running = false,
            Action::Stop(i) => self.stop_step(i, cx),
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
                    s.invalidate_reads();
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
            Action::Parse => match if s.plan.book.is_some() {
                parse_steps(&s.value(0, cx), true)
            } else {
                parse_proposal(&s.value(0, cx))
            } {
                Ok(mut items) if items.len() + s.plan.steps.len() <= MAX_STEPS => {
                    if s.plan.book.is_some() {
                        let mut after = s.plan.book_after();
                        for step in &mut items {
                            for dep in after {
                                if !step.after.contains(&dep) {
                                    step.after.push(dep);
                                }
                            }
                            after = vec![step.id.clone()];
                        }
                    }
                    let raw = s.value(0, cx);
                    self.plan_page(Page::Preview(items, raw), w, cx)
                }
                _ => {
                    s.error = Some(if s.plan.book.is_some() {
                        "book-import-help"
                    } else {
                        "plan-import-invalid"
                    })
                }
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
                Err(_) => {
                    s.error = Some(
                        if matches!(
                            s.page,
                            Page::Book(_)
                                | Page::Step(
                                    _,
                                    Step {
                                        section: Some(_),
                                        ..
                                    }
                                )
                        ) {
                            "book-invalid"
                        } else {
                            "plan-invalid"
                        },
                    )
                }
            },
        }
    }

    pub(super) fn check_plan(&mut self, check: Check, cx: &mut Context<Self>) {
        self.research.pins.reload(self.address);
        let s = self.research.plan.as_mut().unwrap();
        let targets: Vec<usize> = match (&s.page, check) {
            (Page::Dispatch(batch), Check::Dispatch) => batch.iter().map(|(i, _)| *i).collect(),
            (_, Check::Continue) => s
                .plan
                .steps
                .iter()
                .enumerate()
                .filter_map(|(i, step)| {
                    step.attempt
                        .as_ref()
                        .is_some_and(|a| a.phase == Phase::Queued)
                        .then_some(i)
                })
                .collect(),
            (_, Check::Submit(i) | Check::Review(i, true) | Check::Adopt(i) | Check::Retry(i)) => {
                vec![i]
            }
            _ => vec![],
        };
        let verifying = s.plan.proofs(&targets);
        let targets = if matches!(check, Check::Resume | Check::Approve) {
            s.plan
                .steps
                .iter()
                .enumerate()
                .filter_map(|(i, step)| {
                    let section = step.section.as_ref()?;
                    section
                        .passages
                        .iter()
                        .any(|p| p.kyogo.is_some() || p.pdf.is_some())
                        .then_some(i)
                })
                .collect()
        } else {
            targets
        };
        let snapshot = s.plan.clone();
        if s.plan.stale && !matches!(check, Check::Resume | Check::Goal) {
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
            let passage_error = textbook::verify_passages(address, &snapshot, &targets)
                .await
                .err();
            let mut missing = None;
            let mut offline = false;
            for (i, mut a) in verifying {
                let expected = a.artifact.clone();
                if a.refresh(address).await.is_err() {
                    offline = true;
                    break;
                }
                if a.phase != Phase::Complete || expected.is_none() || a.artifact != expected {
                    missing = Some(i);
                    break;
                }
            }
            let mut current = Vec::new();
            for resource in selected {
                let Some(version) = resource.check(address).await else {
                    break;
                };
                current.push(Material { resource, version });
            }
            let _ = view.update(cx, |this, cx| {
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
                } else if next
                    .materials
                    .iter()
                    .any(|m| !pins.is_some_and(|g| g.cards.contains(&m.resource.clone().into())))
                    || current.iter().zip(&next.materials).any(|(a, b)| a != b)
                {
                    next.mark_stale();
                } else if dirty || current.len() != next.materials.len() {
                    s.running = false;
                    s.error = Some(if dirty {
                        "research-source-dirty"
                    } else {
                        "research-source-unavailable"
                    });
                    return;
                } else {
                    if let Some(error) = passage_error {
                        s.running = false;
                        s.error =
                            Some(textbook::passage_error(&error).unwrap_or("book-search-error"));
                        return;
                    }
                    if offline {
                        s.running = false;
                        s.error = Some("run-disconnected");
                        return;
                    }
                    if let Some(i) = missing {
                        s.running = false;
                        next.return_to_planning();
                        let _ = next.reopen(i);
                        if s.save(next) {
                            s.page = Page::Summary;
                            s.invalidate_reads();
                            s.error = Some("run-missing");
                        }
                        return;
                    }
                    let result = match check {
                        Check::Dispatch | Check::Continue | Check::Retry(_) => {
                            this.release_steps(check, cx);
                            return;
                        }
                        Check::Adopt(i) => {
                            this.adopt_step(i, cx);
                            return;
                        }
                        Check::Submit(i)
                            if next.steps[i].attempt.is_some()
                                || next.steps[i].section.is_some() =>
                        {
                            let evidence = next.steps[i].proof().unwrap_or_default();
                            next.submit(i, evidence)
                        }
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
                    s.invalidate_reads();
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
