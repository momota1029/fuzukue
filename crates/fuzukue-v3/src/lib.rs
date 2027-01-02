//! An endpoint can publish several named folders. State tokens are scoped to a document.
pub mod cards;
pub mod guide;
pub mod layout;
pub mod math;
pub mod memory;
pub mod merge;
pub mod migration;
pub mod office;
pub mod replica;
pub mod router;
pub mod routing;
pub mod skills;
mod speed;
pub use speed::FastMode;
pub mod wire;
pub mod yumark_images;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// An edited book must still fit the same document bound as a TeX export.
pub const MANUSCRIPT_BYTES: usize = 4 * 1024 * 1024;
/// The pretty JSON includes the draft and individual source correspondences.
pub const SOURCE_MAP_BYTES: usize = 16 * 1024 * 1024;
/// Leave room for base64 and the JSON envelope in one 32 MiB frame.
pub const INLINE_FILE_BYTES: usize = 20 * 1024 * 1024;
/// An exported PDF may include 32 MiB of original plots plus fonts and text.
/// Such a PDF travels as a bounded binary payload outside the JSON frame.
pub const PDF_BYTES: usize = 64 * 1024 * 1024;
/// A single main.tex (20 MiB), up to 32 MiB of figures, and ZIP headers.
pub const TEX_ZIP_BYTES: usize = 64 * 1024 * 1024;

/// The default folder retains leaf-only keys, including all earlier histories.
pub const PRIMARY: &str = "原稿";
pub fn document_key(path: &str) -> &str {
    match path.split_once('/') {
        Some((PRIMARY, leaf)) if !leaf.contains('/') => leaf,
        _ => path,
    }
}

pub fn leaf(file: &str) -> &str {
    file.rsplit('/').next().unwrap_or(file)
}

/// Private server namespace. Unlike a public folder name this prefix contains
/// a colon, which is never valid in a file picker path.
pub const DRAFT: &str = ":draft/";

pub fn is_draft(file: &str) -> bool {
    file.starts_with(DRAFT)
}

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
    /// Unix milliseconds of the last settled request, independent of archiving.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub completed_at: u64,
    /// Derived from live requests when listing threads.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub running: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    /// Unix milliseconds. Legacy archives have no recorded closing time.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub closed_at: u64,
    /// Unix milliseconds, or zero when no automatic archive is scheduled.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub archive_at: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub research: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub development: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notebook: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    pub key: String,
    pub title: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub folder: bool,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Models {
    pub default: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fast: bool,
    pub rules: Vec<ModelRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ModelRule {
    pub app: String,
    pub condition: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fast: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelOption {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ultrafast: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_default: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modalities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade: Option<String>,
    pub model: String,
    pub label: String,
    pub efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_fast: bool,
}

fn valid_model(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/:[]".contains(&b))
}

/// The existing read-only plan and the upper bound for explicit opt-ins.
pub const DEFAULT_READ_WORKERS: u8 = 4;
pub const MAX_WORKERS: u8 = 12;

/// A turn-local selection. Only these explicit choices can grant another
/// provider access to a dialogue or to the contents of its Git checkout.
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct AgentRun {
    pub front: String,
    pub front_effort: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub front_fast: bool,
    pub guidance: String,
    pub model: String,
    pub effort: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fast: bool,
    /// Zero keeps the ordinary dialogue. Nonzero opts in to Git integration.
    pub workers: u8,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    pub candidates: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reviewer: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reviewer_effort: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reviewer_fast: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub verify: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub economy: bool,
    /// A desktop reservation, with its own Git branch and planning cycle.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub autonomous: bool,
    /// Allow the short work reports of other consenting teams on this root.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cooperate: bool,
}

impl AgentRun {
    pub fn dedicated(&self) -> bool {
        self.workers > 0 || !self.front.is_empty() || Self::external(&self.model)
    }

    pub fn external(model: &str) -> bool {
        model.starts_with("claude:") || model.starts_with("openrouter:")
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        use anyhow::ensure;
        ensure!(
            (self.workers != 0 || self.tools.is_empty())
                && self.tools.iter().enumerate().all(|(i, t)| matches!(
                    t.as_str(),
                    "tests" | "browser" | "desktop" | "github" | "mcp"
                ) && !self.tools[..i].contains(t)),
            "Git の担当に許可するツールを確認してください"
        );
        ensure!(
            self.workers <= MAX_WORKERS
                && self.candidates.len() <= 8
                && (self.workers != 0 || self.candidates.is_empty()),
            "Git の並列数は 1〜{MAX_WORKERS}、モデル候補は 8 件までです"
        );
        ensure!(
            self.guidance.chars().count() <= 1024
                && !self.guidance.contains('\0')
                && (!self.front.is_empty() || self.guidance.is_empty()),
            "応対方針は応対役を選び、1024 文字までで指定してください"
        );
        for (model, effort, fast) in [
            (&self.model, &self.effort, self.fast),
            (&self.reviewer, &self.reviewer_effort, self.reviewer_fast),
            (&self.front, &self.front_effort, self.front_fast),
        ] {
            Models {
                default: model.clone(),
                effort: effort.clone(),
                fast,
                rules: vec![],
            }
            .validate()?;
            ensure!(
                !model.starts_with("claude:") || !matches!(effort.as_str(), "none" | "minimal"),
                "Claude の推論の強さを確認してください"
            );
        }
        ensure!(
            self.workers > 0 || (self.reviewer.is_empty() && !self.verify && !self.economy),
            "レビュー・統合テスト・節約運転には Git の作業先が必要です"
        );
        ensure!(
            self.reviewer.is_empty() || valid_model(&self.reviewer),
            "レビュー担当のモデル名を確認してください"
        );
        ensure!(
            (!self.autonomous || self.workers > 0) && (!self.cooperate || self.autonomous),
            "自律開発は Git 分担でのみ、話題間の相談は自律開発でのみ利用できます"
        );
        for (i, model) in self.candidates.iter().enumerate() {
            ensure!(
                valid_model(model) && model != &self.model && !self.candidates[..i].contains(model),
                "候補には重複のないモデル名を指定してください"
            );
        }
        for model in self
            .candidates
            .iter()
            .chain([&self.model, &self.front, &self.reviewer])
        {
            if let Some(id) = model.strip_prefix("claude:") {
                ensure!(valid_model(id), "Claude のモデル名を確認してください");
            }
            if let Some(id) = model.strip_prefix("openrouter:") {
                ensure!(
                    valid_model(id)
                        && id
                            .split_once('/')
                            .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty()),
                    "OpenRouter は提供元/モデル名で指定してください"
                );
            }
        }
        Ok(())
    }
}

impl Models {
    /// App tools and server routing conditions only run in Codex. External
    /// providers require an explicit dialogue selection in AgentRun.
    pub fn validate_codex(&self) -> anyhow::Result<()> {
        self.validate()?;
        anyhow::ensure!(
            std::iter::once(&self.default)
                .chain(self.rules.iter().map(|rule| &rule.model))
                .all(|model| !AgentRun::external(model) && !model.contains("sk-or-")),
            "Codex のモデル名を指定してください。Claude と OpenRouter は「対話の既定モデル」で選択できます"
        );
        Ok(())
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        use anyhow::ensure;
        ensure!(
            self.default.is_empty() || valid_model(&self.default),
            "既定のモデル名を確認してください"
        );
        let valid_fast =
            |model: &str, fast: bool| !fast || (!model.is_empty() && !AgentRun::external(model));
        ensure!(
            valid_fast(&self.default, self.fast)
                && self.rules.iter().all(|r| valid_fast(&r.model, r.fast)),
            "Fast は Codex のモデルを選んで指定してください"
        );
        fn valid_effort(model: &str, effort: &str) -> bool {
            effort.is_empty()
                || (!model.is_empty()
                    && (routing::effort(effort)
                        && (!AgentRun::external(model) || routing::LEVELS.contains(&effort))))
        }
        ensure!(
            valid_effort(&self.default, &self.effort)
                && self.rules.iter().all(|r| valid_effort(&r.model, &r.effort)),
            "モデルと推論の強さを確認してください"
        );
        ensure!(self.rules.len() <= 32, "モデルの条件は32件までです");
        for r in &self.rules {
            ensure!(
                r.app.len() <= 128 && !r.app.chars().any(char::is_control),
                "対象アプリを確認してください"
            );
            ensure!(valid_model(&r.model), "モデル名を確認してください");
            ensure!(
                !r.condition.trim().is_empty()
                    && r.condition.chars().count() <= 256
                    && !r.condition.chars().any(char::is_control),
                "使い分けの条件は1行、256文字までです"
            );
        }
        Ok(())
    }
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
    /// Opt in only after the server advertised support in List.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub journal: bool,
    pub app_id: String,
    pub known: Known,
    pub selected: Vec<Selection>,
}
/// The dialogue sees the menu of registered actions, never the other tab's
/// transcript, draft prompt, editor contents or local filesystem path.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TabTools {
    pub token: String,
    pub server: String,
    pub app: String,
    pub file: String,
    pub tools: Vec<Value>,
}

/// Pinned by the initiating desktop when a dialogue turn starts. The
/// server resolves aliases again and compares them with the thread before use.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommandContext {
    pub workspaces: Vec<String>,
    /// Only sent for full access on a locally launched host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apps: Option<String>,
}

/// Selected by the user for an individual turn. Keep the v2 names on disk.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    Confirm,
    #[default]
    AcceptEdits,
    Plan,
    Auto,
    AllowAll,
}

impl PermissionMode {
    pub const LEVELS: [Self; 5] = [
        Self::Confirm,
        Self::AcceptEdits,
        Self::Plan,
        Self::Auto,
        Self::AllowAll,
    ];

    pub fn automatic(self) -> bool {
        matches!(self, Self::AcceptEdits | Self::Auto | Self::AllowAll)
    }

    pub fn commands(self) -> bool {
        matches!(self, Self::Auto | Self::AllowAll)
    }
}

/// Existing sibling files pinned before a user-requested reimport. Never
/// interpret any path supplied here as a destination. Recompute from the entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MigrationBase {
    pub files: std::collections::BTreeMap<String, String>,
    pub edited: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Suggestion {
    Edit {
        project: String,
        edit: ProjectEdit,
        lines: Vec<usize>,
    },
    Open {
        project: String,
        path: String,
        revision: String,
        app: String,
        title: String,
    },
    Call {
        token: String,
        name: String,
        arguments: Value,
    },
    Migration {
        project: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous: Option<MigrationBase>,
        /// Empty for an entry-adjacent draft, otherwise a new directory.
        folder: String,
        source: String,
        map: Value,
    },
    Manuscript {
        project: String,
        name: String,
        source: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectEdit {
    pub path: String,
    pub revision: String,
    pub replacements: Vec<Replacement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<cards::CardReview>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Replacement {
    pub before: String,
    pub after: String,
}

pub type Files = BTreeMap<String, String>;
pub fn stamp(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The launcher supplies names, never operating-system paths, to the chat host.
/// Peer reads return over the requesting desktop connection.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopChat {
    pub key: String,
    pub peers: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceQuery {
    pub workspace: String,
    pub operation: WorkspaceOp,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkspaceOp {
    /// The host checks the current turn grant and revalidates the source.
    Apply {
        change: Box<Suggestion>,
    },
    List {
        path: String,
        offset: usize,
    },
    Read {
        path: String,
        offset: usize,
    },
    Cards {
        query: cards::CardQuery,
    },
    /// Read the project's selection plan and return a bounded review summary.
    Literature,
    CheckEdit {
        edit: ProjectEdit,
    },
    CardDocument {
        deck: String,
    },
    TexDocument {
        path: String,
        revision: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        overwrite: bool,
    },
    CheckNew {
        name: String,
    },
    TexSections {
        path: String,
    },
    TexDraft {
        path: String,
        revision: String,
        section: usize,
        folder: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Router {
        key: String,
        file: String,
        #[serde(default)]
        revision: String,
        action: router::RouterAction,
    },
    Office {
        key: String,
        action: office::Action,
    },
    ModelCatalog,
    ModelPreferences,
    SetModelPreferences {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        routing: Option<routing::Routing>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fast_mode: Option<FastMode>,
        base: String,
        models: Models,
    },
    Models,
    SetModels {
        base: String,
        models: Models,
    },
    Roots,
    WorkspaceQuery {
        key: String,
        query: WorkspaceQuery,
    },
    DesktopIdle {
        key: String,
    },
    DesktopFolders {
        key: String,
        action: FolderAction,
    },
    Browse {
        path: String,
    },
    ReadMaterial {
        path: String,
    },
    CheckDestination {
        path: String,
    },
    // A folder copy is staged on this connection. Closing it abandons the copy.
    StartFolder {
        path: String,
        source: String,
        count: usize,
    },
    AddToFolder {
        upload: Upload,
    },
    FinishFolder,
    WriteFile {
        path: String,
        base: Option<String>,
        bytes: String,
    },
    /// The JSON count precedes the raw PDF bytes on this connection.
    WritePdf {
        path: String,
        base: Option<String>,
        bytes: wire::Pdf,
    },
    WriteTexZip {
        path: String,
        base: Option<String>,
        bytes: wire::TexZip,
    },
    MemorySpace,
    MemoryIds,
    MemoryExport {
        ids: Vec<String>,
    },
    MemoryImport {
        records: Vec<Value>,
    },
    List,
    CreateDraft {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        app_id: String,
        slides: bool,
        source: String,
    },
    NameDraft {
        file: String,
        base: String,
        destination: String,
    },
    ProjectCards {
        file: String,
        project: String,
        query: cards::CardQuery,
    },
    /// The server resolves the active manuscript under its registered
    /// folder. A client cannot select arbitrary source or output paths.
    SyncTex {
        file: String,
        base: String,
        command: migration::TexCommand,
    },
    ListMigration {
        file: String,
        project: String,
    },
    PreviewMigration {
        file: String,
        project: String,
        path: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        overwrite: bool,
    },
    ApplyProjectEdit {
        file: String,
        key: Option<String>,
        workspace: String,
        edit: ProjectEdit,
    },
    SaveMigration {
        file: String,
        key: Option<String>,
        workspace: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous: Option<MigrationBase>,
        /// Empty saves the verified draft next to its TeX entry.
        folder: String,
        source: String,
        map: Value,
    },
    SaveWorkspace {
        key: String,
        workspace: String,
        name: String,
        source: String,
    },
    SaveProject {
        file: String,
        project: String,
        name: String,
        source: String,
    },
    Library,
    BindLibrary {
        key: String,
        path: String,
    },
    BindProject {
        file: String,
        previous: String,
        project: String,
    },
    CommitAction {
        file: String,
        app_id: String,
        source: String,
        base: String,
        state: Vec<String>,
    },
    CreateThread,
    CreateResearch,
    CreateDevelopment,
    DevelopmentDiff {
        key: String,
        file: String,
        workspace: String,
    },
    Develop {
        key: String,
        file: String,
        previous: Option<Vec<String>>,
        workspaces: Vec<String>,
    },
    UndoRecord {
        file: String,
        id: String,
    },
    SetNotebook {
        file: String,
        previous: String,
        notebook: String,
    },
    ArchiveThread {
        file: String,
        archived: bool,
    },
    CloseThread {
        file: String,
        after_minutes: Option<u16>,
    },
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
    /// Fetch an earlier page from the same application conversation.
    ChatHistory {
        file: String,
        app_id: String,
        before: usize,
        revision: String,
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
    ManageInbox {
        file: String,
        app_id: String,
        base: String,
        names: Vec<String>,
        action: InboxAction,
    },
    ReadInbox {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        app_id: String,
        file: String,
        name: String,
    },
    CancelTurn {
        file: String,
        app_id: String,
        id: String,
    },
    /// Address a currently running turn. Never start a new one on failure.
    Steer {
        file: String,
        app_id: String,
        id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        key: String,
        note_id: String,
        message: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Upload>,
    },
    Ask {
        /// Read-only investigations in Confirm mode, independent of Git permissions.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        read_workers: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agents: Option<AgentRun>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        permission: Option<PermissionMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commands: Option<CommandContext>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        skills: skills::Skills,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        development: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        desktop: Option<DesktopChat>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        open_apps: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        notebook: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        references: Vec<String>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        project: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tabs: Vec<TabTools>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Upload>,
        file: String,
        app: Option<String>,
        #[serde(default)]
        scope: Option<Scope>,
        message: String,
        id: String,
    },
    Proposal {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        app_id: String,
        file: String,
        id: String,
    },
    /// The desktop installed the exact app/skill proposal or applied
    /// the named action to its live app. Never executes a proposal.
    AppliedLocal {
        file: String,
        app_id: String,
        id: String,
        revision: String,
        action: bool,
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
    /// A byte in the already composed entry file, after source normalization.
    Locate {
        file: String,
        base: String,
        current: u64,
        offset: usize,
    },
    View {
        file: String,
        base: String,
        page: usize,
        previous: Option<u64>,
        /// Read just this page from the accepted layout on this connection.
        /// Omit on the first request, and when talking to an older host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current: Option<u64>,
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
    Router {
        state: Box<router::RouterState>,
    },
    Office {
        board: office::Board,
    },
    DevelopmentDiff {
        text: String,
    },
    Cards {
        page: Box<cards::CardPage>,
    },
    TexSync {
        report: migration::TexReport,
    },
    MigrationFiles {
        paths: Vec<String>,
    },
    MigrationDraft {
        folder: String,
        source: String,
        map: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous: Option<MigrationBase>,
    },
    Library {
        path: String,
        keys: Vec<String>,
    },
    ModelCatalog {
        options: Vec<ModelOption>,
    },
    Models {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        routing: Option<routing::Routing>,
        revision: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fast_mode: Option<FastMode>,
        models: Models,
    },
    WorkspacePage {
        page: Value,
    },
    DesktopFolders(DesktopFolders),
    Roots {
        roots: Vec<String>,
    },
    Entries {
        entries: Vec<Entry>,
    },
    Material {
        bytes: String,
    },
    Destination {
        current: Option<String>,
    },
    MemorySpace {
        key: String,
    },
    MemoryIds {
        ids: Vec<String>,
    },
    Records {
        records: Vec<Value>,
    },
    Draft {
        file: String,
    },
    Files {
        /// Older servers have no selectable read limit and accept up to four Git workers.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_workers: Option<u8>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        supports_read_workers: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        office: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        agents: bool,
        #[serde(default)]
        app_skills: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        manage_workspaces: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        desktop_projects: Option<Vec<String>>,
        /// None for older servers. True when native command modes are available.
        #[serde(default)]
        chat_permissions: Option<bool>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        dialogue_commands: bool,
        #[serde(default)]
        thread_settings: bool,
        #[serde(default)]
        thread_archive: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        workspaces: Vec<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        draft_apps: BTreeMap<String, String>,
        #[serde(default)]
        journal: bool,
        files: Vec<String>,
        #[serde(default)]
        drafts: Vec<String>,
        demo: bool,
        #[serde(default)]
        threads: Vec<Thread>,
    },
    Thread {
        thread: Thread,
    },
    Snapshot(Box<Snapshot>),
    ChatHistory {
        turns: Vec<Turn>,
    },
    Saved {
        revision: String,
    },
    Accepted,
    SkillProposal {
        source: String,
    },
    Proposal {
        source: String,
    },
    Conflict,
    View(View),
    Located {
        site: Option<PreviewSite>,
    },
    ViewExpired,
    Export {
        bytes: String,
    },
    ExportPdf {
        bytes: wire::Pdf,
    },
    ExportTexZip {
        bytes: wire::TexZip,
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
    #[serde(skip_serializing_if = "String::is_empty")]
    pub history: String,
    pub inputs: String,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tex: bool,
    /// Number of older turns to prepend to this page. Never delete them
    /// when a single response would exceed the transport limit.
    #[serde(default)]
    pub earlier: usize,
    /// None on servers that still share one conversation between all apps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox: Option<Vec<InboxItem>>,
    /// Present only on servers that enforce retention. Never mix trash into inbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_settings: Option<InboxSettings>,
    pub known: Known,
    pub source: Option<String>,
    pub app: Option<Vec<String>>,
    pub chat: Option<Vec<Turn>>,
    pub inputs: Option<Files>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalEntry {
    pub revision: String,
    pub offset: usize,
    pub text: String,
}

/// Visible updates are separate from the answer, worker tasks and review
/// proposals. A new client can open an older conversation without these.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatUpdate {
    Message {
        text: String,
    },
    TexRead,
    TexConverting,
    TexReady {
        files: u32,
        formulas: u32,
        literal: u32,
        pending: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unresolved: Option<u32>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        reference: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reference_pages: Option<u32>,
    },
    TexFailed,
    CardsConverting,
    CardsReady {
        cards: u32,
        printed: u32,
        formulas: u32,
        literal: u32,
        pending: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unresolved: Option<u32>,
    },
    CardsFailed,
    EditReady {
        changes: u32,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Supplement {
    pub id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    pub message: String,
    /// Number of progress entries preceding this user message.
    pub after: usize,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Turn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<routing::Trace>,
    /// The effective policy for this turn. "fast" is the latest requested tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<FastMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_workers: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measurements: Vec<Measurement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router_micros: Option<u64>,
    /// The exact Git commit produced by this server, never set by a model.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub topic_head: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_input: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<AgentRun>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub input_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub steerable: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supplements: Vec<Supplement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<PermissionMode>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub skill_bases: skills::Skills,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_edit: Option<skills::Skill>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub progress: Vec<ChatUpdate>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancellable: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notebook: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<Suggestion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    /// Revision and prior byte length of a successful, append-only entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal: Option<JournalEntry>,
    /// Older history did not record which backend answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demo: Option<bool>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fast: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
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

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl Supplement {
    pub fn input(&self) -> String {
        if self.attachments.is_empty() {
            return self.message.clone();
        }
        let names = self
            .attachments
            .iter()
            .map(|n| format!("inbox/{n}"))
            .collect::<Vec<_>>();
        format!(
            "{}\n\n[Attachments available via workspace_read: {}]",
            self.message,
            serde_json::json!(names)
        )
    }
}

impl Turn {
    pub fn user_message(&self) -> String {
        let mut message = self.message.clone();
        for extra in &self.supplements {
            message.push_str("\n\n");
            message.push_str(&extra.input());
        }
        message
    }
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
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Worker {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fast: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    pub task: String,
    pub started: bool,
    pub report: Option<String>,
}
/// Isolated worker observations. The coordinator and reviewer are billed
/// to the whole turn, never attributed to a worker chosen by the dispatcher.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Measurement {
    pub model: String,
    pub success: bool,
    pub millis: u64,
    pub tokens: u64,
    pub router_micros: Option<u64>,
}

/// Zero-based page and a rectangle in points, measured from its top left.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreviewSite {
    pub page: usize,
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}
impl PreviewSite {
    pub fn valid(self, count: usize) -> bool {
        self.page < count
            && [self.left, self.right, self.top, self.bottom]
                .into_iter()
                .all(f32::is_finite)
            && self.left <= self.right
            && self.top <= self.bottom
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct View {
    pub revision: u64,
    pub page: usize,
    pub count: usize,
    /// On a hit the caller already has the immutable book metadata.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub info: String,
    #[serde(default)]
    pub cached: bool,
    pub frame: Value,
}

pub const UPLOAD_LIMIT: usize = 12 * 1024 * 1024;
pub const UPLOAD_COUNT: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Upload {
    pub name: String,
    pub data: String,
    // None inherits this conversation's setting. Older servers reject overrides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<Retention>,
}

pub const INBOX_MINUTES: &[u32] = &[10, 15, 30, 60, 180, 360, 720, 1440, 4320, 10080, 43200];
pub const TRASH_MS: u64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Retention {
    #[default]
    Normal,
    Pinned,
    Minutes(u32),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InboxAction {
    Set(Retention),
    Default(Retention),
    Trash,
    /// Permanently remove selected live entries. Purge only accepts trashed entries.
    DeleteNow,
    Restore,
    Purge,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InboxSettings {
    pub default: Retention,
    pub trash: Vec<InboxItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InboxItem {
    pub name: String,
    pub sha256: String,
    pub bytes: usize,
    pub mime: String,
    /// Zero means an upload from before retention support. Never guess its date.
    #[serde(default)]
    pub added_ms: u64,
    #[serde(default)]
    pub retention: Retention,
    #[serde(default)]
    pub expires_ms: Option<u64>,
    #[serde(default)]
    pub trashed_ms: Option<u64>,
}

impl InboxItem {
    pub fn visible_at(&self, now: u64) -> bool {
        self.trashed_ms.is_none() && self.expires_ms.is_none_or(|t| now < t)
    }
}

/// Available to the desktop launcher or on explicitly managed mTLS servers.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FolderAction {
    Browse { path: String },
    Add { path: String, name: String },
    Remove { name: String },
}
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct DesktopFolders {
    #[serde(default)]
    pub fixed: BTreeMap<String, String>,
    #[serde(default)]
    pub drafts: String,
    pub registered: BTreeMap<String, String>,
    pub folder: String,
    pub parent: Option<String>,
    pub children: Vec<String>,
}

impl Thread {
    pub fn closed(&self) -> bool {
        self.archived || self.closed_at != 0
    }

    // Legacy development threads and ordinary dialogue already share the
    // same storage room. Keep the keys, attachments and folder selections.
    pub fn app(&self) -> &'static str {
        if self.research {
            "research"
        } else {
            ""
        }
    }
}
