use super::*;

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl Server {
    pub(super) fn research_desk(
        &self,
        thread_id: String,
        action: ResearchAction,
    ) -> Result<Response> {
        let id = match &action {
            ResearchAction::List { after } => after.as_deref(),
            ResearchAction::Save { question_id, .. }
            | ResearchAction::Post { question_id, .. }
            | ResearchAction::Get { question_id, .. } => Some(question_id.as_str()),
        };
        if id.is_some_and(|id| !valid_id(id)) {
            return Ok(error("invalid_request", "Invalid research question ID"));
        }
        Ok(match action {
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
