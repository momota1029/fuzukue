use super::{open, owner, register, repo, Controlled, WAIT};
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
        developer_instructions: None,
        effort: None,
        mcp_tools: None,
        mcp_auto_approve: Vec::new(),
        plan: false,
        codex_approval: None,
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
printf '%s\n' '{"type":"system","subtype":"init","session_id":"eeb6b97c-dd30-46be-8ac4-cd22f4075768","model":"fixture-haiku"}' '{"type":"result","subtype":"success","is_error":false}'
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
printf '%s\n' '{"type":"system","subtype":"init","session_id":"eeb6b97c-dd30-46be-8ac4-cd22f4075768","model":"fixture-haiku"}'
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
send(type='system', subtype='init', session_id='eeb6b97c-dd30-46be-8ac4-cd22f4075768')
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
assert args[args.index('--allowedTools') + 1] == 'mcp__toryo__run_tests'
config = json.loads(args[args.index('--mcp-config') + 1])
assert list(config['mcpServers']) == ['toryo']
assert config['mcpServers']['toryo']['url'] == r'${TORYO_CLAUDE_MCP_URL}'
assert config['mcpServers']['toryo']['headers']['Authorization'] == r'${TORYO_CLAUDE_MCP_AUTH}'
instructions = Path(args[args.index('--append-system-prompt-file') + 1]).read_text()
assert 'Treat this as a synthetic job.' in instructions
assert 'mcp__toryo__run_tests' in instructions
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
assert [tool['name'] for tool in invoke('tools/list')['tools']] == ['run_tests']
print(json.dumps(dict(type='system', subtype='init',
    session_id='eeb6b97c-dd30-46be-8ac4-cd22f4075768', permissionMode='acceptEdits',
    mcp_servers=[dict(name='toryo', status='connected')], tools=['mcp__toryo__run_tests'])), flush=True)
Path('source.txt').write_text('edited by Claude')
report = invoke('tools/call', {'name': 'run_tests', 'arguments': {}})
assert not report['isError']
assert json.loads(report['content'][0]['text'])['passed']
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
    let job = local_develop(
        &core,
        input,
        TestSpec {
            argv: vec!["owner-test".into()],
            timeout: 5_000,
        },
        skills,
    )
    .await;
    let build = receive
        .recv_timeout(WAIT)
        .expect("run_tests reached the shared runner");
    assert_eq!(build.job, job);
    assert_eq!(build.input, "edited by Claude");
    build.finish.send(RunOutcome::Exit(0)).unwrap();
    let session = CommandSession::new(core, owner());
    let result = tokio::time::timeout(WAIT, session.agent_result(job))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(0), "{result:?}");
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
printf '%s\n' '{"type":"system","subtype":"init","session_id":"eeb6b97c-dd30-46be-8ac4-cd22f4075768","mcp_servers":[{"name":"toryo","status":"connected"}],"tools":["mcp__toryo__read_one","mcp__toryo__unexpected"]}'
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
