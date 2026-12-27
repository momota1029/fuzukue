//! Per-turn model preferences. Only configured model IDs may become CLI arguments.
use super::{codex, Config, Input};
use anyhow::{ensure, Result};
use serde::Deserialize;
use std::path::Path;

/// A model and its own settings travel together through routing and delegation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub effort: String,
    pub fast: bool,
}

impl Model {
    pub fn new(id: String, effort: String, fast: bool) -> Self {
        Self { id, effort, fast }
    }
    pub(super) fn plain(id: String) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }
}

#[derive(Default)]
pub(super) struct Models {
    pub default: Model,
    pub rules: Vec<(String, Model)>,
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
        !self.default.id.is_empty() || !self.rules.is_empty()
    }

    pub fn validate(&self) -> Result<()> {
        for (index, model) in std::iter::once(&self.default)
            .chain(self.rules.iter().map(|(_, model)| model))
            .enumerate()
        {
            ensure!(
                (index == 0 && model.id.is_empty()) || valid_id(&model.id),
                "Invalid configured model ID"
            );
            ensure!(
                model.effort.is_empty() || (!model.id.is_empty() && valid_effort(&model.effort)),
                "Invalid reasoning effort"
            );
            ensure!(
                !model.fast || (!model.id.is_empty() && !fuzukue_v3::AgentRun::external(&model.id)),
                "Fast requires a Codex model"
            );
        }
        ensure!(
            self.rules.len() <= 32
                && self.rules.iter().all(|(condition, _)| {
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
) -> Model {
    let models = &config.models;
    if !models.rules.is_empty() {
        let stage = codex::Stage::Select {
            conditions: models.rules.iter().map(|(when, _)| when.as_str()).collect(),
        };
        // Fall back to the default model if this optional selection stalls.
        let selection = tokio::time::timeout(
            config.selector_limit,
            codex::invoke::<Choice>(config, path, input, stage, Some(tx)),
        )
        .await;
        if let Ok(Ok(choice)) = selection {
            if let Some((_, model)) = choice
                .choice
                .checked_sub(1)
                .and_then(|i| models.rules.get(i))
            {
                return model.clone();
            }
        }
    }
    models.default.clone()
}
