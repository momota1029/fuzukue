use super::*;
use fuzukue_server_protocol::{WorkRole, research_desk::PlanDestination};

fn valid_step_id(id: &str) -> bool {
    id.strip_prefix("plan-").is_some_and(|key| key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()))
}


fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl Server {
    fn plan_destination(&self, thread: &str, role: WorkRole) -> Result<PlanDestination> {
        let route = self.settings.workspace(None)?;
        anyhow::ensure!(!route.project_workspace.is_empty(), "No default project");
        Ok(PlanDestination {
            workspace: route.name().to_owned(),
            host: route.host,
            project: route.project_workspace,
            role,
            selection: self.resolve_role_model(thread, role.into())?,
            permission: self.store.plan_permission(thread)?,
            limit: self.settings.chat_defaults().max_active_jobs_per_thread,
        })
    }

    pub(super) fn research_desk(
        &self,
        thread_id: String,
        action: ResearchAction,
    ) -> Result<Response> {
        let id = match &action {
            ResearchAction::BreakHistory | ResearchAction::TakeBreak { .. } | ResearchAction::PlanDestination { .. } => None,
            ResearchAction::CancelStep { request_id } => Some(request_id.as_str()),
            ResearchAction::DispatchStep { dispatch } => Some(dispatch.request_id.as_str()),
            ResearchAction::List { after } => after.as_deref(),
            ResearchAction::Save { question_id, .. }
            | ResearchAction::Post { question_id, .. }
            | ResearchAction::Get { question_id, .. } => Some(question_id.as_str()),
        };
        if id.is_some_and(|id| !valid_id(id)) {
            return Ok(error("invalid_request", "Invalid research question ID"));
        }
        Ok(match action {
            ResearchAction::BreakHistory => self.store.break_history(&thread_id)?
                .map_or_else(missing, |thread| Response::Thread { thread }),
            ResearchAction::TakeBreak { post } => {
                if !post.valid() {
                    return Ok(error("invalid_request", "Check the message and progress excerpt"));
                }
                match self.store.admit_message(&thread_id, &post.request(), &post.text(), &[])? {
                    Admission::New(cursor) | Admission::Replay(cursor) => Response::Accepted { thread_id, cursor },
                    Admission::Busy => error("busy", "The chat is busy"),
                    Admission::Conflict => error("conflict", "Message changed"),
                    _ => missing(),
                }
            }
            ResearchAction::PlanDestination { role } => match self.plan_destination(&thread_id, role) {
                Ok(destination) => Response::PlanDestination { thread_id, destination },
                Err(_) => error("unavailable", "No project worker for this chat"),
            },
            ResearchAction::DispatchStep { dispatch } => {
                if !valid_step_id(&dispatch.request_id) || dispatch.instruction.trim().is_empty()
                    || dispatch.instruction.len() > 12 * 1024 || dispatch.instruction.contains('\0')
                    || self.plan_destination(&thread_id, dispatch.destination.role).ok().as_ref() != Some(&dispatch.destination)
                {
                    return Ok(error("conflict", "Check the reviewed worker destination and instruction"));
                }
                match self.store.dispatch_step(&thread_id, &dispatch) {
                    Ok(Admission::New(cursor) | Admission::Replay(cursor)) => {
                        self.announce_changes();
                        Response::Accepted { thread_id, cursor }
                    }
                    Ok(Admission::Busy) => error("busy", "The chat is busy"),
                    Ok(_) => error("conflict", "Check the plan request and destination"),
                    Err(_) => error("unavailable", "Could not queue this step within the current job limit"),
                }
            }
            ResearchAction::CancelStep { request_id } => {
                if !valid_step_id(&request_id) {
                    return Ok(error("invalid_request", "Invalid step request"));
                }
                let cursor = self.store.cancel_step(&thread_id, &request_id)?;
                self.announce_changes();
                Response::Accepted { thread_id, cursor }
            }
            ResearchAction::List { after } => {
                match self
                    .store
                    .list_questions(&thread_id, after.as_deref().unwrap_or(""))?
                {
                    Some((questions, has_more)) => Response::ResearchQuestions {
                        thread_id,
                        questions,
                        has_more,
                    },
                    None => missing(),
                }
            }
            ResearchAction::Get { question_id, after } => {
                if i64::try_from(after).is_err() {
                    return Ok(error("invalid_request", "Invalid event cursor"));
                }
                match self.store.get_question(&thread_id, &question_id, after)? {
                    Some((question, events, has_more)) => Response::ResearchQuestion {
                        thread_id,
                        question,
                        events,
                        has_more,
                    },
                    None => error("not_found", "Unknown research question"),
                }
            }
            ResearchAction::Save {
                question_id,
                expected_revision,
                content,
            } => {
                let invalid = |s: &str| s.trim().is_empty() || s.contains('\0');
                if invalid(&content.text)
                    || content.open_points.iter().any(|p| invalid(p))
                    || i64::try_from(content.reviewed_through).is_err()
                    || content
                        .sources
                        .iter()
                        .any(|source| source.scope() != thread_id)
                {
                    return Ok(error(
                        "invalid_request",
                        "Invalid question, open point, review cursor or source scope",
                    ));
                }
                match self.store.save_question(
                    &thread_id,
                    &question_id,
                    expected_revision,
                    &content,
                )? {
                    Action::Accepted(revision) => Response::ResearchQuestionSaved {
                        thread_id,
                        question_id,
                        revision,
                    },
                    Action::Missing => missing(),
                    Action::Conflict => {
                        error("conflict", "Reload the question revision and review cursor")
                    }
                }
            }
            ResearchAction::Post {
                question_id,
                expected_revision,
                client_request_id,
                text,
                attachment_ids,
            } => {
                if expected_revision == 0
                    || text.trim().is_empty()
                    || text.contains('\0')
                    || client_request_id.trim().is_empty()
                    || client_request_id.contains('\0')
                {
                    return Ok(error(
                        "invalid_request",
                        "A saved revision, request ID and explicit message are required",
                    ));
                }
                self.admit_post(
                    thread_id,
                    &client_request_id,
                    &text,
                    &attachment_ids,
                    Some((&question_id, expected_revision)),
                )?
                .0
            }
        })
    }
}
