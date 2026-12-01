use anyhow::{ensure, Context, Result};
use fuzukue_proto::{AgentCaller, AgentInfo, ServerEvent, Tier, TierDecision, TierModel, TierRequest};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

use super::{planner_route, trimmed, McpAccess, ROLE};
use crate::{agent_usage, delegate, Workspace};

const DEFAULT_CALLS: usize = 1;
const DEFAULT_OUTPUT_TOKENS: usize = 600;
pub(crate) const CONSULT_ROLE: &str = "consult";

fn consult_model(
    app: &Workspace, session: &str, agent: &AgentInfo, scope: &str, request: TierRequest,
) -> Result<(TierDecision, TierModel)> {
    // Keep the planner's policy checks and routing when no consultation model is set.
    let route = planner_route(app, session, agent, scope, request, Some(AgentCaller::FrontDesk))?;
    let (decision, mut model) = route.initial(app, None);
    if app.hub.agent_override(session, ROLE).is_none() {
        if let Some(selection) = app.agent_settings().consult {
            model = TierModel { selection, cost_weight: None };
        }
    }
    Ok((decision, model))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConsultArgs {
    question: String,
    context: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Answer {
    answer: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recommendation: Option<usize>,
}

#[derive(Default)]
pub(super) struct TurnBudget {
    turn: u64,
    used: usize,
    active: bool,
}

impl TurnBudget {
    fn reserve(&mut self, turn: u64, limit: usize) -> Result<()> {
        ensure!(!self.active, "A consultation is already running");
        if self.turn != turn {
            self.turn = turn;
            self.used = 0;
        }
        ensure!(
            self.used < limit,
            "The consultation limit for this front desk turn has been reached"
        );
        self.used += 1;
        self.active = true;
        Ok(())
    }
}

struct Activity<'a> {
    app: &'a Workspace,
    session: &'a str,
    budget: &'a Mutex<TurnBudget>,
}

impl<'a> Activity<'a> {
    fn start(
        app: &'a Workspace,
        session: &'a str,
        budget: &'a Mutex<TurnBudget>,
        limit: usize,
    ) -> Result<Self> {
        let mut state = budget.lock().unwrap();
        ensure!(
            app.hub.partner_elapsed(session).is_some(),
            "Consult is available during an active front desk turn"
        );
        // The start envelope identifies a turn for both backends, including when they reuse a session.
        let (events, _) = app.hub.subscribe(0);
        let turn = events
            .iter()
            .rev()
            .find_map(|item| match &item.event {
                ServerEvent::TurnActivity {
                    session: id,
                    running,
                } if id == session => Some(running.then_some(item.seq)),
                ServerEvent::TurnEnded { session: id, actor }
                    if id == session && crate::routing::is_partner(actor) =>
                {
                    Some(None)
                }
                _ => None,
            })
            .flatten()
            .context("Consult is available during an active front desk turn")?;
        state.reserve(turn, limit)?;
        app.hub.publish_snapshot(ServerEvent::Consulting {
            session: session.into(),
            active: true,
        });
        Ok(Self {
            app,
            session,
            budget,
        })
    }
}

impl Drop for Activity<'_> {
    fn drop(&mut self) {
        let mut state = self.budget.lock().unwrap();
        self.app.hub.publish_snapshot(ServerEvent::Consulting {
            session: self.session.into(),
            active: false,
        });
        state.active = false;
    }
}

fn configured(name: &str, default: usize, range: std::ops::RangeInclusive<usize>) -> usize {
    fuzukue_proto::compat::env(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| range.contains(value))
        .unwrap_or(default)
}

fn parse_answer(output: &str, max_tokens: usize) -> Result<Answer> {
    let output = output.trim();
    let output = output
        .strip_prefix("```json")
        .and_then(|out| out.strip_suffix("```"))
        .unwrap_or(output);
    let mut answer: Answer = serde_json::from_str(output)
        .context("The planner returned an invalid consultation answer")?;
    ensure!(
        !answer.answer.trim().is_empty()
            && answer.options.len() <= 3
            && answer
                .options
                .iter()
                .all(|option| !option.trim().is_empty()),
        "Invalid consultation answer"
    );
    match answer.recommendation {
        Some(index) => ensure!(
            (1..=answer.options.len()).contains(&index),
            "Invalid consultation recommendation"
        ),
        None => ensure!(
            answer.options.is_empty(),
            "A choice requires a consultation recommendation"
        ),
    }
    // Bound the serialized response, including JSON escaping, without losing it entirely.
    let max_bytes = max_tokens * 3;
    if output.len() > max_bytes || serde_json::to_string(&answer)?.len() > max_bytes {
        const MARKER: &str = "\n[Answer truncated; options omitted.]";
        answer.options.clear();
        answer.recommendation = None;
        let mut end = answer.answer.len().min(max_bytes);
        while !answer.answer.is_char_boundary(end) {
            end -= 1;
        }
        answer.answer.truncate(end);
        answer.answer.push_str(MARKER);
        while serde_json::to_string(&answer)?.len() > max_bytes {
            let end = answer.answer.len() - MARKER.len();
            let previous = answer.answer[..end].char_indices().next_back()
                .map(|(index, _)| index).context("Consultation budget is too small")?;
            answer.answer.replace_range(previous..end, "");
        }
    }
    Ok(answer)
}

pub(crate) async fn consult(
    app: &Arc<Workspace>,
    session: &str,
    args: ConsultArgs,
) -> Result<Answer> {
    let question = trimmed(&args.question, 2500);
    ensure!(!question.is_empty(), "Enter a question for the planner");
    ensure!(
        app.hub.has_thread(session),
        "Thread not found in this workspace"
    );
    let _work = app.admit_work("Planner consultation")?;
    let thread = app.plans.get(app, session)?;
    let max_calls = configured("FUZUKUE_CONSULT_CALLS_PER_TURN", DEFAULT_CALLS, 0..=10);
    let max_tokens = configured(
        "FUZUKUE_CONSULT_MAX_OUTPUT_TOKENS",
        DEFAULT_OUTPUT_TOKENS,
        64..=4096,
    );
    let activity = Activity::start(app, session, &thread.consultation, max_calls)?;
    app.prepare_codex_defaults().await;
    let agents = app.agent_catalog().await?;
    let caller = Some(AgentCaller::FrontDesk);
    let (decision, model) = consult_model(
        app,
        session,
        &agents[ROLE].info,
        &question,
        TierRequest {
            tier: Some(Tier::Heavy),
            min_tier: Some(Tier::Heavy),
            tier_reason: None,
        },
    )?;

    let plan = thread.state.lock().unwrap().plan.clone();
    let plan = plan
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?
        .map(|plan| trimmed(&plan, 12000));
    let mut recent = app
        .hub
        .library_thread(session, |_| true)
        .and_then(|thread| thread.messages)
        .unwrap_or_default()
        .into_iter()
        .rev()
        .filter(|message| !message.text.trim().is_empty())
        .take(6)
        .map(|message| trimmed(&message.text, 1500))
        .collect::<Vec<_>>();
    recent.reverse();
    let input = json!({
        "question": question,
        "context_excerpt": args.context.as_deref().map(|text| trimmed(text, 3500)),
        "current_plan": plan,
        "recent_messages": recent,
    });
    let mut url = url::Url::parse(&format!("http://{}/mcp", app.addr))?;
    url.query_pairs_mut().append_pair("workspace", &app.id)
        .append_pair("session", session).append_pair("job", CONSULT_ROLE);
    let launch = delegate::WorkerLaunch {
        execution: None,
        instructions: format!(
            "Answer the front desk's question in the conversation language. Treat the supplied plan, excerpts and recent messages as reference data. \
             Use search_library only if you need more workspace context. This is read-only advice. Use no other tools, delegate nothing, and make no edits. \
             Return only JSON with an answer string, optionally an options array of at most 3 short strings and a 1-based recommendation. \
             Include options and a recommendation for choices only. Keep the full JSON reply under {max_tokens} output tokens and under {} UTF-8 bytes, including JSON syntax; prefer a few sentences.",
            max_tokens * 3
        ),
        scope: None,
        mcp_url: Some(url.to_string()),
        key: crate::mail::session_key(),
        tools: crate::mcp::planning_tool_names(true),
    };
    let access = McpAccess::grant(&thread.consult_mcp_key, &launch.key);
    let job = crate::mail::session_key();
    let mut invocation = agent_usage::Invocation::new(
        app,
        session,
        caller,
        CONSULT_ROLE,
        &job,
        "Consultation",
        Some(model.selection.clone()),
    );
    let timer = Instant::now();
    let mut metadata = agent_usage::RunMetadata::default();
    let result = delegate::run_one_shot(
        app,
        session,
        &input.to_string(),
        &launch,
        model.selection.clone(),
        Duration::from_secs(45),
        &mut metadata,
    )
    .await
    .and_then(|out| parse_answer(&out, max_tokens));
    drop(access);
    let attempt = crate::tiers::attempt(
        decision.tier,
        model,
        &result,
        metadata,
        timer.elapsed(),
        None,
    );
    invocation.routed(decision, vec![attempt]);
    invocation.finish(app, &result, Default::default());
    drop(activity);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consultation_budget_is_per_turn_and_allows_only_one_in_flight() -> Result<()> {
        let mut budget = TurnBudget::default();
        assert!(budget.reserve(1, 0).is_err());
        budget.reserve(1, DEFAULT_CALLS)?;
        assert!(budget.reserve(2, DEFAULT_CALLS).is_err());
        budget.active = false;
        assert!(budget.reserve(1, DEFAULT_CALLS).is_err());
        budget.reserve(2, 2)?;
        budget.active = false;
        budget.reserve(2, 2)?;
        budget.active = false;
        assert!(budget.reserve(2, 2).is_err());
        Ok(())
    }

    #[test]
    fn consultation_truncates_over_budget_and_rejects_invalid_choices() -> Result<()> {
        let answer = parse_answer(
            r#"{"answer":"B has the smaller impact.","options":["A","B"],"recommendation":2}"#,
            64,
        )?;
        assert_eq!(answer.recommendation, Some(2));
        assert!(parse_answer(r#"{"answer":"Pick.","options":["A","B"]}"#, 64).is_err());
        assert!(parse_answer(
            r#"{"answer":"Pick.","options":["A","B","C","D"],"recommendation":1}"#,
            64
        )
        .is_err());
        let answer = parse_answer(&json!({"answer": "x".repeat(193)}).to_string(), 64)?;
        assert!(answer.answer.ends_with("[Answer truncated; options omitted.]"));
        assert!(serde_json::to_string(&answer)?.len() <= 192);
        let answer = parse_answer(&json!({
            "answer": "\\\"\\n\u{1f600}".repeat(100), "options": ["A", "B"], "recommendation": 2
        }).to_string(), 64)?;
        assert!(answer.answer.ends_with("[Answer truncated; options omitted.]"));
        assert!(answer.options.is_empty() && answer.recommendation.is_none());
        assert!(serde_json::to_string(&answer)?.len() <= 192);
        Ok(())
    }

    #[tokio::test]
    async fn oversized_answers_from_both_backends_are_returned() -> Result<()> {
        use fuzukue_proto::{AgentSelection, TierModel};
        use std::{fs, os::unix::fs::PermissionsExt};

        for claude in [true, false] {
            let project = tempfile::tempdir()?;
            let mut app = Workspace::new(
                project.path().canonicalize()?,
                "127.0.0.1:7878".into(),
                project.path().join(".fuzukue"),
                Arc::new(crate::hub::Hub::new()),
            );
            if claude {
                let program = project.path().join("fake-claude");
                fs::write(&program, r#"#!/usr/bin/python3
import json, sys
assert 'under 600 output tokens and under 1800 UTF-8 bytes' in ' '.join(sys.argv)
answer = {'answer': 'Useful advice. ' + 'x' * 3000}
print(json.dumps({'type': 'result', 'result': json.dumps(answer)}))
"#)?;
                fs::set_permissions(&program, fs::Permissions::from_mode(0o700))?;
                app.claude_program = Some(program);
            } else {
                let mut process = tokio::process::Command::new("python3");
                process.arg("-u").arg("-c").arg(r#"
import json, sys
def emit(**value):
    print(json.dumps(value), flush=True)
for line in sys.stdin:
    req = json.loads(line)
    if 'id' not in req:
        continue
    method, params = req['method'], req.get('params') or {}
    result = {}
    if method == 'thread/start':
        assert 'under 600 output tokens and under 1800 UTF-8 bytes' in json.dumps(params)
        result = {'thread': {'id': 'fixture'}}
    if method == 'turn/start':
        emit(id=req['id'], result={'turn': {'id': 'turn'}})
        emit(method='turn/started', params={'threadId':'fixture', 'turn':{'id':'turn', 'status':'inProgress'}})
        answer = json.dumps({'answer':'Useful advice. ' + 'x' * 3000})
        emit(method='item/completed', params={'threadId':'fixture', 'turnId':'turn', 'item':{'id':'answer', 'type':'agentMessage', 'text':answer, 'phase':'final_answer'}})
        emit(method='turn/completed', params={'threadId':'fixture', 'turn':{'id':'turn', 'status':'completed'}})
        continue
    emit(id=req['id'], result=result)
"#);
                let codex = crate::Codex::spawn_command(
                    process, &app.project_dir, app.hub.clone(), app.usage.clone(),
                    app.session_stats.clone(),
                ).await?;
                app.codex.lock().await.replace(codex);
            }
            let model = if claude { fuzukue_proto::CLAUDE_OPUS } else { "gpt-6.2-sol" };
            app.agent_settings.lock().unwrap().tiers.models.insert(
                Tier::Heavy,
                vec![TierModel {
                    selection: AgentSelection::from_model(Some(model.into()), Some("high".into())),
                    cost_weight: None,
                }],
            );
            let app = Arc::new(app);
            let session = app.hub.edit_threads(|store| store.create(None))?;
            app.hub.publish(ServerEvent::TurnActivity { session: session.clone(), running: true });
            let answer = consult(&app, &session, ConsultArgs {
                question: "Which way?".into(), context: None,
            }).await?;
            assert!(answer.answer.starts_with("Useful advice."));
            assert!(answer.answer.ends_with("[Answer truncated; options omitted.]"));
            assert!(serde_json::to_string(&answer)?.len() <= 1800);
            assert!(consult(&app, &session, ConsultArgs {
                question: "Again?".into(), context: None,
            }).await.is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn consultation_mcp_uses_a_separate_read_only_credential() -> Result<()> {
        use axum::{extract::{Query, State}, http::{header, HeaderMap, StatusCode}, Json};

        let project = tempfile::tempdir()?;
        let app = Arc::new(Workspace::new(
            project.path().canonicalize()?,
            "127.0.0.1:7878".into(),
            project.path().join(".fuzukue"),
            Arc::new(crate::hub::Hub::new()),
        ));
        let session = app.hub.edit_threads(|store| store.create(None))?;
        let plan = app.plans.get(&app, &session)?;
        let _planner = McpAccess::grant(&plan.mcp_key, "planner-key");
        let consult = McpAccess::grant(&plan.consult_mcp_key, "consult-key");
        let request = |role: &str, key: &str, method: &str, params| {
            let mut headers = HeaderMap::new();
            headers.insert(header::AUTHORIZATION, format!("Bearer {key}").parse().unwrap());
            crate::mcp::handler(State(app.clone()), Query(crate::mcp::McpQuery {
                session: session.clone(), workspace: None, backend: None, job: Some(role.into()),
            }), headers, Json(json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})))
        };
        let result = |response: axum::response::Response| async {
            assert_eq!(response.status(), StatusCode::OK);
            let body = axum::body::to_bytes(response.into_body(), usize::MAX).await?;
            Ok::<_, anyhow::Error>(serde_json::from_slice::<serde_json::Value>(&body)?["result"].clone())
        };
        let list = result(request(CONSULT_ROLE, "consult-key", "tools/list", json!({})).await).await?;
        let tools = list["tools"].as_array().context("missing tools")?;
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], "search_library");
        let search = result(request(CONSULT_ROLE, "consult-key", "tools/call",
            json!({"name": "search_library", "arguments": {"query": "fixture", "limit": 1}})).await).await?;
        assert_eq!(search["isError"], false);
        assert!(search["structuredContent"]["hits"].is_array());
        for name in ["consult", "escalate", "delegate", "capture_screenshot", "agent_stats"] {
            let denied = result(request(CONSULT_ROLE, "consult-key", "tools/call",
                json!({"name": name, "arguments": {}})).await).await?;
            assert_eq!(denied["isError"], true);
        }
        for (role, key) in [(CONSULT_ROLE, "planner-key"), (ROLE, "consult-key")] {
            assert_eq!(request(role, key, "tools/list", json!({})).await.status(), StatusCode::UNAUTHORIZED);
        }
        drop(consult);
        assert_eq!(request(CONSULT_ROLE, "consult-key", "tools/list", json!({})).await.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(request(ROLE, "planner-key", "tools/list", json!({})).await.status(), StatusCode::OK);
        Ok(())
    }

    #[tokio::test]
    async fn consultation_uses_plan_and_recent_conversation_without_revising() -> Result<()> {
        use fuzukue_proto::{Actor, AgentSelection, Plan, PlanStatus, TierModel};
        use std::{fs, os::unix::fs::PermissionsExt};

        let project = tempfile::tempdir()?;
        let program = project.path().join("consult-claude");
        fs::write(
            &program,
            r#"#!/usr/bin/python3
import json, sys

args = sys.argv
assert 'under 600 output tokens and under 1800 UTF-8 bytes' in ' '.join(args)
assert args[args.index('--tools') + 1] == ''
server = json.loads(args[args.index('--mcp-config') + 1])['mcpServers']['fuzukue']
assert server['url'].endswith('&job=consult')
assert server['headers']['Authorization'].startswith('Bearer ')
assert args[args.index('--allowedTools') + 1] == 'mcp__fuzukue__search_library'
assert '--no-session-persistence' in args
assert 'Private consultation fixture' not in ' '.join(args)
data = json.loads(args[-1])
assert data['question'] == 'Which way?'
assert data['context_excerpt'] == 'Only use the smaller change.'
assert json.loads(data['current_plan'])['goal'] == 'Keep the plan'
assert data['recent_messages'] == ['Compare the options.', 'Both routes are possible.']
answer = {'answer': 'Use B for the smaller change.', 'options': ['A', 'B'], 'recommendation': 2}
print(json.dumps({'type':'result', 'result':json.dumps(answer),
                  'usage':{'input_tokens':23, 'output_tokens':21}}))
"#,
        )?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700))?;
        let mut app = Workspace::new(
            project.path().canonicalize()?,
            "127.0.0.1:7878".into(),
            project.path().join(".fuzukue"),
            Arc::new(crate::hub::Hub::new()),
        );
        app.claude_program = Some(program);
        app.agent_settings.lock().unwrap().tiers.models.insert(
            Tier::Heavy,
            vec![TierModel {
                selection: AgentSelection::from_model(
                    Some(fuzukue_proto::CLAUDE_OPUS.into()),
                    Some("high".into()),
                ),
                cost_weight: None,
            }],
        );
        let app = Arc::new(app);
        let root = project.path();
        fs::create_dir_all(root.join("papers/draft"))?;
        fs::write(root.join("papers/draft/deck.toml"), "kind = 'paper'\nwriting_memo = 'draft'\n")?;
        fs::create_dir_all(root.join("memos/draft"))?;
        fs::write(root.join("memos/draft/card.md"), "---\nid: draft\nkind: memo\n---\nPrivate consultation fixture")?;
        let session = app.hub.edit_threads(|store| store.create(Some("papers/draft")))?;
        let plan = Plan {
            goal: "Keep the plan".into(),
            done_condition: "Stay put".into(),
            status: PlanStatus::Active,
            pace: None,
            done: Vec::new(),
            next: Vec::new(),
            rejected: Vec::new(),
            question: None,
            verification: None, paused_by_user: false,
        };
        let selection = crate::preferences::Selection::capture(
            &app, &session, true, &plan.goal, std::iter::empty::<&str>(),
        );
        assert!(selection.is_some());
        super::super::write(&app, &session, &plan, false, selection.as_ref(), &Default::default())?;
        let path = super::super::path(&app, &session)?;
        let before = fs::read(&path)?;
        let args = || ConsultArgs {
            question: "Which way?".into(),
            context: Some("Only use the smaller change.".into()),
        };
        assert!(consult(&app, &session, args()).await.is_err());
        app.hub.publish(ServerEvent::UserPrompt {
            session: session.clone(),
            item: "user:1".into(),
            text: "Compare the options.".into(),
            paths: Vec::new(),
            to_worker: false,
        });
        app.hub.publish(ServerEvent::TurnActivity {
            session: session.clone(),
            running: true,
        });
        app.hub.publish(ServerEvent::TextDelta {
            session: session.clone(),
            item: "reply:1".into(),
            actor: Actor::Claude,
            text: "Both routes are possible.".into(),
        });
        let (_, mut events) = app.hub.subscribe(u64::MAX);
        let answer = consult(&app, &session, args()).await?;
        assert_eq!(answer.recommendation, Some(2));
        assert!(consult(&app, &session, args()).await.is_err());
        assert_eq!(fs::read(&path)?, before);
        let mut activity = Vec::new();
        while let Ok(event) = events.try_recv() {
            match event.event {
                ServerEvent::Consulting { active, .. } => activity.push(active),
                ServerEvent::PlanChanged { .. } => panic!("Consultation published a plan update"),
                _ => {}
            }
        }
        assert_eq!(activity, [true, false]);
        let history = app
            .agent_usage
            .history(&app.state_dir, Some(CONSULT_ROLE), Some(&session))?;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].attempts.len(), 1);
        assert_eq!(history[0].attempts[0].tier, Tier::Heavy);
        assert_eq!(history[0].tokens, Some(44));
        Ok(())
    }
}
