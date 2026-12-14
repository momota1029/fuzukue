//! Owner review happens before the worker has a remote job or a snapshot.
//! The native command auto-approval rules must never answer this card.
use super::{Event, RemoteError, Server, Toryo, Turn, WorkerJob, text_field, worker_writable};
use anyhow::{Context, Result, ensure};
use fuzukue_server_protocol::{PermissionMode, PromptKind};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use toryo_core::{ControlStatus, ExecutionPolicy, Mode, Workspace, WorkspaceExecution, WorkspaceState};

pub(super) enum Selection {
    Ready(String),
    Declined,
    Paused,
}

async fn open(route: &Toryo, call: &Value) -> Result<String> {
    let workspace = match route.agent(call.clone(), "workspace_info").await {
        Err(error) if error.is::<crate::bridge::MissingCapability>() => {
            // Older hosts reject unknown fields. Negotiation failed before
            // the first frame was sent, so the old request is safe to send.
            let mut legacy = call.clone();
            legacy.as_object_mut().unwrap().remove("mode");
            route.agent(legacy, "workspace_info").await?
        }
        result => result?,
    };
    Ok(text_field(&workspace, "id")?.to_owned())
}

pub(super) async fn select_working_directory(
    server: &Server, job: &WorkerJob, turn: &Turn, route: &Toryo, path: &str,
    mut pause: watch::Receiver<bool>,
) -> Result<Selection> {
    let writable = worker_writable(route.writable, turn.permission_mode);
    let mode = if writable { Mode::Writable } else { Mode::ReadOnly };
    let network = writable && route.allow_network;
    let call = json!({
        "op":"open_directory", "path":path, "mode":mode, "allow_network":network,
        "approval_workspace":(route.environment_policy_from_project && !route.project_workspace.is_empty())
            .then_some(&route.project_workspace),
    });
    let id = match open(route, &call).await {
        Ok(workspace) => return Ok(Selection::Ready(workspace)),
        Err(error) => match error.downcast_ref::<RemoteError>()
            .and_then(|e| e.0["WorkspaceApprovalRequired"].as_str()) {
            Some(id) => id.to_owned(),
            None => return Err(error),
        },
    };
    let workspace: Workspace = serde_json::from_value(route.command(
        json!({"op":"get_workspace", "workspace":id}), "workspace_info",
    ).await?)?;
    let execution: WorkspaceExecution = serde_json::from_value(route.command(
        json!({"op":"workspace_execution", "workspace":id, "mode":mode}), "workspace_execution",
    ).await?)?;
    let policy = execution.policy;
    ensure!(workspace.id.0 == id && policy.workspace == workspace.id && policy.mode == mode
        && policy.allow_network == network && workspace.settings.allow_network == network
        && workspace.settings.allow_local_connections == policy.allow_local_connections
        && policy.unavailable.is_none() && execution.approval_required,
        "Inconsistent execution policy for the selected directory");
    if !execution.approved {
        ensure!(workspace.state == WorkspaceState::Closed, "Close this workspace before reviewing it");
        let folder = workspace.root.to_str().context("Non-Unicode workspace path")?;
        let text = review_text(folder, &policy);
        let digest = Sha256::digest(serde_json::to_vec(&(
            &job.id, &route.host, path, folder, &policy,
        ))?);
        let mut changes = server.subscribe_changes();
        let mut prior = server.store.pending_directory_card(&job.id)?;
        let request = loop {
            if *pause.borrow() { return Ok(Selection::Paused); }
            if server.store.worker_cancelled(&job.id)? { return Ok(Selection::Declined); }
            let (current, generation, _) = server.store.worker_permission(job, "")?;
            if writable && current == PermissionMode::Plan {
                return Ok(Selection::Declined);
            }
            let card = format!("directory-{mode:?}-{digest:x}-{generation}");
            if let Some(decision) = server.store.prompt_decision(turn, &card)? {
                if !matches!(decision, Event::ApprovalDecided { approved: true, .. }) {
                    return Ok(Selection::Declined);
                }
                if !server.store.worker_permission(job, &card)?.2 { continue; }
                break card;
            }
            if prior.as_ref() != Some(&card) {
                let mut events = Vec::new();
                if let Some(old) = &prior {
                    events.push(Event::PromptClosed { prompt_id: old.clone() });
                }
                events.push(Event::WorkerPrompt {
                    job_id: job.id.clone(), prompt_id: card.clone(), kind: PromptKind::Approval,
                    text: text.clone(), approval_choices: None,
                });
                if !server.store.checkpoint_worker_at_permission(job, None, &events, Some(generation))? {
                    continue;
                }
                prior = Some(card);
                server.announce_changes();
            }
            tokio::select! {
                _ = pause.changed() => return Ok(Selection::Paused),
                _ = changes.changed() => (),
                _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => (),
            }
        };
        if server.store.worker_cancelled(&job.id)? { return Ok(Selection::Declined); }
        // Toryo rechecks the pinned directory, exact reviewed policy and owner.
        route.command(json!({
            "op":"approve_weak_isolation", "request":request, "workspace":id, "reviewed":policy,
        }), "workspace").await?;
    }
    // Re-resolve the original path, including symlinks, before taking the snapshot.
    let opened = open(route, &call).await?;
    ensure!(opened == id, "The selected directory changed during approval");
    Ok(Selection::Ready(opened))
}

fn review_text(folder: &str, policy: &ExecutionPolicy) -> String {
    let access = match policy.mode {
        Mode::ReadOnly => "読み取り専用",
        Mode::Writable => "作業コピーの読み書き",
    };
    let network = if policy.allow_network {
        "外部 IP 通信とループバックを許可。読み取った情報を外部に送信できます"
    } else if policy.allow_local_connections {
        "ループバックを許可。ローカルプロキシ経由で外部と通信できる場合があります"
    } else {
        "コマンドの IP 通信は不可"
    };
    let limits = if policy.runner == "macos-seatbelt" {
        "Mac 上の認証情報を含むファイルが読めます。グループを離れた子プロセスは停止できない場合があります。".to_owned()
    } else {
        policy.controls.iter()
            .filter(|c| matches!(c.status, ControlStatus::Missing | ControlStatus::Unverified))
            .map(|c| c.reason.as_str()).collect::<Vec<_>>().join(" ")
    };
    format!(
        "Toryo の実行許可 · {folder:?}\n{access}（{:?}） · {network}\n{limits}\nこの作業先・ユーザー・ホストと同じ実行方針に限り次回以降も有効（{} / {} / {} v{}）。\n取り消しは Mac の Dev 終了後に ~/.fuzukue-dev/fuzukue-dev --revoke-workspace {}",
        policy.mode, policy.host, policy.backend, policy.runner, policy.revision, policy.workspace.0,
    )
}
