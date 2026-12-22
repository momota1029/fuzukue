//! Scoped, non-writing queries for Markdown writing harnesses. Publication
//! always goes through the same revision-checked ProjectEdit as chat.
use crate::ProjectEdit;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CardQuery {
    Decks,
    Index {
        deck: String,
        #[serde(default)]
        offset: usize,
    },
    Read {
        path: String,
    },
    Preview {
        path: String,
        revision: String,
        body: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CardPage {
    Decks {
        decks: Vec<String>,
    },
    Index {
        deck: String,
        total: usize,
        next: Option<usize>,
        rows: Vec<CardRow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        manuscript: Option<CardManuscript>,
    },
    Document {
        row: CardRow,
        revision: String,
        header: String,
        body: String,
    },
    Preview {
        edit: ProjectEdit,
        lines: Vec<usize>,
    },
}

/// Most recent numbered edition in the deck. The current revision may
/// include edits made in Writing since the original conversion.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardManuscript {
    pub path: String,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardRow {
    pub id: String,
    pub title: String,
    pub path: String,
    pub kind: String,
    pub status: Option<String>,
    pub role: Option<String>,
    pub requires: Vec<String>,
    pub explains: Vec<String>,
    pub used_by: Vec<String>,
    pub explained_by: Vec<String>,
    pub section: String,
    pub position: Option<usize>,
    pub proof: Option<String>,
    pub proof_position: Option<usize>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CardReview {
    pub id: String,
    pub old_status: Option<String>,
    pub status: Option<String>,
    pub fact_changed: bool,
    pub used_by: Vec<String>,
    pub explanations: Vec<String>,
    pub warnings: Vec<String>,
}
