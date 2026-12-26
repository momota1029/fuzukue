//! Host-owned, fully specified queries. The model only sees the public
//! descriptors and can never choose the binary, arguments or MCP parameters.
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{
    collections::HashSet,
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
};

const MANIFEST: u64 = 64 * 1024;
const FRAME: u64 = 128 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub(super) id: String,
    pub(super) category: String,
    pub(super) description: String,
    executable: PathBuf,
    #[serde(default)]
    args: Vec<String>,
    mcp: Option<Call>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    name: String,
    #[serde(default)]
    arguments: Map<String, Value>,
}

fn identifier(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

pub(super) fn load(grants: &[String]) -> Result<Vec<Entry>> {
    if grants.iter().all(|s| s == "tests") {
        return Ok(vec![]);
    }
    ensure!(
        env::var_os("FUZUKUE_DEVELOPMENT_NETWORK").is_none_or(|v| v == "1"),
        "外部ツールを使用するにはサーバーの開発用通信を許可してください"
    );
    let path = env::var_os("FUZUKUE_WORKER_TOOLS")
        .context("サーバーに FUZUKUE_WORKER_TOOLS が設定されていません")?;
    load_file(Path::new(&path), grants)
}

fn load_file(path: &Path, grants: &[String]) -> Result<Vec<Entry>> {
    ensure!(
        path.is_absolute()
            && path
                .symlink_metadata()
                .is_ok_and(|meta| meta.is_file() && crate::providers::editor::plain(&meta)),
        "FUZUKUE_WORKER_TOOLS には通常ファイルの絶対パスが必要です"
    );
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MANIFEST + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MANIFEST,
        "外部ツール設定は 64 KiB 以内で指定してください"
    );
    let mut entries: Vec<Entry> = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("外部ツールの設定形式を確認してください"))?;
    entries.retain(|e| grants.contains(&e.category));
    let mut ids = HashSet::new();
    for entry in &entries {
        ensure!(
            matches!(
                entry.category.as_str(),
                "browser" | "desktop" | "github" | "mcp"
            ) && identifier(&entry.id)
                && entry.id != "tests"
                && ids.insert(&entry.id)
                && !entry.description.trim().is_empty()
                && entry.description.len() <= 512
                && !entry.description.chars().any(char::is_control)
                && entry.args.len() <= 64
                && entry.args.iter().all(|a| !a.contains('\0'))
                && entry.executable.is_absolute()
                && entry.executable.is_file()
                && (entry.category != "mcp" || entry.mcp.is_some())
                && entry.mcp.as_ref().is_none_or(|call| identifier(&call.name)),
            "外部ツールの ID、説明、実行ファイル、引数、MCP 設定を確認してください"
        );
        #[cfg(windows)]
        ensure!(
            entry
                .executable
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
            "Windows では外部ツールに .exe を指定してください"
        );
    }
    ensure!(
        entries.len() <= 32,
        "担当に公開できる外部ツールは 32 件までです"
    );
    for grant in grants {
        ensure!(
            grant == "tests" || entries.iter().any(|e| &e.category == grant),
            "選択した外部ツールの設定がサーバー側にありません"
        );
    }
    Ok(entries)
}

impl Entry {
    pub(super) async fn observe(&self) -> Result<String> {
        let scratch = tempfile::Builder::new()
            .prefix("fz-worker-tool-")
            .tempdir()?;
        let mut command = Command::new(&self.executable);
        command
            .args(&self.args)
            .current_dir(scratch.path())
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for key in ["HOME", "USERPROFILE", "TMPDIR", "TEMP", "TMP"] {
            command.env(key, scratch.path());
        }
        if let Some(path) = env::var_os("PATH") {
            let dirs = env::split_paths(&path).filter(|p| p.is_absolute());
            command.env("PATH", env::join_paths(dirs)?);
        }
        for key in [
            "LANG",
            "SystemRoot",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramData",
        ] {
            if let Some(value) = env::var_os(key) {
                command.env(key, value);
            }
        }
        if self.category == "desktop" {
            for key in [
                "DISPLAY",
                "XAUTHORITY",
                "WAYLAND_DISPLAY",
                "XDG_RUNTIME_DIR",
            ] {
                if let Some(value) = env::var_os(key) {
                    command.env(key, value);
                }
            }
        }
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command.spawn().context("外部ツールを起動できません")?;
        #[cfg(unix)]
        let _group = crate::codex::Group(
            child
                .id()
                .and_then(|pid| rustix::process::Pid::from_raw(pid as i32)),
        );
        #[cfg(windows)]
        let _job = crate::codex::windows::attach(&child)?;
        let stdin = child.stdin.take().context("Missing stdin")?;
        let stdout = child.stdout.take().context("Missing stdout")?;
        let mut text = tokio::time::timeout(Duration::from_secs(20), async {
            if let Some(call) = &self.mcp {
                let value = call.request(stdin, stdout).await?;
                let _ = child.start_kill();
                child.wait().await?;
                return Ok(value);
            }
            drop(stdin);
            let mut data = Vec::new();
            stdout.take(FRAME + 1).read_to_end(&mut data).await?;
            ensure!(
                data.len() as u64 <= FRAME,
                "外部ツールの応答が 128 KiB を超えました"
            );
            ensure!(
                child.wait().await?.success(),
                "外部ツールの実行に失敗しました"
            );
            String::from_utf8(data)
                .map_err(|_| anyhow::anyhow!("外部ツールの応答には UTF-8 が必要です"))
        })
        .await
        .context("外部ツールの応答が 20 秒を超えました")??;
        text.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
        if text.len() > 8192 {
            let mut end = 8192;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            text.push_str("…");
        }
        ensure!(
            !text.trim().is_empty(),
            "外部ツールの応答にテキストがありません"
        );
        Ok(text)
    }
}

impl Call {
    async fn request(&self, mut stdin: ChildStdin, stdout: ChildStdout) -> Result<String> {
        let mut reader = BufReader::new(stdout);
        send(
            &mut stdin,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":"2025-06-18","capabilities":{},
                "clientInfo":{"name":"fuzukue","version":env!("CARGO_PKG_VERSION")}
            }}),
        )
        .await?;
        let init = receive(&mut reader, 1).await?;
        ensure!(
            matches!(
                init["protocolVersion"].as_str(),
                Some("2025-06-18" | "2025-03-26" | "2024-11-05")
            ) && init["capabilities"]["tools"].is_object(),
            "MCP サーバーのツールに接続できません"
        );
        send(
            &mut stdin,
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        )
        .await?;
        send(
            &mut stdin,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
                "name":self.name,"arguments":self.arguments
            }}),
        )
        .await?;
        let result = receive(&mut reader, 2).await?;
        ensure!(
            result["isError"].as_bool() != Some(true),
            "MCP ツールの実行に失敗しました"
        );
        let text = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if text.is_empty() && result["structuredContent"].is_object() {
            return Ok(result["structuredContent"].to_string());
        }
        Ok(text)
    }
}

async fn send(stdin: &mut ChildStdin, frame: Value) -> Result<()> {
    stdin.write_all(frame.to_string().as_bytes()).await?;
    stdin.write_all(b"\n").await?;
    stdin.flush().await?;
    Ok(())
}

async fn receive(reader: &mut BufReader<ChildStdout>, id: u64) -> Result<Value> {
    for _ in 0..=8 {
        let mut bytes = Vec::new();
        (&mut *reader)
            .take(FRAME + 1)
            .read_until(b'\n', &mut bytes)
            .await?;
        ensure!(
            bytes.len() as u64 <= FRAME && bytes.ends_with(b"\n"),
            "MCP 応答のサイズまたは改行を確認してください"
        );
        let mut frame: Value = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("MCP 応答が正しい JSON ではありません"))?;
        ensure!(frame["jsonrpc"] == "2.0", "無効な MCP 応答です");
        if frame.get("id").is_none() && frame["method"].is_string() {
            continue;
        }
        ensure!(
            frame["id"] == id
                && frame["result"].is_object()
                && frame.get("error").is_none()
                && frame.get("method").is_none(),
            "MCP 要求に失敗しました"
        );
        return Ok(frame["result"].take());
    }
    anyhow::bail!("MCP の通知数が上限を超えました")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sample(command: &str) -> Value {
        json!({"id":"public","category":"github","description":"Public details",
            "executable":"/bin/sh","args":["-c",command]})
    }

    #[tokio::test]
    async fn only_selected_and_fixed_queries_are_available() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("manifest.json");
        let grants = ["github".to_owned()];
        // macOS may resolve /var to /private/var in the working directory.
        let one = sample(
            "test -z \"$OPENROUTER_API_KEY$GITHUB_TOKEN\" && test \"$HOME\" -ef . && echo ok",
        );
        let mut other = sample("exit 1");
        other["category"] = json!("browser");
        fs::write(&path, json!([one, other]).to_string())?;
        let entries = load_file(&path, &grants)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].observe().await?, "ok\n");
        assert!(load_file(&path, &["desktop".to_owned()]).is_err());
        fs::write(&path, json!([one, one]).to_string())?;
        assert!(load_file(&path, &grants).is_err());
        let mut invalid = one;
        invalid["executable"] = json!("relative");
        fs::write(&path, json!([invalid]).to_string())?;
        assert!(load_file(&path, &grants).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn mcp_query_uses_only_pinned_arguments_and_ignores_notifications() -> Result<()> {
        let mut sample = sample(
            r#"set -eu
IFS= read -r init
case "$init" in *initialize*) ;; *) exit 1;; esac
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}}'
IFS= read -r ready
case "$ready" in *notifications/initialized*) ;; *) exit 1;; esac
IFS= read -r query
case "$query" in *tools/call*) ;; *) exit 1;; esac
case "$query" in *"pinned"*) ;; *) exit 1;; esac
echo '{"jsonrpc":"2.0","method":"notifications/message","params":{"data":"ignore"}}'
echo '{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"accepted"}]}}'
"#,
        );
        sample["category"] = json!("mcp");
        sample["mcp"] = json!({"name":"summary","arguments":{"source":"pinned"}});
        let tool: Entry = serde_json::from_value(sample)?;
        assert_eq!(tool.observe().await?, "accepted");
        Ok(())
    }

    #[tokio::test]
    async fn bounded_output_and_failure_never_echo_private_diagnostics() -> Result<()> {
        let tool: Entry = serde_json::from_value(sample("echo private; echo private >&2; exit 1"))?;
        assert!(!format!("{:#}", tool.observe().await.unwrap_err()).contains("private"));
        let tool: Entry = serde_json::from_value(sample("printf '%09000d' 1"))?;
        let result = tool.observe().await?;
        assert!(result.ends_with('…') && result.len() == 8195);
        let tool: Entry = serde_json::from_value(sample("printf '%0140000d' 1"))?;
        assert!(tool.observe().await.is_err());
        Ok(())
    }
}
