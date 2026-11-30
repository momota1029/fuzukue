use fuzukue_proto::{AgentBackend, AgentSelection, ChatSettings, CodexModel, Tier};

use crate::Workspace;

pub(crate) struct Defaults {
    light: AgentSelection,
    standard: AgentSelection,
    heavy: AgentSelection,
    catalog_fallback: [bool; 3],
}

impl Defaults {
    fn from_catalog(models: &[CodexModel]) -> Option<Self> {
        let select = |slugs: &[&str], effort: &str| {
            let model = slugs.iter().find_map(|slug| models.iter().find(|model| model.slug == *slug))
                .or_else(|| models.first())?;
            let effort = model.effort_levels.iter().find(|level| *level == effort)
                .cloned().or_else(|| model.default_effort.clone());
            Some(AgentSelection {
                backend: AgentBackend::Codex,
                model: Some(model.slug.clone()),
                effort,
            })
        };
        let light = ["gpt-6-luna", "gpt-5.6-luna", "gpt-6.1-terra"];
        let standard = ["gpt-6.1-terra", "gpt-5.6-terra"];
        let heavy = ["gpt-6.2-sol", "gpt-6.1-sol", "gpt-6-sol"];
        let fallback = |slugs: &[&str]| !slugs.iter().any(|slug| models.iter().any(|model| model.slug == *slug));
        Some(Self {
            light: select(&light, "low")?,
            standard: select(&standard, "medium")?,
            heavy: select(&heavy, "high")?,
            catalog_fallback: [fallback(&light), fallback(&standard), fallback(&heavy)],
        })
    }

    pub(crate) fn catalog_fallback(&self, tier: Tier) -> bool {
        self.catalog_fallback[match tier { Tier::Light => 0, Tier::Standard => 1, Tier::Heavy => 2 }]
    }

    pub(crate) fn worker(&self, tier: Tier) -> AgentSelection {
        match tier {
            Tier::Light => &self.light,
            Tier::Standard => &self.standard,
            Tier::Heavy => &self.heavy,
        }.clone()
    }
}

impl Workspace {
    pub(crate) async fn prepare_codex_defaults(&self) {
        self.codex_defaults.get_or_init(|| async {
            #[cfg(test)]
            if !self.codex_only_fixture.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            #[cfg(not(test))]
            if tokio::task::spawn_blocking(crate::claude::cli_efforts).await.map_or(true, |levels| levels.is_some()) {
                return None;
            }
            Defaults::from_catalog(&self.codex_models().await)
        }).await;
    }

    pub(crate) fn codex_defaults(&self) -> Option<&Defaults> {
        self.codex_defaults.get()?.as_ref()
    }

    pub(crate) fn automatic_summary_model(&self, title: bool) -> AgentSelection {
        let settings = self.agent_settings();
        let configured = if title { settings.thread_title.or(settings.summary) } else { settings.summary };
        configured.or_else(|| self.codex_defaults().map(|defaults| defaults.worker(Tier::Light)))
            .unwrap_or_else(AgentSelection::summary_default)
    }

    pub(crate) fn partner_default_selection(&self, session: Option<&str>, mut settings: ChatSettings) -> ChatSettings {
        let Some(defaults) = self.codex_defaults() else { return settings };
        if settings.model.is_none() && settings.effort.is_none()
            && !self.hub.read_threads(|store| store.partner_default_configured
                || session.is_some_and(|id| store.partner_pinned(id)))
        {
            let selection = defaults.worker(Tier::Standard);
            settings.model = selection.model;
            settings.effort = selection.effort;
        }
        settings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_fallback_records_when_standard_preferences_are_missing() {
        let model = |slug: &str| CodexModel {
            slug: slug.into(),
            label: slug.into(),
            effort_levels: vec!["high".into(), "medium".into()],
            default_effort: None,
        };
        let defaults = Defaults::from_catalog(&[model("gpt-6.2-sol")]).unwrap();
        assert_eq!(defaults.worker(Tier::Standard).model.as_deref(), Some("gpt-6.2-sol"));
        assert!(defaults.catalog_fallback(Tier::Standard));
        assert!(!defaults.catalog_fallback(Tier::Heavy));
        let defaults = Defaults::from_catalog(&[model("gpt-6.2-sol"), model("gpt-6.1-terra")]).unwrap();
        assert_eq!(defaults.worker(Tier::Standard).model.as_deref(), Some("gpt-6.1-terra"));
        assert!(!defaults.catalog_fallback(Tier::Standard));
    }
}
