//! Runtime and provider selection, independent of model identifiers.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The executable responsible for the agent's tool loop.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntime {
    Codex,
    ClaudeCode,
}

/// The service receiving inference requests.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelProvider {
    Openai,
    Anthropic,
    Openrouter,
}

/// A resolved model choice. Credentials are deliberately not part of this value.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentModel {
    pub runtime: AgentRuntime,
    pub provider: ModelProvider,
    pub model: String,
}

impl AgentModel {
    /// Preserve the meaning of requests that supplied only a model identifier.
    pub fn legacy(model: impl Into<String>) -> Self {
        Self {
            runtime: AgentRuntime::Codex,
            provider: ModelProvider::Openai,
            model: model.into(),
        }
    }

    /// Reject model identifiers that cannot be passed to a runtime.
    pub fn validate(&self) -> Result<(), crate::Error> {
        if self.model.trim().is_empty() || self.model.contains('\0') {
            return Err(crate::Error::InvalidInput);
        }
        Ok(())
    }
}

/// Availability of a feature or model combination in this Toryo version.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityStatus {
    Available,
    Unavailable,
    Unknown,
}

/// Capabilities reported independently of a model's own, possibly unknown limits.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentCapabilities {
    pub runtime: AgentRuntime,
    pub provider: ModelProvider,
    pub availability: CapabilityStatus,
    pub streaming: CapabilityStatus,
    /// Graceful native interruption. Job cancellation still stops the runtime tree.
    pub interrupt: CapabilityStatus,
    pub approvals: CapabilityStatus,
    pub resume: CapabilityStatus,
    pub usage: CapabilityStatus,
    pub model_list: CapabilityStatus,
    /// Instructions accepted during a turn wait for the next turn boundary.
    pub input_queued: CapabilityStatus,
    /// Model-specific and real-provider execution remain unverified.
    pub model_execution: CapabilityStatus,
    /// Whether the runtime supplies a command sandbox. None means not established.
    pub command_sandbox: Option<bool>,
}

/// Describe what this build implements; a model's own abilities still require discovery.
pub fn agent_capabilities(runtime: AgentRuntime, provider: ModelProvider) -> AgentCapabilities {
    let availability = match (runtime, provider) {
        (AgentRuntime::Codex, ModelProvider::Openai | ModelProvider::Openrouter) => CapabilityStatus::Available,
        (AgentRuntime::ClaudeCode, ModelProvider::Anthropic) if cfg!(any(unix, windows)) => CapabilityStatus::Available,
        _ => CapabilityStatus::Unavailable,
    };
    let codex = if runtime == AgentRuntime::Codex { availability } else { CapabilityStatus::Unavailable };
    AgentCapabilities {
        runtime,
        provider,
        availability,
        streaming: availability,
        interrupt: if runtime == AgentRuntime::ClaudeCode && cfg!(windows) {
            CapabilityStatus::Unavailable
        } else {
            availability
        },
        approvals: codex,
        resume: availability,
        usage: if runtime == AgentRuntime::ClaudeCode {
            availability
        } else if availability == CapabilityStatus::Available {
            CapabilityStatus::Unknown
        } else {
            CapabilityStatus::Unavailable
        },
        // Catalog lookup currently validates one model; it is not a public list API.
        model_list: CapabilityStatus::Unavailable,
        input_queued: availability,
        model_execution: CapabilityStatus::Unknown,
        command_sandbox: if cfg!(windows) && runtime == AgentRuntime::ClaudeCode {
            Some(false)
        } else {
            None
        },
    }
}

/// Named choices can be loaded by an embedding host and resolved before submission.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentModels {
    pub models: BTreeMap<String, AgentModel>,
}

impl AgentModels {
    pub fn validate(&self) -> Result<(), crate::Error> {
        for (name, model) in &self.models {
            if name.trim().is_empty() || name.contains('\0') {
                return Err(crate::Error::InvalidInput);
            }
            model.validate()?;
        }
        Ok(())
    }

    pub fn resolve(&self, name: &str) -> Result<AgentModel, crate::Error> {
        let model = self.models.get(name).ok_or_else(|| {
            crate::Error::AgentSettings("unknown named agent model".into())
        })?;
        model.validate()?;
        Ok(model.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_do_not_advertise_unimplemented_runtimes() {
        assert_eq!(
            agent_capabilities(AgentRuntime::Codex, ModelProvider::Openai).availability,
            CapabilityStatus::Available
        );
        let claude = agent_capabilities(AgentRuntime::ClaudeCode, ModelProvider::Anthropic);
        assert_eq!(claude.availability, if cfg!(any(unix, windows)) {
            CapabilityStatus::Available
        } else {
            CapabilityStatus::Unavailable
        });
        assert_eq!(agent_capabilities(AgentRuntime::ClaudeCode, ModelProvider::Openrouter).availability,
            CapabilityStatus::Unavailable);
        if cfg!(windows) {
            assert_eq!(claude.command_sandbox, Some(false));
        }
    }

    #[test]
    fn named_models_parse_from_toml_without_credential_fields() {
        let text = r#"
            [models.review]
            runtime = "codex"
            provider = "openrouter"
            model = "vendor/model"
        "#;
        let models: AgentModels = toml::from_str(text).unwrap();
        assert_eq!(models.resolve("review").unwrap().provider, ModelProvider::Openrouter);
        assert!(toml::from_str::<AgentModels>(&format!("{text}\napi_key = \"ignored\"")).is_err());
    }

    #[test]
    fn legacy_model_keeps_codex_openai() {
        let model = AgentModel::legacy("example");
        assert_eq!(model.runtime, AgentRuntime::Codex);
        assert_eq!(model.provider, ModelProvider::Openai);
        assert!(model.validate().is_ok());
    }

    #[test]
    fn named_models_are_validated_and_do_not_contain_credentials() {
        let mut models = AgentModels::default();
        models.models.insert("router".into(), AgentModel {
            runtime: AgentRuntime::Codex,
            provider: ModelProvider::Openrouter,
            model: "vendor/model".into(),
        });
        let resolved = models.resolve("router").unwrap();
        assert_eq!(resolved.model, "vendor/model");
        assert!(models.resolve("missing").is_err());
        let wire = serde_json::to_string(&resolved).unwrap();
        assert_eq!(wire, r#"{"runtime":"codex","provider":"openrouter","model":"vendor/model"}"#);
        assert!(AgentModel { model: " ".into(), ..resolved }.validate().is_err());
    }
}
