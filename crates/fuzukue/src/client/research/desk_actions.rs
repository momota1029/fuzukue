//! Route through the same revisioned stores and page actions as the desk.
//! No dispatch, approval, adoption, Stop, deletion or provider request.
use super::*;
use fuzukue_server_protocol::{
    ui::{Action, Args, Status},
    EditorTab, EditorTabTarget, WorkRole,
};
use plan::{Action as A, Page, Review, Step};

impl Desk {
    pub(crate) fn plan_key(&self) -> Option<&str> {
        Some(self.plan.as_ref()?.key.as_str())
    }

    pub(crate) fn desk_busy(&self, allow_plan: bool) -> bool {
        self.writing()
            || self.unsaved()
                && (!allow_plan
                    || self.breaks.rooms.values().any(|r| r.disk_error)
                    || self.notebook.disk_error && self.notebook.editor.is_some()
                    || self
                        .boards
                        .values()
                        .any(|b| b.disk_error && b.local.draft.is_some()))
    }
}

impl Client {
    pub(crate) fn desk_pin(
        &mut self,
        resource: Resource,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Status {
        if self.edit_desk(Change::Pin(resource.into()), w, cx) {
            Status::Applied
        } else {
            Status::Failed
        }
    }

    pub(crate) fn desk_research_change(
        &mut self,
        source: &EditorTab,
        action: Action,
        args: &Args,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Status {
        use Action::*;
        use Status::*;
        let EditorTabTarget::Conversation { thread_id } = &source.target else {
            return Stale;
        };
        if !self.research.active || self.research.notebook.editor.is_some() {
            return Unavailable;
        }
        let index = args.line.unwrap_or(1).saturating_sub(1) as usize;
        let column = args.column.unwrap_or(1).saturating_sub(1) as usize;
        let text = args.text.as_deref().unwrap_or_default();
        let query = args.query.as_deref().unwrap_or_default();
        let layout = &self.research.pins.layout;
        if action == BreakQuote {
            let space = &self.research.breaks;
            let Some(room) = space
                .room()
                .filter(|_| space.open && space.current.as_ref() == Some(thread_id))
            else {
                return Stale;
            };
            if room.draft().pending.is_some()
                || !room.context.read(cx).value().is_empty()
                || text.is_empty()
            {
                return Busy;
            }
            self.set_break_context(None, text.into(), w, cx);
            return if self.research.breaks.room().is_some_and(|r| !r.disk_error) {
                Applied
            } else {
                Failed
            };
        }
        if self.research.breaks.open {
            return Busy;
        }
        if matches!(
            action,
            QuestionNew | QuestionEdit | QuestionArchive | QuestionPreview
        ) {
            if !self.research.questions || self.research.thread.as_ref() != Some(thread_id) {
                return Stale;
            }
            let Some(board) = self.research.board() else {
                return Unavailable;
            };
            if !board.ready()
                || board.archived
                || board.preview.is_some()
                || board.editor.is_some()
                || board.local.draft.is_some()
            {
                return Busy;
            }
            let (question_id, expected_revision, mut content) = if action == QuestionNew {
                (
                    new_id(),
                    0,
                    QuestionContent {
                        text: String::new(),
                        open_points: vec![],
                        sources: vec![],
                        reviewed_through: 0,
                        archived: false,
                    },
                )
            } else {
                let mut questions: Vec<_> = board
                    .entries
                    .iter()
                    .filter(|e| !e.question.content.archived)
                    .collect();
                questions.sort_by_key(|e| board.pinned.as_ref() != Some(&e.question.question_id));
                let Some(entry) = questions.get(index) else {
                    return OutOfRange;
                };
                let q = entry.question.clone();
                if board.local.pending.contains_key(&q.question_id) {
                    return Busy;
                }
                if action == QuestionPreview {
                    self.preview_research(&q.question_id, cx);
                    return if self.research.board().is_some_and(|b| b.preview.is_some()) {
                        Confirmation
                    } else {
                        Unavailable
                    };
                }
                (q.question_id, q.revision, q.content)
            };
            if action == QuestionArchive {
                content.archived = true
            } else {
                if query.trim().is_empty() {
                    return OutOfRange;
                }
                content.text = query.to_owned();
                content.open_points = text
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            self.write_research(
                ResearchAction::Save {
                    question_id,
                    expected_revision,
                    content,
                },
                false,
                cx,
            );
            return if self.research.board().is_some_and(|b| b.writing.is_some()) {
                Queued
            } else {
                Failed
            };
        }
        if self.research.questions {
            return Busy;
        }
        if action == GroupDissolve && self.research.plan.is_none() {
            let Some(group) = layout.groups.get(index) else {
                return OutOfRange;
            };
            self.confirm_dissolve_plan(group.id.clone(), w, cx);
            return Confirmation;
        }
        if action == PlanOpen {
            let Some(group) = layout.groups.get(index).map(|g| g.id.clone()) else {
                return OutOfRange;
            };
            if self.research.plan.is_some() {
                return Busy;
            }
            self.open_plan(&group, w, cx);
            return match &self.research.plan {
                None => Failed,
                Some(s) if s.busy => Queued,
                Some(_) => Applied,
            };
        }
        if matches!(action, GroupCreate | GroupRename | CardMove | CardStep) {
            if self.research.plan.is_some() {
                return Busy;
            }
            let change = if matches!(action, GroupRename | GroupCreate) {
                if !layout::valid_name(text) {
                    return OutOfRange;
                }
                let group = if action == GroupRename {
                    let Some(g) = layout.groups.get(index) else {
                        return OutOfRange;
                    };
                    Some(g.id.clone())
                } else {
                    None
                };
                Change::Name(group, text.into())
            } else {
                let Some(card) = layout
                    .sections()
                    .flat_map(|(_, cards)| cards)
                    .nth(index)
                    .cloned()
                else {
                    return OutOfRange;
                };
                if action == CardStep {
                    if !matches!(query, "up" | "down") {
                        return OutOfRange;
                    }
                    Change::Step(card, query == "down")
                } else {
                    let Some((group, _)) = layout.sections().nth(column) else {
                        return OutOfRange;
                    };
                    Change::Place {
                        card,
                        group: group.into(),
                        before: None,
                    }
                }
            };
            return if self.edit_desk(change, w, cx) {
                Applied
            } else {
                Failed
            };
        }
        let Some(s) = &self.research.plan else {
            return Stale;
        };
        let Some(group) = layout.groups.iter().find(|g| g.id == s.store.group) else {
            return Stale;
        };
        let key = s.key.clone();
        let p = &s.plan;
        let step = p.steps.get(index);
        let role = |name: &str| match name {
            "light" => Some(WorkRole::Light),
            "heavy" => Some(WorkRole::Heavy),
            "bulk" => Some(WorkRole::Bulk),
            _ => None,
        };
        let command = match (action, &s.page) {
            (
                PlanBack,
                Page::Summary | Page::Chats | Page::Todos(_) | Page::Ask | Page::Artifact(_),
            ) if !s.running => A::Back,
            (PlanReload, Page::Summary) if !s.running => A::Reload,
            (PlanBookRole, Page::Book(_)) => {
                let Some(role) = role(text) else {
                    return OutOfRange;
                };
                A::BookRole(
                    match query {
                        "planner" => true,
                        "writer" => false,
                        _ => return OutOfRange,
                    },
                    role,
                )
            }
            (PlanSearch, Page::Draft(..)) => A::Search(None),
            (PlanContinue, Page::Draft(..)) if s.search.more() => A::ContinueSearch,
            (PlanStructure, Page::Summary) if index < p.materials.len() => A::Search(Some(index)),
            (PlanRead, Page::Draft(..)) if s.pdf_source.is_some() && s.inputs.len() > 2 => {
                A::ReadPage(match query {
                    "visual" => true,
                    "text" => false,
                    _ => return OutOfRange,
                })
            }
            (PlanSupplement, Page::Draft(..)) => {
                let Some((extra, _)) = s.supplements.as_ref().and_then(|items| items.get(index))
                else {
                    return OutOfRange;
                };
                A::SelectSupplement(
                    index,
                    match query {
                        "visual" => false,
                        "text" if extra.supplement.as_ref().is_some_and(|s| s.is_pdf()) => true,
                        _ => return OutOfRange,
                    },
                )
            }
            (PlanPage, Page::Draft(_, passages)) => {
                let Some(hit) = passages.get(index).filter(|p| p.pdf.is_some()) else {
                    return OutOfRange;
                };
                A::OpenPage(hit.clone())
            }
            (PlanVisit, Page::Summary) if !s.running => {
                let Some(card) = group.cards.get(index) else {
                    return OutOfRange;
                };
                A::Visit(card.clone())
            }
            (PlanVisitChat, Page::Summary) if !s.running => {
                let Some(thread) = step.and_then(|step| step.todo_thread.clone()) else {
                    return OutOfRange;
                };
                A::VisitChat(thread)
            }
            (PlanRequest, Page::Ask) if p.request.is_none() => A::Request(thread_id.clone()),
            (PlanPrepare, Page::Configure(_)) => A::Prepare,
            (
                PlanField,
                Page::Step(..)
                | Page::Draft(..)
                | Page::Book(_)
                | Page::Goal(_)
                | Page::Submit(_)
                | Page::Review(_),
            ) => {
                let Some(field) = s.inputs.get(index) else {
                    return OutOfRange;
                };
                if !field.read(cx).value().is_empty() || text.trim().is_empty() {
                    return Busy;
                }
                field.update(cx, |field, cx| field.set_value(text.to_owned(), w, cx));
                return Confirmation;
            }
            (PlanAllPdf, Page::Goal(_)) => A::AddPdfs,
            (PlanMaterial, Page::Goal(items)) => {
                let mut options = group
                    .cards
                    .iter()
                    .filter_map(|card| match card {
                        Card::Resource { resource }
                            if !matches!(resource, Resource::Folder { .. }) =>
                        {
                            Some(resource)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                for r in items {
                    if !options.contains(&r) {
                        options.push(r)
                    }
                }
                let Some(r) = options.get(index) else {
                    return OutOfRange;
                };
                A::Toggle((*r).clone())
            }
            (PlanDependency, Page::Step(i, _)) if index < *i => {
                A::Dependency(p.steps[index].id.clone())
            }
            (PlanLink, Page::Step(_, step)) if step.todo_thread.is_none() => {
                let Some(card) = group
                    .cards
                    .iter()
                    .filter(|c| !matches!(c, Card::Resource { .. }))
                    .nth(index)
                else {
                    return OutOfRange;
                };
                A::Link(card.clone())
            }
            (PlanTodo, Page::Step(..)) => {
                let Some(todo) = s.todos.get(index) else {
                    return OutOfRange;
                };
                A::Todo(todo.id)
            }
            (PlanPick, Page::Configure(_)) if step.is_some() && p.can_send(index) => {
                A::PickStep(index)
            }
            (PlanRole, Page::Configure(_)) => A::PickRole(match query {
                "light" => WorkRole::Light,
                "heavy" => WorkRole::Heavy,
                "bulk" => WorkRole::Bulk,
                _ => return OutOfRange,
            }),
            (PlanChat, Page::Configure(_)) | (PlanTodos, Page::Chats) => {
                let Some(t) = self.threads.get(index) else {
                    return OutOfRange;
                };
                if action == PlanChat {
                    A::PickChat(t.id.clone())
                } else {
                    A::Show(Page::Todos(t.id.clone()))
                }
            }
            (PlanTodoStep, Page::Todos(thread)) => {
                let Some(todo) = s.todos.get(index) else {
                    return OutOfRange;
                };
                A::Show(Page::Step(p.steps.len(), todo.step(thread)))
            }
            (PlanPdfList, Page::Draft(..)) => A::PdfList,
            (PlanPdf, Page::Draft(..))
                if p.materials.get(index).is_some_and(|m| m.pdf().is_some()) =>
            {
                A::ChoosePdf(index + 1)
            }
            (PlanSupplements, Page::Draft(..)) if s.pdf_source.is_some() => A::Supplements,
            (PlanCite, Page::Draft(_, passages)) if index < passages.len() => A::Cite(index),
            (_, Page::Summary) => match action {
                PlanChats => A::Show(Page::Chats),
                PlanConfigure if (0..p.steps.len()).any(|i| p.can_send(i)) => {
                    A::Show(Page::Configure(Default::default()))
                }
                PlanGoal => A::Show(s.goal()),
                PlanBook => A::Show(Page::Book(p.book.clone().unwrap_or_default())),
                PlanAsk => A::Show(Page::Ask),
                PlanStep if index <= p.steps.len() => {
                    let step = step.cloned().unwrap_or_else(|| {
                        if p.book.is_some() {
                            Step::book_step(false, p.book_after())
                        } else {
                            Step::new(String::new(), String::new(), String::new(), vec![])
                        }
                    });
                    A::Show(Page::Step(index, step))
                }
                PlanMove if p.can_swap(index, column) => A::Move(index, column),
                PlanArtifact
                    if step
                        .and_then(|s| s.attempt.as_ref())
                        .and_then(|a| a.artifact.as_ref())
                        .is_some() =>
                {
                    A::Show(Page::Artifact(index))
                }
                PlanDelete if step.is_some() => A::Show(Page::Delete(index)),
                PlanSubmit
                    if step.is_some_and(|s| {
                        p.approved
                            && p.ready(s)
                            && s.section.is_none()
                            && !s.accepted()
                            && s.attempt.is_none()
                            && s.review != Review::Submitted
                    }) =>
                {
                    A::Show(Page::Submit(index))
                }
                PlanReview if step.is_some_and(|s| p.approved && s.review == Review::Submitted) => {
                    A::Show(Page::Review(index))
                }
                PlanDraft => {
                    let Some(unit) = step.and_then(|s| s.section.as_ref()) else {
                        return OutOfRange;
                    };
                    A::Show(Page::Draft(index, unit.passages.clone()))
                }
                PlanImport if !text.trim().is_empty() && !p.pending() => {
                    self.plan_action(&key, A::Show(Page::Import(text.into())), w, cx);
                    let Some(s) = self
                        .research
                        .plan
                        .as_ref()
                        .filter(|s| matches!(s.page, Page::Import(_)))
                    else {
                        return Failed;
                    };
                    let key = s.key.clone();
                    self.plan_action(&key, A::Parse, w, cx);
                    return if self
                        .research
                        .plan
                        .as_ref()
                        .is_some_and(|s| matches!(s.page, Page::Preview(..)))
                    {
                        Confirmation
                    } else {
                        Failed
                    };
                }
                _ => return OutOfRange,
            },
            _ => return Unavailable,
        };
        self.plan_action(&key, command, w, cx);
        match &self.research.plan {
            Some(s) if s.error.is_some() => Failed,
            Some(s) if s.busy => Queued,
            Some(_) if matches!(action, PlanDelete | PlanSubmit | PlanReview | PlanAsk) => {
                Confirmation
            }
            Some(_) => Applied,
            None if action == PlanBack => Applied,
            None if action == PlanRequest => Confirmation,
            None if matches!(action, PlanVisit | PlanVisitChat) => Queued,
            None => Stale,
        }
    }
}
