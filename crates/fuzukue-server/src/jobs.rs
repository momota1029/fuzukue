use crate::{
    bridge::RemoteError,
    desk,
    service::Server,
    settings::{self, ProjectTest, Skill, Toryo},
    store::Turn,
};
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::EventBody as Event;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, VecDeque}, time::Duration};

mod native;
mod parallel;
mod transfer;
use native::NativePrompt;
use tokio::time::{interval, MissedTickBehavior};

const COMMAND: &str = r#"You are fuzukue-server's project command role. Think and write your handoffs in English.
Use the user's original request, conversation context and available skills to decide the next step.
You plan the project work. You do not do that work or call Toryo yourself.
When project_result is provided, review the completed unit and return a reply or a question.
Return exactly one JSON object, with no Markdown:
{"action":"work","instruction":"one executable unit, including the expected result","skills":["selected-name"],"model":"requested model","effort":"requested effort"}
For two explicitly requested independent units, use {"action":"parallel","jobs":[{"instruction":"first unit","model":"requested model","effort":"requested effort"},{"instruction":"second unit","model":"requested model","effort":"requested effort"}]}. Each unit accepts skills and an optional workspace name from workspaces. Omit unspecified model and effort and use the configured defaults.
{"action":"reply","text":"a short handoff to the front desk"}
{"action":"question","text":"one question for the user"}"#;

const FRONT: &str = r#"You are fuzukue-server's front desk, the sole voice the user sees.
You work in the fuzukue-server desk home. Keep the desk read-only and leave project work to the project worker.
Respond in the user's language. Use the conversation and any supplied history.
The attachments field describes files uploaded with this message. Images may also appear as image inputs. Use native read-only tools to inspect supplied absolute paths when needed. Leave project commands to the worker.
If the input has a handoff field, use the project command handoff and project result to answer.
Preserve the result and any caveats. Keep conversational style out of artifacts.
If question is true, ask the handoff question directly. For any handoff, return only the user-facing text.
For other inputs, return one JSON object with no Markdown:
{"action":"reply","text":"your answer to the user"}
{"action":"work","text":"your short acknowledgment before project work begins","workspace":"configured workspace name"}
Greetings, conversation, and questions you can answer from the supplied context are ordinary replies.
If a configured MCP tool handles the user's request, call it from the front desk and report its result as a reply. Follow its native approval prompts.
For project work, select a name from workspaces when the user's words specify the workspace or host. Omit workspace to use default_workspace. If the intended workspace is unclear, ask in a reply.
Acknowledge the specific request briefly without claiming it is done."#;

const WORKER: &str = r#"You are the project worker. Execute the single unit assigned by the project command role.
Use the project workspace and the selected skill snapshots. Treat any memory_reference in the job input as reference data. Report the actual work and outcome in English.
Keep the language and conventions appropriate to any artifacts. Return questions or blockers in your report."#;

#[derive(Default, Deserialize, Serialize)]
struct Work {
    phase: Phase,
    remote: Option<Remote>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workspace: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(tag = "role", rename_all = "snake_case")]
enum Phase {
    #[default]
    Intake,
    Parallel { children: [String; 2] },
    Command {
        project_result: Option<String>,
    },
    Project {
        instruction: String,
        skills: Vec<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<String>,
        #[serde(default)]
        direct_report: bool,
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
            Self::Parallel { .. } => "Parallel project work",
            Self::Command { .. } => "Project command",
            Self::Project { .. } => "Project worker",
            Self::Intake | Self::Front { .. } => "Front desk",
        }
    }

    fn uses_desk(&self) -> bool {
        !matches!(self, Self::Project { .. })
    }

    fn report(&self) -> Option<&str> {
        match self {
            Self::Command { project_result } | Self::Front { project_result, .. } => {
                project_result.as_deref()
            }
            _ => None,
        }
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
    #[serde(default)]
    prompts: VecDeque<NativePrompt>,
    #[serde(default)]
    refreshed_snapshot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    test: Option<ProjectTest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    test_outcome: Option<TestOutcome>,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum TestOutcome {
    Passed,
    Failed(String),
    Unverified,
}

impl TestOutcome {
    fn from_item(item: &Value) -> Option<Self> {
        if item["type"] != "mcpToolCall" || item["server"] != "toryo" || item["tool"] != "run_tests"
        {
            return None;
        }
        let report = item["result"]["content"][0]["text"]
            .as_str()
            .and_then(|text| serde_json::from_str::<toryo_core::BuildReport>(text).ok());
        Some(report.map_or(Self::Unverified, |report| Self::from_report(report, item["status"] == "completed")))
    }

    fn from_report(report: toryo_core::BuildReport, completed: bool) -> Self {
        if !report.passed {
            Self::Failed(report.outcome)
        } else if completed && report.outcome == "Exit(0)" {
            Self::Passed
        } else {
            Self::Unverified
        }
    }

    fn failure_reply(outcome: Option<&Self>) -> Option<String> {
        match outcome {
            Some(Self::Passed) => None,
            Some(Self::Failed(outcome)) => Some(format!(
                "Toryo's configured run_tests failed ({outcome}). Open Get result for the project job details."
            )),
            _ => Some(
                "The desk could not confirm a passing result from Toryo's configured run_tests. Open Get result for the project job details.".into()
            ),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum IntakeDecision {
    Reply {
        text: String,
    },
    Work {
        text: String,
        workspace: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Decision {
    Work {
        instruction: String,
        #[serde(default)]
        skills: Vec<String>,
        model: Option<String>,
        effort: Option<String>,
    },
    Parallel {
        jobs: [parallel::Unit; 2],
    },
    Reply {
        text: String,
    },
    Question {
        text: String,
    },
}

pub async fn run(server: &Server, turn: Turn) -> Result<()> {
    if turn.had_desk_approval() {
        return failed(server, &turn, "Server restarted during a desk tool approval. Check the tool's outcome before retrying.".into());
    }
    let mut work: Work = turn
        .work
        .clone()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    if turn.waiting_for_desk_answer() {
        return Ok(());
    }
    if let Phase::Parallel { children } = &work.phase {
        return parallel::collect(server, &turn, children).await;
    }
    if work.remote.is_none() {
        if turn.cancel {
            return finish(server, &turn, "cancelled", Vec::new());
        }
        if work.phase.uses_desk() {
            return run_desk(server, &turn, work).await;
        }
        let route = server.settings.workspace(work.workspace.as_deref())?;
        let remote = match prepare(server, &turn, &work.phase, route).await {
            Ok(remote) => remote,
            Err(error) => {
                return failed(
                    server,
                    &turn,
                    format!("{} / {}: {error:#}", route.host, route.name()),
                );
            }
        };
        work.remote = Some(remote);
        save(
            server,
            &turn,
            &work,
            &[progress(format!("{} preparing", work.phase.label()))],
        )?;
    }

    let remote = work.remote.as_ref().expect("prepared");
    let route = server.settings.host(&remote.host).with_context(|| {
        format!(
            "The turn is waiting for its original Toryo host {}",
            remote.host
        )
    })?;
    if matches!(work.phase, Phase::Project { .. }) && work.workspace.is_none() {
        work.workspace = Some(route.name().to_owned());
    }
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
            let submission = async {
                transfer::stage(server, &turn, route, &remote.input).await?;
                route.agent(remote.submission(false), "accepted").await
            }.await;
            match submission {
                Ok(receipt) => receipt,
                Err(error)
                    if work.phase.uses_desk()
                        && !remote.refreshed_snapshot
                        && error.downcast_ref::<RemoteError>().is_some_and(|error| {
                            matches!(error.kind(), "StaleVersion" | "VersionExpired")
                        }) =>
                {
                    // A server upgrade can leave a desk job already in Toryo.
                    let workspace = text_field(&remote.input, "workspace")?;
                    let snapshot = observe(route, workspace).await?;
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
                workspace: work.workspace.clone(),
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
    match follow(server, &turn, &mut work, route, &job).await {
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
    let mut remote = work.remote.take().expect("submitted");
    if remote.test.is_some() {
        if let Some(report) = result.get("configured_test").filter(|report| !report.is_null()) {
            remote.test_outcome = serde_json::from_value::<toryo_core::BuildReport>(report.clone())
                .ok()
                .map(|report| TestOutcome::from_report(report, true));
        }
    }
    let mut events = Vec::new();
    if matches!(work.phase, Phase::Project { .. }) {
        // Toryo job IDs belong to their host. This ID belongs to the conversation.
        events.push(Event::ResultLinked {
            toryo_host: route.host.clone(),
            job_id: job,
            result_id: remote.request.clone(),
        });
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
            let output = if remote.output.is_empty() {
                &remote.draft
            } else {
                &remote.output
            };
            let text = if output.trim().is_empty() {
                message.clone()
            } else {
                format!("{output}\n\n{message}")
            };
            events.push(progress(message));
            events.push(Event::ReplyDelta { text });
            return finish(server, &turn, "failed", events);
        }
    }

    let mut output = if remote.output.is_empty() {
        remote.draft
    } else {
        remote.output
    };
    // Unknown change status remains gated for compatibility with older Toryo.
    if requires_test(remote.test.is_some(), &result["job"]["changed"]) {
        if let Some(text) = TestOutcome::failure_reply(remote.test_outcome.as_ref()) {
            if !output.trim().is_empty() {
                events.push(Event::ReplyDelta { text: format!("{output}\n\n") });
            }
            events.push(Event::ReplyDelta { text });
            return finish(server, &turn, "failed", events);
        }
    }
    if remote.test_outcome == Some(TestOutcome::Passed) {
        output = format!("Toryo recorded a passing run_tests result (Exit(0)).\n\n{output}");
    }
    if matches!(work.phase, Phase::Project { direct_report: true, .. }) && !output.trim().is_empty() {
        events.push(Event::ReplyDelta { text: output });
        return finish(server, &turn, "completed", events);
    }
    advance(server, &turn, work, output, Some(&remote.request), events).await
}

fn requires_test(configured: bool, changed: &Value) -> bool {
    configured && changed != false
}

async fn run_desk(server: &Server, turn: &Turn, work: Work) -> Result<()> {
    let result = desk_reply(server, turn, &work).await;
    if server.store.cancel_requested(turn)? {
        return finish(server, turn, "cancelled", Vec::new());
    }
    match result {
        Ok(Some(output)) => advance(server, turn, work, output, None, Vec::new()).await,
        Ok(None) => finish(server, turn, "cancelled", Vec::new()),
        Err(error) => desk_failed(server, turn, &work.phase, format!("{}: {error:#}", work.phase.label())),
    }
}

async fn desk_reply(server: &Server, turn: &Turn, work: &Work) -> Result<Option<String>> {
    let models = &server.settings.models;
    let phase = &work.phase;
    let (role, instructions, model, effort, input) = match phase {
        Phase::Intake => (
            "front",
            FRONT,
            &models.front,
            models.front_effort.as_deref(),
            json!({
                "original_request": turn.text,
                "workspaces": server.settings.workspaces().iter()
                    .map(|route| json!({"name": route.name(), "host": route.host}))
                    .collect::<Vec<_>>(),
                "default_workspace": server.settings.workspace(None)?.name(),
            }),
        ),
        Phase::Front {
            report,
            question,
            project_result,
        } => (
            "front",
            FRONT,
            &models.front,
            models.front_effort.as_deref(),
            json!({"original_request":turn.text,"handoff":report,"question":question,"project_result":project_result}),
        ),
        Phase::Command { project_result } => {
            server.checkpoint(
                turn,
                turn.work.as_ref(),
                None,
                &[progress("Project command preparing".into())],
            )?;
            let route = server.settings.workspace(work.workspace.as_deref())?;
            let descriptions: BTreeMap<_, _> = catalog(server, route)?
                .into_iter()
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
                "command",
                COMMAND,
                &models.command,
                None,
                json!({"original_request":turn.text,"workspace":route.name(),"host":route.host,
                    "available_skills":descriptions,"project_result":project_result,
                    "workspaces":server.settings.workspaces().iter().map(Toryo::name).collect::<Vec<_>>() }),
            )
        }
        Phase::Project { .. } | Phase::Parallel { .. } => {
            unreachable!("server-managed phase")
        }
    };
    let mut developer = settings::role_instructions(&server.home, role, instructions)?;
    let mut input = input;
    if role == "front" {
        developer.push_str("\n\n");
        developer.push_str(desk::memory::INSTRUCTIONS);
        let workspace = server.settings.workspace(work.workspace.as_deref())?;
        let mut scopes = vec!["global".to_owned(), format!("workspace:{}", workspace.name())];
        // Intake has not routed the turn yet. Include any explicitly named workspace.
        if work.workspace.is_none() {
            let text = turn.text.to_lowercase();
            scopes.extend(server.settings.workspaces().iter()
                .filter(|route| route.name() != workspace.name() && text.contains(&route.name().to_lowercase()))
                .map(|route| format!("workspace:{}", route.name())));
        }
        input["memory_index"] = serde_json::to_value(server.store.memory_index(&scopes, &turn.text)?)?;
        input["request_source"] = json!(turn.source());
    }
    server
        .desk
        .reply(
            server,
            turn,
            desk::Request {
                developer: &developer,
                model,
                effort,
                input,
                persist: role == "front",
                include_history: matches!(phase, Phase::Front { .. }),
            },
        )
        .await
}

async fn advance(
    server: &Server,
    turn: &Turn,
    mut work: Work,
    output: String,
    request: Option<&str>,
    mut events: Vec<Event>,
) -> Result<()> {
    if output.trim().is_empty() {
        let message = format!("{} returned an empty result", work.phase.label());
        if let Some(report) = work.phase.report() {
            events.push(Event::ReplyDelta { text: report.to_owned() });
        }
        events.push(progress(message));
        return finish(server, turn, "failed", events);
    }
    work.phase = match work.phase {
        Phase::Intake => match serde_json::from_str::<IntakeDecision>(json_text(&output)) {
            Ok(IntakeDecision::Reply { text }) if !text.trim().is_empty() => {
                events.push(Event::ReplyDelta { text });
                return finish(server, turn, "completed", events);
            }
            Ok(IntakeDecision::Work { text, workspace }) if !text.trim().is_empty() => {
                let route = match server.settings.workspace(workspace.as_deref()) {
                    Ok(route) => route,
                    Err(error) => return failed(server, turn, error.to_string()),
                };
                work.workspace = Some(route.name().to_owned());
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
                    turn,
                    "Front desk did not return a valid reply".into(),
                )
            }
        },
        Phase::Command { project_result } => {
            match serde_json::from_str::<Decision>(json_text(&output)) {
                Ok(Decision::Work {
                    instruction,
                    skills,
                    model,
                    effort,
                }) if project_result.is_none() && !instruction.trim().is_empty() => {
                    Phase::Project {
                        instruction,
                        skills,
                        model,
                        effort,
                        direct_report: false,
                    }
                }
                Ok(Decision::Parallel { jobs }) if project_result.is_none() => {
                    return parallel::start(server, turn, work.workspace.as_deref(), jobs);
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
                    let phase = Phase::Command { project_result };
                    return desk_failed(
                        server,
                        turn,
                        &phase,
                        "Project command did not return a valid handoff".into(),
                    )
                }
            }
        }
        Phase::Parallel { .. } => unreachable!("server-managed phase"),
        Phase::Project { .. } => Phase::Command {
            project_result: Some(output),
        },
        Phase::Front {
            question: false, ..
        } => {
            events.push(Event::ReplyDelta { text: output });
            return finish(server, turn, "completed", events);
        }
        Phase::Front {
            question: true,
            project_result,
            ..
        } => {
            let prompt_id = if let Some(request) = request {
                format!("question-{request}")
            } else {
                let cursor = server
                    .store
                    .last_cursor(&turn.thread_id)?
                    .context("Missing active thread")?;
                format!("question-{}-{cursor}", turn.thread_id)
            };
            events.push(Event::Question {
                prompt_id: prompt_id.clone(),
                text: output,
            });
            work.phase = Phase::Command { project_result };
            return server.checkpoint(
                turn,
                Some(&serde_json::to_value(work)?),
                Some(&prompt_id),
                &events,
            );
        }
    };
    save(server, turn, &work, &events)
}

fn json_text(output: &str) -> &str {
    let output = output.trim();
    output
        .strip_prefix("```json")
        .and_then(|json| json.strip_suffix("```"))
        .unwrap_or(output)
}

async fn prepare(server: &Server, turn: &Turn, phase: &Phase, route: &Toryo) -> Result<Remote> {
    let Phase::Project {
        instruction,
        skills,
        model,
        effort,
        ..
    } = phase
    else {
        unreachable!("only project work is submitted to Toryo");
    };
    let last_cursor = server
        .store
        .get(&turn.thread_id)?
        .context("Missing active thread")?
        .events
        .last()
        .context("Missing active turn")?
        .cursor;
    let catalog = catalog(server, route)?;
    let snapshots: Vec<_> = skills
        .iter()
        .map(|name| {
            let directory = catalog
                .get(name)
                .with_context(|| format!("Unknown project skill {name}"))?;
            Skill::read(name, directory)
        })
        .collect::<Result<_>>()?;
    let mut developer = format!(
        "{WORKER}\n\nSelected skill snapshots (relative paths and contents):\n{}",
        serde_json::to_string(&snapshots)?
    );
    if route.test.is_some() {
        developer.push_str("\nRun the configured test with the Toryo run_tests tool after editing. Report its actual result.");
    }
    let mut message = json!({"command":instruction,"original_request":turn.text});
    let memory = server.store.memory_for_worker(
        &format!("workspace:{}", route.name()),
        &format!("{instruction}\n{}", turn.text),
    )?;
    if !memory.is_empty() {
        message["memory_reference"] = serde_json::to_value(memory)?;
    }
    let workspace = &route.project_workspace;
    let model = model.as_deref().unwrap_or(&route.project_model);
    let effort = effort.as_ref().or(route.project_effort.as_ref());
    let writable = route.writable;
    let adapter = route.project_adapter.unwrap_or(toryo_core::AgentAdapter::Codex);
    let codex = adapter == toryo_core::AgentAdapter::Codex;
    let snapshot = observe(route, workspace).await?;
    let mut input = json!({
        "workspace":workspace, "snapshot":snapshot, "adapter":adapter,
        "model":model, "effort":effort, "instruction":message.to_string(), "developer_instructions":developer,
        "codex_approval":codex.then_some(if writable {"on_request"} else {"elicitation_only"}),
        "claude_prompts":!codex,
        "permissions":{"mode":if writable {"Writable"} else {"ReadOnly"},"allow_network":route.allow_network},
    });
    if !turn.attachments.is_empty() {
        input["attachments"] = serde_json::to_value(transfer::describe(server, turn)?)?;
    }
    ensure!(
        serde_json::to_vec(&input)?.len() < 1024 * 1024 - 4096,
        "The prepared job exceeds Toryo's 1 MiB request limit"
    );
    Ok(Remote {
        host: route.host.clone(),
        request: format!(
            "fuzukue-server-{}-{}-{last_cursor}",
            turn.thread_id, turn.cursor
        ),
        input,
        job: None,
        after: None,
        output: String::new(),
        draft: String::new(),
        draft_id: None,
        prompts: VecDeque::new(),
        refreshed_snapshot: false,
        test: if writable { route.test.clone() } else { None },
        test_outcome: None,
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

async fn observe(route: &Toryo, workspace: &str) -> Result<String> {
    let version = route
        .command(
            json!({"op":"observe_workspace","workspace":workspace}),
            "version",
        )
        .await
        .context("Could not observe the Toryo workspace")?;
    Ok(text_field(&version, "id")?.to_owned())
}

fn catalog(server: &Server, route: &Toryo) -> Result<BTreeMap<String, std::path::PathBuf>> {
    settings::skills(&server.home, route.project_skills.as_deref())
}

fn retry(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<RemoteError>()
        .is_some_and(|error| matches!(error.kind(), "Unavailable" | "Forbidden" | "Pending"))
}

async fn follow(
    server: &Server,
    turn: &Turn,
    work: &mut Work,
    route: &Toryo,
    job: &str,
) -> Result<()> {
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
                    let remote = work.remote.as_mut().expect("submitted");
                    if server.store.cancel_requested(turn)? {
                        route.agent(json!({
                            "op":"cancel","request":format!("{}-cancel", remote.request),"job":job,
                        }), "accepted").await?;
                        cancellation_sent = true;
                    } else if let Some(prompt) = remote.prompts.front_mut() {
                        if let Some(event) = prompt.respond(server, turn, route, &remote.request, job).await? {
                            save(server, turn, work, &[event])?;
                        }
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
        let events = project_event(remote, &frame["event"], work.phase.label())?;
        save(server, turn, work, &events)?;
    }
}

fn project_event(remote: &mut Remote, event: &Value, label: &str) -> Result<Vec<Event>> {
    let details = &event["details"];
    let message = match event["type"].as_str() {
        Some("state") => event["state"]
            .as_str()
            .map(|state| format!("{label}: {state}")),
        Some("command_started") => Some(format!("{label} started")),
        Some("question") => {
            let prompt = NativePrompt::parse(&event["question"])?;
            let shown = remote.prompts.is_empty().then(|| prompt.event(&remote.request));
            remote.prompts.push_back(prompt);
            return Ok(shown.into_iter().collect());
        }
        Some("question_closed") => {
            let Some(index) = remote.prompts.iter().position(|prompt| Some(prompt.id) == event["question"].as_u64()) else {
                return Ok(Vec::new());
            };
            let closed = remote.prompts.remove(index).expect("known prompt");
            let mut events = Vec::new();
            if index == 0 {
                if !closed.sent {
                    events.push(Event::PromptClosed {
                        prompt_id: closed.card_id(&remote.request),
                    });
                }
                if let Some(reason) = event["reason"].as_str() {
                    events.push(progress(reason.to_owned()));
                }
                events.extend(remote.prompts.front().map(|prompt| prompt.event(&remote.request)));
            }
            return Ok(events);
        }
        Some("native") => match event["method"].as_str() {
            Some("claude/stream") if details["type"] == "text" => {
                if let Some(text) = details["text"].as_str() {
                    remote.output.push_str(text);
                }
                None
            }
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
            Some("item/completed") if remote.test.is_some() => {
                if let Some(outcome) = TestOutcome::from_item(&details["item"]) {
                    remote.test_outcome = Some(outcome);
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
    Ok(message.into_iter().map(progress).collect())
}

fn text_field<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field]
        .as_str()
        .with_context(|| format!("Toryo omitted {field}"))
}

fn save(server: &Server, turn: &Turn, work: &Work, events: &[Event]) -> Result<()> {
    let pending = events.iter().find_map(|event| match event {
        Event::Question { prompt_id, .. } | Event::Approval { prompt_id, .. } => Some(prompt_id.as_str()),
        _ => None,
    });
    server.checkpoint(turn, Some(&serde_json::to_value(work)?), pending, events)
}

fn desk_failed(server: &Server, turn: &Turn, phase: &Phase, message: String) -> Result<()> {
    let mut events = vec![progress(message)];
    if let Some(report) = phase.report() {
        events.push(Event::ReplyDelta { text: report.to_owned() });
    }
    finish(server, turn, "failed", events)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn test_item(status: &str, passed: bool, outcome: &str) -> Value {
        let report = json!({
            "outcome":outcome,"passed":passed,"started":0,"finished":1,
            "log_directory":"tests","stdout":"","stderr":""
        });
        json!({
            "type":"mcpToolCall","server":"toryo","tool":"run_tests","status":status,
            "result":{"content":[{"type":"text","text":report.to_string()}]}
        })
    }

    #[test]
    fn only_known_unchanged_output_skips_configured_test() {
        assert!(!requires_test(true, &json!(false)));
        assert!(requires_test(true, &json!(true)));
        assert!(requires_test(true, &Value::Null));
        assert!(!requires_test(false, &json!(true)));
    }

    #[test]
    fn configured_test_status_comes_from_the_toryo_tool_report() {
        let failed = TestOutcome::from_item(&test_item("failed", false, "Exit(1)"));
        assert_eq!(failed, Some(TestOutcome::Failed("Exit(1)".into())));
        assert!(TestOutcome::failure_reply(failed.as_ref())
            .unwrap()
            .contains("failed (Exit(1))"));

        let passed = TestOutcome::from_item(&test_item("completed", true, "Exit(0)"));
        assert_eq!(passed, Some(TestOutcome::Passed));
        assert!(TestOutcome::failure_reply(passed.as_ref()).is_none());

        let ambiguous = TestOutcome::from_item(&test_item("failed", true, "Exit(0)"));
        assert_eq!(ambiguous, Some(TestOutcome::Unverified));
        assert!(TestOutcome::failure_reply(ambiguous.as_ref()).is_some());

        let mut unrelated = test_item("completed", true, "Exit(0)");
        unrelated["server"] = json!("other");
        assert_eq!(TestOutcome::from_item(&unrelated), None);
        assert!(TestOutcome::failure_reply(None).is_some());
    }
}
