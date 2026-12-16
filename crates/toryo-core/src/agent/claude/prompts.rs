use super::ClaudeProcess;
use crate::{agent::AgentRun, AgentInput, AgentInputId, JobEnd};
use serde_json::{json, Value};
use std::collections::BTreeMap;

type Failure = (JobEnd, String);

#[derive(Default)]
pub(super) struct Prompts(BTreeMap<String, Pending>);

struct Pending {
    id: AgentInputId,
    input: Value,
}

impl Prompts {
    pub(super) async fn receive(
        &mut self,
        run: &AgentRun<'_>,
        command: AgentInputId,
        process: &mut ClaudeProcess,
        frame: &Value,
        allow_approval: bool,
    ) -> Result<bool, Failure> {
        let Some(request_id) = frame["request_id"].as_str() else {
            return Ok(false);
        };
        match frame["type"].as_str() {
            Some("control_cancel_request") => {
                if let Some(prompt) = self.0.remove(request_id) {
                    run.resolve(prompt.id, None).map_err(failed)?;
                }
            }
            Some("control_request") => {
                if self.0.contains_key(request_id) {
                    return Ok(true);
                }
                let request = &frame["request"];
                let input = &request["input"];
                let tool = request["tool_name"].as_str();
                let prompt = match tool.filter(|_| request["subtype"] == "can_use_tool") {
                    Some("AskUserQuestion") => question_fields(input)
                        .map(|fields| ("claude/requestUserInput", json!({"questions":fields}))),
                    Some(tool) if allow_approval && input.is_object() => {
                        let command = input["command"]
                            .as_str()
                            .map_or_else(|| format!("{tool} {input}"), str::to_owned);
                        Some(("claude/requestApproval", json!({"command":command, "tool":tool})))
                    }
                    _ => None,
                };
                if let Some((method, details)) = prompt {
                    let id = run
                        .question(command, method.into(), details)
                        .map_err(failed)?;
                    self.0.insert(
                        request_id.to_owned(),
                        Pending {
                            id,
                            input: input.clone(),
                        },
                    );
                } else {
                    respond(
                        process,
                        request_id,
                        json!({
                            "behavior":"deny", "message":"The request is unavailable for this job."
                        }),
                    )
                    .await?;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) async fn deliver(
        &mut self,
        run: &AgentRun<'_>,
        process: &mut ClaudeProcess,
    ) -> Result<(), Failure> {
        let mut resolved = Vec::new();
        for (request_id, pending) in &self.0 {
            let Some((answer, response)) = run.answer(pending.id).map_err(failed)? else {
                continue;
            };
            let response = match response {
                AgentInput::Approval { approve: true, .. } => {
                    json!({"behavior":"allow", "updatedInput":pending.input})
                }
                AgentInput::Approval { approve: false, .. } => {
                    json!({"behavior":"deny", "message":"The user declined the request."})
                }
                AgentInput::Answer { answers, .. } => {
                    let answers: BTreeMap<_, _> = answers
                        .into_iter()
                        .map(|(question, values)| (question, values.join(", ")))
                        .collect();
                    let mut input = pending.input.clone();
                    input["answers"] = json!(answers);
                    json!({"behavior":"allow", "updatedInput":input})
                }
                AgentInput::Instruction { .. } | AgentInput::Steer { .. } => continue,
            };
            respond(process, request_id, response).await?;
            run.resolve(pending.id, Some(answer)).map_err(failed)?;
            resolved.push(request_id.clone());
        }
        for id in resolved {
            self.0.remove(&id);
        }
        Ok(())
    }
}

fn question_fields(input: &Value) -> Option<Vec<Value>> {
    let questions = input["questions"]
        .as_array()
        .filter(|items| !items.is_empty())?;
    let mut seen = std::collections::BTreeSet::new();
    questions
        .iter()
        .map(|field| {
            let question = field["question"]
                .as_str()
                .filter(|text| !text.trim().is_empty())?;
            if !seen.insert(question) {
                return None;
            }
            Some(json!({"id":question, "question":question, "options":field["options"]}))
        })
        .collect()
}

async fn respond(process: &mut ClaudeProcess, id: &str, response: Value) -> Result<(), Failure> {
    process
        .write_frame(&json!({
            "type":"control_response",
            "response":{"subtype":"success", "request_id":id, "response":response}
        }))
        .await
        .map_err(failed)
}

fn failed(error: impl ToString) -> Failure {
    (JobEnd::Exit(1), error.to_string())
}
