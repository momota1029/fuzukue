//! Per-turn model preferences. Only configured model IDs may become CLI arguments.
use super::{codex, Config, Input};
use anyhow::{ensure, Result};
use serde::Deserialize;
use std::path::Path;

#[derive(Default)]
pub(super) struct Models {
    pub default: String,
    pub effort: String,
    pub rules: Vec<(String, String, String)>,
}

pub(super) fn valid_effort(s: &str) -> bool {
    matches!(
        s,
        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
    )
}

pub(super) fn valid_id(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('-')
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/' | b'[' | b']')
        })
}

impl Models {
    pub fn configured(&self) -> bool {
        !self.default.is_empty() || !self.rules.is_empty()
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            (self.default.is_empty() || valid_id(&self.default))
                && self.rules.iter().all(|(_, name, _)| valid_id(name)),
            "Invalid configured model ID"
        );
        ensure!(
            (self.effort.is_empty() || (!self.default.is_empty() && valid_effort(&self.effort)))
                && self
                    .rules
                    .iter()
                    .all(|(_, _, effort)| effort.is_empty() || valid_effort(effort)),
            "Invalid reasoning effort"
        );
        ensure!(
            self.rules.len() <= 32
                && self.rules.iter().all(|(condition, _, _)| {
                    !condition.trim().is_empty() && condition.chars().count() <= 512
                }),
            "Invalid model selection conditions"
        );
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    choice: usize,
}

/// The router can only return a one-based rule index. Neither its output nor
/// the user's message may supply an executable, option or model identifier.
pub(super) async fn select(
    config: &Config,
    path: &Path,
    input: &Input,
    tx: &super::mpsc::Sender<super::Event>,
) -> (String, String) {
    let models = &config.models;
    if !models.rules.is_empty() {
        let stage = codex::Stage::Select {
            conditions: models
                .rules
                .iter()
                .map(|(when, _, _)| when.as_str())
                .collect(),
        };
        // Fall back to the default model if this optional selection stalls.
        let selection = tokio::time::timeout(
            config.selector_limit,
            codex::invoke::<Choice>(config, path, input, stage, Some(tx)),
        )
        .await;
        if let Ok(Ok(choice)) = selection {
            if let Some((_, model, effort)) = choice
                .choice
                .checked_sub(1)
                .and_then(|i| models.rules.get(i))
            {
                return (model.clone(), effort.clone());
            }
        }
    }
    (models.default.clone(), models.effort.clone())
}
