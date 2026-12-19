//! Each workspace owns its desk process. Application diagnostics keep its last revision
//! alive. A transport failure invalidates the ordered stream.
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{bail, ensure, Context as _, Result};
use serde::{Deserialize, Serialize};
use smol::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    process::{Child, ChildStdout},
    Timer,
};

const REQUEST_LIMIT: usize = 4 * 1024 * 1024;
const RESPONSE_LIMIT: usize = 8 * 1024 * 1024;

pub(super) fn binary() -> Option<PathBuf> {
    env::var_os("FUZUKUE_YUMARK_APP")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Frame {
    pub revision: u64,
    pub screen: Vec<Node>,
    #[serde(default)]
    pub tools: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Node {
    Workspace {
        children: Vec<Node>,
    },
    Inbox {
        id: String,
        title: String,
        children: Vec<Node>,
    },
    Column {
        id: String,
        children: Vec<Node>,
    },
    Row {
        id: String,
        children: Vec<Node>,
    },
    Text {
        text: String,
    },
    // Action arguments stay in the process that produced this revision.
    Button {
        id: String,
        action: String,
        title: String,
    },
    Editor {
        id: String,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
    },
}

impl Node {
    pub(super) fn children(&self) -> Option<&[Node]> {
        match self {
            Self::Column { children, .. }
            | Self::Row { children, .. }
            | Self::Workspace { children }
            | Self::Inbox { children, .. } => Some(children),
            _ => None,
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request<'a> {
    Reload {
        source: &'a str,
    },
    Click {
        revision: u64,
        id: &'a str,
    },
    Edit {
        revision: u64,
        id: &'a str,
        value: &'a str,
    },
    Call {
        revision: u64,
        name: &'a str,
        arguments: &'a serde_json::Map<String, serde_json::Value>,
    },
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Reply {
    Screen(Frame),
    Diagnostic { error: String },
}

pub(super) struct Engine {
    child: Child,
    output: BufReader<ChildStdout>,
    diagnostics: smol::Task<String>,
}

impl Engine {
    pub(super) fn start(binary: &Path) -> Result<Self> {
        ensure!(
            binary.is_absolute() && binary.is_file(),
            "invalid FUZUKUE_YUMARK_APP path · {}",
            binary.display()
        );
        let mut command = Command::new(binary);
        command
            .arg("desk")
            .current_dir(binary.parent().context("yumark-app directory")?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let mut child = smol::process::Command::from(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .reap_on_drop(true)
            .spawn()
            .with_context(|| format!("cannot start yumark-app desk · {}", binary.display()))?;
        let output = BufReader::new(child.stdout.take().context("yumark-app stdout")?);
        let mut stderr = child.stderr.take().context("yumark-app stderr")?;
        // Drain even after the retained prefix so a full pipe cannot block a reply.
        let diagnostics = smol::spawn(async move {
            let mut log = Vec::new();
            let _ = (&mut stderr).take(4096).read_to_end(&mut log).await;
            let _ = smol::io::copy(stderr, smol::io::sink()).await;
            String::from_utf8_lossy(&log).trim().to_owned()
        });
        Ok(Self {
            child,
            output,
            diagnostics,
        })
    }

    pub(super) async fn reload(&mut self, source: &str) -> Result<Result<Frame, String>> {
        self.request(Request::Reload { source }).await
    }

    pub(super) async fn click(&mut self, revision: u64, id: &str) -> Result<Result<Frame, String>> {
        self.request(Request::Click { revision, id }).await
    }

    pub(super) async fn edit(
        &mut self,
        revision: u64,
        id: &str,
        value: &str,
    ) -> Result<Result<Frame, String>> {
        self.request(Request::Edit {
            revision,
            id,
            value,
        })
        .await
    }

    pub(super) async fn call(
        &mut self,
        revision: u64,
        name: &str,
        arguments: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Result<Frame, String>> {
        self.request(Request::Call {
            revision,
            name,
            arguments,
        })
        .await
    }

    async fn request(&mut self, request: Request<'_>) -> Result<Result<Frame, String>> {
        let text = match &request {
            Request::Reload { source } => source,
            Request::Click { id, .. } => id,
            Request::Edit { value, .. } => value,
            Request::Call { name, .. } => name,
        };
        // Check both the raw text and its escaped JSON representation. No
        // bytes have been sent on rejection, so the previous frame is usable.
        let too_large = "yumark-app request exceeds 4 MiB";
        if text.len() > REQUEST_LIMIT {
            return Ok(Err(too_large.into()));
        }
        let mut bytes = serde_json::to_vec(&request)?;
        bytes.push(b'\n');
        if bytes.len() > REQUEST_LIMIT {
            return Ok(Err(too_large.into()));
        }

        // Restore stdin only after consuming a full response. Cancellation
        // must not let a later request pick up a stale response.
        let mut input = self
            .child
            .stdin
            .take()
            .context("yumark-app stream closed")?;
        let output = &mut self.output;
        let exchange = async {
            input.write_all(&bytes).await.context("yumark-app write")?;
            input.flush().await.context("yumark-app flush")?;
            let mut line = Vec::new();
            output
                .take(RESPONSE_LIMIT as u64 + 1)
                .read_until(b'\n', &mut line)
                .await
                .context("yumark-app read")?;
            parse_reply(&line)
        };
        let deadline = async {
            Timer::after(Duration::from_secs(30)).await;
            bail!("yumark-app desk did not respond within 30 seconds")
        };
        let result = smol::future::race(exchange, deadline).await;
        match result {
            Ok(reply) => {
                self.child.stdin = Some(input);
                Ok(reply)
            }
            Err(error) => {
                drop(input);
                let _ = self.child.kill();
                let log = smol::future::race(&mut self.diagnostics, async {
                    Timer::after(Duration::from_millis(250)).await;
                    String::new()
                })
                .await;
                if log.is_empty() {
                    Err(error)
                } else {
                    bail!("{error:#} · {log}")
                }
            }
        }
    }
}

fn parse_reply(line: &[u8]) -> Result<Result<Frame, String>> {
    ensure!(
        line.len() <= RESPONSE_LIMIT,
        "yumark-app reply exceeds 8 MiB"
    );
    ensure!(
        line.last() == Some(&b'\n'),
        "yumark-app closed before a complete reply"
    );
    match serde_json::from_slice(line).context("invalid yumark-app JSON reply")? {
        Reply::Screen(frame) => Ok(Ok(frame)),
        Reply::Diagnostic { error } => Ok(Err(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_replies_are_transport_errors() {
        for bytes in [
            b"".as_slice(),
            b"{\"error\":\"cut off\"}",
            b"{}\n",
            b"{\"revision\":1,\"screen\":[],\"error\":\"ambiguous\"}\n",
            b"{\"revision\":1,\"screen\":[{\"kind\":\"unknown\"}]}\n",
        ] {
            assert!(parse_reply(bytes).is_err(), "{bytes:?}");
        }
        assert!(parse_reply(&vec![b' '; RESPONSE_LIMIT + 1])
            .unwrap_err()
            .to_string()
            .contains("8 MiB"));
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_reload_keeps_the_previous_screen_clickable() -> Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt as _};
        let dir = tempfile::tempdir()?;
        let binary = dir.path().join("desk-test");
        fs::write(
            &binary,
            r#"#!/bin/sh
set -eu
test "$1" = desk
request() {
    IFS= read -r line
    printf '%s\n' "$line" >> requests
}
request
echo '{"revision":7,"screen":[{"kind":"button","id":"go","action":"run","args":["value"],"title":"Go"}]}'
request
echo '{"error":"unknown name"}'
request
echo '{"revision":8,"screen":[{"kind":"editor","id":"draft","value":"ok"}]}'
"#,
        )?;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700))?;
        smol::block_on(async {
            let mut engine = Engine::start(&binary)?;
            let frame = engine.reload("文\n\"a\"").await?.unwrap();
            assert_eq!(frame.revision, 7);
            assert!(matches!(&frame.screen[..], [Node::Button {id, ..}] if id == "go"));
            let escaped = "\n".repeat(REQUEST_LIMIT / 2);
            assert!(engine
                .reload(&escaped)
                .await?
                .unwrap_err()
                .contains("4 MiB"));
            assert_eq!(engine.reload("bad").await?.unwrap_err(), "unknown name");
            let next = engine.click(frame.revision, "go").await?.unwrap();
            assert_eq!(next.revision, 8);
            assert!(matches!(&next.screen[..], [Node::Editor {value,..}] if value == "ok"));
            let requests = fs::read_to_string(dir.path().join("requests"))?;
            let sent = requests
                .lines()
                .map(serde_json::from_str::<serde_json::Value>)
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(
                sent,
                [
                    serde_json::json!({"op":"reload","source":"文\n\"a\""}),
                    serde_json::json!({"op":"reload","source":"bad"}),
                    serde_json::json!({"op":"click","revision":7,"id":"go"}),
                ]
            );
            Ok(())
        })
    }
}
