//! Per-turn model preferences. Only configured model IDs may become CLI arguments.
use super::{codex, Config, Input};
use anyhow::{ensure, Result};
use serde::Deserialize;
use std::{path::Path, time::Duration};

#[derive(Default)]
pub(super) struct Models {
    pub default: String,
    pub rules: Vec<(String, String)>,
}

fn valid_id(name: &str) -> bool {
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
                && self.rules.iter().all(|(_, name)| valid_id(name)),
            "Invalid configured model ID"
        );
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
pub(super) async fn select(config: &Config, path: &Path, input: &Input) -> String {
    let models = &config.models;
    if !models.rules.is_empty() {
        let stage = codex::Stage::Select {
            conditions: models.rules.iter().map(|(when, _)| when.as_str()).collect(),
        };
        // Do not spend the entire turn's budget on this optional step.
        let selection = tokio::time::timeout(
            Duration::from_secs(15),
            codex::invoke::<Choice>(config, path, input, stage),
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
