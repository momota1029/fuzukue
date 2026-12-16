//! Review the live permission mode before submission. Eligible offline Mac jobs
//! carry a single-use Allow All decision instead of a reusable owner grant.
use super::{text_field, worker_writable, Event, RemoteError, Server, Toryo, Turn, WorkerJob};
use anyhow::Result;
use fuzukue_server_protocol::{EnvironmentConnection, PermissionMode, PromptKind};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use toryo_core::{
    ControlStatus, DirectoryJobPolicy, ExecutionPolicy, Mode, Workspace, WorkspaceExecution, WorkspaceState,
};

pub(super) enum Selection {
    Ready(String),
    Automatic(Automatic, (String, Option<String>)),
    Invalid(&'static str),
    Declined,
    Paused,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Automatic {
    pub scope: DirectoryJobPolicy,
    pub generation: i64,
    audit_id: String,
}

fn local_user_job(turn: &Turn, route: &Toryo) -> bool {
    turn.source() == "user"
        && worker_writable(route.writable, turn.permission_mode)
        && !route.allow_network
        && matches!(route.connection, Some(EnvironmentConnection::ThisPc { .. }))
        && cfg!(target_os = "macos")
}

fn eligible(turn: &Turn, route: &Toryo, policy: &ExecutionPolicy) -> bool {
    local_user_job(turn, route)
        && route.project_workspace != policy.workspace.0
        && policy.supports_directory_job()
}

impl Automatic {
    pub fn matches(&self, turn: &Turn, route: &Toryo, path: Option<&str>) -> bool {
        eligible(turn, route, &self.scope.policy) && path == Some(self.scope.path.as_str())
    }

    pub fn current(&self, store: &crate::store::Store, job: &WorkerJob) -> Result<bool> {
        Ok(store.directory_permission(job)? == Some((PermissionMode::AllowAll, self.generation)))
    }

    pub fn audit(&self, job: &WorkerJob) -> Event {
        let policy = &self.scope.policy;
        Event::AutoApproved {
            prompt_id: Some(self.audit_id.clone()),
            text: format!(
                "Toryo · 全て許可 · この仕事のみ {} · {:?} · Writable · IP 通信・ループバック不可 · {} / {} / {} / {} v{}",
                job.id, self.scope.root, policy.workspace.0, policy.host, policy.backend, policy.runner, policy.revision,
            ),
        }
    }
}

// Another job can already be opening the same directory. Repeat only
// revalidation of the path or its one-job snapshot, never submission.
async fn retry_busy<T, F: std::future::Future<Output = Result<T>>>(mut read: impl FnMut() -> F) -> Result<T> {
    for delay in [50, 150, 400, 800] {
        match read().await {
            Err(error) if workspace_busy(&error) => {
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            }
            result => return result,
        }
    }
    read().await
}

fn workspace_busy(error: &anyhow::Error) -> bool {
    error.downcast_ref::<RemoteError>().is_some_and(|e| e.kind() == "WorkspaceBusy")
}

pub(super) async fn open(route: &Toryo, call: &Value) -> Result<String> {
    let workspace = match retry_busy(|| route.agent(call.clone(), "workspace_info")).await {
        Err(error) if error.is::<crate::bridge::MissingCapability>() => {
            // Older hosts reject unknown fields. Negotiation failed before
            // the first frame was sent, so the old request is safe to send.
            let mut legacy = call.clone();
            legacy.as_object_mut().unwrap().remove("mode");
            retry_busy(|| route.agent(legacy.clone(), "workspace_info")).await?
        }
        result => result?,
    };
    Ok(text_field(&workspace, "id")?.to_owned())
}

pub(super) fn open_request(route: &Toryo, path: &str, permission: PermissionMode) -> Value {
    let writable = worker_writable(route.writable, permission);
    let mode = if writable { Mode::Writable } else { Mode::ReadOnly };
    json!({
        "op":"open_directory", "path":path, "mode":mode, "allow_network":writable && route.allow_network,
        "approval_workspace":(route.environment_policy_from_project && !route.project_workspace.is_empty())
            .then_some(&route.project_workspace),
    })
}

pub(super) async fn select_working_directory(
    server: &Server,
    job: &WorkerJob,
    turn: &Turn,
    route: &Toryo,
    path: &str,
    ordinary_submission: bool,
    mut pause: watch::Receiver<bool>,
) -> Result<Selection> {
    let writable = worker_writable(route.writable, turn.permission_mode);
    let mode = if writable {
        Mode::Writable
    } else {
        Mode::ReadOnly
    };
    let network = writable && route.allow_network;
    if *pause.borrow() {
        return Ok(Selection::Paused);
    }
    let Some((permission, _)) = server.store.directory_permission(job)? else {
        return Ok(Selection::Declined);
    };
    let call = open_request(route, path, turn.permission_mode);
    // A develop request can run a configured test again during integration,
    // after the agent job ends. That still needs the workspace review.
    let for_job = ordinary_submission && permission == PermissionMode::AllowAll && local_user_job(turn, route);
    let selected = if for_job {
        let mut scoped = call.clone();
        scoped["for_job"] = json!(true);
        match retry_busy(|| route.agent(scoped.clone(), "workspace_info")).await {
            Err(error) if error.is::<crate::bridge::MissingCapability>() => open(route, &call).await,
            result => result.and_then(|workspace| Ok(text_field(&workspace, "id")?.to_owned())),
        }
    } else {
        open(route, &call).await
    };
    let id = match selected {
        Ok(workspace) => return ready(server, job, workspace, writable),
        Err(error) => match error
            .downcast_ref::<RemoteError>()
            .and_then(|e| e.0["WorkspaceApprovalRequired"].as_str())
        {
            Some(id) => id.to_owned(),
            None => return Err(error),
        },
    };
    // The Mac card includes a copyable command. Only interpolate Toryo's
    // canonical, generated workspace IDs into it.
    if !id.strip_prefix("workspace-").is_some_and(|suffix| {
        suffix.len() == 16
            && suffix
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    }) {
        return Ok(Selection::Invalid(
            "Invalid workspace ID in directory review",
        ));
    }
    let workspace: Workspace = serde_json::from_value(
        route
            .command(
                json!({"op":"get_workspace", "workspace":id}),
                "workspace_info",
            )
            .await?,
    )?;
    let execution: WorkspaceExecution = serde_json::from_value(
        route
            .command(
                json!({"op":"workspace_execution", "workspace":id, "mode":mode}),
                "workspace_execution",
            )
            .await?,
    )?;
    let policy = execution.policy;
    if workspace.id.0 != id
        || policy.workspace != workspace.id
        || policy.mode != mode
        || policy.allow_network != network
        || workspace.settings.allow_network != network
        || workspace.settings.allow_local_connections != policy.allow_local_connections
        || policy.unavailable.is_some()
        || !execution.approval_required
    {
        return Ok(Selection::Invalid(
            "Inconsistent execution policy for the selected directory",
        ));
    }
    if !execution.approved {
        let scoped = ordinary_submission && eligible(turn, route, &policy);
        let mut try_scoped = scoped;
        if workspace.state != WorkspaceState::Closed
            && !(workspace.state == WorkspaceState::Open && scoped)
        {
            return Ok(Selection::Invalid(
                "Close this workspace before reviewing it",
            ));
        }
        let Some(folder) = workspace.root.to_str() else {
            return Ok(Selection::Invalid("Non-Unicode workspace path"));
        };
        let text = review_text(folder, &policy);
        let digest = Sha256::digest(serde_json::to_vec(&(
            &job.id,
            &route.host,
            path,
            folder,
            &policy,
        ))?);
        let mut changes = server.subscribe_changes();
        let mut prior = server.store.pending_directory_card(&job.id)?;
        let (request, reviewed_generation) = loop {
            if *pause.borrow() {
                return Ok(Selection::Paused);
            }
            let Some((current, generation)) = server.store.directory_permission(job)? else {
                return Ok(Selection::Declined);
            };
            if writable && current == PermissionMode::Plan {
                return Ok(Selection::Declined);
            }
            let card = format!("directory-{mode:?}-{digest:x}-{generation}");
            // Seatbelt's local Allow All decision is scoped to one job. A
            // disqualified job or revoked grant must not silently become a
            // permanent approval for this folder.
            let local_seatbelt = policy.runner == "macos-seatbelt"
                && matches!(route.connection, Some(EnvironmentConnection::ThisPc { .. }));
            let automatic = current == PermissionMode::AllowAll && !local_seatbelt;
            if let Some(decision) = server.store.prompt_decision(turn, &card)? {
                // A disconnect can leave the decision saved before Toryo confirms
                // the grant. Automatic decisions have no open worker prompt.
                let (_, latest, current_card) = server.store.worker_permission(job, &card)?;
                let valid = match decision {
                    Event::AutoApproved { .. } if automatic => latest == generation,
                    Event::ApprovalDecided { approved: true, .. } => current_card,
                    _ => return Ok(Selection::Declined),
                };
                if valid {
                    break (card, generation);
                }
                continue;
            }
            if try_scoped && current == PermissionMode::AllowAll {
                let scope = DirectoryJobPolicy {
                    request: job.id.as_str().into(),
                    path: path.into(), root: folder.into(), policy: policy.clone(),
                };
                // Toryo verifies the owner, both paths and the exact live
                // policy under its snapshot lock. This saves no grant.
                match retry_busy(|| route.agent(json!({
                    "op":"observe_directory_job", "directory":scope,
                }), "version")).await {
                    Ok(version) => {
                        if version["ws"] != id {
                            return Ok(Selection::Invalid("Unexpected directory snapshot"));
                        }
                        if *pause.borrow() {
                            return Ok(Selection::Paused);
                        }
                        if server.store.directory_permission(job)? != Some((current, generation)) {
                            continue;
                        }
                        let decision = Automatic { scope, generation, audit_id: format!("auto-{card}") };
                        let snapshot = (text_field(&version, "id")?.into(), version["base_commit"].as_str().map(str::to_owned));
                        return Ok(Selection::Automatic(decision, snapshot));
                    }
                    Err(error) if error.is::<crate::bridge::MissingCapability>()
                        || error.downcast_ref::<RemoteError>().is_some_and(|e| {
                            e.0["WorkspaceApprovalRequired"] == id
                        }) => {
                        // Older Toryo or an explicit owner revocation.
                        try_scoped = false;
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            if workspace.state == WorkspaceState::Open {
                // A downgrade during selection needs the ordinary closed
                // workspace. Leave any other running jobs undisturbed.
                server.notify_jobs();
                return Ok(Selection::Paused);
            }
            if automatic || prior.as_ref() != Some(&card) {
                let mut events = Vec::new();
                if let Some(old) = &prior {
                    events.push(Event::PromptClosed {
                        prompt_id: old.clone(),
                    });
                }
                events.push(if automatic {
                    Event::AutoApproved {
                        prompt_id: Some(card.clone()),
                        text: text.clone(),
                    }
                } else {
                    Event::WorkerPrompt {
                        job_id: job.id.clone(),
                        prompt_id: card.clone(),
                        kind: PromptKind::Approval,
                        text: text.clone(),
                        approval_choices: None,
                    }
                });
                if !server.store.checkpoint_worker_at_permission(
                    job,
                    None,
                    &events,
                    Some(generation),
                )? {
                    continue;
                }
                server.announce_changes();
                if automatic {
                    break (card, generation);
                }
                prior = Some(card);
            }
            tokio::select! {
                _ = pause.changed() => return Ok(Selection::Paused),
                _ = changes.changed() => (),
                _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => (),
            }
        };
        if *pause.borrow() {
            return Ok(Selection::Paused);
        }
        let Some((_, current_generation)) = server.store.directory_permission(job)? else {
            return Ok(Selection::Declined);
        };
        if reviewed_generation != current_generation {
            server.notify_jobs();
            return Ok(Selection::Paused);
        }
        // Toryo rechecks the pinned directory, exact reviewed policy and owner.
        if let Err(error) = route.command(json!({
            "op":"approve_weak_isolation", "request":request, "workspace":id, "reviewed":policy,
        }), "workspace").await {
            if !workspace_busy(&error) {
                return Err(error);
            }
            // A concurrent approval can win and open the workspace first.
            // Accept that grant only if the exact reviewed policy is live.
            let live: WorkspaceExecution = serde_json::from_value(route.command(json!({
                "op":"workspace_execution", "workspace":id, "mode":mode,
            }), "workspace_execution").await?)?;
            if !live.approved || live.policy != policy {
                return Err(error);
            }
        }
    }
    // Re-resolve the original path, including symlinks, before taking the snapshot.
    let opened = open(route, &call).await?;
    if opened != id {
        return Ok(Selection::Invalid(
            "The selected directory changed during approval",
        ));
    }
    ready(server, job, opened, writable)
}

fn ready(server: &Server, job: &WorkerJob, workspace: String, writable: bool) -> Result<Selection> {
    // Another job may have approved the folder while this one was paused.
    if let Some(prompt_id) = server.store.pending_directory_card(&job.id)? {
        server.store.checkpoint_worker(job, None, &[Event::PromptClosed { prompt_id }])?;
        server.announce_changes();
    }
    match server.store.directory_permission(job)? {
        None => Ok(Selection::Declined),
        Some((PermissionMode::Plan, _)) if writable => Ok(Selection::Declined),
        _ => Ok(Selection::Ready(workspace)),
    }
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
        policy
            .controls
            .iter()
            .filter(|c| matches!(c.status, ControlStatus::Missing | ControlStatus::Unverified))
            .map(|c| c.reason.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let revoke = if policy.runner == "macos-seatbelt" {
        "取り消しは Mac の Dev 終了後に ~/.fuzukue-dev/fuzukue-dev --revoke-workspace"
    } else {
        "取り消しはホスト側の所有者が作業先を閉じて登録を解除 ·"
    };
    format!(
        "Toryo の実行許可 · {folder:?}\n{access}（{:?}） · {network}\n{limits}\nこの作業先・ユーザー・ホストと同じ実行方針に限り次回以降も有効（{} / {} / {} v{}）。\n{revoke} {}",
        policy.mode, policy.host, policy.backend, policy.runner, policy.revision, policy.workspace.0,
    )
}

#[tokio::test]
async fn concurrent_directory_open_retries_only_workspace_busy() -> Result<()> {
    let mut attempts = 0;
    let result = retry_busy(|| {
        attempts += 1;
        std::future::ready(match attempts {
            1 => Err(RemoteError(json!("WorkspaceBusy")).into()),
            _ => Ok("open"),
        })
    }).await?;
    assert_eq!((result, attempts), ("open", 2));
    let result = retry_busy(|| {
        attempts += 1;
        std::future::ready(Err::<(), _>(RemoteError(json!("Forbidden")).into()))
    }).await;
    assert!(result.is_err());
    assert_eq!(attempts, 3);
    Ok(())
}

#[cfg(test)]
fn mac_policy() -> ExecutionPolicy {
    ExecutionPolicy {
        workspace: "workspace-0000000000000001".into(),
        host: "macos-aarch64:mac:501".into(),
        backend: "copy".into(),
        runner: "macos-seatbelt".into(),
        revision: 1,
        mode: Mode::Writable,
        allow_network: false,
        allow_local_connections: false,
        capabilities: toryo_core::IsolationCapabilities {
            separate_working_tree: true, network_isolation: true, ..Default::default()
        },
        controls: Vec::new(),
        unavailable: None,
    }
}

#[test]
fn mac_review_matches_the_headless_fixture() {
    let policy = mac_policy();
    assert_eq!(
        review_text("/Users/reader/原稿", &policy),
        include_str!("../../../../tests/shots/mac-directory-review.txt").trim()
    );
}

#[cfg(target_os = "macos")]
#[test]
fn offline_directory_job_requires_a_direct_local_turn_and_current_generation() -> Result<()> {
    use crate::store::Store;

    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("db");
    let db = Store::open(&path)?;
    let thread = db.create_with_permission("Local", PermissionMode::AllowAll)?.id;
    db.admit(&thread, "request", "Work here")?;
    let mut turn = db.active_turn(&thread)?.unwrap();
    db.delegate(&thread, "developer", &json!({"instruction":"Work"}), 1)?;
    let job = db.active_workers()?.pop().unwrap();
    let mut route: Toryo = toml::from_str(
        "host = 'developer'\nowner_key_file = 'key'\nproject_model = 'ordinary'\nwritable = true\n\
         [connection]\nkind = 'this_pc'\nendpoint = '/local/socket'",
    )?;
    let policy = mac_policy();
    assert!(eligible(&turn, &route, &policy));
    for source in ["worker:event", "scheduled:job", "external:event"] {
        turn.request_id = source.into();
        assert!(!eligible(&turn, &route, &policy));
    }
    turn.request_id = "request".into();
    for change in [
        |p: &mut ExecutionPolicy| p.allow_network = true,
        |p: &mut ExecutionPolicy| p.allow_local_connections = true,
        |p: &mut ExecutionPolicy| p.mode = Mode::ReadOnly,
        |p: &mut ExecutionPolicy| p.runner = "unknown".into(),
        |p: &mut ExecutionPolicy| p.backend = "other".into(),
        |p: &mut ExecutionPolicy| p.revision += 1,
        |p: &mut ExecutionPolicy| p.unavailable = Some("probe failed".into()),
    ] {
        let mut changed = policy.clone();
        change(&mut changed);
        assert!(!eligible(&turn, &route, &changed));
    }
    route.writable = false;
    assert!(!eligible(&turn, &route, &policy));
    route.writable = true;
    route.allow_network = true;
    assert!(!eligible(&turn, &route, &policy));
    route.allow_network = false;
    route.connection = Some(EnvironmentConnection::Address {
        address: "remote".into(), socket: "/remote/socket".into(),
    });
    assert!(!eligible(&turn, &route, &policy));
    route.connection = Some(EnvironmentConnection::Wsl {
        distro: "distro".into(), user: "user".into(), socket: "/wsl/socket".into(),
    });
    assert!(!eligible(&turn, &route, &policy));
    route.connection = None;
    assert!(!eligible(&turn, &route, &policy));

    let decision = Automatic {
        scope: DirectoryJobPolicy {
            request: job.id.as_str().into(), path: "/folder".into(), root: "/folder".into(), policy,
        },
        generation: db.directory_permission(&job)?.unwrap().1, audit_id: "auto-directory".into(),
    };
    let remote: super::Remote = serde_json::from_value(json!({
        "host":"developer", "request":job.id, "input":{
            "workspace":decision.scope.policy.workspace, "snapshot":"snapshot",
            "adapter":"codex", "model":"ordinary", "instruction":"Work",
            "permissions":{"mode":"Writable","allow_network":false}
        },
        "job":null, "after":null, "output":"", "directory":decision,
    }))?;
    assert!(db.checkpoint_directory_job(
        &job, decision.generation, &serde_json::to_string(&remote)?, decision.audit(&job),
    )?);
    db.checkpoint(&turn, None, None, &[Event::TurnFinished { outcome: "completed".into() }])?;
    drop(db);
    let db = Store::open(&path)?;
    let job = db.active_workers()?.pop().unwrap();
    let remote: super::Remote = serde_json::from_str(job.remote.as_deref().unwrap())?;
    assert!(!remote.submission_cancelled(&db, &job)?);
    assert!(matches!(serde_json::from_value(remote.submission(false))?,
        toryo_core::local::AgentCall::SubmitDirectoryJob { directory, .. } if directory == decision.scope));
    let mut development = remote.submission(false);
    development["test"] = json!({"argv":["test"], "timeout":1000});
    assert!(serde_json::from_value::<toryo_core::local::AgentCall>(development).is_err());
    db.set_permission_mode(&thread, PermissionMode::Confirm)?;
    db.set_permission_mode(&thread, PermissionMode::AllowAll)?;
    assert!(remote.submission_cancelled(&db, &job)?);
    assert_eq!(remote.submission(true)["op"], "reconcile_submission");
    assert!(remote.submission(true).get("directory").is_none());
    Ok(())
}
