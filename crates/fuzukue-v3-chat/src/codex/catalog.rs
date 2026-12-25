//! Fetch the same public model list as v2. This short-lived CLI gets no
//! manuscript, memory, history, MCP configuration or chat prompt.
use super::{configure_cli, Config};
use crate::models::{valid_effort, valid_id};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
};

type Entry = (String, String, Vec<String>);

impl Config {
    pub async fn catalog(&self) -> Result<Vec<Entry>> {
        if self.executable.is_none() {
            return Ok(Vec::new());
        }
        tokio::time::timeout(Duration::from_secs(12), self.load_catalog())
            .await
            .context("Codex model list timed out")?
    }

    async fn load_catalog(&self) -> Result<Vec<Entry>> {
        let path = self.executable.as_ref().context("no CLI")?;
        ensure!(path.is_absolute(), "Codex needs an absolute executable");
        #[cfg(windows)]
        ensure!(
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe")),
            "Select a native Codex .exe"
        );
        let _slot = self.slots.acquire().await?;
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
        let mut rpc = Rpc::start(&mut cmd).await?;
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

fn append(items: &mut Vec<Entry>, page: &Value) -> Result<()> {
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
        if row["hidden"] == true || items.iter().any(|(key, _, _)| key == id) {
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
        items.push((id.into(), label.into(), efforts));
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
        rpc.call(
            1,
            "initialize",
            json!({"clientInfo":{"name":"fuzukue-v3","version":"3.0.0"}}),
        )
        .await?;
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
            let mut message = self.read().await?;
            if message["id"] == id {
                if !message["error"].is_null() {
                    return Err(super::stream::failure(&message["error"]));
                }
                ensure!(message["result"].is_object(), "Codex RPC failed");
                return Ok(message["result"].take());
            }
        }
    }
    pub(super) async fn read(&mut self) -> Result<Value> {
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
            message["id"].is_null() || message["method"].is_null(),
            "Unexpected Codex request"
        );
        Ok(message)
    }
}
