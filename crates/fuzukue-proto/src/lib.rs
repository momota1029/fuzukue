//! Shared document and display types, path compatibility and inspection results.
//! The desktop transport is defined in fuzukue-server-protocol.

use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};

pub mod compat;
mod folder_grants;
pub use folder_grants::*;

/// The private directory used for durable thread saves.
pub const THREAD_SAVE_DIR: &str = ".fuzukue-thread-save";

/// Identify a previous generation left by an older server, returning its Markdown name.
pub fn legacy_thread_previous(name: &str) -> Option<&str> {
    name.strip_prefix('.')
        .and_then(|name| name.strip_suffix(".previous"))
        .filter(|name| name.ends_with(".md"))
}

/// Identify staging names used before thread saves had a private directory.
pub fn is_legacy_thread_temp(name: &str) -> bool {
    name.starts_with(".fuzukue-thread-backup-")
        || name.strip_prefix(".tmp").is_some_and(|suffix| {
            suffix.len() == 6 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

/// Workspace discovery skips private thread saves, including artifacts awaiting migration.
pub fn is_thread_save_artifact(path: &std::path::Path) -> bool {
    let mut in_threads = false;
    for part in path.components() {
        let name = part.as_os_str();
        if name == THREAD_SAVE_DIR
            || in_threads && name.to_str().is_some_and(|name| {
                legacy_thread_previous(name).is_some() || is_legacy_thread_temp(name)
            })
        {
            return true;
        }
        in_threads = name == "threads";
    }
    false
}

/// Automatically discovered workspace content excludes the legacy upload directories.
pub fn is_inbox_upload_path(path: &std::path::Path) -> bool {
    let mut parts = path.iter();
    if !parts.next().is_some_and(|part| part == "inbox") {
        return false;
    }
    let Some(name) = parts.next().and_then(|part| part.to_str()) else { return false };
    name == "folders" || (name.len() == 10 && name.bytes().enumerate().all(|(i, byte)|
        if i == 4 || i == 7 { byte == b'-' } else { byte.is_ascii_digit() }
    ))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Actor {
    User,
    Claude,
    Codex { thread_id: String, parent_tool_use: Option<String> },
    System,
}

/// A read-only component schema understood by the connecting client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkdownComponentCapability {
    pub tag: String,
    pub version: u32,
}

/// Post-build checks for one PDF, identified by its workspace-relative path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfAudit {
    pub pdf: String,
    pub links: PdfAuditCheck,
    pub bookmarks: PdfAuditCheck,
    pub synctex: PdfAuditCheck,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfAuditCheck {
    pub status: PdfAuditStatus,
    pub findings: Vec<PdfAuditFinding>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PdfAuditStatus {
    Pass,
    Fail,
    Incomplete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfAuditFinding {
    pub code: String,
    pub location: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MathMacro {
    pub name: String,
    pub body: String,
    pub arguments: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<MathMacroParameter>,
}

impl MathMacro {
    pub fn new(name: String, body: String, arguments: u8) -> Self {
        Self { name, body, arguments, parameters: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MathMacroParameter {
    Required,
    Optional(Option<String>),
    Star,
}

/// 論文に紐づく、送信前のコメント。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentView {
    pub card: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<CommentSource>,
    /// 書いた時刻（Unix 秒）
    pub created: i64,
}

/// Prefix of `CommentView::card` for a comment on manuscript text outside the
/// cards (abstract, introduction, body prose, references). The rest is the
/// deck-relative TeX path, empty for text without a file. `source` then holds
/// the byte range in that file and the TeX text that anchors the comment.
pub const MANUSCRIPT_COMMENT_PREFIX: &str = "manuscript:";

/// The TeX path of a manuscript comment, or `None` for a card comment.
pub fn manuscript_comment_path(card: &str) -> Option<&str> {
    card.strip_prefix(MANUSCRIPT_COMMENT_PREFIX)
}

/// Original UTF-8 byte range and text in the body of the card, or in the
/// manuscript file for a manuscript comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentSource {
    pub range: std::ops::Range<usize>,
    pub text: String,
    /// Surrounding manuscript text used to distinguish repeated selections.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardStyleDiagnostic {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub textlint_rule: Option<String>,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<CardStyleNote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardStyleNote {
    /// Half-open UTF-8 byte ranges in the assembled card body.
    pub range: std::ops::Range<usize>,
    pub excerpt: std::ops::Range<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Known usage periods and their existing wire names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsagePeriod {
    FiveHours,
    SevenDays,
}

impl UsagePeriod {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::FiveHours => "5時間",
            Self::SevenDays => "7日",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        if name == Self::FiveHours.wire_name() || name == "5h" {
            Some(Self::FiveHours)
        } else if name == Self::SevenDays.wire_name() || name == "7d" {
            Some(Self::SevenDays)
        } else {
            None
        }
    }

    pub fn seconds(self) -> i64 {
        match self {
            Self::FiveHours => 5 * 3600,
            Self::SevenDays => 7 * 86400,
        }
    }
}

/// 使用量の枠 1 つ。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageWindow {
    /// "claude" / "codex"
    pub agent: String,
    /// 枠の名前（"5時間" / "7日" など、表示用）
    pub name: String,
    /// 使用率 0.0〜1.0
    pub used: f32,
    /// リセットの時刻（Unix 秒）
    pub resets_at: Option<i64>,
    /// 上限に達して断られている
    pub rejected: bool,
    /// Recent consumption for display, when successive readings support an estimate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recent_pace: Option<UsagePace>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct UsagePace {
    /// Unix time of the latest observed increase.
    pub observed_at: i64,
    /// Fraction of this window's quota consumed per hour.
    pub used_per_hour: f64,
}

impl UsagePace {
    pub const MAX_AGE_SECS: i64 = 15 * 60;

    /// Seconds the reported allowance lasts at this pace, if the estimate is fresh.
    pub fn runway_seconds(self, used: f32, now: i64) -> Option<f64> {
        if !(0..=Self::MAX_AGE_SECS).contains(&now.saturating_sub(self.observed_at))
            || !self.used_per_hour.is_finite()
            || self.used_per_hour <= 0.0
            || !used.is_finite()
            || used < 0.0
        {
            return None;
        }
        let seconds = (1.0 - f64::from(used)).max(0.0) * 3600.0 / self.used_per_hour;
        seconds.is_finite().then_some(seconds)
    }
}

/// 論文の並び（ハーネスの structure.yaml）の節。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocSection {
    pub title: String,
    pub items: Vec<DocItem>,
    /// Read-only manuscript text inserted before the indicated outline item.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prose: Vec<DocProse>,
    /// Outline cards with no confirmed position in the manuscript.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unmatched: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocProse {
    pub before_item: usize,
    #[serde(flatten)]
    pub text: DocProseText,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocProseText {
    Tex(String),
    Source(Vec<DocProseSpan>),
}

/// Byte range in a deck-relative TeX file. The digest identifies the exact excerpt.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DocProseSpan {
    pub path: String,
    pub start: u64,
    pub len: usize,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub newline_before: bool,
}

pub const DOC_PROSE_SPAN_BYTES: usize = 256 * 1024;

/// PDF を作ったときに確定した相互参照と文献の表示番号。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocReferences {
    pub labels: BTreeMap<String, DocReference>,
    pub citations: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocReference {
    pub kind: String,
    pub number: String,
    pub page: String,
    pub title: String,
    pub card: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DocItem {
    Card { id: String },
    Subsection { title: String },
}

/// 縦タブ 1 つ（研究 1 つ。研究の区分がないプロジェクトはプロジェクト全体）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TabView {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub status: String,
    pub next: String,
    /// 計画のファイル（research/<id>/plan.md）。deck.toml の形では None。
    pub plan: Option<String>,
    /// このタブ自身のデッキ（deck.toml の形の研究・本・原稿）。タブを選ぶと開く。
    #[serde(default)]
    pub deck: Option<String>,
    /// "research" / "paper" / "book" / "slides" / "document"
    #[serde(default)]
    pub kind: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_exploration: bool,
    pub papers: Vec<PaperView>,
    /// 研究ノート（Markdown）
    pub notes: Vec<String>,
    /// 関係する Lean のパッケージ（lean/<name>）
    pub lean: Vec<String>,
    /// 原稿を共有する、ほかのタブ
    pub related: Vec<RelatedTab>,
}

/// タブに関係する原稿 1 つ（writing/<name>）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaperView {
    pub name: String,
    /// 研究ノートからの参照の数
    pub refs: usize,
    /// カードのデッキ（プロジェクトからの相対パス）
    pub decks: Vec<String>,
    pub pdfs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tex_entries: Vec<PaperTexEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaperTexEntry {
    pub deck: String,
    pub tex: String,
    pub pdf: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelatedTab {
    pub id: String,
    /// 共有している原稿
    pub shared: Vec<String>,
}

/// Zero-based line and UTF-16 column, as in LSP.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct LspPosition {
    pub line: u32,
    pub character: u32,
}

/// Recorded publication details from a paper deck.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ManuscriptPublication {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub journal: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub journal_targets: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub arxiv: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub arxiv_submission_date: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub doi: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub bibkey: String,
}

impl ManuscriptPublication {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Root metadata and bibliography used when rendering a manuscript's cards.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardResources {
    pub title: String,
    pub author: String,
    pub bibliography: Vec<SourceCardReference>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale_numbers: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCardReference {
    pub key: String,
    pub label: String,
    pub text: String,
}
