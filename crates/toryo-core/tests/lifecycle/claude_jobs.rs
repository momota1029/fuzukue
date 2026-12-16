use super::{git, job_dir, open, owner, register, repo, Controlled, WAIT};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{mpsc, Arc};
use toryo_core::client::Endpoint;
use toryo_core::local::{AgentCall, LocalServer, Response};
use toryo_core::*;

fn fixture(root: &Path, script: &str) -> ClaudeAdapter {
    let executable = root.join("claude-fixture");
    fs::write(&executable, script).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    ClaudeAdapter::new(executable)
}

fn setup(root: &Path, claude: ClaudeAdapter) -> (ToryoCore, AgentRequest) {
    let (sender, _receiver) = mpsc::channel();
    setup_with_runner(root, claude, Arc::new(Controlled(sender)))
}

fn setup_with_runner(
    root: &Path,
    claude: ClaudeAdapter,
    runner: Arc<dyn Runner>,
) -> (ToryoCore, AgentRequest) {
    let workspace = root.join("workspace");
    repo(&workspace);
    let core = ToryoCore::with_agent_adapters(
        root.join("management"),
        Arc::new(CopyBackend),
        runner,
        Retention::default(),
        CodexAdapter::new(root.join("no-codex")),
        claude,
    )
    .unwrap();
    let workspace = register(&core, &workspace, "register", 1);
    open(&core, &workspace, "open");
    let snapshot = core.observe_workspace(&owner(), &workspace).unwrap().id;
    let input = AgentRequest {
        workspace,
        snapshot,
        adapter: AgentAdapter::Claude,
        model: "fixture-haiku".into(),
        instruction: "test dispatch".into(),
        commit_message: None,
        todo_title: None,
        attachments: Vec::new(),
        developer_instructions: None,
        effort: None,
        mcp_tools: None,
        mcp_auto_approve: Vec::new(),
        plan: false,
        codex_approval: None,
        claude_prompts: false,
        claude_manual: false,
        fast: false,
        permissions: AgentPermissions {
            mode: Mode::Writable,
            allow_network: false,
        },
    };
    (core, input)
}

#[tokio::test]
async fn claude_named_submission_dispatches_without_codex() {
    let root = tempfile::tempdir().unwrap();
    let adapter = fixture(
        root.path(),
        r#"#!/bin/sh
case "$*" in *"--model fixture-haiku"*"--permission-mode acceptEdits"*"--permission-prompts none"*"--restricted"*) ;; *) exit 42 ;; esac
IFS= read -r prompt
case "$prompt" in *"test dispatch"*) ;; *) exit 43 ;; esac
printf '%s\n' '{"type":"system","subtype":"init","session_id":"eeb6b97c-dd30-46be-8ac4-cd22f4075768","model":"fixture-haiku","mcp_servers":[{"name":"toryo","status":"connected"}],"tools":["mcp__toryo__report_milestone","mcp__toryo__report_outcome"]}' '{"type":"result","subtype":"success","is_error":false}'
"#,
    );
    let (core, input) = setup(root.path(), adapter);
    let model = AgentModel {
        runtime: AgentRuntime::ClaudeCode,
        provider: ModelProvider::Anthropic,
        model: input.model.clone(),
    };
    core.configure_agent_models(AgentModels {
        models: [("review".into(), model.clone())].into(),
    })
    .unwrap();
    let job = core
        .submit_named_agent(
            &owner(),
            &"dispatch".into(),
            input,
            "review",
            SkillSnapshot::default(),
            None,
        )
        .unwrap()
        .accepted;
    let session = CommandSession::new(core.clone(), owner());
    let result = tokio::time::timeout(WAIT, session.agent_result(job.id.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(core.agent_model(&owner(), &job.id).unwrap(), model);
    assert_eq!(result.job.end, JobEnd::Exit(0), "{result:?}");
    assert_eq!(result.job.worker_reports.outcome.unwrap().outcome, WorkerOutcomeKind::Unreported);
}

#[tokio::test]
async fn claude_uses_native_question_and_permission_replies() {
    let root = tempfile::tempdir().unwrap();
    let adapter = fixture(root.path(), r#"#!/usr/bin/env python3
import json, sys

def send(**frame):
    print(json.dumps(frame), flush=True)

def request(id, tool, data):
    send(type="control_request", request_id=id,
         request={"subtype":"can_use_tool","tool_name":tool,"input":data})
    frame = json.loads(sys.stdin.readline())
    assert frame["type"] == "control_response"
    assert frame["response"]["request_id"] == id
    return frame["response"]["response"]

assert sys.argv[sys.argv.index("--permission-prompt-tool")+1] == "stdio"
assert "--permission-prompts" not in sys.argv
assert sys.argv[sys.argv.index("--permission-mode")+1] == "manual"
sys.stdin.readline()
send(type="system", subtype="init", session_id="eeb6b97c-dd30-46be-8ac4-cd22f4075768",
     model="fixture-haiku", permissionMode="manual", mcp_servers=[dict(name='toryo', status='connected')],
         tools=['mcp__toryo__report_milestone', 'mcp__toryo__report_outcome'])
answer = request("q", "AskUserQuestion", {"questions":[{"question":"Which color?"}]})
assert answer["updatedInput"]["answers"] == {"Which color?":"green"}
edit = {"file_path": "fixture.txt", "content": "approved"}
assert request("a", "Write", edit) == {"behavior":"allow", "updatedInput":edit}
assert request("d", "Write", {"file_path":"declined.txt","content":"rejected"})["behavior"] == "deny"
send(type="result", subtype="success", is_error=False, result="Native replies received")
"#);
    let (core, mut input) = setup(root.path(), adapter);
    input.claude_prompts = true;
    input.claude_manual = true;
    let session = CommandSession::new(core.clone(), owner());
    let job = session.submit_agent("interactive".into(), input).await.unwrap().accepted.id;
    let mut events = session.agent_events(job.clone(), None);
    for decision in [None, Some(true), Some(false)] {
        let question = loop {
            let progress = tokio::time::timeout(WAIT, events.next()).await.unwrap().unwrap().unwrap();
            if let AgentEvent::Question { question } = progress.event {
                break question;
            }
        };
        let input = if let Some(approve) = decision {
            assert_eq!(question.method, "claude/requestApproval");
            AgentInput::Approval { question: question.id, approve }
        } else {
            assert_eq!(question.method, "claude/requestUserInput");
            AgentInput::Answer {
                question: question.id,
                answers: [("Which color?".to_owned(), vec!["green".to_owned()])].into(),
            }
        };
        let request = RequestId(format!("answer-{}", question.id.0));
        session.send_agent_input(request, job.clone(), input).await.unwrap();
    }
    let result = tokio::time::timeout(WAIT, session.agent_result(job)).await.unwrap().unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(0), "{result:?}");
    core.shutdown().unwrap();
}

async fn next_common(events: &mut AgentSubscription) -> CommonAgentEvent {
    let progress = tokio::time::timeout(WAIT, events.next())
        .await
        .unwrap()
        .unwrap()
        .expect("next Claude event");
    CommonAgentEvent::from_agent(progress.event)
}

#[tokio::test]
async fn claude_streams_and_resumes_queued_input_at_the_next_turn() {
    let root = tempfile::tempdir().unwrap();
    let gate = root.path().join("first-turn-gate");
    assert!(std::process::Command::new("mkfifo")
        .arg(&gate)
        .status()
        .unwrap()
        .success());
    let adapter = fixture(
        root.path(),
        r#"#!/bin/sh
set -eu
session=eeb6b97c-dd30-46be-8ac4-cd22f4075768
case "$*" in *--continue*) exit 41 ;; esac
IFS= read -r prompt
printf '%s\n' '{"type":"system","subtype":"init","session_id":"eeb6b97c-dd30-46be-8ac4-cd22f4075768","model":"fixture-haiku","mcp_servers":[{"name":"toryo","status":"connected"}],"tools":["mcp__toryo__report_milestone","mcp__toryo__report_outcome"]}'
case "$prompt" in
    *"test dispatch"*)
        case "$*" in *--resume*) exit 42 ;; esac
        printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"first"}}}'
        IFS= read -r gate < "$(dirname "$0")/first-turn-gate"
        printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"first"},{"type":"tool_use","id":"tool1","name":"Read"}]}}'
        printf '%s\n' '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool1"}]}}'
        printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":5,"output_tokens":2},"total_cost_usd":0.001}'
        ;;
    *"second instruction"*)
        case "$*" in *"--resume $session"*"--permission-mode plan"*"--permission-prompts none"*"--restricted"*) ;; *) exit 43 ;; esac
        printf '%s\n' '{"type":"user","isReplay":true}'
        printf '%s\n' '{"type":"result","subtype":"error_during_execution","is_error":true}'
        ;;
    *) exit 44 ;;
esac
"#,
    );
    let (core, input) = setup(root.path(), adapter);
    let session = CommandSession::new(core.clone(), owner());
    let job = session
        .submit_agent("submit".into(), input)
        .await
        .unwrap()
        .accepted
        .id;
    let mut events = session.agent_events(job.clone(), None);
    while !matches!(next_common(&mut events).await,
        CommonAgentEvent::TextDelta { text, .. } if text == "first")
    {}
    let input = session
        .send_agent_input(
            "follow-up".into(),
            job.clone(),
            AgentInput::Instruction {
                text: "second instruction".into(),
            },
        )
        .await
        .unwrap()
        .accepted
        .input;
    let status = session.agent_status(job.clone()).await.unwrap();
    assert_eq!(status.inputs[&input], InputDelivery::Accepted);
    assert_ne!(status.running_command, Some(input));
    let grant = session
        .set_agent_permissions(
            "read-only".into(),
            job.clone(),
            AgentPermissions {
                mode: Mode::ReadOnly,
                allow_network: false,
            },
        )
        .await
        .unwrap()
        .accepted;
    assert_eq!(
        session
            .agent_status(job.clone())
            .await
            .unwrap()
            .running_permissions,
        status.running_permissions
    );
    fs::write(&gate, b"go\n").unwrap();
    let result = tokio::time::timeout(WAIT, session.agent_result(job.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(1));
    assert_eq!(result.commands.len(), 2);
    assert_eq!(
        result.commands[0].effective.model.as_deref(),
        Some("fixture-haiku")
    );
    assert_eq!(result.commands[0].end, JobEnd::Exit(0));
    assert_eq!(
        result.commands[0].permissions.permissions.mode,
        Mode::Writable
    );
    assert_eq!(result.commands[1].permissions, grant);
    assert_eq!(result.commands[1].command, input);
    assert_eq!(
        result.commands[1].reason.as_deref(),
        Some("Claude turn failed (error_during_execution)")
    );
    let mut usage = false;
    let mut tool_calls = 0;
    while let Some(progress) = tokio::time::timeout(WAIT, events.next())
        .await
        .unwrap()
        .unwrap()
    {
        match CommonAgentEvent::from_agent(progress.event) {
            CommonAgentEvent::Usage {
                input_tokens: Some(5),
                output_tokens: Some(2),
                total_cost_usd: Some(_),
                ..
            } => usage = true,
            CommonAgentEvent::ToolStarted { .. } | CommonAgentEvent::ToolCompleted { .. } => {
                tool_calls += 1
            }
            CommonAgentEvent::TextDelta { text, .. } => panic!("duplicate text: {text}"),
            _ => {}
        }
    }
    assert!(usage);
    assert_eq!(tool_calls, 2);
    assert_eq!(
        session.agent_status(job).await.unwrap().inputs[&input],
        InputDelivery::Delivered
    );
}

#[tokio::test]
async fn claude_cancel_interrupts_the_process_and_closes_queued_input() {
    let root = tempfile::tempdir().unwrap();
    let adapter = fixture(
        root.path(),
        r#"#!/usr/bin/env python3
import json
import signal
import sys

def send(**fields):
    print(json.dumps(fields), flush=True)

def stop(*_):
    send(type='result', subtype='error_during_execution', is_error=True)
    sys.exit(0)

signal.signal(signal.SIGINT, stop)
sys.stdin.readline()
send(type='system', subtype='init', session_id='eeb6b97c-dd30-46be-8ac4-cd22f4075768',
     mcp_servers=[dict(name='toryo', status='connected')],
         tools=['mcp__toryo__report_milestone', 'mcp__toryo__report_outcome'])
send(type='assistant', message={'content':[{'type':'text','text':'ready'}]})
signal.pause()
"#,
    );
    let (core, input) = setup(root.path(), adapter);
    let session = CommandSession::new(core, owner());
    let job = session
        .submit_agent("submit".into(), input)
        .await
        .unwrap()
        .accepted
        .id;
    let mut events = session.agent_events(job.clone(), None);
    while !matches!(
        next_common(&mut events).await,
        CommonAgentEvent::TextDelta { .. }
    ) {}
    let input = session
        .send_agent_input(
            "follow-up".into(),
            job.clone(),
            AgentInput::Instruction {
                text: "queued at cancel".into(),
            },
        )
        .await
        .unwrap()
        .accepted
        .input;
    session.cancel("cancel".into(), job.clone()).await.unwrap();
    let result = tokio::time::timeout(WAIT, session.agent_result(job.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.job.end, JobEnd::Cancelled);
    assert_eq!(result.job.worker_reports.outcome.unwrap().outcome, WorkerOutcomeKind::Cancelled);
    assert_eq!(result.commands.len(), 1);
    assert_eq!(result.commands[0].end, JobEnd::Cancelled);
    assert!(matches!(
        session.agent_status(job).await.unwrap().inputs[&input],
        InputDelivery::Undelivered { .. }
    ));
}

async fn local_develop(
    core: &ToryoCore,
    input: AgentRequest,
    test: TestSpec,
    skills: SkillSnapshot,
) -> JobId {
    let mut server = LocalServer::bind(core.clone(), owner()).unwrap();
    let endpoint = Endpoint::Unix(server.socket_path().to_owned());
    let key = server.enable_agent_access().unwrap().to_owned();
    let server = tokio::spawn(server.serve());
    let response = endpoint
        .agent_call(
            &key,
            AgentCall::Develop {
                request: "develop".into(),
                input,
                test,
                skills,
            },
        )
        .await
        .unwrap();
    server.abort();
    let Response::Accepted(receipt) = response else {
        panic!("missing develop receipt")
    };
    receipt.accepted.id
}

#[tokio::test]
async fn claude_develop_uses_the_job_mcp_and_pinned_skills() {
    let root = tempfile::tempdir().unwrap();
    let adapter = fixture(
        root.path(),
        r#"#!/usr/bin/env python3
import json
import os
from pathlib import Path
import sys
import urllib.request

args = sys.argv[1:]
assert '--strict-mcp-config' in args
names = ['report_milestone', 'report_outcome', 'run_tests']
qualified = ['mcp__toryo__' + name for name in names]
assert args[args.index('--allowedTools') + 1].split(',') == qualified
config = json.loads(args[args.index('--mcp-config') + 1])
assert list(config['mcpServers']) == ['toryo']
assert config['mcpServers']['toryo']['url'] == r'${TORYO_CLAUDE_MCP_URL}'
assert config['mcpServers']['toryo']['headers']['Authorization'] == r'${TORYO_CLAUDE_MCP_AUTH}'
instructions = Path(args[args.index('--append-system-prompt-file') + 1]).read_text()
assert 'Treat this as a synthetic job.' in instructions
assert 'mcp__toryo__run_tests' in instructions
assert 'Call report_outcome exactly once' in instructions
content = json.loads(sys.stdin.readline())['message']['content']
assert content[0]['text'].endswith('Pinned synthetic skill.')
assert content[1] == {'type': 'text', 'text': 'test dispatch'}

def invoke(method, params=None):
    data = json.dumps(dict(jsonrpc='2.0', id=1, method=method, params=params)).encode()
    req = urllib.request.Request(os.environ['TORYO_CLAUDE_MCP_URL'], data=data, headers={
        'Content-Type': 'application/json',
        'Authorization': os.environ['TORYO_CLAUDE_MCP_AUTH'],
    })
    with urllib.request.urlopen(req, timeout=8) as resp:
        return json.load(resp)['result']

assert invoke('initialize', {'protocolVersion': '2025-03-26'})['serverInfo']['name'] == 'toryo'
assert [tool['name'] for tool in invoke('tools/list')['tools']] == names
def call(name, arguments):
    reply = invoke('tools/call', {'name': name, 'arguments': arguments})
    return reply['isError'], json.loads(reply['content'][0]['text'])

milestone = dict(request_id='m1', message='Testing changes', step=0, total=1)
assert call('report_milestone', {**milestone, 'step': 2})[1]['code'] == 'invalid_arguments'
assert call('report_milestone', milestone) == (False, {'accepted': True})
assert call('report_milestone', milestone) == (False, {'accepted': True})
assert call('report_milestone', {**milestone, 'message': 'different'})[1]['code'] == 'idempotency_conflict'
print(json.dumps(dict(type='system', subtype='init',
    session_id='eeb6b97c-dd30-46be-8ac4-cd22f4075768', permissionMode='acceptEdits',
    mcp_servers=[dict(name='toryo', status='connected')], tools=qualified)), flush=True)
Path('source.txt').write_text('edited by Claude')
report = invoke('tools/call', {'name': 'run_tests', 'arguments': {}})
assert not report['isError']
assert json.loads(report['content'][0]['text'])['passed']
outcome = dict(request_id='o1', outcome='succeeded', summary='Changes tested', evidence=[dict(kind='test', id='owner-test')])
assert call('report_outcome', {**outcome, 'outcome': 'unknown'})[1]['code'] == 'invalid_arguments'
assert call('report_outcome', {**outcome, 'outcome': 'failed'})[1]['code'] == 'invalid_arguments'
assert call('report_outcome', outcome) == (False, {'accepted': True})
assert call('report_outcome', outcome) == (False, {'accepted': True})
assert call('report_outcome', {**outcome, 'summary': 'different'})[1]['code'] == 'idempotency_conflict'
assert call('report_outcome', {**outcome, 'request_id': 'o2', 'summary': 'different'})[1]['code'] == 'outcome_already_reported'
assert call('report_outcome', {**outcome, 'request_id': 'o2'}) == (False, {'accepted': True})
assert call('report_milestone', {**milestone, 'request_id': 'o2'})[1]['code'] == 'idempotency_conflict'
print(json.dumps(dict(type='result', subtype='success', is_error=False)), flush=True)
"#,
    );
    let (send, receive) = mpsc::channel();
    let (core, mut input) = setup_with_runner(root.path(), adapter, Arc::new(Controlled(send)));
    input.developer_instructions = Some("Treat this as a synthetic job.".into());
    let content = "Pinned synthetic skill.";
    let skills = SkillSnapshot::new(vec![PinnedSkill {
        extension_id: "fixture".into(),
        distribution_version: "1".into(),
        distribution_digest: "fixture-distribution".into(),
        element_id: "test".into(),
        content: content.into(),
        content_sha256: PinnedSkill::hash_content(content),
    }])
    .unwrap();
    let workspace = input.workspace.clone();
    let test = TestSpec {
        argv: vec!["owner-test".into()],
        timeout: 5_000,
    };
    let job = local_develop(&core, input, test.clone(), skills).await;
    let build = receive
        .recv_timeout(WAIT)
        .expect("run_tests reached the shared runner");
    assert_eq!(build.job, job);
    assert_eq!(build.input, "edited by Claude");
    let mut local = LocalServer::bind(core.clone(), owner()).unwrap();
    let endpoint = Endpoint::Unix(local.socket_path().to_owned());
    let key = local.enable_agent_access().unwrap().to_owned();
    let local = tokio::spawn(local.serve());
    let Response::AgentStatus(status) = endpoint
        .agent_call(&key, AgentCall::Status { job: job.clone() })
        .await
        .unwrap() else { panic!("expected agent status") };
    assert_eq!(status.worker_reports.milestones.len(), 1);
    assert_eq!(status.worker_reports.milestones[0].request_id, RequestId::from("m1"));
    assert!(status.worker_reports.outcome.is_none());
    build.finish.send(RunOutcome::Exit(0)).unwrap();
    let session = CommandSession::new(core.clone(), owner());
    let result = tokio::time::timeout(WAIT, session.agent_result(job.clone()))
        .await
        .unwrap()
        .unwrap();
    let Response::AgentResult(local_result) = endpoint
        .agent_call(&key, AgentCall::Result { job: job.clone() })
        .await
        .unwrap() else { panic!("expected agent result") };
    assert_eq!(local_result, result);
    local.abort();
    let _ = local.await;
    assert_eq!(result.job.end, JobEnd::Exit(0), "{result:?}");
    assert!(result.configured_test.as_ref().is_some_and(|report| report.passed));
    let reports = result.job.worker_reports;
    assert_eq!(reports.milestones, status.worker_reports.milestones);
    let outcome = reports.outcome.as_ref().unwrap();
    assert_eq!(outcome.outcome, WorkerOutcomeKind::Succeeded);
    assert_eq!(outcome.evidence[0].id, "owner-test");
    let published = core.agent_git_result(&owner(), &job).unwrap();
    git(&root.path().join("workspace"), &["branch", "trial"]);
    let item = core.enqueue(&owner(), &job, "trial".into(), test).unwrap();
    assert_eq!(item.candidate, published.commit);
    assert_eq!(item.status, QueueStatus::Pending);
    let integration_core = core.clone();
    let integration =
        tokio::task::spawn_blocking(move || integration_core.integrate_next(&owner(), &workspace, "trial"));
    let build = receive.recv_timeout(WAIT).expect("queue reran the tests");
    assert_eq!(build.input, "edited by Claude");
    build.finish.send(RunOutcome::Exit(0)).unwrap();
    let item = integration.await.unwrap().unwrap().unwrap();
    assert_eq!(item.status, QueueStatus::Promoted);
    assert!(item.attempts[0].test.as_ref().unwrap().passed);
    drop(session);
    core.shutdown().unwrap();
    drop(core);
    let management = root.path().join("management");
    super::wait_for_core_release(&management).await;
    let reopened = ToryoCore::open(&management).unwrap();
    assert_eq!(reopened.get_job_result(&owner(), &job).unwrap().worker_reports, reports);
    reopened.shutdown().unwrap();
    drop(reopened);

    // The registered clone retains both the publication and the integration
    // commit after the job's managed copy and build artifacts are removed.
    fs::remove_dir_all(management).unwrap();
    let repo = root.path().join("workspace");
    git(&repo, &["merge-base", "--is-ancestor", &published.commit.0, "trial"]);
    git(&repo, &["cat-file", "-e", &published.reference]);
}

#[tokio::test]
async fn claude_scoped_mcp_rejects_an_ungranted_catalog() {
    let root = tempfile::tempdir().unwrap();
    let adapter = fixture(
        root.path(),
        r#"#!/bin/sh
set -eu
case "$*" in
  *"synthetic-connection-secret"*) exit 41 ;;
  *"--allowedTools mcp__toryo__read_one"*) ;;
  *) exit 42 ;;
esac
test "$TORYO_CLAUDE_MCP_AUTH" = "Bearer synthetic-connection-secret"
IFS= read -r prompt
printf '%s\n' '{"type":"system","subtype":"init","session_id":"eeb6b97c-dd30-46be-8ac4-cd22f4075768","mcp_servers":[{"name":"toryo","status":"connected"},{"name":"toryo_reports","status":"connected"}],"tools":["mcp__toryo__read_one","mcp__toryo_reports__report_milestone","mcp__toryo_reports__report_outcome","mcp__toryo__unexpected"]}'
"#,
    );
    let (core, mut input) = setup(root.path(), adapter);
    input.mcp_tools = Some(vec!["read_one".into()]);
    input.mcp_auto_approve = vec!["read_one".into()];
    let job = core
        .submit_agent_scoped(
            &owner(),
            &"scoped".into(),
            input,
            Some(AgentMcpConnection {
                url: "http://127.0.0.1:1234/mcp".into(),
                bearer: "synthetic-connection-secret".into(),
            }),
        )
        .unwrap()
        .accepted
        .id;
    let session = CommandSession::new(core, owner());
    let result = tokio::time::timeout(WAIT, session.agent_result(job))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.job.end, JobEnd::StartFailed, "{result:?}");
    assert_eq!(
        result.commands[0].reason.as_deref(),
        Some("Claude MCP tools did not match the job's grants")
    );
    let state = fs::read_to_string(root.path().join("management/state.json")).unwrap();
    assert!(!state.contains("synthetic-connection-secret"));
}

#[tokio::test]
async fn claude_recovers_saved_sessions_and_falls_back_only_when_they_are_missing() {
    for missing in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let adapter = fixture(
            root.path(),
            r#"#!/usr/bin/env python3
import json
from pathlib import Path
import re
import signal
import sys

args = sys.argv[1:]
original = 'eeb6b97c-dd30-46be-8ac4-cd22f4075768'
fresh = '1c7fb381-1f5a-4abd-a8df-38399d366071'
fixture = Path(sys.argv[0]).parent
prompt = json.loads(sys.stdin.readline())['message']['content']

def send(**fields):
    print(json.dumps(fields), flush=True)

def stop(*_):
    send(type='result', subtype='error_during_execution', is_error=True)
    sys.exit(0)

if prompt == 'test dispatch':
    assert '--resume' not in args
    signal.signal(signal.SIGINT, stop)
    Path('source.txt').write_text('interrupted edit')
    send(type='system', subtype='init', session_id=original,
         mcp_servers=[dict(name='toryo', status='connected')],
         tools=['mcp__toryo__report_milestone', 'mcp__toryo__report_outcome'])
    send(type='assistant', message={'content':[{'type':'text','text':'ready'}]})
    signal.pause()
else:
    assert prompt == 'new task after close'
    instructions = Path(args[args.index('--append-system-prompt-file') + 1]).read_text()
    path = re.search(r'Retained changed copy from agent-\d+ at (.+)', instructions)[1]
    assert Path(path, 'source.txt').read_text() == 'interrupted edit'
    assert args[args.index('--permission-mode') + 1] == 'plan'
    if '--resume' in args:
        assert args[args.index('--resume') + 1] == original
        if (fixture / 'missing-transcript').exists():
            (fixture / 'resume-attempted').touch()
            send(type='result', subtype='error_during_execution', is_error=True,
                session_id=original, num_turns=0, startup_failure_reason='resume_target_not_found')
            sys.exit(1)
        session = original
    else:
        assert (fixture / 'resume-attempted').exists()
        session = fresh
    send(type='system', subtype='init', session_id=session,
         mcp_servers=[dict(name='toryo', status='connected')],
         tools=['mcp__toryo__report_milestone', 'mcp__toryo__report_outcome'])
    send(type='result', subtype='success', is_error=False)
"#,
        );
        let (core, mut input) = setup(root.path(), adapter.clone());
        let session = CommandSession::new(core.clone(), owner());
        let previous = session
            .submit_agent("previous".into(), input.clone())
            .await
            .unwrap()
            .accepted
            .id;
        let mut events = session.agent_events(previous.clone(), None);
        while !matches!(
            next_common(&mut events).await,
            CommonAgentEvent::TextDelta { .. }
        ) {}
        core.shutdown().unwrap();
        assert_eq!(
            session
                .agent_result(previous.clone())
                .await
                .unwrap()
                .job
                .end,
            JobEnd::Interrupted
        );
        drop(events);
        drop(session);
        drop(core);
        if missing {
            fs::write(root.path().join("missing-transcript"), "").unwrap();
        }
        let (sender, _receiver) = mpsc::channel();
        let management = root.path().join("management");
        super::wait_for_core_release(&management).await;
        let core = ToryoCore::with_agent_adapters(
            &management,
            Arc::new(CopyBackend),
            Arc::new(Controlled(sender)),
            Retention::default(),
            CodexAdapter::new(root.path().join("no-codex")),
            adapter,
        )
        .unwrap();
        open(&core, &input.workspace, "reopen");
        input.snapshot = core
            .observe_workspace(&owner(), &input.workspace)
            .unwrap()
            .id;
        input.instruction = "new task after close".into();
        input.permissions.mode = Mode::ReadOnly;
        let session = CommandSession::new(core.clone(), owner());
        let job = session
            .submit_agent("recovery".into(), input)
            .await
            .unwrap()
            .accepted
            .id;
        let result = tokio::time::timeout(WAIT, session.agent_result(job.clone()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.job.end, JobEnd::Exit(0), "{result:?}");
        assert_eq!(result.commands.len(), 1);
        let mut events = session.agent_events(job.clone(), None);
        let mut recovery = Vec::new();
        while let Some(event) = tokio::time::timeout(WAIT, events.next())
            .await
            .unwrap()
            .unwrap()
        {
            if let AgentEvent::Native {
                method, details, ..
            } = event.event
            {
                if method == "toryo/conversation_recovery" {
                    recovery.push(details);
                }
            }
        }
        assert_eq!(recovery.len(), 1);
        assert_eq!(recovery[0]["interruptedJob"], previous.0);
        assert_eq!(
            recovery[0]["outcome"],
            if missing { "fresh" } else { "resumed" }
        );
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(management.join("state.json")).unwrap()).unwrap();
        assert_eq!(
            saved["jobs"][&job.0]["agent"]["claude_session_id"],
            if missing {
                "1c7fb381-1f5a-4abd-a8df-38399d366071"
            } else {
                "eeb6b97c-dd30-46be-8ac4-cd22f4075768"
            }
        );
        core.shutdown().unwrap();
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "uses signed-in Claude Code and sends a synthetic test job to Anthropic"]
async fn claude_job_live_mcp_and_integration_queue() {
    let root = tempfile::tempdir().unwrap();
    let runner = LinuxSandboxRunner::default();
    assert_eq!(
        runner.unavailable(),
        None,
        "the shared test runner must be available"
    );
    let (core, mut input) =
        setup_with_runner(root.path(), ClaudeAdapter::default(), Arc::new(runner));
    input.model = "claude-haiku-5-5".into();
    input.instruction = "Overwrite source.txt with exactly the 6 bytes edited (no newline), then call mcp__toryo__run_tests exactly once and report the result briefly.".into();
    let workspace = input.workspace.clone();
    let test = TestSpec {
        argv: vec![
            "/bin/sh".into(),
            "-c".into(),
            "test \"$(cat source.txt)\" = edited".into(),
        ],
        timeout: 5_000,
    };
    let job = local_develop(&core, input, test.clone(), SkillSnapshot::default()).await;
    let session = CommandSession::new(core.clone(), owner());
    let result = match tokio::time::timeout(
        std::time::Duration::from_secs(90),
        session.agent_result(job.clone()),
    )
    .await
    {
        Ok(result) => result.unwrap(),
        Err(_) => {
            session
                .cancel("live-timeout".into(), job.clone())
                .await
                .unwrap();
            core.shutdown().unwrap();
            panic!("Claude live job timed out");
        }
    };
    let mut events = session.agent_events(job.clone(), None);
    let mut model_turns = None;
    let mut called_tests = 0;
    while let Some(event) = tokio::time::timeout(WAIT, events.next())
        .await
        .unwrap()
        .unwrap()
    {
        if let AgentEvent::Native {
            method, details, ..
        } = event.event
        {
            if method == "claude/stream" {
                match details["type"].as_str() {
                    Some("usage") => {
                        model_turns = details["num_turns"].as_u64();
                        println!("Claude reported usage: {}", details);
                    }
                    Some("tool_started") if details["name"] == "mcp__toryo__run_tests" => {
                        called_tests += 1
                    }
                    _ => {}
                }
            }
        }
    }
    assert_eq!(result.job.end, JobEnd::Exit(0), "{result:?}");
    assert_eq!(result.commands.len(), 1);
    assert_eq!(
        result.commands[0].effective.model.as_deref(),
        Some("claude-haiku-5-5")
    );
    assert_eq!(called_tests, 1);
    let tests = job_dir(&root.path().join("management"), &job).join("tests");
    let reports: Vec<_> = fs::read_dir(tests)
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(reports.len(), 1);
    let report: BuildReport =
        serde_json::from_slice(&fs::read(reports[0].path().join("result.json")).unwrap()).unwrap();
    assert!(report.passed, "{report:?}");
    let published = core.agent_git_result(&owner(), &job).unwrap();
    let repo = root.path().join("workspace");
    git(&repo, &["branch", "live-trial"]);
    let queued = core
        .enqueue(&owner(), &job, "live-trial".into(), test)
        .unwrap();
    assert_eq!(queued.candidate, published.commit);
    let merged = core
        .integrate_next(&owner(), &workspace, "live-trial")
        .unwrap()
        .unwrap();
    assert_eq!(merged.status, QueueStatus::Promoted, "{merged:?}");
    assert!(merged.attempts[0].test.as_ref().unwrap().passed);
    let file = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["show", "live-trial:source.txt"])
        .output()
        .unwrap();
    assert!(file.status.success());
    assert_eq!(file.stdout, b"edited");
    assert_eq!(fs::read(repo.join("source.txt")).unwrap(), b"original");
    println!("One Claude CLI turn, {} reported model iterations, one MCP run_tests call and one integration test.",
        model_turns.expect("Claude result must report num_turns"));
    core.shutdown().unwrap();
}

#[tokio::test]
async fn build_outputs_keep_the_cargo_target_after_promotion() {
    exercise_build_copy_promotion(Arc::new(ProcessRunner)).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn bubblewrap_routes_build_outputs_and_retires_them_after_promotion() {
    let runner = LinuxSandboxRunner::default();
    if let Some(reason) = runner.unavailable() {
        assert!(std::env::var_os("TORYO_REQUIRE_BUBBLEWRAP").is_none(), "{reason}");
        eprintln!("skipping native shared-build test: {reason}");
        return;
    }
    exercise_build_copy_promotion(Arc::new(runner)).await;
}

async fn exercise_build_copy_promotion(runner: Arc<dyn Runner>) {
    struct LocalBuilds {
        controls: Controlled,
        runner: Arc<dyn Runner>,
        observed: mpsc::Sender<std::path::PathBuf>,
    }

    impl Runner for LocalBuilds {
        fn name(&self) -> &'static str {
            "local-build-fixture"
        }

        fn isolation(&self) -> IsolationCapabilities {
            self.controls.isolation()
        }

        fn run(&self, context: RunContext<'_>) -> RunOutcome {
            self.runner.run(context)
        }

        fn run_cached(&self, context: RunContext<'_>, output: &Path, target: &Path) -> RunOutcome {
            let result = self.runner.run_cached(context, output, target);
            if result == RunOutcome::Exit(0) {
                assert_eq!(fs::read(target.join("output")).unwrap(), b"written by build\n");
                assert!(!target.starts_with(output));
                for path in ["project/node_modules", "project/.lake", "project/.toryo-latex"] {
                    assert_eq!(fs::read(output.join(path).join("output")).unwrap(), b"written by build\n");
                }
                self.observed.send(output.to_owned()).unwrap();
            }
            result
        }
    }

    let root = tempfile::tempdir().unwrap();
    let adapter = fixture(
        root.path(),
        r#"#!/bin/sh
IFS= read -r prompt
printf edited > source.txt
printf '%s\n' '{"type":"system","subtype":"init","session_id":"eeb6b97c-dd30-46be-8ac4-cd22f4075768","model":"fixture-haiku","mcp_servers":[{"name":"toryo","status":"connected"}],"tools":["mcp__toryo__report_milestone","mcp__toryo__report_outcome"]}' '{"type":"result","subtype":"success","is_error":false}'
"#,
    );
    let (send, _receive) = mpsc::channel();
    let (observed, copies) = mpsc::channel();
    let runner = LocalBuilds { controls: Controlled(send), runner, observed };
    let (core, mut input) = setup_with_runner(root.path(), adapter, Arc::new(runner));
    let workspace = root.path().join("workspace");
    fs::write(workspace.join("package.json"), "{}").unwrap();
    fs::write(workspace.join("lakefile.toml"), "name = 'demo'\n").unwrap();
    fs::write(workspace.join("document.tex"), "\\bye\n").unwrap();
    for dir in ["target", "node_modules", ".lake", ".toryo-latex"] {
        fs::create_dir(workspace.join(dir)).unwrap();
        fs::write(workspace.join(dir).join("stale"), "source checkout cache").unwrap();
    }
    fs::write(workspace.join("document.aux"), "old output").unwrap();
    // Even generated files tracked in Git must stay out of the disposable build copy.
    git(&workspace, &["add", "--all"]);
    git(&workspace, &["-c", "user.name=Fixture", "-c", "user.email=fixture@example.com", "commit", "-m", "Add build fixtures"]);
    git(&workspace, &["branch", "trial"]);
    input.snapshot = core.observe_workspace(&owner(), &input.workspace).unwrap().id;
    let ws = input.workspace.clone();
    let session = CommandSession::new(core.clone(), owner());
    let job = session.submit_agent("copy-build-merge".into(), input).await.unwrap().accepted.id;
    assert_eq!(
        tokio::time::timeout(WAIT, session.agent_result(job.clone())).await.unwrap().unwrap().job.end,
        JobEnd::Exit(0)
    );

    let command = r#"
set -eu
test "$(cat source.txt)" = edited
test -f document.tex
test ! -e document.aux
for dir in "$CARGO_TARGET_DIR" node_modules .lake "$TORYO_LATEX_OUTPUT_DIR"; do
    test ! -e "$dir/stale"
    mkdir -p "$dir"
    printf 'written by build\n' > "$dir/output"
done
"#;
    core.enqueue(&owner(), &job, "trial".into(), TestSpec {
        argv: vec!["/bin/sh".into(), "-c".into(), command.into()],
        timeout: 10_000,
    }).unwrap();
    let item = core.integrate_next(&owner(), &ws, "trial").unwrap().unwrap();
    assert_eq!(item.status, QueueStatus::Promoted, "{item:?}");
    let report = item.attempts[0].test.as_ref().unwrap();
    assert!(report.passed, "{report:?}");
    let output = copies.recv_timeout(WAIT).unwrap();
    let shared = root.path().canonicalize().unwrap().join("management/build-copies");
    assert!(output.starts_with(&shared));
    assert!(!output.parent().unwrap().exists());
    assert!(report.log_directory.join("result.json").is_file());
    let merged = std::process::Command::new("git")
        .arg("-C").arg(&workspace).args(["show", "trial:source.txt"]).output().unwrap();
    assert!(merged.status.success());
    assert_eq!(merged.stdout, b"edited");
    assert_eq!(fs::read(workspace.join("source.txt")).unwrap(), b"original");
    assert_eq!(fs::read(workspace.join("target/stale")).unwrap(), b"source checkout cache");
}
