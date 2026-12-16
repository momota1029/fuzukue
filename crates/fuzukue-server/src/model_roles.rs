use anyhow::{Result, ensure};
use fuzukue_server_protocol::{
    ConversationBackend, ConversationModelOption, ConversationModelSelection, FastMode, ModelRole, rate_limits,
};
use toryo_core::AgentAdapter;

use crate::{service::Server, settings::Toryo};

pub(crate) fn backend(adapter: Option<AgentAdapter>) -> ConversationBackend {
    if adapter == Some(AgentAdapter::Claude) {
        ConversationBackend::Claude
    } else {
        ConversationBackend::Codex
    }
}

pub(crate) fn adapter(backend: Option<ConversationBackend>) -> AgentAdapter {
    match backend {
        Some(ConversationBackend::Claude) => AgentAdapter::Claude,
        _ => AgentAdapter::Codex,
    }
}

pub(crate) fn configured_worker_model(route: &Toryo) -> ConversationModelSelection {
    ConversationModelSelection {
        automatic: false,
        fast: Default::default(),
        backend: Some(backend(route.project_adapter)),
        model: route.project_model.clone(),
        effort: route.project_effort.clone(),
    }
}

impl Server {
    pub(crate) fn default_role_model(&self, role: ModelRole) -> Result<ConversationModelSelection> {
        Ok(self
            .store
            .role_model(None, role)?
            .unwrap_or_else(|| self.initial_role_model(role)))
    }

    fn initial_role_model(&self, role: ModelRole) -> ConversationModelSelection {
        let front = || ConversationModelSelection {
            automatic: false,
            fast: Default::default(),
            backend: Some(backend(self.settings.desk.adapter)),
            model: self.settings.models.front.clone(),
            effort: self.settings.models.front_effort.clone(),
        };
        match role {
            ModelRole::Front => front(),
            ModelRole::Consult => ConversationModelSelection {
                automatic: false,
                fast: Default::default(),
                backend: Some(backend(self.settings.desk.adapter)),
                model: self.settings.consult_model().to_owned(),
                effort: None,
            },
            ModelRole::Light | ModelRole::Heavy | ModelRole::Bulk => self
                .settings
                .workspace(None)
                .as_ref()
                .map(configured_worker_model)
                .unwrap_or_else(|_| front()),
        }
    }

    pub(crate) fn role_override(
        &self,
        thread: &str,
        role: ModelRole,
    ) -> Result<Option<ConversationModelSelection>> {
        Ok(self
            .store
            .role_model(Some(thread), role)?
            .map(|mut choice| {
                // Older front-desk choices belonged to the configured desk backend.
                // Preserve that pairing when the editable global default changes.
                if choice.backend.is_none() {
                    let legacy_default = self.initial_role_model(ModelRole::Front);
                    choice.backend = legacy_default.backend;
                    choice.effort = legacy_default.effort;
                }
                choice
            }))
    }

    pub(crate) fn resolve_role_model(
        &self,
        thread: &str,
        role: ModelRole,
    ) -> Result<ConversationModelSelection> {
        match self.role_override(thread, role)? {
            Some(choice) => Ok(choice),
            None => self.default_role_model(role),
        }
    }
}

/// Only the originating user message can opt into higher quota consumption.
/// Do not scan history, tool output, delegate instructions or scheduled events.
fn urgent(text: &str) -> bool {
    let text = text.to_lowercase().replace('’', "'");
    let contains = |phrases: &[&str]| phrases.iter().any(|phrase| text.contains(phrase));
    if contains(&[
        "急がな", "急ぎでは", "急ぎじゃ", "急ぎでない", "急ぎません", "急いでない",
        "急ぐ必要", "ゆっくり", "節約", "温存", "通常で", "通常速度", "使わない", "使わず",
        "使わなく", "不要", "抑えて", "抑えたい", "急ぎでなく", "急いでいな", "通常モード",
        "急ぎでなけ", "急いでません", "急ぐな",
        "no rush", "not urgent", "not in a hurry", "no hurry", "no need to rush", "non-urgent",
        "not an urgent", "not that urgent", "isn't urgent", "avoid fast", "save tokens", "low quota",
        "take your time", "save quota", "save my quota", "conserve", "limit usage",
        "save credits", "save usage", "save my credits", "standard speed", "no fast", "don't use fast", "do not use fast",
    ]) {
        return false;
    }
    contains(&["至急", "急ぎ", "急いで", "今すぐ", "最優先で", "緊急", "速度優先",
               "なるべく早く", "できるだけ早く", "早急に", "fast を使って", "fastを使って",
               "right away", "as soon as possible"])
        || text.trim_start().starts_with("use fast mode")
        || text.split(|c: char| !c.is_alphanumeric())
            .any(|word| matches!(word, "urgent" | "urgently" | "asap" | "immediately"))
}

fn select_model(
    mut choice: ConversationModelSelection, catalog: &[ConversationModelOption], hurry: bool,
) -> Result<(ConversationModelSelection, bool)> {
    ensure!(choice.fast != FastMode::Auto || choice.automatic,
        "Automatic Fast requires automatic model selection");
    let supported = choice.supports_fast(catalog);
    ensure!(choice.fast != FastMode::On || supported, "Fast is unavailable for this model and effort");
    let priority = choice.fast == FastMode::On || (choice.fast == FastMode::Auto && hurry && supported);
    if choice.automatic {
        // Prefer the role's concrete model when eligible, then provider order.
        // Keep the saved fallback for standard requests during discovery outages.
        let selected = choice.candidates(catalog)
            .filter(|option| !priority || option.supports_fast)
            .min_by_key(|option| option.model != choice.model)
            .map(|option| option.model.clone());
        if let Some(model) = selected {
            choice.model = model;
        }
    }
    Ok((choice, priority))
}

impl Server {
    pub(crate) async fn request_model(
        &self, choice: ConversationModelSelection, turn: Option<&crate::store::Turn>,
        worker: Option<&Toryo>,
    ) -> Result<(ConversationModelSelection, bool)> {
        if !choice.automatic && choice.fast == FastMode::Off {
            return Ok((choice, false));
        }
        ensure!(choice.backend == Some(ConversationBackend::Codex),
            "Fast and automatic model selection require Codex");
        let catalog = self.desk.models(self, ConversationBackend::Codex, true).await.unwrap_or_default();
        let hurry = choice.fast == FastMode::Auto
            && turn.is_some_and(|turn| turn.source() == "user" && urgent(&turn.text))
            && !self.desk.rate_limits.current().await.iter().any(|limits| {
                limits.provider == ConversationBackend::Codex
                    && limits.tightest(rate_limits::now())
                        .is_some_and(|window| window.remaining_percent < rate_limits::WARNING_PERCENT)
            });
        let (selected, priority) = select_model(choice.clone(), &catalog, hurry)?;
        if let Some(route) = worker.filter(|_| priority) {
            // The remote CLI/account can differ from the one providing the UI catalog.
            let confirmed = route.agent(serde_json::json!({
                "op":"check_settings", "model":selected.model, "effort":selected.effort, "fast":true,
            }), "agent_model").await;
            if !confirmed.is_ok_and(|model| model == selected.model) {
                ensure!(choice.fast == FastMode::Auto, "The worker could not confirm Fast support");
                return select_model(choice, &catalog, false);
            }
        }
        Ok((selected, priority))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_auto_requires_positive_urgency_and_respects_conservation() {
        for text in ["急ぎで頼む", "至急直して", "今すぐ返事して", "URGENT!", "Fix ASAP"] {
            assert!(urgent(text), "{text}");
        }
        for text in [
            "普通の依頼", "urgent but save quota", "not urgent", "insurgent", "fast modeの設定を説明して",
            "急ぎじゃない", "急いで。ただし利用枠は節約して", "急ぎだけど通常で", "至急。Fast は使わないで",
        ] {
            assert!(!urgent(text), "{text}");
        }
    }

    #[test]
    fn fast_auto_resolves_a_concrete_model_and_tier_per_request() -> Result<()> {
        let catalog = ["normal", "priority"].map(|model| ConversationModelOption {
            backend: ConversationBackend::Codex,
            supports_fast: model == "priority",
            model: model.into(),
            label: model.into(),
            efforts: vec!["low".into()],
        });
        let mut choice = ConversationModelSelection {
            model: "normal".into(), backend: Some(ConversationBackend::Codex),
            effort: Some("low".into()), automatic: true, fast: FastMode::Auto,
        };
        for (hurry, name, fast) in [(true, "priority", true), (false, "normal", false)] {
            let (selected, tier) = select_model(choice.clone(), &catalog, hurry)?;
            assert_eq!(selected.model, name);
            assert_eq!(tier, fast);
        }
        for missing in [&catalog[..1], &catalog[..0]] {
            assert_eq!(select_model(choice.clone(), missing, true)?, (choice.clone(), false));
        }
        choice.effort = Some("high".into());
        assert!(!select_model(choice.clone(), &catalog, true)?.1);
        choice.effort = None;
        choice.automatic = false;
        assert!(select_model(choice.clone(), &catalog, true).is_err());
        choice.fast = FastMode::On;
        assert!(select_model(choice.clone(), &catalog, true).is_err());
        choice.model = "priority".into();
        assert!(select_model(choice.clone(), &catalog, false)?.1);
        choice.fast = FastMode::Off;
        assert!(!select_model(choice, &catalog, true)?.1);
        Ok(())
    }
}
