use super::{Event, Server, Toryo, Turn, text_field};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize, Serialize)]
pub(super) struct NativePrompt {
    pub(super) id: u64,
    kind: Kind,
    #[serde(default)]
    pub(super) sent: bool,
}

#[derive(Deserialize, Serialize)]
enum Kind {
    Approval(String),
    Question {
        fields: Vec<Field>,
        answers: BTreeMap<String, Vec<String>>,
    },
}

#[derive(Deserialize, Serialize)]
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
        let kind = match text_field(question, "method")? {
            "item/commandExecution/requestApproval"
            | "item/fileChange/requestApproval"
            | "claude/requestApproval" => {
                let command = details["command"]
                    .as_str()
                    .unwrap_or("Approve the proposed file changes");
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
            sent: false,
        })
    }

    pub(super) fn card_id(&self, request: &str) -> String {
        let field = match &self.kind {
            Kind::Approval(_) => 0,
            Kind::Question { answers, .. } => answers.len(),
        };
        format!("{request}-prompt-{}-{field}", self.id)
    }

    pub(super) fn event(&self, request: &str) -> Event {
        let prompt_id = self.card_id(request);
        match &self.kind {
            Kind::Approval(text) => Event::Approval {
                prompt_id,
                text: text.clone(),
            },
            Kind::Question { fields, answers } => Event::Question {
                prompt_id,
                text: fields[answers.len()].text.clone(),
            },
        }
    }

    pub(super) async fn respond(
        &mut self,
        server: &Server,
        turn: &Turn,
        route: &Toryo,
        request: &str,
        job: &str,
    ) -> Result<Option<Event>> {
        if self.sent {
            return Ok(None);
        }
        let card = self.card_id(request);
        let decision = server.store.prompt_decision(turn, &card)?;
        let input = match (&mut self.kind, decision) {
            (Kind::Approval(_), Some(Event::AutoApproved { .. })) => {
                json!({"type":"approval", "question":self.id, "approve":true})
            }
            (Kind::Approval(_), Some(Event::ApprovalDecided { approved, .. })) => {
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
                    return Ok(Some(self.event(request)));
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
