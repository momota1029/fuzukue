//! A live approval raised by a delegated worker.

use fuzukue_proto::Actor;
use serde_json::Value;

use crate::Workspace;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Owner {
    session: String,
    job: String,
    backend_id: String,
}

impl Owner {
    pub(super) fn new(session: &str, job: &str, backend_id: &str) -> Self {
        Self { session: session.into(), job: job.into(), backend_id: backend_id.into() }
    }

    pub(super) fn session(&self) -> &str {
        &self.session
    }

    pub(super) fn job(&self) -> &str {
        &self.job
    }
}

pub(super) fn tool_summary(tool: &str, input: &Value, has_description: bool) -> String {
    if has_description {
        if let Some(mut fields) = input.as_object().cloned() {
            fields.remove("description");
            return format!("{tool} {}", Value::Object(fields));
        }
    }
    format!("{tool} {input}")
}

pub(super) async fn request(
    app: &Workspace, owner: Owner, tool: &str, input: &Value, human_only: bool, item: Option<&str>,
) -> anyhow::Result<String> {
    let mut full = crate::full_approval::worker_registration(
        &owner.session, &owner.job, "claude", tool, &owner.backend_id, input,
    );
    full.tool_item = item.map(|id| crate::full_approval::worker_tool_item(&owner.job, "claude", id));
    let trusted = app.delegates.worker_approval_trusted(&owner.session, &owner.job);
    let guarded = app.hub.guarded(tool, input);
    if !trusted || human_only || guarded.is_some() || !crate::full_approval::guard::automatic_tool(tool) {
        crate::full_approval::require_person(&mut full);
    }
    let requester_description = crate::claude::command_description(tool, input);
    let mut summary = tool_summary(tool, input, requester_description.is_some());
    if matches!(tool, "Bash" | "Monitor") && guarded.is_some_and(|reason| reason.may_push()) {
        summary.push_str(&crate::privacy_findings::push_note(&app.project_dir, &app.state_dir).await);
    }
    let summary = super::ApprovalSummary::Plain { text: summary, requester_description };
    let (_wait, reply) = super::open_approval_with(app, &owner.session, &owner.job, Actor::Claude,
        summary, Some(owner.clone()), None, None, Some(full))?;
    Ok(reply.await?.decision)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delegate::RunningJob;
    use anyhow::Result;
    use futures_util::poll;
    use fuzukue_proto::{ClientMsg, ServerEvent};
    use serde_json::json;
    use std::{sync::Arc, time::Duration};
    use crate::Hub;
    use std::task::Poll;

    const SESSION: &str = "worker-approval-test";
    const JOB: &str = "delegate:fixture";

    fn fixture() -> Result<(tempfile::TempDir, Workspace)> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?.join("worktree");
        let state = temp.path().join("state");
        std::fs::create_dir(&root)?;
        std::fs::create_dir(&state)?;
        std::fs::write(root.join("README.md"), "worktree file")?;
        std::fs::write(state.join("private.txt"), "state")?;
        let hub = Arc::new(Hub::with_timeline(&state));
        let app = Workspace::new(root.clone(), String::new(), state, hub);
        app.delegates.running.lock().unwrap().insert(JOB.into(), Arc::new(RunningJob {
            help_context: Default::default(),
            session: SESSION.into(), key: String::new(), approach: String::new(),
            external_approval: false,
            external_message: Default::default(),
            summary: Default::default(), retry: Default::default(), tools: Default::default(),
            input: Default::default(), cancel: Default::default(), toryo_state: None, started: true.into(),
            drain_notice: Default::default(), capture_scope: Default::default(),
            exec: Default::default(), exec_revoked: false.into(),
            workspace_read_scope: Default::default(),
            workspace_write_scope: Default::default(),
        }));
        Ok((temp, app))
    }

    fn pending(app: &Workspace) -> String {
        let (events, _) = app.hub.subscribe_client(0, true);
        let mut requests = events.into_iter().filter_map(|env| match env.event {
            ServerEvent::ApprovalRequested { request_id, .. } => Some(request_id),
            _ => None,
        });
        let id = requests.next().expect("live approval is replayed");
        assert!(requests.next().is_none());
        assert!(app.hub.live_approval_threads().contains(SESSION));
        id
    }

    #[tokio::test]
    async fn full_sweep_and_human_resolution_share_the_claude_worker_waiter() -> Result<()> {
        let (_temp, app) = fixture()?;
        let owner = Owner::new(SESSION, JOB, "native-rpc");
        let input = json!({"command": "printf fixture"});
        let waiting = request(&app, owner, "Bash", &input, true, None);
        tokio::pin!(waiting);
        assert!(poll!(waiting.as_mut()).is_pending());
        let id = pending(&app);
        let mut events = app.hub.subscribe(u64::MAX).1;
        let barrier = std::sync::Barrier::new(2);

        let denied = std::thread::scope(|threads| -> Result<bool> {
            let human = threads.spawn(|| {
                barrier.wait();
                app.delegates.resolve_approval(&id, "decline", false)
            });
            barrier.wait();
            app.hub.set_full_approval(
                fuzukue_proto::FullApprovalChange::Full { duration: fuzukue_proto::FullApprovalDuration::OneHour },
                &crate::remote::SettingsPrincipal::fixture(),
            )?;
            human.join().unwrap()
        })?;
        let expected = if denied { "decline" } else { "accept" };
        assert_eq!(waiting.await?, expected);
        assert!(!app.delegates.resolve_approval(&id, "accept", false)?);
        let resolutions = std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|env| match env.event {
                ServerEvent::ApprovalResolved { request_id, decision, automatic } if request_id == id =>
                    Some((decision, automatic)),
                _ => None,
            }).collect::<Vec<_>>();
        assert_eq!(resolutions, [(expected.into(), !denied)]);
        let audit = app.hub.full_approval_settings(None)?.audit;
        assert_eq!(audit.len(), usize::from(!denied));
        if let Some(entry) = audit.first() {
            assert_eq!(entry.approval_id, id);
            assert_eq!(entry.granted_by, "full_mode");
        }
        Ok(())
    }

    fn thread_mode(app: &Workspace, mode: fuzukue_proto::PermissionMode) -> Result<String> {
        let session = app.hub.edit_threads(|threads| threads.create(None))?;
        app.hub.edit_threads(|threads| threads.set_partner_permission(&session, mode))?;
        // Move the fixture's running job into the new thread.
        let job = app.delegates.running.lock().unwrap().remove(JOB).unwrap();
        let mut job = Arc::try_unwrap(job).ok().expect("unshared job");
        job.session = session.clone();
        app.delegates.running.lock().unwrap().insert(JOB.into(), Arc::new(job));
        Ok(session)
    }

    #[tokio::test]
    async fn an_automatic_thread_grants_its_workers_but_not_guarded_or_external_requests() -> Result<()> {
        use fuzukue_proto::PermissionMode;
        let (_temp, app) = fixture()?;
        let session = thread_mode(&app, PermissionMode::BypassPermissions)?;
        let ask = |backend: &str, command: &str| {
            request(&app, Owner::new(&session, JOB, backend), "Bash",
                Box::leak(Box::new(json!({"command": command}))), false, None)
        };
        assert_eq!(ask("local", "cargo build").await?, "accept");

        // The CLI's own reservation, outbound tools and unreadable lines wait.
        let input = json!({"command": "cargo build"});
        let web = json!({"url": "https://example.test"});
        let unreadable = json!({"command": "echo 'open"});
        for (backend, tool, input, human_only) in [
            ("reserved", "Bash", &input, true), ("web", "WebFetch", &web, false),
            ("unreadable", "Bash", &unreadable, false),
        ] {
            let waiting = request(&app, Owner::new(&session, JOB, backend), tool, input, human_only, None);
            tokio::pin!(waiting);
            assert!(poll!(waiting.as_mut()).is_pending(), "{backend}");
            app.hub.sweep_thread_approvals(&session)?;
            assert!(poll!(waiting.as_mut()).is_pending(), "{backend}");
        }

        let waiting = ask("push", "git push");
        tokio::pin!(waiting);
        assert!(poll!(waiting.as_mut()).is_pending());
        let (events, _) = app.hub.subscribe_client(0, true);
        let id = events.into_iter().find_map(|env| match env.event {
            ServerEvent::ApprovalRequested { request_id, .. } => Some(request_id),
            _ => None,
        }).expect("a push asks a person");
        // Later mode changes never take the question away from the person.
        app.hub.set_full_approval(
            fuzukue_proto::FullApprovalChange::Full { duration: fuzukue_proto::FullApprovalDuration::OneHour },
            &crate::remote::SettingsPrincipal::fixture(),
        )?;
        app.hub.sweep_thread_approvals(&session)?;
        assert!(poll!(waiting.as_mut()).is_pending());
        assert!(app.delegates.resolve_approval(&id, "decline", false)?);
        assert_eq!(waiting.await?, "decline");
        Ok(())
    }

    #[tokio::test]
    async fn changing_the_thread_to_automatic_releases_only_eligible_pending_worker_requests() -> Result<()> {
        use fuzukue_proto::PermissionMode;
        for (command, external, released) in [
            ("cargo build", false, true), ("git reset --hard", false, false), ("cargo build", true, false),
        ] {
            let (_temp, app) = fixture()?;
            let session = thread_mode(&app, PermissionMode::AcceptEdits)?;
            if external {
                let job = app.delegates.running.lock().unwrap().remove(JOB).unwrap();
                let mut job = Arc::try_unwrap(job).ok().expect("unshared job");
                job.external_approval = true;
                app.delegates.running.lock().unwrap().insert(JOB.into(), Arc::new(job));
            }
            let input = json!({"command": command});
            let waiting = request(&app, Owner::new(&session, JOB, "backend"), "Bash", &input, false, None);
            tokio::pin!(waiting);
            assert!(poll!(waiting.as_mut()).is_pending(), "{command}");
            app.hub.edit_threads(|threads| threads.set_partner_permission(&session, PermissionMode::BypassPermissions))?;
            app.hub.sweep_thread_approvals(&session)?;
            match poll!(waiting.as_mut()) {
                Poll::Ready(decision) => assert!(released && decision? == "accept", "{command} {external}"),
                Poll::Pending => assert!(!released, "{command} {external}"),
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    async fn check_approval_resolution_retry(decision: &str, opposite: &str, behavior: &str) -> Result<()> {
        let (_temp, app) = fixture()?;
        let app = Arc::new(app);
        let mut command = tokio::process::Command::new("/usr/bin/python3");
        command.arg("-c").arg(r#"
import json, sys
from pathlib import Path

def emit(**fields):
    print(json.dumps(fields), flush=True)

assert json.loads(sys.stdin.readline())["type"] == "user"
emit(type="control_request", request_id="backend", request={
    "subtype": "can_use_tool", "tool_name": "Edit", "input": {"file_path": "README.md"},
})
response = json.loads(sys.stdin.readline())["response"]
assert response["request_id"] == "backend"
assert response["response"]["behavior"] == sys.argv[1]
emit(type="result", is_error=False)
assert json.loads(sys.stdin.readline())["type"] == "user", "received a duplicate backend reply"
Path("approval-verified").touch()
emit(type="result", is_error=False)
sys.stdin.readline()
"#).arg(behavior);
        let session = crate::ClaudeSession::spawn_command(
            command, SESSION.into(), app.project_dir.clone(), &app, Box::new(|_| {}),
        )?;
        app.sessions.lock().await.insert(SESSION.into(), session.clone());
        let (_, mut events) = app.hub.subscribe(u64::MAX);
        session.prompt("Request an approval.").await?;

        tokio::time::timeout(Duration::from_secs(5), async {
            let request_id = loop {
                if let ServerEvent::ApprovalRequested { request_id, .. } = events.recv().await?.event {
                    break request_id;
                }
            };
            let resolve = |decision: &str| crate::handle(&app, ClientMsg::Resolve {
                request_id: request_id.clone(), decision: decision.into(),
            });
            resolve(decision).await?;
            let mut ended = 0;
            loop {
                match events.recv().await?.event {
                    ServerEvent::ApprovalResolved { request_id: id, decision: applied, automatic } if id == request_id => {
                        assert_eq!(applied, decision);
                        assert!(!automatic);
                        break;
                    }
                    ServerEvent::TurnEnded { .. } => ended += 1,
                    _ => {}
                }
            }

            for retry in [decision, decision, opposite] {
                resolve(retry).await?;
            }
            session.prompt("Check that the backend received a single decision.").await?;
            while ended < 2 {
                match events.recv().await?.event {
                    ServerEvent::ApprovalResolved { request_id: id, .. } if id == request_id => {
                        anyhow::bail!("the approval resolved twice");
                    }
                    ServerEvent::Error { message } => anyhow::bail!("{message}"),
                    ServerEvent::TurnEnded { .. } => ended += 1,
                    _ => {}
                }
            }
            assert!(app.project_dir.join("approval-verified").is_file());
            Ok::<_, anyhow::Error>(())
        }).await??;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn approval_resolution_retry_preserves_accept() -> Result<()> {
        check_approval_resolution_retry("accept", "decline", "allow").await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn approval_resolution_retry_preserves_decline() -> Result<()> {
        check_approval_resolution_retry("decline", "accept", "deny").await
    }

    #[tokio::test]
    async fn approval_resolution_retry_rejects_unknown_ids() -> Result<()> {
        let (_temp, app) = fixture()?;
        let app = Arc::new(app);
        for request_id in [
            "missing".to_owned(),
            format!("{}missing", fuzukue_proto::DELEGATE_JOB),
            format!("{}missing", crate::codex::WORKER_APPROVAL_PREFIX),
        ] {
            let error = crate::handle(&app, ClientMsg::Resolve {
                request_id: request_id.clone(), decision: "accept".into(),
            }).await.expect_err("an unissued approval ID must be rejected");
            assert_eq!(error.to_string(), format!("unknown approval request {request_id}"));
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn remember_shell_requires_a_live_eligible_request_and_replies_with_checked_input() -> Result<()> {
        let (_temp, app) = fixture()?;
        let root = &app.project_dir;
        let scope = crate::worker_scope::Scope::open(root, root, root)?;
        let shell = |command: &str| {
            super::super::request_shell_approval(&app, SESSION, JOB, "backend", &scope,
                json!({"command": command, "description": "Run a fixture command."}), None)
        };
        let rejected = shell("rm README.md");
        tokio::pin!(rejected);
        assert!(poll!(rejected.as_mut()).is_pending());
        let rejected_id = pending(&app);
        let events = app.hub.subscribe_client(0, true).0;
        assert!(events.iter().any(|env| matches!(&env.event, ServerEvent::ApprovalRequested {
            request_id, summary, requester_description: Some(description), ..
        } if request_id == &rejected_id && summary == r#"Bash {"command":"rm README.md"}"#
            && description == "Run a fixture command.")));
        assert!(crate::remember_shell_approval(&app, &rejected_id, None).await.is_err());
        assert!(app.shell_approval_rules.list().is_empty());
        assert!(app.delegates.resolve_approval(&rejected_id, "decline", false)?);
        assert!(rejected.await?.is_none());

        let request = shell("cat README.md");
        tokio::pin!(request);
        assert!(poll!(request.as_mut()).is_pending());
        let id = pending(&app);
        let events = app.hub.subscribe_client(0, true).0;
        assert!(events.iter().any(|env| matches!(&env.event, ServerEvent::ApprovalRequested {
            request_id, shell_directory: Some(directory), shell_prefix: Some(prefix), requester_description: Some(description), ..
        } if request_id == &id && directory == root.to_str().unwrap() && prefix == "cat"
            && description == "Run a fixture command.")));
        assert!(crate::remember_shell_approval(&app, &id, Some("sh")).await.is_err());
        assert!(app.shell_approval_rules.list().is_empty());
        crate::remember_shell_approval(&app, &id, Some("cat")).await?;
        assert!(request.await?.unwrap()["command"].as_str().unwrap().contains("/usr/bin/cat"));
        assert!(crate::remember_shell_approval(&app, &id, Some("cat")).await.is_err());
        let saved = app.shell_approval_rules.list();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].prefix.as_deref(), Some("cat"));
        Ok(())
    }

}
