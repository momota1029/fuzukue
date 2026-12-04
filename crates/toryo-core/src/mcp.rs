//! Explicit per-job MCP server configuration. No server is started by this module.
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A server launched by an adapter using stdio, within the job's execution boundary.
/// Values are persisted with the job; do not put secrets in this configuration.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct McpServer {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

/// Ordered, explicit selection for a job. An empty selection exposes no servers.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct McpSnapshot {
    servers: Vec<McpServer>,
}

impl McpSnapshot {
    /// Reject ambiguous names and values that cannot be passed to a process.
    pub fn new(servers: Vec<McpServer>) -> Result<Self, crate::Error> {
        let mut names = BTreeSet::new();
        for server in &servers {
            if server.name.is_empty()
                || server.name.contains('\0')
                || !names.insert(&server.name)
                || server.command.is_empty()
                || server.command.contains('\0')
                || server.args.iter().any(|s| s.contains('\0'))
                || server
                    .env
                    .iter()
                    .any(|(k, v)| k.is_empty() || k.contains(['\0', '=']) || v.contains('\0'))
            {
                return Err(crate::Error::InvalidInput);
            }
        }
        Ok(Self { servers })
    }

    pub fn servers(&self) -> &[McpServer] {
        &self.servers
    }
}

impl<'de> Deserialize<'de> for McpSnapshot {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            servers: Vec<McpServer>,
        }
        let wire = Wire::deserialize(deserializer)?;
        Self::new(wire.servers).map_err(serde::de::Error::custom)
    }
}
