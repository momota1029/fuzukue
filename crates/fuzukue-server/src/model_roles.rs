use anyhow::Result;
use fuzukue_server_protocol::{ConversationBackend, ConversationModelSelection, ModelRole};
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
            backend: Some(backend(self.settings.desk.adapter)),
            model: self.settings.models.front.clone(),
            effort: self.settings.models.front_effort.clone(),
        };
        match role {
            ModelRole::Front => front(),
            ModelRole::Consult => ConversationModelSelection {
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
