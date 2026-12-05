use super::{open, owner, register, repo, Controlled, WAIT};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{mpsc, Arc};
use toryo_core::*;

fn fixture(root: &Path, script: &str) -> ClaudeAdapter {
    let executable = root.join("claude-fixture");
    fs::write(&executable, script).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    ClaudeAdapter::new(executable)
}

fn setup(root: &Path, claude: ClaudeAdapter) -> (ToryoCore, AgentRequest) {
    let workspace = root.join("workspace");
    repo(&workspace);
    let (sender, _receiver) = mpsc::channel();
    let core = ToryoCore::with_agent_adapters(
        root.join("management"),
        Arc::new(CopyBackend),
        Arc::new(Controlled(sender)),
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
        permissions: AgentPermissions { mode: Mode::Writable, allow_network: false },
    };
    (core, input)
}

#[tokio::test]
async fn claude_named_submission_dispatches_without_codex() {
    let root = tempfile::tempdir().unwrap();
    let adapter = fixture(root.path(), r#"#!/bin/sh
case "$*" in *"--model fixture-haiku"*) ;; *) exit 42 ;; esac
IFS= read -r prompt
case "$prompt" in *"test dispatch"*) ;; *) exit 43 ;; esac
printf '%s\n' '{"type":"result","subtype":"success","is_error":false}'
"#);
    let (core, input) = setup(root.path(), adapter);
    let model = AgentModel {
        runtime: AgentRuntime::ClaudeCode,
        provider: ModelProvider::Anthropic,
        model: input.model.clone(),
    };
    core.configure_agent_models(AgentModels { models: [("review".into(), model.clone())].into() })
        .unwrap();
    let job = core.submit_named_agent(
        &owner(), &"dispatch".into(), input, "review", SkillSnapshot::default(), None,
    ).unwrap().accepted;
    let session = CommandSession::new(core.clone(), owner());
    let result = tokio::time::timeout(WAIT, session.agent_result(job.id.clone()))
        .await.unwrap().unwrap();
    assert_eq!(core.agent_model(&owner(), &job.id).unwrap(), model);
    assert_eq!(result.job.end, JobEnd::Exit(0), "{result:?}");
}
