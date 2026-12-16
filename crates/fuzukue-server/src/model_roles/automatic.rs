use super::{
    speed, workload, AutoModelDecision, AutoModelReason, Candidate, ConversationBackend,
    ConversationModelSelection, ModelRequest, ModelRole,
};
use anyhow::{ensure, Context, Result};
use std::cmp::Reverse;
use toryo_core::codex_family::Family;

// Filter the desk's choices and the dispatcher's choices in the same place.
// Never apply this filter to the manual model picker or to its cached catalog.
pub(super) struct AutomaticCatalog {
    backend: ConversationBackend,
    models: Vec<Candidate>,
    managed: bool,
}

fn gpt_family(model: &str) -> Option<((u32, u32), &str)> {
    let (version, family) = model.strip_prefix("gpt-")?.split_once('-')?;
    let (major, minor) = version.split_once('.').unwrap_or((version, "0"));
    Some(((major.parse().ok()?, minor.parse().ok()?), family))
}

fn family(c: &Candidate) -> Family {
    Family::parse(&c.option.model)
        .expect("validated Codex model")
        .0
}

const EFFORTS: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "ultra"];

fn allowed_efforts(role: ModelRole) -> &'static [&'static str] {
    match role {
        ModelRole::Light | ModelRole::Bulk => &EFFORTS[..=2],
        ModelRole::Front => &EFFORTS[1..],
        ModelRole::Heavy | ModelRole::Consult => &EFFORTS[2..],
    }
}

fn recognized_codex(model: &str) -> bool {
    model == "gpt-reserve"
        || gpt_family(model).is_some_and(|(_, family)| {
            matches!(
                family.split('-').next(),
                Some("astra" | "sol" | "terra" | "luna" | "mini")
            )
        })
}

impl AutomaticCatalog {
    pub(super) fn new(
        backend: ConversationBackend,
        role: ModelRole,
        mut models: Vec<Candidate>,
    ) -> Result<Self> {
        models.retain(|c| c.option.backend == backend);
        // Recognize the catalog before removing legacy entries. A partial list must
        // never turn a restricted Codex catalog into a generic one.
        let managed = backend == ConversationBackend::Codex
            && models.iter().any(|c| recognized_codex(&c.option.model));
        models.retain(|c| !c.older);
        if managed {
            models.retain_mut(|c| {
                let Some((kind, _)) = Family::parse(&c.option.model) else { return false };
                let allowed = match kind {
                    Family::Terra | Family::Luna => allowed_efforts(ModelRole::Light),
                    _ => allowed_efforts(role),
                };
                c.option
                    .efforts
                    .retain(|level| allowed.contains(&level.as_str()));
                true
            });
            ensure!(
                !models.is_empty(),
                "No supported current Codex generation in the model list. Refresh the list or choose a fixed model."
            );
            ensure!(
                models.iter().any(|c| !c.option.efforts.is_empty()),
                "No current Codex model supports the reasoning effort required for the {} role.",
                role.as_str()
            );
            models.sort_by_cached_key(|c| {
                let (kind, version) = Family::parse(&c.option.model).unwrap();
                (kind, Reverse(version))
            });
        }
        Ok(Self {
            backend,
            models,
            managed,
        })
    }

    // Generic providers can omit effort levels or modality metadata. Respect
    // explicit exclusions while retaining their existing provider defaults.
    fn missing(&self, c: &Candidate, fast: bool, image: bool) -> Option<&'static str> {
        if self.managed && c.option.efforts.is_empty() {
            Some("role reasoning effort")
        } else if fast && !c.option.supports_fast {
            Some("Fast")
        } else if image && c.images == Some(false) {
            Some("image input")
        } else {
            None
        }
    }

    // Show one compatible generation per family. A suggestion cannot pin a
    // previous family or bypass version and capability checks.
    pub(super) fn candidates(&self, fast: bool, image: bool) -> impl Iterator<Item = &Candidate> {
        let mut previous = None;
        self.models.iter().filter(move |c| {
            if self.missing(c, fast, image).is_some() {
                return false;
            }
            if !self.managed {
                return true;
            }
            let kind = family(c);
            previous.replace(kind) != Some(kind)
        })
    }

    pub(super) fn choose(
        &self,
        setting: &ConversationModelSelection,
        role: ModelRole,
        text: &str,
        request: ModelRequest<'_>,
    ) -> Result<AutoModelDecision> {
        let task = workload(role, text);
        let desired = match task {
            AutoModelReason::Complex => "high",
            AutoModelReason::Quick => "low",
            _ => "medium",
        };
        let delegated = |c: &Candidate| {
            request.requested.is_some_and(|(name, effort)| {
                name == c.option.model
                    && effort.is_none_or(|e| c.option.efforts.iter().any(|v| v == e))
            })
        };
        // For custom catalogs and Claude preserve task fit and catalog order
        // as the tie-breaker. No generation ordering is known for these IDs.
        let rank = |c: &&Candidate| {
            Reverse((
                delegated(c),
                c.option.model != "default",
                !request.image || c.images == Some(true),
                c.kind == task,
                c.option.efforts.iter().any(|e| e == desired),
                c.kind == AutoModelReason::Standard,
            ))
        };
        let (model, missing) = if self.managed {
            use Family::*;
            let intent = Family::for_task(text, task == AutoModelReason::Quick, request.image);
            let order: &[Family] = match intent {
                Astra => &[Astra],
                Sol => &[Sol, Astra],
                Terra => &[Terra, Luna, Sol, Astra],
                Luna => &[Luna, Terra, Sol, Astra],
            };
            let pick = order.iter().find_map(|kind| {
                self.candidates(setting.fast, request.image)
                    .find(|c| family(c) == *kind)
            });
            let missing = self
                .models
                .iter()
                .find(|c| family(c) == intent)
                .or_else(|| pick.and_then(|target| self.models.iter().find(|c| family(c) == family(target))))
                .and_then(|c| self.missing(c, setting.fast, request.image));
            (pick, missing)
        } else {
            let preferred = self.models.iter().min_by_key(rank);
            let missing = preferred.and_then(|c| self.missing(c, setting.fast, request.image));
            (
                self.candidates(setting.fast, request.image)
                    .min_by_key(rank),
                missing,
            )
        };
        let model = model
        .with_context(|| {
            let requirements = match (setting.fast, request.image) {
                (true, true) => " with Fast and image input",
                (true, false) => " with Fast",
                (false, true) => " with image input",
                (false, false) => "",
            };
            format!(
                "No compatible non-legacy {} model for the {} role{requirements}. Check the model list or choose a fixed model.",
                self.backend.as_str(),
                role.as_str()
            )
        })?;

        let option = &model.option;
        let (fast, fast_reason) = speed(setting, request, option.supports_fast);
        let (effort, mut reason) = if self.managed {
            if matches!(family(model), Family::Terra | Family::Luna) {
                codex_effort(model, AutoModelReason::Quick, "low", text, request)?
            } else {
                codex_effort(model, task, desired, text, request)?
            }
        } else if delegated(model) {
            let level = request.requested.and_then(|(_, level)| level);
            (level.map(str::to_owned), AutoModelReason::Delegated)
        } else {
            (
                option
                    .efforts
                    .iter()
                    .find(|e| e.as_str() == desired)
                    .cloned(),
                task,
            )
        };
        if let Some(requirement) = missing {
            // Only bounded, server-defined values belong in this diagnostic.
            eprintln!(
                "Automatic {} {} fallback: preferred model lacks {requirement}",
                self.backend.as_str(),
                role.as_str()
            );
            reason = AutoModelReason::Fallback;
        }
        Ok(AutoModelDecision {
            selection: ConversationModelSelection {
                backend: Some(option.backend),
                model: option.model.clone(),
                automatic: false,
                effort,
                fast,
                auto_fast: false,
            },
            reason,
            fast_reason,
        })
    }
}

fn codex_effort(
    model: &Candidate,
    task: AutoModelReason,
    desired: &str,
    text: &str,
    request: ModelRequest<'_>,
) -> Result<(Option<String>, AutoModelReason)> {
    let option = &model.option;
    // The model, reasoning effort and Fast suggestions are independent.
    // A stale model name can still carry a useful, compatible effort.
    let suggested = request
        .suggested_effort
        .or_else(|| request.requested.and_then(|(_, level)| level));
    let compatible = suggested.filter(|level| option.efforts.iter().any(|v| v == level));
    let deep = compatible.is_none() && task != AutoModelReason::Quick && needs_deep_reasoning(text);
    let reason = if (request.requested.is_some() || compatible.is_some())
        && request
            .requested
            .is_none_or(|(name, _)| name == option.model)
        && suggested == compatible
    {
        AutoModelReason::Delegated
    } else if deep {
        AutoModelReason::Complex
    } else {
        task
    };
    let desired = if deep { "ultra" } else { desired };
    let rank = |level: &str| {
        EFFORTS
            .iter()
            .position(|&v| v == level)
            .expect("validated effort")
    };
    let effort = compatible
        .or_else(|| {
            let target = rank(desired);
            option
                .efforts
                .iter()
                .min_by_key(|level| rank(level).abs_diff(target))
                .map(String::as_str)
        })
        .context("No supported reasoning effort for the selected model")?;
    Ok((Some(effort.to_owned()), reason))
}

// Do not spend Ultra on every Heavy job, routine change or long document.
fn needs_deep_reasoning(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let has = |keywords: &[&str]| keywords.iter().any(|keyword| lower.contains(keyword));
    has(&[
        "根本原因",
        "デッドロック",
        "競合状態",
        "セキュリティ監査",
        "脅威分析",
        "深く考",
        "徹底的に検証",
        "root cause",
        "deadlock",
        "race condition",
        "security audit",
        "threat model",
        "deep reasoning",
    ]) || (has(&["設計", "design", "architecture"])
        && has(&["実装", "implement", "refactor"])
        && has(&["検証", "テスト", "verify", "test"]))
}
