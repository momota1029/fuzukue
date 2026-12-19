//! Previously saved plans for the disposable desktop profile. No dispatch or decision.
use super::*;
use crate::research::{
    client_state_dir,
    layout::{Group, Layout},
    Client, Desk,
};
use fuzukue_server_protocol::{
    research_desk::{PlanDestination, PlanDispatch},
    ConversationModelSelection, WorkRole,
};
use gpui_kit::App;
use serde_json::json;

impl Client {
    pub(crate) fn shot_plans(&mut self, thread: &str, cx: &App) -> Result<()> {
        let root = client_state_dir();
        let path = pins::path(&root, self.address);
        let material = |name: &str| -> Result<Material> {
            let tab = self
                .tabs
                .iter()
                .find(|t| {
                    t.document
                        .as_ref()
                        .is_some_and(|d| d.locator.relative_path == name)
                })
                .ok_or_else(|| anyhow::anyhow!("Missing {name}"))?;
            Ok(Material {
                resource: Resource::from_tab(tab)
                    .ok_or_else(|| anyhow::anyhow!("Missing resource for {name}"))?,
                version: tab
                    .viewer
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("No viewer for {name}"))?
                    .read(cx)
                    .desk_revision()
                    .ok_or_else(|| anyhow::anyhow!("No revision for {name}"))?
                    .to_owned(),
            })
        };
        let materials = vec![material("atlas.pdf")?, material("structure.md")?];
        let methods = Group {
            id: new_id(),
            name: "Methods".into(),
            cards: vec![Card::Question {
                thread: thread.into(),
                id: new_id(),
            }],
        };
        let guide = Group {
            id: new_id(),
            name: "Field guide".into(),
            cards: materials
                .iter()
                .map(|m| m.resource.clone().into())
                .collect(),
        };
        let work = Store::new(&root, self.address, &methods.id);
        let book = Store::new(&root, self.address, &guide.id);
        {
            let _lock = pins::lock_layout(&path)?;
            ensure!(pins::read(&path)? == Layout::default());
            crate::preferences::save(
                &path,
                &Layout {
                    groups: vec![methods, guide],
                    loose: vec![],
                },
            )?;
        }
        let step =
            |name: &str| Step::new(name.into(), "Table".into(), "Units included".into(), vec![]);
        let mut saved = Plan {
            artifact: "Sky survey".into(),
            steps: vec![
                step("Observe"),
                step("Measure"),
                step("Plot"),
                step("Discuss"),
            ],
            approved: true,
            ..Default::default()
        };
        saved.steps[1].todo_thread = Some(thread.into());
        saved.steps[1].todo = Some(7);
        saved.steps[2].review = Review::Submitted;
        saved.steps[2].evidence = "Magnitude plot".into();
        let mut saved = work.save(saved)?;
        let previous = &saved.steps[3];
        let brief =
            json!({"request":"historical", "revision":saved.revision, "goal":saved.artifact,
            "step":previous.title,"output":previous.output,"criteria":previous.criteria})
            .to_string();
        let body = "Recorded starlight";
        saved.steps[3].attempt = Some(Attempt {
            revision: saved.revision,
            thread: thread.into(),
            step: previous.id.clone(),
            phase: Phase::Complete,
            job: Some("job-star".into()),
            cursor: Some(1),
            memo: None,
            progress: String::new(),
            artifact: Some(Artifact {
                remote: "result".into(),
                body: body.into(),
                digest: digest(body),
            }),
            dispatch: PlanDispatch {
                request_id: "historical".into(),
                instruction: run::instruction(&brief),
                destination: PlanDestination {
                    host: "fixture".into(),
                    project: "stars".into(),
                    workspace: "fixture".into(),
                    limit: 1,
                    role: WorkRole::Light,
                    permission: Default::default(),
                    selection: ConversationModelSelection {
                        automatic: false,
                        fast: Default::default(),
                        backend: None,
                        model: "fixture".into(),
                        effort: None,
                    },
                },
            },
        });
        work.save(saved)?;
        let mut chapter = step("Starlight");
        chapter.section = Some(Section::default());
        book.save(Plan {
            artifact: "Field guide".into(),
            materials,
            steps: vec![chapter],
            book: Some(Book {
                audience: "Students".into(),
                goals: "Study the stars".into(),
                ..Default::default()
            }),
            ..Default::default()
        })?;
        self.research.pins.reload(self.address);
        Ok(())
    }
}

impl Desk {
    pub(crate) fn shot_end_research(&mut self, thread: &str) {
        self.notebook.editor = None;
        if let Some(b) = self.boards.get_mut(thread) {
            b.preview = None;
        }
    }

    // End the inspection of a synthetic unsent page. Never press Save, Back
    // with unsaved work, or any of the review/dispatch buttons.
    pub(crate) fn shot_end_plan(&mut self) {
        self.plan = None;
    }

    pub(crate) fn shot_plan_effect(&self, name: &str, cx: &App) -> bool {
        if name == "plan_request" {
            return self.plan.is_none()
                && self
                    .board()
                    .and_then(|b| b.local.draft.as_ref())
                    .is_some_and(|d| d.text.contains("Sky survey"));
        }
        if name == "research_preview" {
            return self
                .board()
                .and_then(|b| b.preview.as_ref())
                .is_some_and(|(_, p)| p.text == "Measure starlight?");
        }
        let Some(s) = &self.plan else { return false };
        if s.busy || s.error.is_some() || s.plan.stale || s.running {
            return false;
        }
        match (name, &s.page) {
            ("plan_open" | "plan_reload" | "plan_back", Page::Summary)
            | ("plan_goal", Page::Goal(_))
            | ("plan_artifact", Page::Artifact(3))
            | ("plan_review", Page::Review(2))
            | ("plan_submit_review", Page::Submit(0))
            | ("plan_delete_review", Page::Delete(0))
            | ("plan_chats", Page::Chats)
            | ("plan_configure", Page::Configure(_))
            | ("plan_ask", Page::Ask)
            | ("plan_book", Page::Book(_))
            | ("plan_step", Page::Step(4, _))
            | ("plan_draft", Page::Draft(0, _)) => true,
            ("plan_book_role", Page::Book(b)) => b.writer == WorkRole::Bulk,
            ("plan_pick", Page::Configure(c)) => c.steps == [0],
            ("plan_role", Page::Configure(c)) => c.role == WorkRole::Heavy,
            ("plan_chat", Page::Configure(c)) => !c.thread.is_empty(),
            ("plan_prepare", Page::Dispatch(items)) => {
                items.len() == 1
                    && items[0].0 == 0
                    && items[0].1.dispatch.destination.role == WorkRole::Heavy
                    && !s.plan.pending()
            }
            ("plan_todos", Page::Todos(_)) => !s.todos.is_empty(),
            ("plan_dependency", Page::Step(_, step)) => step.after == [s.plan.steps[0].id.clone()],
            ("plan_link", Page::Step(_, step)) => step.link.is_some() && !s.todos.is_empty(),
            ("plan_todo" | "plan_todo_step", Page::Step(_, step)) => step.todo == Some(7),
            ("plan_move", Page::Summary) => s.plan.steps[0].title == "Measure" && !s.plan.approved,
            ("plan_import", Page::Preview(items, _)) => {
                items.first().is_some_and(|i| i.title == "Star")
            }
            ("plan_structure", Page::Preview(items, _)) => {
                items.first().is_some_and(|i| i.title.contains("Starlight"))
            }
            ("plan_search", Page::Draft(_, hits)) => {
                !hits.is_empty() && s.search.more() && s.search.pages == 480
            }
            ("plan_continue", Page::Draft(_, hits)) => {
                !hits.is_empty() && !s.search.more() && s.search.pages == 485
            }
            ("plan_pdf_list", Page::Draft(..)) => s.choosing_pdf,
            ("plan_pdf", Page::Draft(..)) => !s.choosing_pdf && s.pdf_source == Some(1),
            ("plan_supplements", Page::Draft(..)) => {
                s.supplements.as_ref().is_some_and(|v| !v.is_empty())
            }
            ("plan_read_page", Page::Draft(_, hits)) => hits
                .iter()
                .any(|p| p.pdf.as_ref().is_some_and(|x| x.page.get() == 1)),
            ("plan_supplement", Page::Draft(_, hits)) => hits
                .iter()
                .any(|p| p.pdf.as_ref().is_some_and(|x| x.supplement.is_some())),
            ("plan_cite", Page::Draft(_, hits)) => hits
                .first()
                .is_some_and(|hit| s.inputs[0].read(cx).value().contains(&hit.tag)),
            _ => false,
        }
    }

    pub(crate) fn shot_plan_error(&self) -> Option<&'static str> {
        self.plan.as_ref()?.error
    }
}
