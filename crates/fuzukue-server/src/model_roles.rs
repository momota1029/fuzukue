use anyhow::Result;
use fuzukue_server_protocol::{
    AutoFastReason, AutoModelDecision, AutoModelReason, ConversationBackend, ConversationModelOption,
    ConversationModelSelection, ModelRole,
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
        auto_fast: false,
        fast: false,
        automatic: false,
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
            auto_fast: false,
            fast: false,
            automatic: false,
            backend: Some(backend(self.settings.desk.adapter)),
            model: self.settings.models.front.clone(),
            effort: self.settings.models.front_effort.clone(),
        };
        match role {
            ModelRole::Front => front(),
            ModelRole::Consult => ConversationModelSelection {
                auto_fast: false,
                fast: false,
                automatic: false,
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
        Ok(self.store.role_model(Some(thread), role)?.map(|mut choice| {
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

    pub(crate) fn resolve_role_model(&self, thread: &str, role: ModelRole) -> Result<ConversationModelSelection> {
        match self.role_override(thread, role)? {
            Some(choice) => Ok(choice),
            None => self.default_role_model(role),
        }
    }
}

// Classify locally so choosing the first model never costs another model turn.
fn workload(role: ModelRole, text: &str) -> AutoModelReason {
    use AutoModelReason::*;
    let text = text.trim();
    if text.is_empty() {
        return Standard;
    }
    if role == ModelRole::Heavy || (role != ModelRole::Bulk && text.chars().nth(1200).is_some()) {
        return Complex;
    }
    let lower = text.to_ascii_lowercase();
    if [
        "設計",
        "実装",
        "レビュー",
        "仕様",
        "矛盾",
        "検証",
        "調査",
        "調べ",
        "原因",
        "解析",
        "修正",
        "変更",
        "更新",
        "削除",
        "移行",
        "最適化",
        "セキュリティ",
        "デプロイ",
        "慎重",
        "じっくり",
        "review",
        "implement",
        "debug",
        "analy",
        "design",
        "investigat",
        "migrat",
        "security",
        "refactor",
        "deploy",
        "optimiz",
        "diagnos",
        "verify",
        "fix ",
    ]
    .iter()
    .any(|keyword| lower.contains(keyword))
    {
        return Complex;
    }
    let short = text.chars().nth(160).is_none();
    if matches!(role, ModelRole::Bulk | ModelRole::Light)
        || (short
            && [
                "短く",
                "言い換",
                "書き換え",
                "要約",
                "翻訳",
                "訳して",
                "一言",
                "教えて",
                "とは",
                "って何",
                "意味",
                "何時",
                "何日",
                "何曜日",
                "ありがとう",
                "おはよう",
                "こんにちは",
                "？",
                "?",
                "shorten",
                "rephrase",
                "summarize",
                "translate",
                "hello",
                "thanks",
            ]
            .iter()
            .any(|keyword| lower.contains(keyword)))
    {
        Quick
    } else {
        Standard
    }
}

// Provider descriptions stay on the server. They are useful for matching
// tasks to a capability, but are not instructions for the model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub option: ConversationModelOption,
    kind: AutoModelReason,
    older: bool,
    images: Option<bool>,
}

impl Candidate {
    pub(crate) fn from_cli(option: ConversationModelOption, row: &serde_json::Value) -> Self {
        use AutoModelReason::*;
        let info = format!(
            "{} {} {}",
            row["description"].as_str().unwrap_or_default(),
            option.label,
            option.model
        )
        .to_ascii_lowercase();
        let has = |keywords: &[&str]| keywords.iter().any(|word| info.contains(word));
        let kind = if has(&["complex", "most capable", "advanced reasoning", "heavy", "opus"]) {
            Complex
        } else if has(&["everyday", "general purpose", "balanced", "sonnet"]) {
            Standard
        } else if has(&["fast", "light", "mini", "haiku", "affordable", "simpler", "easier"]) {
            Quick
        } else {
            Standard
        };
        let images = row["inputModalities"]
            .as_array()
            .map(|modes| modes.iter().any(|mode| mode == "image"));
        Self {
            option,
            kind,
            older: has(&["previous generation", "legacy", "deprecated"]),
            images,
        }
    }
}

// The router only sees a service, its live catalog and the current request.
// There is deliberately no fixed model, saved effort or role preference here.
fn decide(
    backend: ConversationBackend,
    reason: AutoModelReason,
    models: &[Candidate],
    requested: Option<(&str, Option<&str>)>,
    image: bool,
    fast: bool,
) -> Result<AutoModelDecision> {
    use AutoModelReason::*;
    let candidates = models.iter().filter(|c| {
        c.option.backend == backend && (!fast || c.option.supports_fast) && (!image || c.images != Some(false))
    });
    let selection = |model: &str, effort: Option<&str>, reason| AutoModelDecision {
        selection: ConversationModelSelection {
            auto_fast: false,
            fast,
            automatic: false,
            backend: Some(backend),
            model: model.to_owned(),
            effort: effort.map(str::to_owned),
        },
        reason,
        fast_reason: None,
    };
    if let Some((model, effort)) = requested {
        if candidates
            .clone()
            .any(|c| c.option.model == model && effort.is_none_or(|e| c.option.efforts.iter().any(|v| v == e)))
        {
            return Ok(selection(model, effort, Delegated));
        }
    }
    let desired = match reason {
        Quick => "low",
        Complex => "high",
        _ => "medium",
    };
    // Resolve ties in catalog order without interpreting a provider's default
    // flag as a preference. Prefer explicit capabilities to opaque aliases.
    let chosen = candidates.rev().max_by_key(|c| (
        c.option.model != "default",
        !image || c.images == Some(true),
        !c.older,
        c.kind == reason,
        c.option.efforts.iter().any(|e| e == desired),
        c.kind == Standard,
    )).ok_or_else(|| anyhow::anyhow!(
        "No compatible {}{} models available for automatic selection. Check the model list or choose a model.",
        backend.as_str(), if fast { " Fast" } else { "" }))?;
    let effort = chosen
        .option
        .efforts
        .iter()
        .find(|e| e.as_str() == desired)
        .map(String::as_str);
    Ok(selection(&chosen.option.model, effort, reason))
}

/// User text stays separate from generated instructions, tool output and documents.
#[derive(Clone, Copy, Default)]
pub(crate) struct ModelRequest<'a> {
    pub user: &'a str,
    pub suggested_fast: Option<bool>,
    pub requested: Option<(&'a str, Option<&'a str>)>,
    pub image: bool,
}

// The desk needs a tier before its first token. Ignore quotations, Markdown code and
// quoted replies, and reserve priority for an explicit cue or a desk suggestion.
fn speed_hint(text: &str) -> Option<AutoFastReason> {
    use AutoFastReason::*;
    let mut fenced = false;
    let mut urgent = false;
    let mut quote = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced || line.starts_with('>') {
            continue;
        }
        let mut words = String::from(" ");
        let mut compact = String::with_capacity(line.len());
        for ch in line.chars() {
            if let Some(end) = quote {
                if ch == end {
                    quote = None;
                }
                continue;
            }
            quote = match ch {
                '「' => Some('」'),
                '『' => Some('』'),
                '“' => Some('”'),
                '"' | '`' => Some(ch),
                _ => None,
            };
            if quote.is_none() && !ch.is_whitespace() {
                compact.push(ch.to_ascii_lowercase());
            }
            if ch.is_ascii_alphanumeric() {
                words.push(ch.to_ascii_lowercase());
            } else if !words.ends_with(' ') {
                words.push(' ');
            }
        }
        words.push(' ');
        let has = |ja: &[&str], en: &[&str]| {
            ja.iter().any(|p| compact.contains(p)) || en.iter().any(|p| words.contains(p))
        };
        if has(
            &[
                "急がない",
                "急がなく",
                "急いでない",
                "急いでいない",
                "急ぎじゃな",
                "急ぎではな",
                "急ぎでない",
                "急ぎでなく",
                "急ぎません",
                "急いでません",
                "急いでいません",
                "急ぐ必要はな",
                "至急ではな",
                "至急じゃな",
                "至急ではありま",
                "今すぐじゃな",
                "今すぐでな",
                "今すぐではな",
                "急ぎではありま",
                "ゆっくり",
                "節約",
                "通常速度",
                "通常で",
                "速さより",
                "コスト優先",
                "消費を抑",
                "fastオフ",
                "fastはオフ",
                "fastをオフ",
                "fast不要",
                "fastは不要",
                "fastなし",
                "fastを使わ",
                "fastは使わ",
            ],
            &[
                " no rush ",
                " not urgent ",
                " not immediately ",
                " not right away ",
                " not an urgent ",
                " non urgent ",
                " not in a hurry ",
                " no hurry ",
                " take your time ",
                " don t rush ",
                " do not rush ",
                " save credits ",
                " save quota ",
                " minimize cost ",
                " fast off ",
                " no fast ",
                " normal speed ",
                " don t use fast ",
                " do not use fast ",
                " not time sensitive ",
                " no urgency ",
            ],
        ) {
            return Some(Economy);
        }
        urgent |= has(
            &[
                "至急",
                "急いで",
                "急ぎ",
                "最優先で",
                "今すぐ",
                "できるだけ早く",
                "できるだけ速く",
                "早めに",
                "速さ優先",
                "速度優先",
                "fastで頼",
                "fastでお願",
                "fastで実行",
                "fastをオン",
                "fastオン",
            ],
            &[
                " urgent ",
                " urgently ",
                " asap ",
                " right away ",
                " immediately ",
                " as soon as possible ",
                " time sensitive ",
                " use fast mode ",
                " fast on ",
            ],
        );
    }
    urgent.then_some(Urgent)
}

fn speed(
    setting: &ConversationModelSelection,
    request: ModelRequest<'_>,
    catalog: &[Candidate],
) -> (bool, Option<AutoFastReason>) {
    use AutoFastReason::*;
    if !setting.automatic || !setting.auto_fast || setting.backend != Some(ConversationBackend::Codex) {
        return (setting.fast, None);
    }
    if request.user.trim().is_empty() {
        return (false, Some(Standard));
    }
    let (priority, reason) = match speed_hint(request.user) {
        Some(Economy) => (false, Economy),
        Some(Urgent) => (true, Urgent),
        _ => match request.suggested_fast {
            Some(fast) => (fast, Delegated),
            None => (false, Standard),
        },
    };
    if priority
        && !catalog.iter().any(|c| {
            Some(c.option.backend) == setting.backend
                && c.option.supports_fast
                && (!request.image || c.images != Some(false))
                && (reason == Urgent || request.requested.is_none_or(|(name, _)| c.option.model == name))
        })
    {
        return (false, Some(Unsupported));
    }
    (priority, Some(reason))
}

impl Server {
    pub(crate) fn worker_model_options(&self, thread: &str) -> Result<(serde_json::Value, serde_json::Value)> {
        let mut options = serde_json::Map::new();
        let mut fast = serde_json::Map::new();
        for role in [ModelRole::Light, ModelRole::Heavy, ModelRole::Bulk] {
            let choice = self.resolve_role_model(thread, role)?;
            if let Some(backend) = choice.backend.filter(|_| choice.automatic) {
                let mut candidates = serde_json::Map::new();
                let mut eligible = Vec::new();
                for entry in self.desk.auto_catalog(&self.home, backend) {
                    let model = entry.option;
                    if choice.fast && !model.supports_fast {
                        continue;
                    }
                    if choice.auto_fast && model.supports_fast {
                        eligible.push(model.model.clone());
                    }
                    candidates.insert(model.model, serde_json::json!(model.efforts));
                }
                if !candidates.is_empty() {
                    options.insert(role.as_str().to_owned(), candidates.into());
                }
                if !eligible.is_empty() {
                    fast.insert(role.as_str().to_owned(), serde_json::json!(eligible));
                }
            }
        }
        Ok((options.into(), fast.into()))
    }

    pub(crate) async fn select_model(
        &self,
        thread: Option<&str>,
        role: ModelRole,
        text: &str,
        request: ModelRequest<'_>,
    ) -> Result<ConversationModelSelection> {
        let setting = match thread {
            Some(id) => self.resolve_role_model(id, role)?,
            None => self.default_role_model(role)?,
        };
        if !setting.automatic {
            return Ok(setting);
        }
        let backend = setting
            .backend
            .ok_or_else(|| anyhow::anyhow!("Choose a service for automatic selection"))?;
        let catalog = self.desk.routing_catalog(&self.home, backend).await?;
        let (fast, fast_reason) = speed(&setting, request, &catalog);
        let mut decision = decide(
            backend,
            workload(role, text),
            &catalog,
            request.requested,
            request.image,
            fast,
        )?;
        decision.fast_reason = fast_reason;
        if let Some(id) = thread {
            self.store.save_auto_model(id, role, &decision)?;
        }
        Ok(decision.selection)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(model: &str, description: &str) -> Candidate {
        Candidate::from_cli(
            ConversationModelOption {
                supports_fast: false,
                backend: ConversationBackend::Codex,
                model: model.into(),
                label: model.into(),
                efforts: vec!["low".into(), "medium".into(), "high".into()],
            },
            &serde_json::json!({"description":description}),
        )
    }

    #[test]
    fn quick_intent_never_overrides_complex_context() {
        use AutoModelReason::*;
        for (text, expected) in [
            ("この一文を短くして", Quick),
            ("Translate this into English", Quick),
            ("仕様の矛盾を短くまとめて？", Complex),
            ("Review this code?", Complex),
            ("そのまま進めて", Standard),
            ("", Standard),
        ] {
            assert_eq!(workload(ModelRole::Front, text), expected);
        }
        assert_eq!(workload(ModelRole::Heavy, "shorten this"), Complex);
        assert_eq!(workload(ModelRole::Bulk, "translate texts"), Quick);
    }

    #[test]
    fn automatic_selection_uses_task_fit_not_the_default_or_a_saved_role() -> Result<()> {
        use AutoModelReason::*;
        let models = [
            candidate("a", "Most capable model"),
            candidate("b", "Fast and affordable for easier tasks"),
            candidate("c", "Everyday coding"),
            candidate("d", "Legacy fast model"),
        ];
        for (role, text, name, effort) in [
            (ModelRole::Front, "短くして", "b", "low"),
            (ModelRole::Front, "次の段落を続けて", "c", "medium"),
            (ModelRole::Consult, "仕様をレビュー", "a", "high"),
            (ModelRole::Light, "translate this", "b", "low"),
            (ModelRole::Heavy, "extend this", "a", "high"),
            (ModelRole::Bulk, "edit titles", "b", "low"),
        ] {
            let result = decide(
                ConversationBackend::Codex,
                workload(role, text),
                &models,
                None,
                false,
                false,
            )?;
            assert_eq!(result.selection.model, name);
            assert_eq!(result.selection.effort.as_deref(), Some(effort));
            assert!(!result.selection.automatic);
        }
        let pick = |request| decide(ConversationBackend::Codex, Quick, &models, request, false, false);
        assert_eq!(pick(Some(("a", Some("medium"))))?.reason, Delegated);
        assert_eq!(pick(Some(("a", Some("unknown"))))?, pick(None)?);
        assert_eq!(pick(Some(("unavailable", None)))?, pick(None)?);
        Ok(())
    }

    #[test]
    fn no_automatic_route_to_a_missing_unsupported_or_cross_service_model() -> Result<()> {
        use AutoModelReason::*;
        use ConversationBackend::*;
        let mut text = candidate("a", "everyday");
        text.images = Some(false);
        let mut visual = candidate("b", "visual");
        visual.images = Some(true);
        visual.option.efforts.clear();
        let mut other = candidate("c", "everyday");
        other.option.backend = Claude;
        let models = [text, visual, other];
        assert!(decide(Codex, Standard, &[], None, false, false).is_err());
        assert!(decide(Codex, Quick, &models[2..], None, false, false).is_err());
        assert!(decide(Codex, Standard, &models[..1], None, true, false).is_err());
        let image = decide(Codex, Standard, &models, Some(("a", None)), true, false)?;
        assert_eq!(image.selection.model, "b");
        assert_eq!(image.selection.effort, None);
        assert_eq!(image.reason, Standard);
        let text = decide(Codex, Standard, &models, Some(("c", None)), false, false)?;
        assert_eq!(text.selection.model, "a");
        assert_eq!(text.reason, Standard);
        Ok(())
    }

    #[test]
    fn fast_limits_all_roles_and_worker_suggestions_without_changing_effort() -> Result<()> {
        use ConversationBackend::Codex;
        let plain = candidate("quick", "fast, affordable");
        let mut eligible = candidate("eligible", "everyday");
        eligible.option.supports_fast = true;
        let models = [plain, eligible];
        for role in ModelRole::ALL {
            let reason = workload(role, "translate");
            let picked = decide(Codex, reason, &models, Some(("quick", None)), false, true)?;
            assert!(picked.selection.fast);
            assert_eq!(picked.selection.model, "eligible");
            assert_eq!(picked.reason, reason);
            let regular = decide(Codex, reason, &models, Some(("quick", None)), false, false)?;
            assert!(!regular.selection.fast);
            assert_eq!(regular.selection.model, "quick");
            let delegated = decide(Codex, reason, &models, Some(("eligible", Some("high"))), false, true)?;
            assert_eq!(delegated.reason, AutoModelReason::Delegated);
            assert_eq!(delegated.selection.effort.as_deref(), Some("high"));
            assert!(delegated.selection.fast);
            assert!(decide(Codex, reason, &models[..1], None, false, true).is_err());
        }
        Ok(())
    }

    #[test]
    fn priority_needs_an_explicit_cue_and_respects_economy_first() {
        use AutoFastReason::*;
        for text in ["至急、お願い", "できるだけ早く調査して", "ASAP!", "urgent review", "Fast をオンにして"]
        {
            assert_eq!(speed_hint(text), Some(Urgent), "{text}");
        }
        for text in [
            "急ぎではないよ",
            "急いで。でも消費を抑えて",
            "至急\nFast はオフで",
            "Non-urgent",
            "Not urgent",
            "ASAP if possible, but no rush",
            "Do not use Fast mode",
        ] {
            assert_eq!(speed_hint(text), Some(Economy), "{text}");
        }
        for text in [
            "",
            "短くして",
            "Fast とは？",
            "Fastですか",
            "urgentcare",
            "「至急」を訳して",
            "次を要約「原文\n至急、調べて」",
            "Translate \"URGENT\"",
            "> 急いで\nこれを要約",
            "`今すぐ`",
            "```\nASAP!\n```",
        ] {
            assert_eq!(speed_hint(text), None, "{text}");
        }
    }

    #[test]
    fn automatic_fast_respects_manual_settings_and_ignores_background_text() {
        use AutoFastReason::*;
        let mut eligible = candidate("eligible", "everyday");
        eligible.option.supports_fast = true;
        eligible.images = Some(false);
        let models = [eligible, candidate("plain", "most capable")];
        let auto = ConversationModelSelection {
            auto_fast: true,
            fast: false,
            automatic: true,
            backend: Some(ConversationBackend::Codex),
            model: "plain".into(),
            effort: None,
        };
        let proposal = ModelRequest {
            user: "Review",
            suggested_fast: Some(true),
            ..Default::default()
        };
        let choose = |req| speed(&auto, req, &models);
        assert_eq!(choose(proposal), (true, Some(Delegated)));
        assert_eq!(
            choose(ModelRequest {
                suggested_fast: Some(false),
                ..proposal
            }),
            (false, Some(Delegated))
        );
        assert_eq!(choose(ModelRequest { user: "", ..proposal }), (false, Some(Standard)));
        assert_eq!(
            choose(ModelRequest {
                user: "急がない",
                ..proposal
            }),
            (false, Some(Economy))
        );
        assert_eq!(
            choose(ModelRequest {
                user: "至急",
                suggested_fast: Some(false),
                ..proposal
            }),
            (true, Some(Urgent))
        );
        assert_eq!(
            choose(ModelRequest {
                image: true,
                user: "至急",
                ..proposal
            }),
            (false, Some(Unsupported))
        );
        assert_eq!(
            choose(ModelRequest {
                requested: Some(("plain", None)),
                ..proposal
            }),
            (false, Some(Unsupported))
        );
        assert_eq!(speed(&auto, proposal, &models[1..]), (false, Some(Unsupported)));
        for fast in [false, true] {
            for automatic in [false, true] {
                let manual = ConversationModelSelection {
                    fast,
                    automatic,
                    auto_fast: false,
                    ..auto.clone()
                };
                let opposite = ModelRequest {
                    suggested_fast: Some(!fast),
                    ..proposal
                };
                assert_eq!(speed(&manual, opposite, &models), (fast, None));
            }
        }
        let prior = serde_json::json!({"selection":{"backend":"codex","model":"plain"},"reason":"quick"});
        let history: AutoModelDecision = serde_json::from_value(prior.clone()).unwrap();
        assert_eq!(history.fast_reason, None);
        assert_eq!(serde_json::to_value(history).unwrap(), prior);
    }

    #[test]
    fn prior_settings_are_fixed_and_never_serialize_an_automatic_flag() {
        let prior = serde_json::json!({"backend":"codex","model":"base","effort":"high"});
        let old: ConversationModelSelection = serde_json::from_value(prior.clone()).unwrap();
        assert!(!old.automatic && !old.fast);
        assert_eq!(serde_json::to_value(old).unwrap(), prior);
    }
}
