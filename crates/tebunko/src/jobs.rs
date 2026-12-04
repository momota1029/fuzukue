use crate::{
    bridge::RemoteError,
    service::Server,
    settings::{self, ProjectTest, Skill},
    store::Turn,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, time::Duration};
use tebunko_protocol::EventBody as Event;
use tokio::time::{interval, MissedTickBehavior};

const COMMAND: &str = r#"You are tebunko's project command role. Think and write your handoffs in English.
Use the user's original request, conversation context and available skills to decide the next step.
You plan the project work. You do not do that work or call Toryo yourself.
When project_result is provided, review the completed unit and return a reply or a question.
Return exactly one JSON object, with no Markdown:
{"action":"work","instruction":"one executable unit, including the expected result","skills":["selected-name"]}
{"action":"reply","text":"a short handoff to the front desk"}
{"action":"question","text":"one question for the user"}"#;

const FRONT: &str = r#"You are tebunko's front desk, the sole voice the user sees.
Use the supplied conversation and project command handoff or project result to answer the user.
You cannot dispatch work. Preserve the result, including any caveats, and keep conversational style out of artifacts.
For a question handoff, ask that question directly in the user's language. Return only your user-facing text."#;

const INTAKE: &str = r#"You are tebunko's front desk, the sole voice the user sees.
Respond directly to the latest user message in the user's language, using the conversation history.
Use only the supplied conversation. Do not call tools, read files, or run commands.
If the user needs work in the project, acknowledge the specific request briefly without claiming it is done.
Greetings, conversation, and questions you can answer from the supplied context are ordinary replies.
Return one JSON object with no Markdown:
{"action":"reply","text":"your answer to the user"}
{"action":"work","text":"your short acknowledgment before project work begins"}"#;

const WORKER: &str = r#"You are the project worker. Execute the single unit assigned by the project command role.
Use the project workspace and the selected skill snapshots. Report the actual work and outcome in English.
Keep the language and conventions appropriate to any artifacts. Return questions or blockers in your report."#;

#[derive(Default, Deserialize, Serialize)]
struct Work {
    phase: Phase,
    remote: Option<Remote>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(tag = "role", rename_all = "snake_case")]
enum Phase {
    #[default]
    Intake,
    Command {
        project_result: Option<String>,
    },
    Project {
        instruction: String,
        skills: Vec<String>,
    },
    Front {
        report: String,
        question: bool,
        project_result: Option<String>,
    },
}

impl Phase {
    fn label(&self) -> &str {
        match self {
            Self::Command { .. } => "Project command",
            Self::Project { .. } => "Project worker",
            Self::Intake | Self::Front { .. } => "Front desk",
        }
    }

    fn uses_desk(&self) -> bool {
        !matches!(self, Self::Project { .. })
    }
}

#[derive(Deserialize, Serialize)]
struct Remote {
    host: String,
    request: String,
    input: Value,
    job: Option<String>,
    after: Option<u64>,
    output: String,
    #[serde(default)]
    draft: String,
    #[serde(default)]
    draft_id: Option<String>,
    unsupported_prompt: bool,
    #[serde(default)]
    refreshed_snapshot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    test: Option<ProjectTest>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum IntakeDecision {
    Reply { text: String },
    Work { text: String },
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Decision {
    Work {
        instruction: String,
        #[serde(default)]
        skills: Vec<String>,
    },
    Reply {
        text: String,
    },
    Question {
        text: String,
    },
}

pub async fn run(server: &Server, turn: Turn) -> Result<()> {
    let mut work: Work = turn
        .work
        .clone()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    if turn.pending && !turn.cancel {
        return Ok(());
    }
    if work.remote.is_none() {
        if turn.cancel {
            return finish(server, &turn, "cancelled", Vec::new());
        }
        let remote = match prepare(server, &turn, &work.phase).await {
            Ok(remote) => remote,
            Err(error) if retry(&error) => return Err(error),
            Err(error) => return failed(server, &turn, format!("{error:#}")),
        };
        work.remote = Some(remote);
        save(
            server,
            &turn,
            &work,
            &[progress(format!("{} preparing", work.phase.label()))],
        )?;
    }

    let route = &server.settings.toryo;
    let remote = work.remote.as_ref().expect("prepared");
    ensure!(
        remote.host == route.host,
        "The turn is waiting for its original Toryo host {}",
        remote.host
    );
    while let Some(remote) = work.remote.as_ref().filter(|remote| remote.job.is_none()) {
        let receipt = if server.store.cancel_requested(&turn)? {
            let receipt = route
                .agent(remote.submission(true), "agent_submission")
                .await?;
            if receipt.is_null() {
                return finish(server, &turn, "cancelled", Vec::new());
            }
            receipt
        } else {
            match route.agent(remote.submission(false), "accepted").await {
                Ok(receipt) => receipt,
                Err(error)
                    if work.phase.uses_desk()
                        && !remote.refreshed_snapshot
                        && error.downcast_ref::<RemoteError>().is_some_and(|error| {
                            matches!(error.kind(), "StaleVersion" | "VersionExpired")
                        }) =>
                {
                    let old = text_field(&remote.input, "snapshot")?;
                    let snapshot = desk_snapshot(server, Some(old)).await?;
                    let remote = work.remote.as_mut().expect("prepared");
                    remote.input["snapshot"] = json!(snapshot);
                    remote.refreshed_snapshot = true;
                    save(server, &turn, &work, &[])?;
                    continue;
                }
                Err(error) if error.downcast_ref::<RemoteError>().is_some() && !retry(&error) => {
                    return failed(server, &turn, format!("{error:#}"));
                }
                Err(error) => return Err(error),
            }
        };
        let job = text_field(&receipt["accepted"], "id")?.to_owned();
        let events = if matches!(work.phase, Phase::Project { .. }) {
            vec![Event::JobLinked {
                toryo_host: route.host.clone(),
                job_id: job.clone(),
            }]
        } else {
            Vec::new()
        };
        work.remote.as_mut().expect("prepared").job = Some(job);
        save(server, &turn, &work, &events)?;
    }
    let job = work
        .remote
        .as_ref()
        .and_then(|remote| remote.job.clone())
        .expect("submitted");
    match follow(server, &turn, &mut work, &job).await {
        Ok(()) => {}
        Err(error) if error.downcast_ref::<RemoteError>().is_some() && !retry(&error) => {
            return failed(server, &turn, format!("{error:#}"));
        }
        Err(error) => return Err(error),
    }
    let result = match route
        .agent(json!({"op":"result","job":job}), "agent_result")
        .await
    {
        Ok(result) => result,
        Err(error) if error.downcast_ref::<RemoteError>().is_some() && !retry(&error) => {
            return failed(server, &turn, format!("{error:#}"));
        }
        Err(error) => return Err(error),
    };
    let remote = work.remote.expect("submitted");
    let mut events = Vec::new();
    if matches!(work.phase, Phase::Project { .. }) {
        // Toryo addresses an agent result by its job ID.
        events.push(Event::ResultLinked {
            toryo_host: route.host.clone(),
            job_id: job.clone(),
            result_id: job,
        });
    }
    if remote.unsupported_prompt {
        events.push(progress(
            "The Codex job stopped at a native prompt. Use a conversation question to continue."
                .into(),
        ));
        return finish(server, &turn, "failed", events);
    }
    match &result["job"]["end"] {
        end if end == "Cancelled" => return finish(server, &turn, "cancelled", events),
        end if *end == json!({"Exit":0}) => {}
        end => {
            let reason = result["commands"]
                .as_array()
                .and_then(|commands| commands.last())
                .and_then(|command| command["reason"].as_str());
            let message = reason.map_or_else(
                || format!("{} ended with {end}", work.phase.label()),
                |reason| format!("{} ended with {end}: {reason}", work.phase.label()),
            );
            events.push(progress(message));
            return finish(server, &turn, "failed", events);
        }
    }

    let output = if remote.output.is_empty() {
        remote.draft
    } else {
        remote.output
    };
    if output.trim().is_empty() {
        events.push(progress(format!(
            "{} returned an empty result",
            work.phase.label()
        )));
        return finish(server, &turn, "failed", events);
    }
    let next = match work.phase {
        Phase::Intake => match serde_json::from_str::<IntakeDecision>(json_text(&output)) {
            Ok(IntakeDecision::Reply { text }) if !text.trim().is_empty() => {
                events.push(Event::ReplyDelta { text });
                return finish(server, &turn, "completed", events);
            }
            Ok(IntakeDecision::Work { text }) if !text.trim().is_empty() => {
                events.push(Event::ReplyDelta {
                    text: format!("{}\n\n", text.trim_end()),
                });
                Phase::Command {
                    project_result: None,
                }
            }
            _ => {
                return failed(
                    server,
                    &turn,
                    "Front desk did not return a valid reply".into(),
                )
            }
        },
        Phase::Command { project_result } => {
            match serde_json::from_str::<Decision>(json_text(&output)) {
                Ok(Decision::Work {
                    instruction,
                    skills,
                }) if project_result.is_none() && !instruction.trim().is_empty() => {
                    Phase::Project {
                        instruction,
                        skills,
                    }
                }
                Ok(Decision::Reply { text }) if !text.trim().is_empty() => Phase::Front {
                    report: text,
                    question: false,
                    project_result,
                },
                Ok(Decision::Question { text }) if !text.trim().is_empty() => Phase::Front {
                    report: text,
                    question: true,
                    project_result,
                },
                _ => {
                    return failed(
                        server,
                        &turn,
                        "Project command did not return a valid handoff".into(),
                    )
                }
            }
        }
        Phase::Project { .. } => Phase::Command {
            project_result: Some(output),
        },
        Phase::Front {
            question: false, ..
        } => {
            events.push(Event::ReplyDelta { text: output });
            return finish(server, &turn, "completed", events);
        }
        Phase::Front {
            question: true,
            project_result,
            ..
        } => {
            let prompt_id = format!("question-{}", remote.request);
            events.push(Event::Question {
                prompt_id: prompt_id.clone(),
                text: output,
            });
            let resume = Work {
                phase: Phase::Command { project_result },
                remote: None,
            };
            return server.checkpoint(
                &turn,
                Some(&serde_json::to_value(resume)?),
                Some(&prompt_id),
                &events,
            );
        }
    };
    save(
        server,
        &turn,
        &Work {
            phase: next,
            remote: None,
        },
        &events,
    )
}

fn json_text(output: &str) -> &str {
    let output = output.trim();
    output
        .strip_prefix("```json")
        .and_then(|json| json.strip_suffix("```"))
        .unwrap_or(output)
}

async fn prepare(server: &Server, turn: &Turn, phase: &Phase) -> Result<Remote> {
    let route = &server.settings.toryo;
    let thread = server
        .store
        .get(&turn.thread_id)?
        .context("Missing active thread")?;
    let last_cursor = thread.events.last().context("Missing active turn")?.cursor;
    let mut history: Vec<_> = thread
        .events
        .into_iter()
        .rev()
        .filter(|event| {
            event.cursor as i64 != turn.cursor
                && matches!(
                    event.body,
                    Event::UserMessage { .. }
                        | Event::ReplyDelta { .. }
                        | Event::Question { .. }
                        | Event::Answered { .. }
                )
        })
        .take(24)
        .collect();
    history.reverse();

    let (workspace, model, developer, message, writable) = match phase {
        Phase::Intake => (
            &route.desk_workspace,
            &server.settings.models.front,
            settings::role_instructions(&server.home, "front", INTAKE)?,
            json!({"original_request":turn.text,"history":history}),
            false,
        ),
        Phase::Command { project_result } => {
            let catalog = catalog(server)?;
            let descriptions: BTreeMap<_, _> = catalog
                .iter()
                .map(|(name, dir)| {
                    let main = std::fs::read_to_string(dir.join("SKILL.md"))?;
                    let description = main
                        .lines()
                        .find_map(|line| line.strip_prefix("description:"))
                        .unwrap_or("")
                        .trim()
                        .to_owned();
                    Ok((name, description))
                })
                .collect::<Result<_>>()?;
            (
                &route.desk_workspace,
                &server.settings.models.command,
                settings::role_instructions(&server.home, "command", COMMAND)?,
                json!({"original_request":turn.text,"history":history,"available_skills":descriptions,"project_result":project_result}),
                false,
            )
        }
        Phase::Project {
            instruction,
            skills,
        } => {
            let catalog = catalog(server)?;
            let snapshots: Vec<_> = skills
                .iter()
                .map(|name| {
                    let directory = catalog
                        .get(name)
                        .with_context(|| format!("Unknown project skill {name}"))?;
                    Skill::read(name, directory)
                })
                .collect::<Result<_>>()?;
            (
                &route.project_workspace,
                &route.project_model,
                format!(
                    "{WORKER}\n\nSelected skill snapshots (relative paths and contents):\n{}",
                    serde_json::to_string(&snapshots)?
                ),
                json!({"command":instruction,"original_request":turn.text}),
                route.writable,
            )
        }
        Phase::Front {
            report,
            question,
            project_result,
        } => (
            &route.desk_workspace,
            &server.settings.models.front,
            settings::role_instructions(&server.home, "front", FRONT)?,
            json!({"original_request":turn.text,"history":history,"handoff":report,"question":question,"project_result":project_result}),
            false,
        ),
    };
    let snapshot = if phase.uses_desk() {
        desk_snapshot(server, None).await?
    } else {
        observe(server, workspace).await?
    };
    let input = json!({
        "workspace":workspace, "snapshot":snapshot, "adapter":"codex",
        "model":model, "instruction":message.to_string(), "developer_instructions":developer,
        "codex_approval":"elicitation_only",
        "permissions":{"mode":if writable {"Writable"} else {"ReadOnly"},"allow_network":false},
    });
    ensure!(
        serde_json::to_vec(&input)?.len() < 1024 * 1024 - 4096,
        "The prepared job exceeds Toryo's 1 MiB request limit"
    );
    Ok(Remote {
        host: route.host.clone(),
        request: format!("tebunko-{}-{}-{last_cursor}", turn.thread_id, turn.cursor),
        input,
        job: None,
        after: None,
        output: String::new(),
        draft: String::new(),
        draft_id: None,
        unsupported_prompt: false,
        refreshed_snapshot: false,
        test: if writable { route.test.clone() } else { None },
    })
}

impl Remote {
    fn submission(&self, cancel_pending: bool) -> Value {
        let op = match (cancel_pending, self.test.is_some()) {
            (false, false) => "submit",
            (false, true) => "develop",
            (true, false) => "reconcile_submission",
            (true, true) => "reconcile_development",
        };
        let mut call = json!({"op":op,"request":self.request,"input":self.input});
        if let Some(test) = &self.test {
            call["test"] = json!(test);
        }
        if cancel_pending {
            call["cancel_pending"] = json!(true);
        }
        call
    }
}

async fn desk_snapshot(server: &Server, rejected: Option<&str>) -> Result<String> {
    let mut cached = server.desk_snapshot.lock().await;
    if let Some(snapshot) = cached.as_ref().filter(|id| Some(id.as_str()) != rejected) {
        return Ok(snapshot.clone());
    }
    let snapshot = observe(server, &server.settings.toryo.desk_workspace).await?;
    *cached = Some(snapshot.clone());
    Ok(snapshot)
}

async fn observe(server: &Server, workspace: &str) -> Result<String> {
    let version = server
        .settings
        .toryo
        .command(
            json!({"op":"observe_workspace","workspace":workspace}),
            "version",
        )
        .await
        .map_err(|error| {
            if error.downcast_ref::<RemoteError>().is_none() {
                error.context(RetryPrepare)
            } else {
                error
            }
        })?;
    Ok(text_field(&version, "id")?.to_owned())
}

fn catalog(server: &Server) -> Result<BTreeMap<String, std::path::PathBuf>> {
    settings::skills(
        &server.home,
        server.settings.toryo.project_skills.as_deref(),
    )
}

#[derive(Debug)]
struct RetryPrepare;

impl std::fmt::Display for RetryPrepare {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Toryo connection unavailable")
    }
}

fn retry(error: &anyhow::Error) -> bool {
    error.is::<RetryPrepare>()
        || error
            .downcast_ref::<RemoteError>()
            .is_some_and(|error| matches!(error.kind(), "Unavailable" | "Forbidden" | "Pending"))
}

async fn follow(server: &Server, turn: &Turn, work: &mut Work, job: &str) -> Result<()> {
    let route = &server.settings.toryo;
    let mut stream = route
        .events(job, work.remote.as_ref().and_then(|remote| remote.after))
        .await?;
    let mut tick = interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut cancellation_sent = false;
    loop {
        // Keep a single outstanding read. Cancelling it mid-frame can consume
        // part of a JSON line, especially when wsl.exe flushes across pipes.
        let read = stream.next();
        tokio::pin!(read);
        let reply = loop {
            tokio::select! {
                reply = &mut read => break reply?,
                _ = tick.tick(), if !cancellation_sent => {
                    let remote = work.remote.as_ref().expect("submitted");
                    if remote.unsupported_prompt || server.store.cancel_requested(turn)? {
                        route.agent(json!({
                            "op":"cancel","request":format!("{}-cancel", remote.request),"job":job,
                        }), "accepted").await?;
                        cancellation_sent = true;
                    }
                }
            }
        };
        if reply.kind == "end" {
            return Ok(());
        }
        let frame = reply.expect("agent_progress")?;
        let cursor = frame["cursor"]
            .as_u64()
            .context("Toryo omitted the event cursor")?;
        let remote = work.remote.as_mut().expect("submitted");
        ensure!(
            cursor == remote.after.unwrap_or(0) + 1,
            "Toryo progress cursor is not contiguous"
        );
        remote.after = Some(cursor);
        let events = project_event(remote, &frame["event"], work.phase.label());
        save(server, turn, work, &events)?;
    }
}

fn project_event(remote: &mut Remote, event: &Value, label: &str) -> Vec<Event> {
    let details = &event["details"];
    let message = match event["type"].as_str() {
        Some("state") => event["state"]
            .as_str()
            .map(|state| format!("{label}: {state}")),
        Some("command_started") => Some(format!("{label} started")),
        Some("question") => {
            remote.unsupported_prompt = true;
            Some(format!("{label} encountered a native Codex prompt"))
        }
        Some("native") => match event["method"].as_str() {
            Some("item/agentMessage/delta") => {
                let item = details["itemId"].as_str();
                if remote.draft_id.as_deref() != item {
                    remote.draft.clear();
                    remote.draft_id = item.map(str::to_owned);
                }
                if let Some(delta) = details["delta"].as_str() {
                    remote.draft.push_str(delta);
                }
                None
            }
            Some("item/completed") if details["item"]["type"] == "agentMessage" => {
                let item = &details["item"];
                if item["phase"] != "commentary" {
                    if let Some(text) = item["text"].as_str() {
                        remote.output = text.to_owned();
                    }
                }
                if remote.draft_id.as_deref() == item["id"].as_str() {
                    remote.draft.clear();
                    remote.draft_id = None;
                }
                None
            }
            Some("item/started") => match details["item"]["type"].as_str() {
                Some("commandExecution") => Some(format!("{label} running a command")),
                Some("fileChange") => Some(format!("{label} editing files")),
                _ => None,
            },
            Some("turn/plan/updated") => Some(format!("{label} updated its plan")),
            _ => None,
        },
        _ => None,
    };
    message.into_iter().map(progress).collect()
}

fn text_field<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field]
        .as_str()
        .with_context(|| format!("Toryo omitted {field}"))
}

fn save(server: &Server, turn: &Turn, work: &Work, events: &[Event]) -> Result<()> {
    server.checkpoint(turn, Some(&serde_json::to_value(work)?), None, events)
}

fn failed(server: &Server, turn: &Turn, message: String) -> Result<()> {
    finish(server, turn, "failed", vec![progress(message)])
}

fn finish(server: &Server, turn: &Turn, outcome: &str, mut events: Vec<Event>) -> Result<()> {
    events.push(Event::TurnFinished {
        outcome: outcome.into(),
    });
    server.checkpoint(turn, None, None, &events)
}

fn progress(text: String) -> Event {
    Event::Progress { text }
}
