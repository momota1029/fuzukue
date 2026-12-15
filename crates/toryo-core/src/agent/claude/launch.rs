//! Construction of the documented Claude Code CLI invocation.

use crate::AgentMcpConnection;
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, process::Command};

/// A Claude Code permission mode, using the CLI's own terminology.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ClaudePermissionMode {
    #[serde(rename = "acceptEdits")]
    AcceptEdits,
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "bypassPermissions")]
    BypassPermissions,
    #[serde(rename = "manual")]
    Manual,
    #[serde(rename = "dontAsk")]
    DontAsk,
    #[serde(rename = "plan")]
    Plan,
}

impl ClaudePermissionMode {
    pub(super) fn argument(self) -> &'static str {
        match self {
            Self::AcceptEdits => "acceptEdits",
            Self::Auto => "auto",
            Self::BypassPermissions => "bypassPermissions",
            Self::Manual => "manual",
            Self::DontAsk => "dontAsk",
            Self::Plan => "plan",
        }
    }
}

/// Options for one CLI process. Connection credentials are transient.
/// Claude expands the scoped MCP connection from the process environment.
#[derive(Clone, Default)]
pub struct ClaudeLaunch {
    pub model: String,
    pub resume: Option<String>,
    /// None leaves the user's Claude Code permission setting in effect.
    pub permission_mode: Option<ClaudePermissionMode>,
    /// Apply Claude's built-in restricted mode for the job's tool access.
    pub restricted: bool,
    /// Exclude project and local configuration from a mail-enabled desk.
    pub user_settings_only: bool,
    /// Deny tool requests that require an interactive approval.
    pub unattended: bool,
    /// Request native tool permission decisions over the CLI's JSON stream.
    pub prompt_on_stdio: bool,
    pub effort: Option<String>,
    pub no_session_persistence: bool,
    pub mcp: Option<AgentMcpConnection>,
    /// Name of the host's MCP server. Defaults to "toryo".
    pub mcp_name: Option<&'static str>,
    pub extra_mcp_servers: serde_json::Map<String, serde_json::Value>,
    pub extra_mcp_env: std::collections::BTreeMap<String, String>,
    /// Disable built-in tools for a desk that only uses the host MCP server.
    pub mcp_only: bool,
    /// Fully qualified MCP tools approved by the host for this launch.
    pub allowed_mcp_tools: Vec<String>,
    /// Additional trusted instructions for the current job.
    pub system_prompt_file: Option<PathBuf>,
}

impl std::fmt::Debug for ClaudeLaunch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ClaudeLaunch")
            .field("model", &self.model)
            .field("resume", &self.resume)
            .field("permission_mode", &self.permission_mode)
            .field("restricted", &self.restricted)
            .field("unattended", &self.unattended)
            .field("effort", &self.effort)
            .field("no_session_persistence", &self.no_session_persistence)
            .field("mcp", &self.mcp.as_ref().map(|_| "[redacted]"))
            .field("allowed_mcp_tools", &self.allowed_mcp_tools)
            .field("system_prompt_file", &self.system_prompt_file)
            .finish()
    }
}

impl ClaudeLaunch {
    /// Apply flags and transient connection environment to an existing command.
    /// The caller supplies input through stdin and must supervise the process tree.
    pub fn apply(&self, command: &mut Command) -> Result<(), crate::Error> {
        if self.model.trim().is_empty() || self.model.contains('\0')
            || self.resume.as_deref().is_some_and(|id| !valid_session_id(id))
        {
            return Err(crate::Error::InvalidInput);
        }
        command.args([
            "-p", "--input-format", "stream-json", "--output-format", "stream-json",
            "--verbose", "--include-partial-messages", "--replay-user-messages", "--strict-mcp-config",
            "--model", &self.model,
        ]);
        if self.no_session_persistence {
            command.arg("--no-session-persistence");
        }
        if let Some(id) = &self.resume {
            command.args(["--resume", id]);
        }
        if let Some(mode) = self.permission_mode {
            command.args(["--permission-mode", mode.argument()]);
        }
        if self.unattended {
            command.args(["--permission-prompts", "none"]);
        } else if self.prompt_on_stdio {
            command.args(["--permission-prompt-tool", "stdio"]);
        }
        if self.user_settings_only {
            command.args(["--setting-sources", "user"]);
        }
        if self.restricted {
            command.arg("--restricted");
        }
        if let Some(effort) = &self.effort {
            command.args(["--effort", effort]);
        }
        if !self.allowed_mcp_tools.is_empty() {
            command.arg("--allowedTools").arg(self.allowed_mcp_tools.join(","));
        }
        if let Some(path) = &self.system_prompt_file {
            command.arg("--append-system-prompt-file").arg(path);
        }
        // Rebuild on explicit resume so a new job gets its own host instructions.
        if self.system_prompt_file.is_some() || self.resume.is_some() {
            command.args(["--system-prompt-snapshot", "off"]);
        }
        command.env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");
        if self.mcp_only {
            command.args(["--tools", ""]);
        }
        command.envs(&self.extra_mcp_env);
        let mut config = serde_json::json!({"mcpServers":self.extra_mcp_servers});
        if let Some(mcp) = &self.mcp {
            command.env("TORYO_CLAUDE_MCP_URL", &mcp.url);
            command.env("TORYO_CLAUDE_MCP_AUTH", format!("Bearer {}", mcp.bearer));
            config["mcpServers"][self.mcp_name.unwrap_or("toryo")] = serde_json::json!({
                "type":"http","alwaysLoad":true,"url":"${TORYO_CLAUDE_MCP_URL}",
                "headers":{"Authorization":"${TORYO_CLAUDE_MCP_AUTH}"}
            });
        }
        command.arg("--mcp-config").arg(config.to_string());
        Ok(())
    }
}

pub(super) fn valid_session_id(id: &str) -> bool {
    id.len() == 36 && id.bytes().enumerate().all(|(index, byte)| {
        if matches!(index, 8 | 13 | 18 | 23) { byte == b'-' } else { byte.is_ascii_hexdigit() }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_and_auth_are_not_in_the_command_arguments() {
        let launch = ClaudeLaunch {
            model: "haiku".into(),
            resume: Some("eeb6b97c-dd30-46be-8ac4-cd22f4075768".into()),
            permission_mode: None,
            no_session_persistence: false,
            mcp: Some(AgentMcpConnection {
                url: "http://127.0.0.1:1234/mcp".into(),
                bearer: "synthetic-value".into(),
            }),
            ..Default::default()
        };
        let mut command = Command::new("claude");
        launch.apply(&mut command).unwrap();
        let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy()).collect();
        assert!(args.iter().any(|a| a == "--strict-mcp-config"));
        assert!(args.iter().any(|a| a == "--resume"));
        assert!(!args.iter().any(|a| a.contains("synthetic-value") || a.contains("127.0.0.1")));
        assert!(!format!("{launch:?}").contains("synthetic-value"));
        assert!(command.get_envs().any(|(key, value)|
            key == "TORYO_CLAUDE_MCP_AUTH" && value.is_some()));
        assert!(command.get_envs().any(|(key, value)|
            key == "CLAUDE_CODE_DISABLE_AUTO_MEMORY" && value == Some(std::ffi::OsStr::new("1"))));
    }
}
