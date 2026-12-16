use anyhow::Result;
use fuzukue_server_protocol::{
    AutoFastReason, AutoModelDecision, AutoModelReason, ConversationBackend, ConversationModelOption,
    ConversationModelSelection, ModelRole,
};
use toryo_core::AgentAdapter;

use crate::{service::Server, settings::Toryo};

mod automatic;
use automatic::AutomaticCatalog;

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
            older: has(&["previous generation", "previous-generation", "legacy", "deprecated"])
                || row["deprecated"] == true,
            images,
        }
    }
}

/// User text stays separate from generated instructions, tool output and documents.
#[derive(Clone, Copy, Default)]
pub(crate) struct ModelRequest<'a> {
    pub user: &'a str,
    pub suggested_fast: Option<bool>,
    pub suggested_effort: Option<&'a str>,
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
    supports_fast: bool,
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
    if priority && !supports_fast {
        return (false, Some(Unsupported));
    }
    (priority, Some(reason))
}

impl Server {
    pub(crate) fn worker_model_options(
        &self,
        thread: &str,
        image: bool,
    ) -> Result<(serde_json::Value, serde_json::Value)> {
        let mut options = serde_json::Map::new();
        let mut fast = serde_json::Map::new();
        for role in [ModelRole::Light, ModelRole::Heavy, ModelRole::Bulk] {
            let choice = self.resolve_role_model(thread, role)?;
            if let Some(backend) = choice.backend.filter(|_| choice.automatic) {
                // Building the prompt must not block unrelated work on a missing
                // automatic route. Actual dispatch will surface the specific error.
                let models = self.desk.auto_catalog(&self.home, backend);
                let Ok(catalog) = AutomaticCatalog::new(backend, role, models) else {
                    continue;
                };
                let mut candidates = serde_json::Map::new();
                let mut eligible = Vec::new();
                for entry in catalog.candidates(choice.fast, image) {
                    let model = &entry.option;
                    if choice.auto_fast && model.supports_fast {
                        eligible.push(model.model.clone());
                    }
                    candidates.insert(model.model.clone(), serde_json::json!(model.efforts));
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
        let models = self.desk.routing_catalog(&self.home, backend).await?;
        let decision = AutomaticCatalog::new(backend, role, models)?.choose(&setting, role, text, request)?;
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

    fn current_astra() -> Candidate {
        let mut astra = candidate("gpt-6.3-astra", "Our most capable and intuitive model.");
        astra.option.efforts.extend(["xhigh", "max", "ultra", "persistent"].map(String::from));
        astra.option.supports_fast = true;
        astra
    }

    fn automatic_codex() -> ConversationModelSelection {
        ConversationModelSelection {
            backend: Some(ConversationBackend::Codex),
            model: "gpt-6-sol".into(),
            effort: Some("low".into()),
            automatic: true,
            fast: false,
            auto_fast: true,
        }
    }

    #[test]
    fn automatic_codex_reconsiders_task_and_limits_each_family_to_current_generation() -> Result<()> {
        let models = vec![
            candidate("gpt-6-sol", "Legacy model"),
            candidate("gpt-6.2-sol", "Fast, go-to model for coding and everyday work."),
            candidate("gpt-6.1-terra", "Efficient model"),
            candidate("gpt-6-luna", "Fast and affordable"),
            candidate("gpt-6.2-astra", "Previous generation model"),
            candidate("default", "Most capable"),
            current_astra(),
        ];
        for role in ModelRole::ALL {
            let catalog = AutomaticCatalog::new(ConversationBackend::Codex, role, models.clone())?;
            let mut options = catalog.candidates(false, false);
            let only = options.next().expect("one current Astra");
            assert_eq!(options.map(|c| c.option.model.as_str()).collect::<Vec<_>>(),
                ["gpt-6.2-sol", "gpt-6.1-terra", "gpt-6-luna"]);
            assert_eq!(only.option.model, "gpt-6.3-astra");
            let efforts: &[&str] = match role {
                ModelRole::Light | ModelRole::Bulk => &["low", "medium", "high"],
                ModelRole::Heavy | ModelRole::Consult => &["high", "xhigh", "max", "ultra"],
                ModelRole::Front => &["medium", "high", "xhigh", "max", "ultra"],
            };
            assert_eq!(only.option.efforts, efforts);
            for stale in ["gpt-6-sol", "gpt-6.2-sol", "gpt-6.2-astra", "missing"] {
                let request = ModelRequest {
                    user: "設計を実装して",
                    requested: Some((stale, Some("high"))),
                    suggested_fast: Some(true),
                    ..Default::default()
                };
                let decision = catalog.choose(&automatic_codex(), role, "設計を実装して", request)?;
                assert_eq!(decision.selection.model, "gpt-6.3-astra");
                assert_eq!(decision.selection.effort.as_deref(), Some("high"));
                assert!(decision.selection.fast);
                assert_ne!(decision.reason, AutoModelReason::Delegated);
            }
        }
        Ok(())
    }

    #[test]
    fn changing_tasks_ignore_old_models_and_compare_minor_versions_numerically() -> Result<()> {
        let mut models = vec![current_astra()];
        for name in ["gpt-6-sol", "gpt-6.2-sol", "gpt-6.10-sol", "gpt-6.9-sol",
                     "gpt-6.1-terra", "gpt-6-luna", "gpt-5.6-luna"] {
            models.push(candidate(name, "fixture"));
        }
        for role in ModelRole::ALL {
            let catalog = AutomaticCatalog::new(ConversationBackend::Codex, role, models.clone())?;
            for (text, id) in [
                ("Implement changes to the skill and harness", "gpt-6.3-astra"),
                ("変更せずに原因を調査して", "gpt-6.10-sol"),
                ("Review the design. No edits", "gpt-6.10-sol"),
                ("実装の問題点と修正案を調べて", "gpt-6.10-sol"),
                ("Investigate the prefix handling", "gpt-6.10-sol"),
                ("Review how to implement the new design", "gpt-6.10-sol"),
                ("画面を確認", "gpt-6.1-terra"),
                ("短く要約", "gpt-6-luna"),
                ("設計と実装と検証", "gpt-6.3-astra"),
            ] {
                let req = ModelRequest { requested: Some(("gpt-6-sol", None)), ..Default::default() };
                let decision = catalog.choose(&automatic_codex(), role, text, req)?;
                assert_eq!(decision.selection.model, id, "{role:?}, {text}");
                if id.ends_with("luna") || id.ends_with("terra") {
                    assert_eq!(decision.selection.effort.as_deref(), Some("low"));
                }
                assert!(!decision.selection.fast);
            }
        }
        Ok(())
    }

    #[test]
    fn automatic_astra_effort_tracks_role_and_depth_and_respects_supported_hints() -> Result<()> {
        use ModelRole::*;
        for (role, text, suggested_effort, expected) in [
            (Front, "こんにちは", None, "medium"),
            (Front, "デッドロックとは？", None, "medium"),
            (Front, "実装して", None, "high"),
            (Front, "セキュリティ監査", None, "ultra"),
            (Light, "translate", None, "low"),
            (Light, "書き換え", Some("medium"), "medium"),
            (Bulk, "translate", None, "low"),
            (Bulk, "設計・実装・テスト", Some("ultra"), "high"),
            (Heavy, "実装", Some("low"), "high"),
            (Heavy, "修正", Some("xhigh"), "xhigh"),
            (Heavy, "デッドロックの根本原因", None, "ultra"),
            (Consult, "意見は？", None, "high"),
            (Consult, "Security audit", None, "ultra"),
            (Consult, "design, implement and test", Some("persistent"), "ultra"),
        ] {
            let catalog = AutomaticCatalog::new(ConversationBackend::Codex, role, vec![current_astra()])?;
            let request = ModelRequest { user: text, suggested_effort, ..Default::default() };
            let decision = catalog.choose(&automatic_codex(), role, text, request)?;
            assert_eq!(decision.selection.effort.as_deref(), Some(expected), "{role:?} {text}");
            assert!(!decision.selection.fast);
        }
        let catalog = AutomaticCatalog::new(
            ConversationBackend::Codex,
            Heavy,
            vec![candidate("gpt-7-astra", "Most capable")],
        )?;
        let pick = catalog.choose(&automatic_codex(), Heavy, "security audit", ModelRequest::default())?;
        assert_eq!(pick.selection.effort.as_deref(), Some("high"));
        Ok(())
    }

    #[test]
    fn astra_only_switches_for_hard_requirements_and_prompts_match() -> Result<()> {
        let role = ModelRole::Heavy;
        let mut newest = candidate("gpt-7-astra", "Most capable");
        newest.images = Some(false);
        let mut visual = candidate("gpt-6.10-astra", "");
        visual.images = Some(true);
        let mut priority = current_astra();
        priority.option.model = "gpt-6.9-astra".into();
        priority.images = Some(false);
        let mut both = current_astra();
        both.images = Some(true);
        let catalog = AutomaticCatalog::new(
            ConversationBackend::Codex,
            role,
            vec![priority, both, candidate("gpt-8-astra", "Deprecated"), newest, visual],
        )?;
        for (fast, image, expected, expected_fast) in [
            (false, false, "gpt-7-astra", false),
            (false, true, "gpt-6.10-astra", false),
            (true, false, "gpt-6.9-astra", true),
            (true, true, "gpt-6.3-astra", true),
        ] {
            let setting = ConversationModelSelection { fast, auto_fast: !fast, ..automatic_codex() };
            let options: Vec<_> = catalog.candidates(fast, image).map(|c| c.option.model.as_str()).collect();
            assert_eq!(options, [expected]);
            for user in ["review", "ASAP"] {
                let request = ModelRequest {
                    user,
                    image,
                    requested: Some(("gpt-6.3-astra", Some("ultra"))),
                    suggested_fast: Some(true),
                    ..Default::default()
                };
                let pick = catalog.choose(&setting, role, user, request)?;
                assert_eq!(pick.selection.model, expected);
                assert_eq!(pick.selection.fast, expected_fast);
                assert_eq!(pick.fast_reason, (!fast).then_some(AutoFastReason::Unsupported));
                assert_eq!(pick.reason, if fast || image { AutoModelReason::Fallback } else { AutoModelReason::Complex });
                let effort = if fast { "ultra" } else { "high" };
                assert_eq!(pick.selection.effort.as_deref(), Some(effort));
            }
        }
        Ok(())
    }

    #[test]
    fn astra_filters_efforts_per_generation_and_records_the_actual_fallback() -> Result<()> {
        let role = ModelRole::Heavy;
        let mut newest = candidate("gpt-7.1-astra", "");
        newest.option.efforts = vec!["low".into(), "persistent".into()];
        let mut eligible = candidate("gpt-7-astra", "");
        eligible.option.efforts = vec!["medium".into(), "xhigh".into()];
        let models = vec![current_astra(), newest, eligible];
        let light = AutomaticCatalog::new(ConversationBackend::Codex, ModelRole::Light, models.clone())?;
        let first = light.candidates(false, false).next().unwrap();
        assert_eq!(first.option.model, "gpt-7.1-astra");
        assert_eq!(first.option.efforts, ["low"]);

        let catalog = AutomaticCatalog::new(ConversationBackend::Codex, role, models)?;
        let pick = catalog.choose(&automatic_codex(), role, "review", ModelRequest::default())?;
        assert_eq!(pick.selection.model, "gpt-7-astra");
        assert_eq!(pick.selection.effort.as_deref(), Some("xhigh"));
        assert_eq!(pick.reason, AutoModelReason::Fallback);
        let home = tempfile::tempdir()?;
        let store = crate::store::Store::open(&home.path().join("routing.db"))?;
        let id = store.create("fixture")?.id;
        store.save_auto_model(&id, role, &pick)?;
        assert_eq!(store.last_auto_models(&id)?[&role], pick);
        Ok(())
    }

    #[test]
    fn astra_requires_all_capabilities_on_one_allowed_model() -> Result<()> {
        use ConversationBackend::{Claude, Codex};
        let role = ModelRole::Front;
        let mut text = current_astra();
        text.images = Some(false);
        let mut other = current_astra();
        other.option.backend = Claude;
        let mut models = vec![text, other, candidate("gpt-7-astra", "")];
        for name in ["gpt-6.2-astra", "gpt-6.1-sol", "gpt-9-astra-mini", "default"] {
            let mut excluded = current_astra();
            excluded.option.model = name.into();
            models.push(excluded);
        }
        let catalog = AutomaticCatalog::new(Codex, role, models)?;
        assert!(catalog.candidates(true, true).next().is_none());
        let fast = ConversationModelSelection { auto_fast: false, fast: true, ..automatic_codex() };
        let request = ModelRequest {
            user: "private request",
            requested: Some(("private model", None)),
            image: true,
            ..Default::default()
        };
        let error = catalog.choose(&fast, role, request.user, request).unwrap_err().to_string();
        assert!(error.contains("Fast") && error.contains("image") && error.contains("front"));
        assert!(!error.contains("private") && error.len() < 200);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn fixed_model_bypasses_automatic_selection_and_recording() -> Result<()> {
        let home = tempfile::tempdir()?;
        let server = crate::service::test_fixture(home.path())?;
        let id = server.store.create("fixture")?.id;
        let role = ModelRole::Heavy;
        let fixed = ConversationModelSelection {
            automatic: false,
            auto_fast: false,
            ..automatic_codex()
        };
        server.store.set_role_model(Some(&id), role, Some(&fixed))?;
        let request = ModelRequest {
            user: "urgent",
            suggested_fast: Some(true),
            requested: Some(("gpt-7-astra", Some("high"))),
            image: true,
            ..Default::default()
        };
        assert_eq!(server.select_model(Some(&id), role, "review", request).await?, fixed);
        assert!(server.store.last_auto_models(&id)?.is_empty());
        Ok(())
    }

    #[test]
    fn missing_current_astra_is_explicit_and_custom_catalogs_still_route() -> Result<()> {
        use ConversationBackend::{Claude, Codex};
        let role = ModelRole::Heavy;
        let mut incompatible = current_astra();
        incompatible.option.efforts = vec!["low".into()];
        let mut misleading = candidate("gpt-6-sol", "Newest model");
        misleading.option.label = "Astra 6.3 or newer".into();
        for model in [
            misleading,
            candidate("gpt-6-astra", ""),
            candidate("gpt-6.2-astra", "Most capable"),
            candidate("gpt-6.3-astra", "Previous generation model"),
            candidate("gpt-7-astra", "Legacy"),
            candidate("gpt-7-astra-mini", "Astra"),
            incompatible,
        ] {
            let mut other = current_astra();
            other.option.backend = Claude;
            let result = AutomaticCatalog::new(Codex, role, vec![model, other, candidate("default", "Fast")]);
            assert!(result.is_err());
        }
        for backend in [Codex, Claude] {
            let mut model = candidate("fixture-heavy", "Most capable");
            model.option.backend = backend;
            let catalog = AutomaticCatalog::new(backend, role, vec![model])?;
            let setting = ConversationModelSelection { backend: Some(backend), ..automatic_codex() };
            let decision = catalog.choose(&setting, role, "Review", ModelRequest::default())?;
            assert_eq!(decision.selection.model, "fixture-heavy");
        }
        Ok(())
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
            let catalog = AutomaticCatalog::new(ConversationBackend::Codex, role, models.to_vec())?;
            let result = catalog.choose(&automatic_codex(), role, text, ModelRequest::default())?;
            assert_eq!(result.selection.model, name);
            assert_eq!(result.selection.effort.as_deref(), Some(effort));
            assert!(!result.selection.automatic);
        }
        let role = ModelRole::Light;
        let catalog = AutomaticCatalog::new(ConversationBackend::Codex, role, models.to_vec())?;
        let pick = |requested| {
            catalog.choose(&automatic_codex(), role, "translate", ModelRequest { requested, ..Default::default() })
        };
        assert_eq!(pick(Some(("a", Some("medium"))))?.reason, Delegated);
        assert_eq!(pick(Some(("a", Some("unknown"))))?, pick(None)?);
        assert_eq!(pick(Some(("unavailable", None)))?, pick(None)?);
        assert_eq!(pick(Some(("d", None)))?, pick(None)?);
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
        let role = ModelRole::Front;
        let pick = |models, requested, image| {
            let catalog = AutomaticCatalog::new(Codex, role, models)?;
            let request = ModelRequest { requested, image, ..Default::default() };
            catalog.choose(&automatic_codex(), role, "", request)
        };
        assert!(pick(vec![], None, false).is_err());
        assert!(pick(vec![other.clone()], None, false).is_err());
        assert!(pick(vec![text.clone(), candidate("old", "legacy")], None, true).is_err());
        let models = vec![text, visual, other];
        let image = pick(models.clone(), Some(("a", None)), true)?;
        assert_eq!(image.selection.model, "b");
        assert_eq!(image.selection.effort, None);
        assert_eq!(image.reason, Fallback);
        let text = pick(models, Some(("c", None)), false)?;
        assert_eq!(text.selection.model, "a");
        assert_eq!(text.reason, Standard);
        Ok(())
    }

    #[test]
    fn generic_routing_switches_only_for_required_fast() -> Result<()> {
        use ConversationBackend::Codex;
        let plain = candidate("quick", "fast, affordable");
        let mut eligible = candidate("eligible", "everyday");
        eligible.option.supports_fast = true;
        let mut old = candidate("old", "legacy fast");
        old.option.supports_fast = true;
        let auto = automatic_codex();
        let forced = ConversationModelSelection { fast: true, auto_fast: false, ..auto.clone() };
        for role in ModelRole::ALL {
            let catalog = AutomaticCatalog::new(Codex, role, vec![plain.clone(), old.clone(), eligible.clone()])?;
            let options: Vec<_> = catalog.candidates(true, false).map(|c| c.option.model.as_str()).collect();
            assert_eq!(options, ["eligible"]);
            let request = ModelRequest {
                requested: Some(("quick", None)),
                user: "urgent",
                ..Default::default()
            };
            let picked = catalog.choose(&forced, role, "translate", request)?;
            assert!(picked.selection.fast);
            assert_eq!(picked.selection.model, "eligible");
            assert_eq!(picked.reason, AutoModelReason::Fallback);
            let regular = catalog.choose(&auto, role, "translate", request)?;
            assert!(!regular.selection.fast);
            assert_eq!(regular.selection.model, "quick");
            assert_eq!(regular.fast_reason, Some(AutoFastReason::Unsupported));
            let request = ModelRequest { requested: Some(("eligible", Some("high"))), ..request };
            let delegated = catalog.choose(&forced, role, "translate", request)?;
            assert_eq!(delegated.reason, AutoModelReason::Delegated);
            assert_eq!(delegated.selection.effort.as_deref(), Some("high"));
            assert!(delegated.selection.fast);
            let unavailable = AutomaticCatalog::new(Codex, role, vec![plain.clone(), old.clone()])?;
            assert!(unavailable.choose(&forced, role, "translate", request).is_err());
        }
        Ok(())
    }

    #[test]
    fn optional_fast_uses_the_selected_generic_model() -> Result<()> {
        let role = ModelRole::Front;
        let mut eligible = candidate("eligible", "everyday");
        eligible.option.supports_fast = true;
        eligible.images = Some(false);
        let models = vec![eligible, candidate("plain", "most capable")];
        let catalog = AutomaticCatalog::new(ConversationBackend::Codex, role, models)?;
        for (text, image, model, reason) in [
            ("review", false, "plain", AutoFastReason::Unsupported),
            ("urgent review", false, "plain", AutoFastReason::Unsupported),
            ("urgent", true, "plain", AutoFastReason::Unsupported),
            ("urgent", false, "eligible", AutoFastReason::Urgent),
        ] {
            let req = ModelRequest { user: text, suggested_fast: Some(true), image, ..Default::default() };
            let pick = catalog.choose(&automatic_codex(), role, text, req)?;
            assert_eq!(pick.selection.model, model);
            assert_eq!(pick.selection.fast, model == "eligible");
            assert_eq!(pick.fast_reason, Some(reason));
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
        let auto = automatic_codex();
        let proposal = ModelRequest {
            user: "Review",
            suggested_fast: Some(true),
            ..Default::default()
        };
        let choose = |req| speed(&auto, req, true);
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
        assert_eq!(speed(&auto, proposal, false), (false, Some(Unsupported)));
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
                assert_eq!(speed(&manual, opposite, true), (fast, None));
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
