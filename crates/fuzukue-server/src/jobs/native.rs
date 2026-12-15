use super::{Event, PermissionMode, Server, Toryo, Turn, WorkerJob, text_field};
use anyhow::{Context, Result, bail};
use fuzukue_server_protocol::PromptKind;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct NativePrompt {
    pub(super) id: u64,
    kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    approval_choices: Option<Vec<bool>>,
    #[serde(default)]
    pub(super) sent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    generation: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    committed_approval: Option<bool>,
    #[serde(default)]
    edit: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Action, Store};

    #[test]
    fn pending_worker_approval_is_rechecked_before_commit() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let store = Store::open(&temp.path().join("db"))?;
        let thread = store.create("Live approvals")?.id;
        store.set_permission_mode(&thread, PermissionMode::Confirm)?;
        store.admit(&thread, "message", "Delegate")?;
        let turn = store.active_turn(&thread)?.unwrap();
        store.delegate(&thread, "project", &json!({"instruction":"Run command"}), 1)?;
        store.checkpoint(&turn, None, None, &[Event::TurnFinished { outcome: "completed".into() }])?;
        let job = store.active_workers()?.pop().unwrap();
        let request = "worker";
        let prompt = NativePrompt::parse(&json!({
            "id": 1, "method": "item/commandExecution/requestApproval", "details": {"command":"test"}
        }))?;

        let (pending, generation, events) =
            prompt.evaluate_approval(&store, &turn, &job, request, true)?.unwrap();
        assert!(pending.committed_approval.is_none());
        assert!(store.checkpoint_worker_at_permission(&job, None, &events, Some(generation))?);
        let old_card = pending.card_id(request);

        store.set_permission_mode(&thread, PermissionMode::AllowAll)?;
        assert_eq!(store.approve(&thread, &old_card, true)?, Action::Conflict);
        let (allowed, generation, events) =
            pending.evaluate_approval(&store, &turn, &job, request, true)?.unwrap();
        assert_eq!(allowed.committed_approval, Some(true));
        assert!(events.iter().any(|event| matches!(event, Event::AutoApproved { .. })));

        store.set_permission_mode(&thread, PermissionMode::Confirm)?;
        let stale = serde_json::to_string(&allowed)?;
        assert!(!store.checkpoint_worker_at_permission(&job, Some(&stale), &events, Some(generation))?);
        let (replacement, generation, events) =
            pending.evaluate_approval(&store, &turn, &job, request, true)?.unwrap();
        assert!(replacement.committed_approval.is_none());
        assert!(store.checkpoint_worker_at_permission(&job, None, &events, Some(generation))?);
        let replacement_card = replacement.card_id(request);
        assert_ne!(replacement_card, old_card);
        assert!(matches!(store.approve(&thread, &replacement_card, true)?, Action::Accepted(_)));

        store.set_permission_mode(&thread, PermissionMode::Plan)?;
        let (denied, _, _) = replacement.evaluate_approval(&store, &turn, &job, request, true)?.unwrap();
        assert_eq!(denied.committed_approval, Some(false));
        store.set_permission_mode(&thread, PermissionMode::AllowAll)?;
        let (denied, _, _) = replacement.evaluate_approval(&store, &turn, &job, request, false)?.unwrap();
        assert_eq!(denied.committed_approval, Some(false));

        let restricted = NativePrompt::parse(&json!({
            "id": 2, "method": "item/commandExecution/requestApproval",
            "details": {"command":"test", "availableDecisions":["accept"]}
        }))?;
        let (shown, generation, events) =
            restricted.evaluate_approval(&store, &turn, &job, request, false)?.unwrap();
        assert!(shown.committed_approval.is_none());
        assert!(events.iter().any(|event| matches!(event,
            Event::WorkerPrompt { approval_choices: Some(options), .. } if options.is_empty())));
        assert!(store.checkpoint_worker_at_permission(&job, None, &events, Some(generation))?);
        assert_eq!(store.approve(&thread, &shown.card_id(request), true)?, Action::Conflict);
        Ok(())
    }
}

#[derive(Clone, Deserialize, Serialize)]
enum Kind {
    Approval(String),
    Question {
        fields: Vec<Field>,
        answers: BTreeMap<String, Vec<String>>,
    },
}

#[derive(Clone, Deserialize, Serialize)]
struct Field {
    id: String,
    text: String,
}

impl NativePrompt {
    pub(super) fn parse(question: &Value) -> Result<Self> {
        let id = question["id"]
            .as_u64()
            .context("Toryo omitted the prompt ID")?;
        let details = &question["details"];
        let method = text_field(question, "method")?;
        let approval_choices = if method == "item/commandExecution/requestApproval" {
            details["availableDecisions"].as_array().map(|decisions| {
                [(true, "accept"), (false, "decline")].into_iter()
                    .filter_map(|(approve, name)| decisions.iter().any(|value| value == name).then_some(approve))
                    .collect()
            })
        } else {
            None
        };
        let kind = match method {
            "item/commandExecution/requestApproval"
            | "item/fileChange/requestApproval"
            | "claude/requestApproval" => {
                let command = details["command"].as_str().unwrap_or(match method {
                    "item/commandExecution/requestApproval" => "Approve the requested command",
                    _ => "Approve the proposed file changes",
                });
                let mut text = command.to_owned();
                if let Some(cwd) = details["cwd"].as_str() {
                    text.push_str(&format!("\nWorking directory: {cwd}"));
                }
                if let Some(reason) = details["reason"].as_str() {
                    text.push_str(&format!("\n{reason}"));
                }
                Kind::Approval(text)
            }
            "item/tool/requestUserInput" | "claude/requestUserInput" => {
                let fields: Vec<_> = details["questions"]
                    .as_array()
                    .context("Toryo omitted the question fields")?
                    .iter()
                    .map(|field| {
                        let mut text = text_field(field, "question")?.to_owned();
                        for option in field["options"].as_array().into_iter().flatten() {
                            let label = text_field(option, "label")?;
                            let description = option["description"].as_str().unwrap_or("");
                            text.push_str(&format!("\n- {label}  {description}"));
                        }
                        Ok(Field {
                            id: text_field(field, "id")?.to_owned(),
                            text,
                        })
                    })
                    .collect::<Result<_>>()?;
                if fields.is_empty() {
                    bail!("Toryo sent an empty question");
                }
                Kind::Question {
                    fields,
                    answers: BTreeMap::new(),
                }
            }
            method => bail!("Toryo returned an unsupported native prompt ({method})"),
        };
        Ok(Self {
            id,
            kind,
            approval_choices,
            sent: false,
            generation: None,
            committed_approval: None,
            edit: method == "item/fileChange/requestApproval"
                || method == "claude/requestApproval"
                    && matches!(details["tool"].as_str(), Some("Edit" | "MultiEdit" | "Write" | "NotebookEdit")),
        })
    }

    pub(super) fn is_approval(&self) -> bool {
        matches!(self.kind, Kind::Approval(_))
    }

    pub(super) fn card_id(&self, request: &str) -> String {
        let field = match &self.kind {
            Kind::Approval(_) => 0,
            Kind::Question { answers, .. } => answers.len(),
        };
        let card = format!("{request}-prompt-{}-{field}", self.id);
        match self.generation {
            Some(generation) => format!("{card}-permission-{generation}"),
            None => card,
        }
    }

    /// Prepare a card replacement or a final, retryable approval response.
    /// The caller checkpoints the result with a generation check before delivery.
    pub(super) fn evaluate_approval(
        &self, store: &crate::store::Store, turn: &Turn, job: &WorkerJob, request: &str, writable: bool,
    ) -> Result<Option<(Self, i64, Vec<Event>)>> {
        if !self.is_approval() || self.sent || self.committed_approval.is_some() {
            return Ok(None);
        }
        let card = self.card_id(request);
        let (mode, generation, current) = store.worker_permission(job, &card)?;
        let decision = if current {
            store.prompt_decision(turn, &card)?
        } else {
            None
        };
        Ok(self.approval_update(job, request, writable, mode, generation, current, decision))
    }

    fn approval_update(
        &self, job: &WorkerJob, request: &str, writable: bool, mode: PermissionMode,
        generation: i64, current: bool, decision: Option<Event>,
    ) -> Option<(Self, i64, Vec<Event>)> {
        let Kind::Approval(text) = &self.kind else { return None };
        let selectable = |approve| self.approval_choices.as_ref().is_none_or(|choices| choices.contains(&approve));
        let can_approve = writable && mode != PermissionMode::Plan && selectable(true);
        let automatic = can_approve && (mode == PermissionMode::AllowAll
            || mode == PermissionMode::AcceptEdits && self.edit);
        let answer = match decision {
            Some(Event::ApprovalDecided { approved: false, .. }) => Some(false),
            _ if !writable || mode == PermissionMode::Plan => selectable(false).then_some(false),
            Some(Event::ApprovalDecided { approved: true, .. }) if can_approve => Some(true),
            _ if automatic => Some(true),
            _ => None,
        };
        let card = self.card_id(request);
        let mut revised = self.clone();
        let mut events = Vec::new();
        if let Some(answer) = answer {
            revised.committed_approval = Some(answer);
            events.push(Event::PromptClosed { prompt_id: card.clone() });
            if automatic && answer && !matches!(decision, Some(Event::ApprovalDecided { .. })) {
                events.push(Event::AutoApproved {
                    text: format!("Worker · {text}"), prompt_id: Some(card),
                });
                events.push(Event::Progress {
                    text: String::new(),
                    worker_report: Some(fuzukue_server_protocol::WorkerReport::AllowedCommand {
                        job_id: job.id.clone(), command: text.clone(),
                    }),
                });
            }
        } else if !current {
            events.push(Event::PromptClosed { prompt_id: card });
            revised.generation = Some(generation);
            let mut event = revised.event(request, &job.id);
            if !can_approve && !selectable(false) {
                // A provider may omit the one-shot decline. Never grant
                // permissions outside the job's scope or hide the wait.
                if let Event::WorkerPrompt { text, approval_choices, .. } = &mut event {
                    text.push_str("\nNo permitted one-time decision is available. Cancel this job to stop waiting.");
                    *approval_choices = Some(Vec::new());
                }
            }
            events.push(event);
        } else {
            return None;
        }
        Some((revised, generation, events))
    }

    pub(super) fn event(&self, request: &str, job_id: &str) -> Event {
        let (kind, text) = match &self.kind {
            Kind::Approval(text) => (PromptKind::Approval, text),
            Kind::Question { fields, answers } => (PromptKind::Question, &fields[answers.len()].text),
        };
        Event::WorkerPrompt {
            job_id: job_id.into(),
            prompt_id: self.card_id(request),
            kind,
            text: text.clone(),
            approval_choices: self.approval_choices.clone(),
        }
    }

    pub(super) async fn respond(
        &mut self,
        server: &Server,
        turn: &Turn,
        route: &Toryo,
        request: &str,
        job: &str,
        local_job: &str,
    ) -> Result<Option<Event>> {
        if self.sent {
            return Ok(None);
        }
        let card = self.card_id(request);
        let decision = if self.is_approval() { None } else { server.store.prompt_decision(turn, &card)? };
        let input = match (&mut self.kind, decision) {
            (Kind::Approval(_), _) => {
                let Some(approved) = self.committed_approval else { return Ok(None) };
                json!({"type":"approval", "question":self.id, "approve":approved})
            }
            (
                Kind::Question { fields, answers },
                Some(Event::Answered { text, .. } | Event::WorkerAnswered { text, .. }),
            ) => {
                let accept = answers.len() + 1 == fields.len();
                let field = &fields[answers.len()];
                if !accept {
                    answers.insert(field.id.clone(), vec![text]);
                    return Ok(Some(self.event(request, local_job)));
                }
                // Keep the last answer in the event log until Toryo acknowledges
                // delivery. A retry uses the same request ID and payload.
                let mut answers = answers.clone();
                answers.insert(field.id.clone(), vec![text]);
                json!({"type":"answer", "question":self.id, "answers":answers})
            }
            _ => return Ok(None),
        };
        let result = route
            .agent(
                json!({
                    "op":"input", "request":card, "job":job, "input":input,
                }),
                "agent_input",
            )
            .await;
        match result {
            Ok(_) => {}
            Err(error)
                if error
                    .downcast_ref::<super::RemoteError>()
                    .is_some_and(|remote| {
                        matches!(remote.kind(), "AgentQuestionClosed" | "AgentInputClosed")
                    }) => {}
            Err(error) => return Err(error),
        }
        self.sent = true;
        Ok(None)
    }
}
