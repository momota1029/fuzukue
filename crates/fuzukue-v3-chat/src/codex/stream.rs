//! One ephemeral app-server per visible answer.
use super::{catalog::Rpc, configure_cli, Config};
use crate::{mpsc, Event};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio::{process::Command, time::timeout};

const LIMIT: usize = 2 * 1024 * 1024;

// Only negotiate before sending the prompt. Never replay a turn on an RPC error.
pub(super) struct Session {
    rpc: Rpc,
    thread: String,
    policy: Value,
    steering: Option<crate::Steering>,
}

pub(super) async fn connect(
    exec: &Command,
    work: &Path,
    config: &Config,
    network: Option<bool>,
) -> Option<Session> {
    let mut cmd = Command::new(exec.as_std().get_program());
    cmd.env_clear()
        .current_dir(work)
        .args(["app-server", "--listen", "stdio://"]);
    // Share feature restrictions, effort and the per-turn workspace registration with exec.
    let mut args = exec.as_std().get_args();
    while let Some(arg) = args.next() {
        if arg == "-c" {
            cmd.arg(arg).arg(args.next()?);
        }
    }
    configure_cli(&mut cmd, work);
    let mut policy = json!({"type":"readOnly","networkAccess":false});
    let personal = network.is_some()
        && config.local_cli
        && config.permission == fuzukue_v3::PermissionMode::AllowAll;
    let mut params = json!({"ephemeral":true,"approvalPolicy":"never","sandbox":"read-only"});
    if let Some(network) = network {
        let roots = if config.development.is_empty() {
            &config.roots
        } else {
            &config.development
        };
        let root = roots
            .first()
            .map(|(_, path)| path.as_path())
            .unwrap_or(work);
        let extra: Vec<_> = roots.iter().skip(1).map(|(_, path)| path).collect();
        if !personal {
            cmd.args(["-c", "features.codex_hooks=false"]);
        }
        for (key, value) in exec.as_std().get_envs() {
            if let Some(value) = value {
                cmd.env(key, value);
            }
        }
        params["cwd"] = json!(root);
        if config.permission == fuzukue_v3::PermissionMode::AllowAll {
            params["sandbox"] = json!("danger-full-access");
            policy = json!({"type":"dangerFullAccess"});
        } else {
            params["sandbox"] = json!("workspace-write");
            params["config"] = json!({"sandbox_workspace_write":{"network_access":network,"writable_roots":extra}});
            policy = json!({"type":"workspaceWrite","networkAccess":network,"writableRoots":extra});
        }
    }
    timeout(Duration::from_secs(15), async {
        let mut rpc = Rpc::start(&mut cmd).await.ok()?;
        // A full-access local dialogue intentionally inherits the user's CLI
        // setup. Other turns switch off its MCP servers, plugins and notifier.
        // Providers, instructions and unknown overrides still need exec's
        // --ignore-user-config.
        if !personal {
            let profile = rpc
                .call(2, "config/read", json!({"includeLayers":true}))
                .await
                .ok()?;
            isolate(&profile, &mut params)?;
        }
        if !config.models.default.id.is_empty() {
            params["model"] = json!(config.models.default.id);
        }
        let expected_cwd = params["cwd"].clone();
        let opened = rpc.call(3, "thread/start", params).await.ok()?;
        if network.is_some() && opened["cwd"] != expected_cwd {
            return None;
        }
        if opened["sandbox"]["type"] != policy["type"]
            || opened["sandbox"]["networkAccess"] != policy["networkAccess"]
            || opened["approvalPolicy"] != "never"
        {
            return None;
        }
        Some(Session {
            rpc,
            thread: opened["thread"]["id"].as_str()?.to_owned(),
            policy,
            steering: config.steering.clone(),
        })
    })
    .await
    .ok()?
}

/// Keep the streaming connection for an ordinary CLI profile without
/// letting its tools into this turn. None selects the exec fallback.
fn isolate(profile: &Value, params: &mut Value) -> Option<()> {
    for layer in profile["layers"].as_array()? {
        if layer["name"]["type"] == "sessionFlags" {
            continue;
        }
        for (key, value) in layer["config"].as_object()? {
            match key.as_str() {
                // Display and account preferences, or values that this
                // connection already sets for itself and verifies.
                "projects"
                | "notice"
                | "tui"
                | "desktop"
                | "windows"
                | "marketplaces"
                | "model"
                | "model_reasoning_effort"
                | "model_reasoning_summary"
                | "model_verbosity"
                | "personality"
                | "service_tier"
                | "history"
                | "approval_policy"
                | "approvals_reviewer"
                | "sandbox_mode"
                | "sandbox_workspace_write"
                | "web_search"
                | "features"
                | "file_opener"
                | "check_for_update_on_startup"
                | "suppress_unstable_features_warning" => {}
                "notify" => params["config"]["notify"] = json!([]),
                "mcp_servers" => {
                    for name in value.as_object()?.keys() {
                        // A server named fuzukue would merge with the one for
                        // this turn. Other names must be plain path segments.
                        if name == "fuzukue"
                            || !name
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                        {
                            return None;
                        }
                        // A nested table would replace the session's whole
                        // mcp_servers table, including fuzukue itself.
                        params["config"][format!("mcp_servers.{name}.enabled")] = json!(false);
                    }
                }
                "plugins" => {
                    for name in value.as_object()?.keys() {
                        params["config"]["plugins"][name]["enabled"] = json!(false);
                    }
                }
                _ => return None,
            }
        }
    }
    Some(())
}

/// Codex's own public diagnostic. This is never model or tool output.
pub(super) fn failure(error: &Value) -> anyhow::Error {
    let detail: String = error["message"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(1000)
        .collect();
    let summary = match error["codexErrorInfo"].as_str() {
        Some("usageLimitExceeded") => "Codex の利用上限に達しました。",
        Some("rateLimitExceeded" | "serverOverloaded") => "Codex が混み合っています。",
        Some("unauthorized") => "Codex へのログインを確認してください。",
        Some("modelNotFound") => "選択したモデルを利用できません。",
        Some("contextWindowExceeded") => "会話と資料がモデルの上限を超えました。",
        _ => "Codex の処理が完了しませんでした。",
    };
    if detail.trim().is_empty() {
        anyhow::anyhow!(summary)
    } else {
        anyhow::anyhow!("{summary}\n{}", detail.trim())
    }
}

pub(super) async fn answer(
    Session {
        mut rpc,
        thread,
        policy,
        steering,
    }: Session,
    prompt: &str,
    schema: Value,
    tx: &mpsc::Sender<Event>,
) -> Result<Vec<u8>> {
    let development = schema.is_null();
    let started = rpc
        .call(
            4,
            "turn/start",
            json!({
                "threadId":thread, "input":[{"type":"text","text":prompt}],
                "outputSchema":schema, "approvalPolicy":"never",
                "sandboxPolicy":policy
            }),
        )
        .await?;
    let turn = started["turn"]["id"]
        .as_str()
        .context("Missing Codex turn")?;
    let mut live = live::Input::start(steering, &thread, turn, tx).await;
    let mut item = String::new();
    let mut draft = String::new();
    let mut last = None;
    let mut visible_len = 0;
    let mut completed_answer = false;
    let mut commentary = None;
    let mut usage = None;
    loop {
        let frame = live.frame(&mut rpc).await?;
        let p = &frame["params"];
        if p["threadId"] != thread {
            continue;
        }
        match frame["method"].as_str() {
            Some("thread/tokenUsage/updated") if p["turnId"] == turn => {
                // An ephemeral thread has one turn. Later notifications replace
                // the cumulative values instead of adding a second charge.
                let total = &p["tokenUsage"]["total"];
                usage = Some(Event::Usage {
                    input: total["inputTokens"].as_u64().unwrap_or_default(),
                    output: total["outputTokens"].as_u64().unwrap_or_default(),
                });
            }
            Some("item/started") if p["turnId"] == turn && p["item"]["type"] == "agentMessage" => {
                // A phase can also be missing until item/completed. In that
                // case wait for the final item before exposing commentary.
                commentary = p["item"]["id"]
                    .as_str()
                    .filter(|_| !development && p["item"]["phase"] == "commentary")
                    .map(str::to_owned);
            }
            Some("item/agentMessage/delta") if p["turnId"] == turn => {
                let id = p["itemId"].as_str().context("Missing message ID")?;
                completed_answer = false;
                if id != item {
                    item = id.into();
                    draft.clear();
                    last = None;
                    if visible_len != 0 {
                        visible_len = 0;
                        let _ = tx.send(Event::Draft(String::new())).await;
                    }
                }
                draft.push_str(p["delta"].as_str().context("Missing message delta")?);
                ensure!(draft.len() <= LIMIT, "Codex output exceeds 2 MiB");
                if last.is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(80)) {
                    // Large edits can come before reply. Bound work even when no
                    // complete reply prefix is available yet.
                    if draft.len() > 4096 {
                        last = Some(Instant::now());
                    }
                    let text = if development {
                        Some(draft.clone())
                    } else if commentary.as_deref() == Some(id) {
                        crate::bridge::progress::message(&draft).map(|_| draft.clone())
                    } else {
                        preview(&draft)
                    };
                    if let Some(text) = text {
                        if text.len() > visible_len && text.len() <= 512 * 1024 {
                            let len = text.len();
                            if tx.try_send(Event::Draft(text)).is_ok() {
                                visible_len = len;
                            }
                            last = Some(Instant::now());
                        }
                    }
                }
            }
            Some("item/completed")
                if p["turnId"] == turn && p["item"]["type"] == "agentMessage" =>
            {
                item = p["item"]["id"]
                    .as_str()
                    .context("Missing message ID")?
                    .into();
                draft = p["item"]["text"]
                    .as_str()
                    .context("Missing Codex answer")?
                    .into();
                ensure!(draft.len() <= LIMIT, "Codex output exceeds 2 MiB");
                completed_answer = p["item"]["phase"] != "commentary";
                // Commit the whole public message once. No reasoning,
                // raw tool traffic, edits or worker output is forwarded.
                if !development && !completed_answer {
                    if visible_len != 0 {
                        visible_len = 0;
                        let _ = tx.send(Event::Draft(String::new())).await;
                    }
                    if let Some(update) = crate::bridge::progress::message(&draft) {
                        let _ = tx.send(Event::Progress(update)).await;
                    }
                }
                commentary = None;
                if development && draft.len() <= 512 * 1024 {
                    let _ = tx.send(Event::Draft(draft.clone())).await;
                }
            }
            Some("item/completed") if development && p["turnId"] == turn => {
                super::report_activity(&p["item"], tx);
            }
            Some("turn/completed") if p["turn"]["id"] == turn => {
                live.close(&mut rpc).await;
                if let Some(event) = usage {
                    let _ = tx.send(event).await;
                }
                if p["turn"]["status"] != "completed" {
                    return Err(failure(&p["turn"]["error"]));
                }
                ensure!(
                    !development || completed_answer,
                    "Missing final development answer"
                );
                return Ok(draft.into_bytes());
            }
            _ => {}
        }
    }
}

mod live;

// Only expose a top-level reply. In particular, synthesis can put edits
// before reply, and an edit may itself contain arbitrary JSON.
fn preview(raw: &str) -> Option<String> {
    let mut fields = raw.trim_start().strip_prefix('{')?;
    loop {
        let mut keys = serde_json::Deserializer::from_str(fields).into_iter::<String>();
        let key = keys.next()?.ok()?;
        let value = fields[keys.byte_offset()..]
            .trim_start()
            .strip_prefix(':')?
            .trim_start();
        if key == "reply" {
            value.strip_prefix('"')?;
            // A split escape (including a surrogate pair) waits for the next update.
            let mut prefix = value.to_owned();
            prefix.push('"');
            return serde_json::Deserializer::from_str(&prefix)
                .into_iter::<String>()
                .next()?
                .ok();
        }
        let mut skip =
            serde_json::Deserializer::from_str(value).into_iter::<serde::de::IgnoredAny>();
        skip.next()?.ok()?;
        fields = value[skip.byte_offset()..].trim_start().strip_prefix(',')?;
    }
}

#[test]
fn ordinary_profiles_stream_without_their_tools() {
    let profile = |config: Value| {
        json!({"layers":[
            {"name":{"type":"sessionFlags"}, "config":{"mcp_servers":{"fuzukue":{}}}},
            {"name":{"type":"user"}, "config":config}
        ]})
    };
    let mut params = json!({"config":{"sandbox_workspace_write":{"network_access":false}}});
    isolate(
        &profile(json!({
            "personality":"friendly", "notify":["program"], "features":{"apps":true},
            "mcp_servers":{"my-tool":{"command":"x"}}, "plugins":{"a@b":{"enabled":true}}
        })),
        &mut params,
    )
    .unwrap();
    assert_eq!(
        params["config"],
        json!({
            "sandbox_workspace_write":{"network_access":false}, "notify":[],
            "mcp_servers.my-tool.enabled":false, "plugins":{"a@b":{"enabled":false}}
        })
    );
    for config in [
        json!({"model_provider":"custom"}),
        json!({"developer_instructions":"custom"}),
        json!({"hooks":{}}),
        json!({"mcp_servers":{"fuzukue":{"command":"x"}}}),
        json!({"mcp_servers":{"with.dot":{"command":"x"}}}),
    ] {
        assert!(isolate(&profile(config), &mut json!({})).is_none());
    }
}

#[test]
fn failures_keep_the_reason_and_reset_time() {
    let error = json!({"codexErrorInfo":"usageLimitExceeded", "message":"Try again at 6:59 AM."});
    assert_eq!(
        failure(&error).to_string(),
        "Codex の利用上限に達しました。\nTry again at 6:59 AM."
    );
    let error = json!({"codexErrorInfo":{"httpConnectionFailed":{}}, "message":"x".repeat(5000)});
    assert!(failure(&error).to_string().chars().count() < 1100);
    assert!(!failure(&Value::Null).to_string().contains('\n'));
}

#[test]
fn preview_skips_other_fields_and_incomplete_escapes() {
    assert_eq!(
        preview(r#"{"edits":[{"reply":"private"}],"note":"private"}"#),
        None
    );
    assert_eq!(preview(r#"{"edits":[],"reply":"\uD83D"#), None);
    assert_eq!(
        preview(r#"{"edits":[],"reply":"\uD83D\uDCDA\"本","note":"private"#).as_deref(),
        Some("📚\"本")
    );
}
