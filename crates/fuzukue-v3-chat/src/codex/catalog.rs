//! Read model and usage metadata. This short-lived CLI gets no
//! manuscript, memory, history, MCP configuration or chat prompt.
use super::{configure_cli, Config};
use crate::models::{valid_effort, valid_id};
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{office::CodexLimits, ModelOption};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
};

const TIMEOUT: Duration = Duration::from_secs(12);

impl Config {
    pub async fn catalog(&self) -> Result<Vec<ModelOption>> {
        if self.executable.is_none() {
            return Ok(Vec::new());
        }
        tokio::time::timeout(TIMEOUT, self.load_catalog())
            .await
            .context("Codex model list timed out")?
    }

    /// A fresh read of the default account. Neither a thread nor any kind of
    /// credit redemption is part of this RPC.
    pub async fn codex_limits(&self) -> Result<CodexLimits> {
        let response = tokio::time::timeout(TIMEOUT, async {
            let (_slot, _dir, mut rpc) = self.metadata_rpc().await?;
            rpc.call(
                2,
                "account/rateLimits/read",
                json!({"excludeResetCreditDetails":true}),
            )
            .await
        })
        .await
        .context("Codex usage read timed out")?
        // Neither initialization errors nor provider messages are public.
        .map_err(|_| anyhow::anyhow!("Could not read Codex usage"))?;
        limits(&response)
    }

    // Keep the permit and private working directory until the RPC exits.
    async fn metadata_rpc(
        &self,
    ) -> Result<(tokio::sync::SemaphorePermit<'_>, tempfile::TempDir, Rpc)> {
        let path = self.executable.as_deref().context("no CLI")?;
        super::check_executable(path)?;
        let slot = self.slots.acquire().await?;
        let dir = tempfile::Builder::new().prefix("v3-models-").tempdir()?;
        let mut cmd = Command::new(path);
        cmd.env_clear().current_dir(dir.path()).args([
            "app-server",
            "--listen",
            "stdio://",
            "-c",
            "features.codex_hooks=false",
        ]);
        configure_cli(&mut cmd, dir.path());
        let rpc = Rpc::start(&mut cmd).await?;
        Ok((slot, dir, rpc))
    }

    async fn load_catalog(&self) -> Result<Vec<ModelOption>> {
        let (_slot, _dir, mut rpc) = self.metadata_rpc().await?;
        let mut items = vec![];
        let mut cursor = Value::Null;
        for id in 2..=17 {
            let page = rpc
                .call(
                    id,
                    "model/list",
                    json!({"cursor":cursor,"includeHidden":false}),
                )
                .await?;
            append(&mut items, &page)?;
            if page["nextCursor"].is_null() {
                return Ok(items);
            }
            ensure!(
                page["nextCursor"].is_string() && page["nextCursor"] != cursor,
                "invalid model cursor"
            );
            cursor = page["nextCursor"].clone();
        }
        anyhow::bail!("Too many pages in Codex catalog")
    }
}

fn limits(result: &Value) -> Result<CodexLimits> {
    // Only the ordinary Codex bucket is relevant. Never pool model-specific
    // quotas or treat purchased credits as permission for ordinary usage.
    let bucket = result["rateLimitsByLimitId"]
        .get("codex")
        .unwrap_or(&result["rateLimits"]);
    let allowed = result["ordinaryUsageAllowed"].as_bool();
    let spend = &bucket["spendControlReached"];
    let cap = &bucket["individualLimit"];
    let finite = !cap.is_null() && cap["limit"] != "unlimited";
    let cap_remaining = cap["remainingPercent"].as_i64();
    let mut blocked = allowed == Some(false)
        || spend.as_bool() == Some(true)
        || (finite && cap_remaining.is_some_and(|n| n <= 0))
        || !bucket["rateLimitReachedType"].is_null();

    let mut valid = bucket.is_object()
        && (spend.is_null() || spend.is_boolean())
        && (!finite || cap_remaining.is_some());
    let mut tightest = None;
    for window in [&bucket["primary"], &bucket["secondary"]] {
        if window.is_null() {
            continue;
        }
        let Some(used) = window["usedPercent"].as_u64() else {
            valid = false;
            continue;
        };
        let reset = window["resetsAt"].as_u64().unwrap_or_default();
        // When both are exhausted, the later reset is the relevant one.
        tightest = tightest.max(Some((used.min(100) as u8, reset)));
    }
    let remaining = tightest.map(|(used, _)| 100 - used);
    blocked |= remaining == Some(0);
    // An explicit denial still applies if a window is unreadable.
    // A timer, a reset credit or a positive percentage cannot clear a block.
    // Require an affirmative permission from this account read.
    ensure!(
        blocked || (valid && allowed == Some(true) && remaining.is_some()),
        "Codex usage unavailable"
    );
    Ok(CodexLimits {
        enabled: true,
        remaining,
        resets_at: tightest.map_or(0, |(_, reset)| reset),
        blocked,
        ..Default::default()
    })
}

fn append(items: &mut Vec<ModelOption>, page: &Value) -> Result<()> {
    for row in page["data"]
        .as_array()
        .context("Missing Codex model catalog")?
    {
        let Some(id) = row["model"]
            .as_str()
            .or_else(|| row["id"].as_str())
            .filter(|id| valid_id(id))
        else {
            continue;
        };
        if row["hidden"] == true || items.iter().any(|item| item.model == id) {
            continue;
        }
        let label = row["displayName"]
            .as_str()
            .filter(|s| {
                !s.trim().is_empty()
                    && s.len() <= 128
                    && !s.contains(char::REPLACEMENT_CHARACTER)
                    && !s.chars().any(char::is_control)
            })
            .unwrap_or(id);
        let mut efforts = vec![];
        for level in row["supportedReasoningEfforts"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Some(effort) = level["reasoningEffort"]
                .as_str()
                .filter(|e| valid_effort(e))
            {
                if !efforts.iter().any(|s| s == effort) {
                    efforts.push(effort.to_owned());
                }
            }
        }
        ensure!(items.len() < 256, "Too many Codex models");
        // Codex calls Fast "priority" on the wire. Older CLIs only
        // advertised additionalSpeedTiers, with string values.
        let supports_fast = row["serviceTiers"].as_array().map_or_else(
            || {
                row["additionalSpeedTiers"].as_array().is_some_and(|tiers| {
                    tiers
                        .iter()
                        .any(|tier| tier == "fast" || tier == "priority")
                })
            },
            |tiers| {
                tiers
                    .iter()
                    .any(|tier| tier["id"] == "priority" || tier["id"] == "fast")
            },
        );
        if fuzukue_v3::AgentRun::external(id) || id.contains("sk-or-") {
            continue;
        }
        let ultrafast = row["serviceTiers"].as_array().map_or_else(
            || {
                row["additionalSpeedTiers"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|t| t == "ultrafast"))
            },
            |v| v.iter().any(|t| t["id"] == "ultrafast"),
        );
        let modalities = row["inputModalities"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t.as_str())
            .filter(|v| matches!(*v, "text" | "image" | "audio"))
            .take(3)
            .map(String::from)
            .collect();
        let upgrade = row["upgrade"]
            .as_str()
            .filter(|u| valid_id(u))
            .map(String::from);
        items.push(ModelOption {
            ultrafast,
            modalities,
            upgrade,
            is_default: row["isDefault"] == true,
            model: id.into(),
            label: label.into(),
            efforts,
            supports_fast,
        });
    }
    Ok(())
}

pub(super) struct Rpc {
    _child: tokio::process::Child,
    #[cfg(unix)]
    _group: super::Group,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    // A concurrent steering request can interrupt a read mid-frame.
    partial: Vec<u8>,
}
impl Rpc {
    pub(super) async fn start(cmd: &mut Command) -> Result<Self> {
        Self::open(cmd, false).await
    }
    pub(super) async fn open(cmd: &mut Command, live_settings: bool) -> Result<Self> {
        let mut child = cmd.spawn().context("Could not start Codex")?;
        #[cfg(unix)]
        let _group = super::Group(
            child
                .id()
                .and_then(|pid| rustix::process::Pid::from_raw(pid as i32)),
        );
        #[cfg(windows)]
        let _job = super::windows::attach(&child)?;
        let mut rpc = Rpc {
            input: child.stdin.take().context("missing CLI input")?,
            output: BufReader::new(child.stdout.take().context("missing CLI output")?),
            partial: Vec::new(),
            _child: child,
            #[cfg(unix)]
            _group,
            #[cfg(windows)]
            _job,
        };
        let mut hello = json!({"clientInfo":{"name":"fuzukue-v3","version":"3.0.0"}});
        if live_settings {
            hello["capabilities"] = json!({"experimentalApi":true});
        }
        rpc.call(1, "initialize", hello).await?;
        rpc.send(json!({"method":"initialized","params":{}}))
            .await?;
        Ok(rpc)
    }
    pub(super) async fn send(&mut self, body: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&body)?;
        line.push(b'\n');
        self.input.write_all(&line).await?;
        Ok(())
    }
    pub(super) async fn call(&mut self, id: u32, method: &str, params: Value) -> Result<Value> {
        self.send(json!({"id":id,"method":method,"params":params}))
            .await?;
        loop {
            let mut message = self.read(false).await?;
            if message["id"] == id {
                if !message["error"].is_null() {
                    return Err(super::stream::failure(&message["error"]));
                }
                ensure!(message["result"].is_object(), "Codex RPC failed");
                return Ok(message["result"].take());
            }
        }
    }
    pub(super) async fn read(&mut self, live: bool) -> Result<Value> {
        const LIMIT: usize = 5 * 1024 * 1024;
        (&mut self.output)
            .take((LIMIT - self.partial.len()) as u64)
            .read_until(b'\n', &mut self.partial)
            .await?;
        ensure!(
            self.partial.last() == Some(&b'\n'),
            "Incomplete Codex response"
        );
        let message: Value = serde_json::from_slice(&self.partial)
            .map_err(|_| anyhow::anyhow!("Invalid Codex frame"))?;
        self.partial.clear();
        ensure!(
            message["id"].is_null()
                || message["method"].is_null()
                || (live && message["method"] == "item/tool/call"),
            "Unexpected Codex request"
        );
        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_is_an_explicit_model_capability() -> Result<()> {
        let mut options = vec![];
        append(
            &mut options,
            &json!({"data":[
                {"model":"current","serviceTiers":[{"id":"priority","name":"Fast"}]},
                {"model":"old","additionalSpeedTiers":["fast"]},
                {"model":"other","serviceTiers":[{"id":"ultra","name":"Ultrafast"}]},
                {"model":"missing"}, {"model":"private","hidden":true,"additionalSpeedTiers":["fast"]}
            ]}),
        )?;
        assert_eq!(
            options.iter().map(|m| m.supports_fast).collect::<Vec<_>>(),
            [true, true, false, false]
        );
        Ok(())
    }

    #[test]
    fn tighter_window_owns_its_reset_and_no_credits_are_counted() -> Result<()> {
        let mut response = json!({
            "ordinaryUsageAllowed":true,
            "rateLimits":{
                "primary":{"usedPercent":24,"resetsAt":300},
                "secondary":{"usedPercent":81,"resetsAt":200},
                "credits":{"hasCredits":false,"unlimited":false},
                "individualLimit":{"limit":"unlimited","remainingPercent":100}
            },
            "rateLimitsByLimitId":{"other":{"primary":{"usedPercent":100}}}
        });
        assert_eq!(
            limits(&response)?,
            CodexLimits {
                enabled: true,
                remaining: Some(19),
                resets_at: 200,
                ..Default::default()
            }
        );
        response["rateLimits"]["secondary"] = Value::Null;
        let snapshot = limits(&response)?;
        assert_eq!((snapshot.remaining, snapshot.resets_at), (Some(76), 300));
        response["rateLimitsByLimitId"]["codex"] = json!({"secondary":{"usedPercent":10}});
        let snapshot = limits(&response)?;
        assert_eq!((snapshot.remaining, snapshot.resets_at), (Some(90), 0));
        Ok(())
    }

    #[test]
    fn explicit_denials_and_exhaustion_survive_past_resets() -> Result<()> {
        for snapshot in [
            json!({"spendControlReached":true}),
            json!({"rateLimitReachedType":"workspace_member_usage_limit_reached"}),
            json!({"individualLimit":{"limit":"4.0","remainingPercent":0}}),
        ] {
            let mut body = json!({"ordinaryUsageAllowed":true,"rateLimits":snapshot});
            body["rateLimits"]["primary"] = json!({"usedPercent":2,"resetsAt":1});
            assert!(limits(&body)?.blocked);
        }
        assert!(
            limits(&json!({"ordinaryUsageAllowed":false,"rateLimits":{"primary":{}}}))?.blocked
        );
        let exhausted = limits(&json!({
            "rateLimits":{
                "primary":{"usedPercent":100,"resetsAt":1},
                "secondary":{"usedPercent":101,"resetsAt":2},
                "credits":{"hasCredits":true,"unlimited":true}
            },
            "rateLimitResetCredits":{"availableCount":4}
        }))?;
        assert!(exhausted.blocked);
        assert_eq!((exhausted.remaining, exhausted.resets_at), (Some(0), 2));
        Ok(())
    }

    #[test]
    fn missing_permission_or_malformed_windows_cannot_signal_recovery() {
        for response in [
            json!({}),
            json!({"ordinaryUsageAllowed":true,"rateLimits":{}}),
            json!({"ordinaryUsageAllowed":null,"rateLimits":{"primary":{"usedPercent":0,"resetsAt":1}}}),
            json!({"rateLimits":{"secondary":{"usedPercent":2},"spendControlReached":false}}),
            json!({"ordinaryUsageAllowed":true,"rateLimits":{"primary":{"usedPercent":-1}}}),
            json!({"ordinaryUsageAllowed":true,"rateLimits":{"primary":{"usedPercent":10},"secondary":{}}}),
        ] {
            assert!(limits(&response).is_err());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn read_is_stateless_does_not_start_a_turn_and_redacts_rpc_errors() -> Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = tempfile::tempdir()?;
        let cli = dir.path().join("mock-codex");
        fs::write(
            &cli,
            r#"#!/usr/bin/env python3
import json, sys
from pathlib import Path
assert sys.argv[1:4] == ["app-server","--listen","stdio://"]
assert not any("mcp_servers" in arg for arg in sys.argv)
assert not list(Path.cwd().iterdir())
def read(method):
    line = sys.stdin.readline()
    assert "private marker" not in line
    request = json.loads(line)
    assert request["method"] == method
    return request
init = read("initialize")
print(json.dumps({"id":init["id"],"result":{}}), flush=True)
read("initialized")
request = read("account/rateLimits/read")
assert request["params"] == {"excludeResetCreditDetails": True}
state = Path(__file__).with_name("reads")
n = int(state.read_text()) if state.exists() else 0
state.write_text(str(n + 1))
if n == 2:
    result = {"error":{"message":"account secret"}}
else:
    result = {"result":{"ordinaryUsageAllowed":n == 1,
                        "rateLimits":{"primary":{"usedPercent":20,"resetsAt":1}}}}
print(json.dumps({"id":request["id"],**result}), flush=True)
"#,
        )?;
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700))?;
        let config = Config::codex(cli)
            .with_slots(1)?
            .with_memory("private marker".into());
        assert!(config.codex_limits().await?.blocked);
        assert!(!config.codex_limits().await?.blocked);
        let error = config.codex_limits().await.unwrap_err();
        assert!(!format!("{error:#}").contains("account secret"));
        assert_eq!(fs::read_to_string(dir.path().join("reads"))?, "3");
        Ok(())
    }
}
