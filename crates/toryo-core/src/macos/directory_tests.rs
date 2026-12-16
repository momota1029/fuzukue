use super::MacosSeatbeltRunner;
use crate::*;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::sync::Arc;

#[test]
fn offline_directory_job_is_bound_to_its_request_path_and_live_policy() -> anyhow::Result<()> {
    exercise_directory_job(false)
}

#[test]
fn offline_directory_job_dispatches_only_after_release() -> anyhow::Result<()> {
    exercise_directory_job(true)
}

fn exercise_directory_job(dispatch: bool) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let project = temp.path().join("fresh");
    let alias = temp.path().join("selected");
    fs::create_dir(&project)?;
    fs::write(project.join("source.txt"), "original")?;
    symlink(&project, &alias)?;
    let executable = temp.path().join("codex-fixture");
    fs::write(
        &executable,
        include_str!("../../tests/lifecycle/codex_fixture.py"),
    )?;
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
    // Drive the dispatcher explicitly to inspect the hand-off without a socket.
    let open = |unavailable| {
        ToryoCore::with_runtime(
            temp.path().join("state"),
            Arc::new(CopyBackend),
            Arc::new(MacosSeatbeltRunner { unavailable }),
            Retention::default(),
            CodexAdapter::new(&executable),
            ClaudeAdapter::default(),
            false,
        )
    };
    let core = open(None)?;
    let owner = ActorId::from("owner");
    let Err(Error::WorkspaceApprovalRequired(id)) =
        core.open_directory_for_mode(&owner, &alias, false, None, Some(Mode::Writable), true)
    else {
        panic!("expected an unapproved directory");
    };
    let scope = DirectoryJobPolicy {
        request: "one".into(),
        path: alias.to_str().unwrap().into(),
        root: project.canonicalize()?.to_str().unwrap().into(),
        policy: core
            .workspace_execution(&owner, &id, Mode::Writable)?
            .policy,
    };
    assert!(matches!(
        core.observe_directory(&"other".into(), &id, Some(&scope)),
        Err(Error::Forbidden)
    ));
    let mut stale = scope.clone();
    stale.policy.controls.pop();
    assert!(matches!(
        core.observe_directory(&owner, &id, Some(&stale)),
        Err(Error::SandboxUnavailable)
    ));
    let (snapshot, _) = core.observe_directory(&owner, &id, Some(&scope))?;
    let input: AgentRequest = serde_json::from_value(serde_json::json!({
        "workspace":id, "snapshot":snapshot.id, "adapter":"codex", "model":"ordinary",
        "instruction":"local fixture", "permissions":{"mode":"Writable","allow_network":false}
    }))?;
    let submit = |request: &RequestId| {
        core.submit_configured_agent(
            &owner,
            request,
            input.clone(),
            Default::default(),
            None,
            None,
            None,
            None,
            Some(scope.clone()),
        )
    };
    assert_eq!(submit(&"other".into()), Err(Error::InvalidInput));
    fs::remove_file(&alias)?;
    symlink(temp.path(), &alias)?;
    assert_eq!(submit(&scope.request), Err(Error::InvalidRoot));
    fs::remove_file(&alias)?;
    symlink(&project, &alias)?;
    let accepted = submit(&scope.request)?;
    assert_eq!(submit(&scope.request)?, accepted);
    assert_eq!(
        core.get_workspace(&owner, &id)?.state,
        WorkspaceState::Closed
    );
    assert_eq!(
        core.start_directory_job(&owner, &accepted.accepted.id, &stale),
        Err(Error::RequestConflict)
    );
    if dispatch {
        // Even an already-open workspace cannot start a pending submission.
        core.open_job_directory(&owner, &id, Some(&scope))?;
        let mut runtime = core.inner.lock()?;
        core.inner.dispatch(&mut runtime);
        assert_eq!(
            runtime.state.jobs[&accepted.accepted.id].job.state,
            JobState::Queued
        );
    }
    core.start_directory_job(&owner, &accepted.accepted.id, &scope)?;
    assert_eq!(
        core.open_directory_for_mode(&owner, &alias, false, None, Some(Mode::Writable), true),
        Err(Error::WorkspaceApprovalRequired(id.clone())),
    );
    assert!(
        !core
            .workspace_execution(&owner, &id, Mode::Writable)?
            .approved
    );
    assert_eq!(
        core.submit_agent(&owner, &"ordinary".into(), input.clone()),
        Err(Error::SandboxUnavailable)
    );
    let entry = core.inner.lock()?.state.jobs[&accepted.accepted.id].clone();
    assert!(entry.agent.as_ref().unwrap().directory_ready);
    if dispatch {
        let mut runtime = core.inner.lock()?;
        core.inner.dispatch(&mut runtime);
        let job = &accepted.accepted.id;
        assert_eq!(runtime.state.jobs[job].job.state, JobState::Running);
        // Stop at dispatch, before the fixture agent would bind its MCP port.
        runtime.active[job].request(StopReason::Cancel);
        drop(runtime);
        core.shutdown()?;
        assert!(core.inner.lock()?.state.jobs[job]
            .agent
            .as_ref()
            .unwrap()
            .directory_job
            .is_none());
        assert!(
            !core
                .workspace_execution(&owner, &id, Mode::Writable)?
                .approved
        );
        return Ok(());
    }
    let stop = StopToken::default();
    let run = agent::AgentRun {
        inner: &core.inner,
        entry: &entry,
        stop: &stop,
        investigation: None,
        conversation: None,
    };
    let command = run.next(None)?.unwrap();
    assert_eq!(command.denied, None);
    assert_eq!(command.grant.permissions, input.permissions);
    drop(core);

    let core = open(Some("probe failed".into()))?;
    assert!(matches!(
        core.observe_directory(&owner, &id, Some(&scope)),
        Err(Error::SandboxUnavailableWithReason(_))
    ));
    drop(core);
    let core = open(None)?;
    assert!(
        !core.inner.lock()?.state.jobs[&accepted.accepted.id]
            .agent
            .as_ref()
            .unwrap()
            .directory_ready
    );
    let saved = core.inner.lock()?.state.jobs[&accepted.accepted.id]
        .agent
        .as_ref()
        .unwrap()
        .directory_job
        .clone();
    assert_eq!(saved.as_ref(), Some(&scope));
    core.revoke_execution_approvals(&owner, &id)?;
    assert_eq!(
        core.start_directory_job(&owner, &accepted.accepted.id, &scope),
        Err(Error::WorkspaceApprovalRequired(id.clone()))
    );
    assert_eq!(
        core.open_directory(&owner, &alias, false, None),
        Err(Error::WorkspaceApprovalRequired(id.clone()))
    );
    // Simulate the old on-disk representation of a revoked fixture grant.
    core.approve_weak_isolation(&owner, &"manual".into(), &id, &scope.policy)?;
    core.revoke_execution_approvals(&owner, &id)?;
    drop(core);
    let state = temp.path().join("state/state.json");
    let mut legacy: serde_json::Value = serde_json::from_slice(&fs::read(&state)?)?;
    legacy["workspaces"][&id.0]
        .as_object_mut()
        .unwrap()
        .remove("review_required");
    fs::write(state, serde_json::to_vec(&legacy)?)?;
    let core = open(None)?;
    assert_eq!(
        core.observe_directory(&owner, &id, Some(&scope)),
        Err(Error::WorkspaceApprovalRequired(id))
    );
    Ok(())
}
