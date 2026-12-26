//! OpenRouter settings belong to one server. The credential is write-only.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RouterAction {
    Status,
    Refresh,
    Test,
    Save {
        secret: String,
    },
    Delete,
    Policy {
        monthly: Option<f64>,
        chat: Option<f64>,
        free_only: bool,
    },
}

impl std::fmt::Debug for RouterAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Status => "Status",
            Self::Refresh => "Refresh",
            Self::Test => "Test",
            Self::Save { .. } => "Save([redacted])",
            Self::Delete => "Delete",
            Self::Policy { .. } => "Policy",
        })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RouterModel {
    pub id: String,
    pub name: String,
    pub context: u64,
    #[serde(default)]
    pub quality: Option<f64>,
    /// USD per million tokens.
    pub input: f64,
    pub output: f64,
    /// Flat fee in USD per call.
    pub request: f64,
    pub free: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RouterAccount {
    pub usage: f64,
    pub monthly: Option<f64>,
    pub remaining: Option<f64>,
    pub balance: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RouterState {
    pub revision: String,
    pub source: String,
    pub can_manage: bool,
    pub shared: bool,
    pub monthly: Option<f64>,
    pub chat: Option<f64>,
    pub free_only: bool,
    pub month_spent: f64,
    pub chat_spent: f64,
    pub pending: f64,
    pub estimated: bool,
    pub models: Vec<RouterModel>,
    pub account: Option<RouterAccount>,
    pub updated: i64,
}
