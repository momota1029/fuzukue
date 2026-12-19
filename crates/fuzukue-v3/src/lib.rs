//! One folder per endpoint. State tokens are scoped to a document.
pub mod layout;
pub mod memory;
pub mod replica;
pub mod wire;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const DIALOGUE: &str = ":dialogue";

/// Conversation keys can never be legal manuscript filenames.
pub fn is_dialogue(key: &str) -> bool {
    key == DIALOGUE
        || key
            .strip_prefix(":dialogue:")
            .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Thread {
    pub key: String,
    pub title: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub name: String,
    pub sha256: String,
    #[serde(default)]
    pub bytes: Option<[usize; 2]>,
    #[serde(default)]
    pub attachment: Option<String>,
}
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub app_id: String,
    pub known: Known,
    pub selected: Vec<Selection>,
}
pub type Files = BTreeMap<String, String>;
pub fn stamp(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    MemorySpace,
    MemoryIds,
    MemoryExport {
        ids: Vec<String>,
    },
    MemoryImport {
        records: Vec<Value>,
    },
    List,
    CreateThread,
    RenameThread {
        file: String,
        previous: String,
        title: String,
    },
    Create {
        file: String,
        source: String,
    },
    Sync {
        file: String,
        #[serde(default)]
        app_id: String,
        #[serde(default)]
        known: Known,
    },
    Save {
        file: String,
        base: String,
        source: String,
    },
    State {
        file: String,
        #[serde(default)]
        app_id: String,
        base: String,
        state: Vec<String>,
    },
    Ask {
        file: String,
        app: Option<String>,
        #[serde(default)]
        scope: Option<Scope>,
        message: String,
        id: String,
    },
    Proposal {
        file: String,
        id: String,
    },
    Place {
        file: String,
        base: String,
        revision: u64,
        page: usize,
        panel: usize,
        x: u32,
        y: u32,
    },
    View {
        file: String,
        base: String,
        page: usize,
        previous: Option<u64>,
    },
    Export {
        file: String,
        base: String,
        inputs: String,
        format: String,
    },
    Import {
        file: String,
        name: String,
        bytes: String,
    },
    Image {
        file: String,
        name: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Reply {
    MemorySpace {
        key: String,
    },
    MemoryIds {
        ids: Vec<String>,
    },
    Records {
        records: Vec<Value>,
    },
    Files {
        files: Vec<String>,
        demo: bool,
        #[serde(default)]
        threads: Vec<Thread>,
    },
    Thread {
        thread: Thread,
    },
    Snapshot(Box<Snapshot>),
    Saved {
        revision: String,
    },
    Accepted,
    Proposal {
        source: String,
    },
    Conflict,
    View(View),
    Export {
        bytes: String,
    },
    Imported {
        name: String,
    },
    Image {
        bytes: String,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Known {
    pub source: String,
    pub app: String,
    pub chat: String,
    pub inputs: String,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub known: Known,
    pub source: Option<String>,
    pub app: Option<Vec<String>>,
    pub chat: Option<Vec<Turn>>,
    pub inputs: Option<Files>,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Turn {
    pub id: String,
    pub base: String,
    #[serde(default)]
    pub manuscript: String,
    #[serde(default)]
    pub document_edit: bool,
    pub message: String,
    pub reply: String,
    pub phase: Phase,
    pub tasks: Vec<Worker>,
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Planning,
    Running,
    Synthesizing,
    Done,
    Proposed,
    Failed,
}
impl Phase {
    pub fn active(self) -> bool {
        matches!(self, Self::Planning | Self::Running | Self::Synthesizing)
    }
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Worker {
    pub task: String,
    pub started: bool,
    pub report: Option<String>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct View {
    pub revision: u64,
    pub page: usize,
    pub count: usize,
    pub info: String,
    pub frame: Value,
}
