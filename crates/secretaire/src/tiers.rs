use fuzukue_proto::{
    AgentBackend, AgentOutcome, AgentSelection, AgentSettings, GoalPace, Tier, TierAttempt,
    TierDecision, TierModel, TierRequest, UsageWindow,
};

use crate::{
    agent_usage::RunMetadata,
    usage::pacing::{self, Candidates, Cause, Choice, Outcome, Switch},
    Workspace,
};

#[derive(Clone, Debug)]
pub(crate) enum Retry {
    Tests(String),
    Stalled(String),
    Confidence(String),
    Rejected(String),
}

impl std::fmt::Display for Retry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (label, reason) = match self {
            Self::Tests(reason) => (harness_text!("Tests failed", "テストが失敗した"), reason),
            Self::Stalled(reason) => (harness_text!("Work stalled", "作業が停滞した"), reason),
            Self::Confidence(reason) => (
                harness_text!("More reasoning needed", "さらに検討が必要"),
                reason,
            ),
            Self::Rejected(reason) => (
                harness_text!("Verification rejected the attempt", "検証で棄却された"),
                reason,
            ),
        };
        write!(f, "{label}: {reason}")
    }
}

impl std::error::Error for Retry {}

#[derive(Clone)]
pub(crate) struct Route {
    pub decision: TierDecision,
    min: Tier,
    role: String,
    primary: AgentSelection,
    pinned: bool,
    configured_default: bool,
    codex_defaults: Option<[AgentSelection; 3]>,
    /// Someone is waiting for the result, so usage pacing does not hold it back.
    pub urgent: bool,
    /// High-risk work keeps its tier and waits instead.
    pub sensitive: bool,
}

/// Where a queued job goes now, given current usage.
pub(crate) struct Routed {
    pub decision: TierDecision,
    pub model: TierModel,
    /// Why usage moved the job to another model or tier.
    pub note: Option<String>,
    /// Jobs allowed to run at once on the backend while its usage is tight.
    pub limit: Option<usize>,
    /// Set when no suitable model can start yet.
    pub hold: Option<(AgentBackend, Option<i64>, Cause)>,
}

/// Whether an assignment must not be moved to a cheaper tier without being asked.
pub(crate) fn sensitive(text: &str, request: &TierRequest) -> bool {
    let text = text.to_lowercase();
    request.tier == Some(Tier::Heavy)
        || request.min_tier > Some(Tier::Light)
        || [
            "security", "vulnerab", "architecture", "design judgement", "design review", "cross-cutting",
            "lean proof", "formaliz", "proof", "セキュリティ", "脆弱", "設計判断", "設計の査読", "横断",
            "証明", "形式化",
        ]
        .iter()
        .any(|term| text.contains(term))
}

/// Whether the assignment requests an irreversible or destructive operation.
fn high_risk(text: &str) -> bool {
    use regex::Regex;
    use std::sync::LazyLock;

    const OPERATIONS: &str = r#"(?:
        \b(?:irreversible|destructive|delet(?:e[sd]?|ing|ions?)|remove\s+files?|
            force[-\s]+push(?:es|ed|ing)?|hard\s+reset|git\s+reset\s+--hard|
            history\s+rewrit(?:es?|ing)|rewrit(?:es?|ing)\s+(?:(?:the|git|branch)\s+)*history|
            rm\s+-rf|drop\s+table)\b
        | \bgit\s+push\b[^\x60]*?[\x20\t](?:-f|--force(?:-with-lease(?:=[^\s\x60'")]+)?)?)
            (?:$|[\s\x60'"),.])
    )"#;
    const OPERATION_NOUNS: &str = r"(?:operations?|actions?|commands?|changes?|steps?|files?)";
    const CONJUNCTION: &str = r"(?:[,/]\s*(?:(?:and|or)\b)?|\b(?:and|or)\b)";
    static CLAUSE_BREAK: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"[;\r\n!?]|\.(?:\s|$)|[\u{3002}\u{FF01}\u{FF1F}]|,\s*then\b|\b(?:but|however|instead|and\s+then)\b"
    ).unwrap());
    static OPERATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        &format!("(?x){OPERATIONS}")
    ).unwrap());
    static NEGATED_PREFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r#"(?x)
        \b(?:no|not|never|without|avoid(?:ing)?|forbid|prohibit|[a-z]+n['\u{2019}]t|cannot|
            (?:do|does|did|must|should|may|can|will)\s+not)\b
        (?:\s+(?:any|all|the|a|an|ever|even|potentially|actually|to|run|use|attempt|
            perform|execute|make|do|need|allow|require|files?|data|of|strictly)\b)*
        [\s\x60'"(:]*$
        "#
    ).unwrap());
    static NEGATED_SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        &format!(r#"(?x)
        ^[\s\x60'"()]*(?:{OPERATION_NOUNS}\b\s*)?
        (?:{CONJUNCTION}\s*(?:files?\s+)?{OPERATIONS}[\s\x60'"()]*
            (?:{OPERATION_NOUNS}\b\s*)?)*
        (?: (?:is|are|must\s+be|should\s+be)\s+)?
        (?:prohibited|forbidden|disallowed|out\s+of\s+scope|
            not\s+(?:allowed|permitted|required|needed|in\s+scope)|:\s*none)\b
        "#)
    ).unwrap());
    static LIST_JOIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        &format!(r#"(?x)
        ^[\s\x60'"()]*(?:{OPERATION_NOUNS}\s*)?
        (?: / | ,\s*(?:and|or)\b | \b(?:and|or)\b | (?P<comma>,) )\s*
        (?:(?:run|execute|perform|use|files?|any)\s+)?[\s\x60'"(]*$
        "#)
    ).unwrap());
    static SERIAL_COMMA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r",\s*(?:and|or)\b").unwrap());
    static JAPANESE: LazyLock<(Regex, Regex)> = LazyLock::new(|| {
        let (operations, constraint) = include_str!("../prompts/ja/tier-risk.regex").split_once('\n').unwrap();
        let constraint = constraint.replace("{operations}", operations);
        (Regex::new(operations).unwrap(), Regex::new(&constraint).unwrap())
    });

    let text = text.to_lowercase();
    CLAUSE_BREAK.split(&text).any(|clause| {
        let mut last_negated = None;
        let english = OPERATION.find_iter(clause).any(|operation| {
            let matched = operation.as_str().trim_end_matches([' ', '\t', '\x60', '\'', '"', ')', ',', '.']);
            let end = operation.start() + matched.len();
            let after = &clause[end..];
            let negated = NEGATED_PREFIX.is_match(&clause[..operation.start()])
                || NEGATED_SUFFIX.is_match(after)
                || last_negated.is_some_and(|previous| {
                    LIST_JOIN.captures(&clause[previous..operation.start()]).is_some_and(|join| {
                        // A bare comma can introduce a separate instruction.
                        join.name("comma").is_none() || SERIAL_COMMA.is_match(after)
                    })
                });
            if negated {
                last_negated = Some(end);
            }
            !negated
        });
        let (operations, constraint) = &*JAPANESE;
        english || operations.find_iter(clause).any(|operation| !constraint.is_match(&clause[operation.end()..]))
    })
}

pub(crate) fn classify(
    text: &str, hint: Option<Tier>, request: &TierRequest,
) -> (TierDecision, Tier) {
    classify_with_reason_language(text, hint, request, crate::harness::japanese())
}

pub(crate) fn classify_in_english(
    text: &str, hint: Option<Tier>, request: &TierRequest,
) -> (TierDecision, Tier) {
    classify_with_reason_language(text, hint, request, false)
}

fn classify_with_reason_language(
    text: &str, hint: Option<Tier>, request: &TierRequest, japanese: bool,
) -> (TierDecision, Tier) {
    let reason_text = |en, ja| if japanese { ja } else { en };
    let (tier, reason) = if let Some(tier) = request.tier {
        (tier, reason_text("Requested tier", harness_text!("依頼で指定された段階", "依頼で指定された段階")))
    } else if let Some(tier) = hint {
        (tier, reason_text("Definition's tier hint", harness_text!("定義の段階指定", "定義の段階指定")))
    } else {
        (Tier::Standard, reason_text("Default tier", harness_text!("既定の段階", "既定の段階")))
    };
    let destructive = high_risk(text);
    let min = if destructive { Tier::Heavy } else { request.min_tier.unwrap_or(Tier::Light) };
    let reason = if destructive && tier < Tier::Heavy {
        reason_text("Irreversible or destructive operation", harness_text!("不可逆または破壊的な操作", "不可逆または破壊的な操作"))
    } else if tier < min {
        reason_text("Required minimum tier", harness_text!("リスクまたは指定による最低段階", "リスクまたは指定による最低段階"))
    } else {
        reason
    };
    let mut reason = reason.to_owned();
    if let Some(detail) = request.tier_reason.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        reason.push_str(": ");
        reason.push_str(detail);
    }
    (TierDecision { tier: tier.max(min), reason }, min)
}

impl Route {
    pub fn new(
        app: &Workspace,
        session: &str,
        role: &str,
        primary: AgentSelection,
        locked: bool,
        (decision, min): (TierDecision, Tier),
    ) -> Self {
        let selection = if locked {
            None
        } else {
            app.hub.agent_override(session, role).or_else(|| {
                app.agent_settings
                    .lock()
                    .unwrap()
                    .overrides
                    .get(role)
                    .cloned()
            })
        };
        let pinned = locked || selection.is_some();
        let primary = selection.unwrap_or(primary);
        Self {
            decision,
            min,
            role: role.into(),
            primary,
            pinned,
            configured_default: role != crate::planner::ROLE && app.hub.read_threads(|store| store.worker_default_configured),
            codex_defaults: None,
            urgent: false,
            sensitive: min > Tier::Light,
        }
    }

    /// A worker model fixed on the thread stays when it also applies to a named agent,
    /// which happens once a worker default replaces the agent definitions' models.
    pub fn keep_thread_model(&mut self, app: &Workspace, session: &str, named: bool) {
        self.pinned |= app.hub.read_threads(|store| {
            store.worker_pinned(session) && (!named || store.worker_default_configured)
        });
    }

    pub fn with_codex_defaults(mut self, app: &Workspace, built_in: bool) -> Self {
        if built_in && !self.pinned && !self.configured_default {
            self.codex_defaults = app.codex_defaults().map(|defaults| Tier::ALL.map(|tier| defaults.worker(tier)));
        }
        self
    }

    pub fn repeat(&self, tier: Tier, model: &TierModel, reason: &str) -> Self {
        let mut route = self.clone();
        route.decision = TierDecision { tier, reason: reason.into() };
        route.min = tier;
        route.primary = model.selection.clone();
        route.pinned = true;
        route
    }

    pub fn initial(&self, app: &Workspace, pace: Option<GoalPace>) -> (TierDecision, TierModel) {
        let routed = self.plan(app, pace);
        (routed.decision, routed.model)
    }

    pub fn plan(&self, app: &Workspace, pace: Option<GoalPace>) -> Routed {
        let usage = app.worker_admission().usage_pacing();
        // Planning runs outside the job queue and keeps its own model.
        let queued = self.role != crate::planner::ROLE;
        // The threshold of a paced goal, matching its pause progress.
        let threshold = pace.map(|pace| match pace {
            GoalPace::Full => 1.0,
            GoalPace::Normal => 0.90,
            GoalPace::Economy => 0.80,
        });
        let condition = |backend: AgentBackend| app.usage.condition(backend.usage_key(), threshold, usage.pacing_from);
        let settings = app.agent_settings.lock().unwrap();
        let windows = app.usage.current();
        let mut decision = self.decision.clone();
        let mut model = self.model(&settings, &windows, decision.tier, pace);
        // Planning, and queued work with rerouting off, choose a tier from usage alone.
        let rerouted = queued && usage.reroute;
        let nearly_exhausted = (usage.pacing || !queued) && !(rerouted && self.sensitive)
            && windows.iter().any(|window| {
                window.agent == model.selection.backend.usage_key()
                    && (window.rejected || window.used >= 0.90)
            })
            // A paused backend looks for room at the same tier first.
            && !(rerouted && matches!(condition(model.selection.backend), pacing::Condition::Paused { .. }));
        let economy = pace == Some(GoalPace::Economy) && !(rerouted && self.sensitive);
        let mut lowered = false;
        if economy || nearly_exhausted {
            let lower = decision.tier.lower().max(self.min);
            if lower < decision.tier {
                lowered = true;
                decision.tier = lower;
                decision.reason.push_str(harness_text!(
                    "; reduced for pacing or usage",
                    "。ペースまたは使用枠に合わせて一段下げた"
                ));
                model = self.model(&settings, &windows, lower, pace);
            }
        }
        let source: String = if self.pinned {
            harness_text!("pinned model", "指定されたモデル").into()
        } else if (self.role != crate::planner::ROLE && settings.tier_models.contains_key(&decision.tier))
            || settings.tiers.models.get(&decision.tier).is_some_and(|models| !models.is_empty()) {
            harness_text!("configured tier model", "ティアに設定されたモデル").into()
        } else if decision.tier == Tier::Light && settings.fallbacks.contains_key(&self.role) {
            harness_text!("configured role fallback model", "役割に設定された代替モデル").into()
        } else if self.codex_defaults.is_some() {
            if let Some(source) = app.codex_defaults().and_then(|defaults| defaults.catalog_fallback(decision.tier)) {
                let source = source.key();
                harness_format!("preferred models unavailable; using {source}-tier model", "優先モデルが利用できないため {source} ティアのモデルを使用")
            } else {
                harness_text!("built-in tier model", "組み込みのティア別モデル").into()
            }
        } else {
            harness_text!("worker default model", "ワーカーの既定モデル").into()
        };
        decision.reason.push_str(harness_text!("; model selection: ", "。モデルの選択: "));
        decision.reason.push_str(&source);
        let mut routed = Routed { decision, model, note: None, limit: None, hold: None };
        if !queued {
            return routed;
        }
        // An ordered list may already have skipped a nearly full backend.
        let preferred = self.model(&settings, &[], routed.decision.tier, pace).selection;
        if preferred != routed.model.selection {
            routed.note = Some(switch_note(&preferred, &routed.model.selection, None, None));
        }
        let tier = routed.decision.tier;
        let current = routed.model.selection.clone();
        let can_lower = !self.sensitive && !lowered && tier > self.min && tier > Tier::Light;
        let (same, unknown_same) = self.alternatives(app, &settings, tier, &current);
        let lower_tier = tier.lower();
        let (lower, unknown_lower) = if can_lower {
            self.alternatives(app, &settings, lower_tier, &current)
        } else {
            (Vec::new(), Vec::new())
        };
        let automatic = !self.configured_default
            && !settings.tier_models.contains_key(&tier)
            && !settings.tiers.models.get(&tier).is_some_and(|models| !models.is_empty())
            && !(tier == Tier::Light && settings.fallbacks.contains_key(&self.role));
        let candidates = Candidates {
            current_unavailable: automatic && !app.usage.available(current.backend),
            same,
            lower: lower.into_iter().map(|model| Choice { tier: lower_tier, model }).collect(),
            unknown: unknown_same.into_iter().map(|model| Choice { tier, model })
                .chain(unknown_lower.into_iter().map(|model| Choice { tier: lower_tier, model })).collect(),
            current: Choice { tier, model: routed.model.clone() },
            pinned: self.pinned,
            urgent: self.urgent || pace == Some(GoalPace::Full),
        };
        let rules = pacing::Settings { pacing: usage.pacing && pace != Some(GoalPace::Full), ..usage };
        match pacing::decide(candidates, rules, condition) {
            Outcome::Start { choice, changed, limit } => {
                routed.limit = limit;
                if let Some(cause) = changed {
                    let lowered = (choice.tier != tier).then_some(choice.tier);
                    let note = switch_note(&current, &choice.model.selection, Some(cause), lowered);
                    routed.decision.tier = choice.tier;
                    routed.model = choice.model;
                    routed.note = Some(note);
                }
            }
            Outcome::Wait { backend, resume_at, cause } => routed.hold = Some((backend, resume_at, cause)),
        }
        if let Some(note) = &routed.note {
            routed.decision.reason.push_str(harness_text!("; ", "。"));
            routed.decision.reason.push_str(note);
        }
        routed
    }

    /// Configured models for a tier, then the built-in ones when no ordered list is set.
    fn alternatives(
        &self, app: &Workspace, settings: &AgentSettings, tier: Tier, current: &AgentSelection,
    ) -> (Vec<TierModel>, Vec<TierModel>) {
        let listed = settings.tiers.models.get(&tier).filter(|models| !models.is_empty());
        let plain = |selection: &AgentSelection| TierModel {
            selection: selection.clone(),
            cost_weight: listed.into_iter().flatten()
                .find(|model| model.selection == *selection).and_then(|model| model.cost_weight),
        };
        let preferred = settings.tier_models.get(&tier).map(&plain);
        // A role's fallback model is its light-tier choice. Heavier work reaches it only
        // by lowering its tier, and high-risk work never takes it.
        let role = settings.fallbacks.get(&self.role)
            .filter(|_| tier == Tier::Light && !self.sensitive).map(&plain);
        let different = |model: &TierModel| {
            model.selection.backend != current.backend || model.selection.model != current.model
        };
        let mut alternatives: Vec<_> = preferred.into_iter()
            .chain(listed.into_iter().flatten().cloned()).chain(role).filter(different).collect();
        let (known, unknown): (Vec<_>, Vec<_>) = (listed.is_none() && self.codex_defaults.is_none())
            .then(|| pacing::default_fallbacks(tier)).into_iter().flatten()
            .filter(different)
            .filter(|model| app.usage.available(model.selection.backend))
            .partition(|model| app.usage.known(model.selection.backend.usage_key()));
        alternatives.extend(known);
        (alternatives, unknown)
    }

    /// The route of the next attempt one tier up. It queues again, so the usage gate
    /// and the model choice apply to it, and pacing never lowers it back.
    pub fn retry(&self, app: &Workspace, tier: Tier, retries: usize, reason: &str) -> Option<Self> {
        let limit = app.agent_settings.lock().unwrap().tiers.max_escalations;
        let next = next_tier(tier, retries, limit)?;
        let mut route = self.clone();
        route.decision = TierDecision { tier: next, reason: reason.into() };
        route.min = next;
        Some(route)
    }

    fn model(
        &self,
        settings: &AgentSettings,
        windows: &[UsageWindow],
        tier: Tier,
        pace: Option<GoalPace>,
    ) -> TierModel {
        let configured = settings.tiers.models.get(&tier).into_iter().flatten();
        if self.pinned {
            return TierModel {
                selection: self.primary.clone(),
                cost_weight: configured
                    .filter(|model| model.selection == self.primary)
                    .find_map(|model| model.cost_weight),
            };
        }
        let blocked = |model: &TierModel| {
            windows.iter().any(|window| {
                window.agent == model.selection.backend.usage_key()
                    && (window.rejected
                        || window.used
                            >= match pace {
                                Some(GoalPace::Economy) => 0.80,
                                Some(GoalPace::Normal) => 0.90,
                                _ => 0.95,
                            })
            })
        };
        let preferred = (self.role != crate::planner::ROLE).then(|| settings.tier_models.get(&tier)).flatten()
            .map(|selection| TierModel {
                selection: selection.clone(),
                cost_weight: configured.clone().find(|entry| entry.selection == *selection).and_then(|entry| entry.cost_weight),
            });
        let configured = preferred.iter().chain(configured);
        let mut configured = configured.peekable();
        if let Some(first) = configured.peek().copied() {
            return configured
                .find(|model| !blocked(model))
                .unwrap_or(first)
                .clone();
        }
        let mut selection = self.primary.clone();
        if let Some(defaults) = &self.codex_defaults {
            let index = match tier { Tier::Light => 0, Tier::Standard => 1, Tier::Heavy => 2 };
            selection = settings.fallbacks.get(&self.role).filter(|_| tier == Tier::Light)
                .unwrap_or(&defaults[index]).clone();
        } else if tier == Tier::Light {
            if let Some(fallback) = settings.fallbacks.get(&self.role) {
                selection.clone_from(fallback);
            } else if !self.configured_default {
                selection.effort = Some("low".into());
            }
        } else if tier == Tier::Heavy && !self.configured_default {
            selection.effort = Some("high".into());
        }
        TierModel {
            selection,
            cost_weight: None,
        }
    }
}

/// The line shown in job details and lists when usage changes a job's model.
fn switch_note(from: &AgentSelection, to: &AgentSelection, cause: Option<Switch>, lowered: Option<Tier>) -> String {
    let name = |selection: &AgentSelection| match &selection.model {
        Some(model) => format!("{} {model}", selection.backend.label()),
        None => selection.backend.label().into(),
    };
    let (backend, from, to) = (from.backend.label(), name(from), name(to));
    let why = match cause {
        Some(Switch::Unavailable) => format!("{backend}{}", harness_text!(" is unavailable", " が利用できない")),
        Some(Switch::Usage(Cause::Paused)) => harness_format!("{backend} usage is paused", "{backend} の使用量による一時停止"),
        Some(Switch::Usage(Cause::Tight)) => harness_format!(
            "{backend} usage is projected to run out before reset",
            "{backend} の使用量がリセット前に尽きる見込み"
        ),
        None => harness_format!("{backend} usage is near its limit", "{backend} の使用量が上限に近い"),
    };
    let mut note = harness_format!(
        "switched from {from} to {to} because {why}",
        "{why}ため、{from} から {to} に切り替えた"
    );
    if let Some(tier) = lowered {
        let tier = tier.key();
        note.push_str(&harness_format!(" (lowered to the {tier} tier)", "（段階を {tier} に下げた）"));
    }
    note
}

fn next_tier(tier: Tier, retries: usize, limit: u8) -> Option<Tier> {
    (retries < usize::from(limit))
        .then(|| tier.higher())
        .flatten()
}

pub(crate) fn attempt<T>(
    tier: Tier,
    mut model: TierModel,
    result: &anyhow::Result<T>,
    metadata: RunMetadata,
    elapsed: std::time::Duration,
    escalation_reason: Option<String>,
) -> TierAttempt {
    model.selection.model = metadata.model.or(model.selection.model);
    model.selection.effort = metadata.effort.or(model.selection.effort);
    TierAttempt {
        tier,
        selection: model.selection,
        duration_ms: elapsed.as_millis() as u64,
        outcome: outcome(result),
        tokens: metadata.tokens,
        cost_usd: metadata.cost_usd,
        weighted_tokens: model
            .cost_weight
            .filter(|weight| weight.is_finite() && *weight >= 0.0)
            .zip(metadata.tokens)
            .map(|(weight, tokens)| weight * tokens as f64),
        escalation_reason,
    }
}

pub(crate) fn outcome<T>(result: &anyhow::Result<T>) -> AgentOutcome {
    match result {
        Ok(_) => AgentOutcome::Ok,
        Err(error) if matches!(error.downcast_ref::<Retry>(), Some(Retry::Stalled(_))) => {
            AgentOutcome::Stalled
        }
        Err(error) if error.is::<crate::cancellation::Cancelled>() => AgentOutcome::Cancelled,
        Err(_) => AgentOutcome::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_selection_reason_uses_classification_language() {
        let project = crate::test_support::TestDir::new();
        let app = Workspace::new(project.path().into(), "127.0.0.1:0".into(),
            project.path().join("state"), std::sync::Arc::new(crate::Hub::new()));
        let selection = AgentSelection::from_model(Some("fixture-model".into()), None);
        let (base, min) = classify("Update notes", None, &TierRequest::default());
        let route = Route::new(&app, "fixture", "worker", selection, false, (base.clone(), min));
        let reason = route.plan(&app, None).decision.reason;
        assert!(reason.starts_with(&base.reason), "{reason}");
        assert!(reason.contains(harness_text!("; model selection: worker default model",
            "。モデルの選択: ワーカーの既定モデル")), "{reason}");
    }

    #[test]
    fn configured_standard_model_can_be_the_heavy_model() {
        let project = crate::test_support::TestDir::new();
        let app = Workspace::new(project.path().into(), "127.0.0.1:0".into(),
            project.path().join("state"), std::sync::Arc::new(crate::Hub::new()));
        let heavy = AgentSelection::from_model(Some("heavy-fixture-model".into()), None);
        app.agent_settings.lock().unwrap().tier_models.insert(Tier::Standard, heavy.clone());
        let route = Route::new(&app, "fixture", "worker", heavy.clone(), false,
            classify_in_english("Update notes", None, &TierRequest::default()));
        let routed = route.plan(&app, None);
        assert_eq!(routed.decision.tier, Tier::Standard);
        assert_eq!(routed.model.selection, heavy);
        assert!(routed.decision.reason.contains(harness_text!("configured tier model", "ティアに設定されたモデル")));
    }

    #[test]
    fn retry_triggers_record_the_reason_and_respect_the_limit() {
        let project = crate::test_support::TestDir::new();
        let app = Workspace::new(project.path().into(), "127.0.0.1:0".into(),
            project.path().join("state"), std::sync::Arc::new(crate::Hub::new()));
        app.agent_settings.lock().unwrap().tiers.max_escalations = 1;
        let route = Route::new(&app, "fixture", "worker",
            AgentSelection::from_model(Some("fixture-model".into()), None), false,
            classify_in_english("Update notes", None, &TierRequest::default()));
        for trigger in [Retry::Tests("fixture tests".into()), Retry::Stalled("fixture stall".into()),
            Retry::Confidence("fixture confidence".into()), Retry::Rejected("fixture rejection".into())] {
            let reason = trigger.to_string();
            let retry = route.retry(&app, Tier::Standard, 0, &reason).unwrap();
            assert_eq!(retry.decision.tier, Tier::Heavy);
            assert_eq!(retry.decision.reason, reason);
            assert!(route.retry(&app, Tier::Standard, 1, &reason).is_none());
        }
    }

    #[test]
    fn old_tier_requests_deserialize_without_a_reason() {
        let request: TierRequest = serde_json::from_str(r#"{"tier":"heavy","min_tier":null}"#).unwrap();
        assert_eq!(request.tier, Some(Tier::Heavy));
        assert_eq!(request.tier_reason, None);
    }

    #[test]
    fn old_plan_step_retains_its_flattened_tier_reason() {
        let original = serde_json::json!({
            "task": "Verify references", "agent": null, "reason": "Review the release evidence",
            "tier": "heavy", "min_tier": null, "tier_reason": "Two independent sources are needed"
        });
        let step: fuzukue_proto::PlanStep = serde_json::from_value(original.clone()).unwrap();
        assert_eq!(step.routing.tier, Some(Tier::Heavy));
        assert_eq!(serde_json::to_value(step).unwrap(), original);
    }

    #[test]
    fn requested_tiers_defaults_and_risk_are_distinct() {
        for text in ["Proof of a result", "Update 4 files", "ambiguous design", "Format one paragraph"] {
            let (decision, _) = classify_in_english(text, None, &TierRequest::default());
            assert_eq!(decision.tier, Tier::Standard, "{text}");
        }
        let request = TierRequest { tier: Some(Tier::Light), ..Default::default() };
        assert_eq!(classify_in_english("Proof", Some(Tier::Heavy), &request).0.tier, Tier::Light);
        assert_eq!(classify_in_english("Delete the file", None, &request).0.tier, Tier::Heavy);
        for text in [
            "force push", "git push origin main --force-with-lease", "git push -f origin main",
            "git push origin main --force-with-lease=refs/heads/main",
            "hard reset", "history rewrite", "rm -rf", "drop table", "deletion",
        ] {
            assert_eq!(classify_in_english(text, None, &TierRequest::default()).0.tier, Tier::Heavy, "{text}");
        }
        for text in [
            "undelete the file", "delete_cache", "indestructible", "proof", "architecture",
            "security review", "git push origin main --force-if-includes",
        ] {
            assert_eq!(classify_in_english(text, None, &TierRequest::default()).0.tier, Tier::Standard, "{text}");
        }
        assert_eq!(classify_in_english("notes", Some(Tier::Light), &TierRequest::default()).0.tier, Tier::Light);
        let request = TierRequest { tier: Some(Tier::Light), min_tier: Some(Tier::Heavy), tier_reason: Some("specific reason".into()) };
        let decision = classify_in_english("notes", None, &request).0;
        assert_eq!(decision.tier, Tier::Heavy);
        assert!(decision.reason.contains("specific reason"));
    }

    #[test]
    fn tier_usage_regression_distinguishes_destructive_requests_from_constraints() {
        let constraints = [
            "Review the docs. No history rewriting / no destructive operations.",
            "Update the notes (do not force-push, delete files, or run git reset --hard).",
            "Do not run `git push origin main -f`, delete files, or rewrite history.",
            "Keep the existing branch history without rewriting history.",
            "Constraints: force pushes and file deletion are prohibited.",
            "Avoid any potentially destructive operation.",
            "Destructive operations: none.",
            "Read only: absolutely no `git push origin main --force-with-lease`.",
            "文書を確認。履歴の書き換え・破壊的操作・ファイルの削除は禁止。",
            "カードは削除しないで、表記だけ直す。",
            "削除、強制プッシュ、破壊的な変更は禁止。",
        ];
        let destructive = [
            "Delete the obsolete draft.",
            "A history rewrite is required.",
            "Rewrite git history to remove credentials.",
            "Do not rewrite history, but delete the obsolete draft.",
            "No history rewriting, delete the generated archive.",
            "Delete the temporary log, history rewriting is prohibited.",
            "Keep the source files. Then run `git push origin main --force-with-lease`.",
            "No destructive operations on source files. Delete the generated archive.",
            "履歴は変更しない。古いカードを削除する。",
            "古い下書きを削除、新しい資料の削除は禁止。",
            "履歴を書き換え、新しい資料の削除は禁止。",
        ];
        for tier in [Tier::Light, Tier::Standard] {
            let request = TierRequest { tier: Some(tier), ..Default::default() };
            for prompt in constraints {
                let (decision, min) = classify_in_english(prompt, None, &request);
                assert_eq!((decision.tier, min), (tier, Tier::Light), "{prompt}");
            }
            for prompt in destructive {
                let (decision, min) = classify_in_english(prompt, None, &request);
                assert_eq!((decision.tier, min), (Tier::Heavy, Tier::Heavy), "{prompt}");
                assert_eq!(decision.reason, "Irreversible or destructive operation");
            }
        }
    }

    #[test]
    fn an_ordered_list_replaces_built_in_fallbacks() {
        let request = TierRequest::default();
        assert!(sensitive("Do a security review of the parser", &request));
        assert!(sensitive("承認の設計判断", &request));
        assert!(sensitive("Tidy", &TierRequest { min_tier: Some(Tier::Standard), ..Default::default() }));
        assert!(!sensitive("Run the tests and fix small failures", &request));

        let project = crate::test_support::TestDir::new();
        let app = Workspace::new(project.path().into(), "127.0.0.1:0".into(),
            project.path().join("state"), std::sync::Arc::new(crate::Hub::new()));
        let reset = crate::usage::now() + 3600;
        for (percent, expected) in [(20, "gpt-6.2-sol"), (96, "claude-sonnet-5-5")] {
            app.usage.update_claude(&serde_json::json!({
                "unifiedWindows": {"five_hour": {"utilization": 0.1, "resetsAt": reset}},
            }));
            app.usage.update_codex(&serde_json::json!({
                "primary": {"usedPercent": percent, "windowDurationMins": 300, "resetsAt": reset},
            }));
            let route = Route::new(&app, "fixture", "worker",
                AgentSelection::from_model(Some("gpt-6.2-sol".into()), None), false,
                classify("Update the notes", None, &request));
            let routed = route.plan(&app, None);
            assert_eq!(routed.model.selection.model.as_deref(), Some(expected));
            assert!(routed.decision.reason.contains(harness_text!("worker default model", "ワーカーの既定モデル")));
            if let Some(note) = &routed.note { assert!(routed.decision.reason.contains(note)); }
            assert_eq!(routed.note.is_some(), percent == 96);
            assert!(routed.hold.is_none());
        }

        // The configured list names only the paused backend, so the job waits.
        app.agent_settings.lock().unwrap().tiers.models.insert(Tier::Standard, vec![TierModel {
            selection: AgentSelection::from_model(Some("gpt-6.2-sol".into()), None),
            cost_weight: None,
        }]);
        let mut route = Route::new(&app, "fixture", "worker",
            AgentSelection::from_model(Some("gpt-6.2-sol".into()), None), false,
            classify("Security review", Some(Tier::Standard), &request));
        route.sensitive = true;
        assert!(matches!(route.plan(&app, None).hold, Some((AgentBackend::Codex, Some(_), Cause::Paused))));
    }

    #[test]
    fn a_cold_workspace_can_route_to_codex_before_getting_usage() {
        let project = crate::test_support::TestDir::new();
        let app = Workspace::new(project.path().into(), "127.0.0.1:0".into(),
            project.path().join("state"), std::sync::Arc::new(crate::Hub::new()));
        let reset = crate::usage::now() + 3600;
        app.usage.update_claude(&serde_json::json!({
            "unifiedWindows": {"five_hour": {"utilization": 0.96, "resetsAt": reset}},
        }));
        app.usage.started(AgentBackend::Codex);
        let route = Route::new(&app, "fixture", "worker",
            AgentSelection::from_model(Some("claude-sonnet-5-5".into()), None), false,
            classify("Update the notes", None, &TierRequest::default()));

        let routed = route.plan(&app, None);
        assert_eq!(routed.model.selection.backend, AgentBackend::Codex);
        assert_eq!(routed.decision.tier, Tier::Standard);
        assert_eq!(routed.limit, Some(app.worker_admission().usage_pacing().tight_running));

        app.usage.issue(AgentBackend::Codex, fuzukue_proto::UsageIssue::ReadFailed);
        assert_eq!(route.plan(&app, None).model.selection.backend, AgentBackend::Codex);
        app.usage.issue(AgentBackend::Codex, fuzukue_proto::UsageIssue::LoginRequired);
        let routed = route.plan(&app, None);
        assert!(matches!(routed.hold, Some((AgentBackend::Claude, Some(_), Cause::Paused))));
    }

    #[test]
    fn a_thread_model_applied_to_a_named_agent_is_never_replaced() -> anyhow::Result<()> {
        let project = crate::test_support::TestDir::new();
        let app = Workspace::new(project.path().into(), "127.0.0.1:0".into(),
            project.path().join("state"), std::sync::Arc::new(crate::Hub::new()));
        app.hub.load_threads(project.path(), &app.state_dir);
        let worker = fuzukue_proto::DelegateSettings { model: "gpt-6.2-sol".into(), effort: String::new() };
        let session = app.hub.edit_threads(|store| {
            store.worker_default_configured = true;
            store.create_workshop_thread("fixture".into(), Vec::new(), worker)
        })?;
        let reset = crate::usage::now() + 3600;
        app.usage.update_claude(&serde_json::json!({
            "unifiedWindows": {"five_hour": {"utilization": 0.1, "resetsAt": reset}},
        }));
        app.usage.update_codex(&serde_json::json!({
            "primary": {"usedPercent": 96, "windowDurationMins": 300, "resetsAt": reset},
        }));
        let mut route = Route::new(&app, &session, "reviewer",
            AgentSelection::from_model(Some("gpt-6.2-sol".into()), None), false,
            classify("Update the notes", None, &TierRequest::default()));
        assert_eq!(route.plan(&app, None).model.selection.backend, AgentBackend::Claude);
        route.keep_thread_model(&app, &session, true);
        let routed = route.plan(&app, None);
        assert_eq!(routed.model.selection.model.as_deref(), Some("gpt-6.2-sol"));
        assert!(routed.decision.reason.contains(harness_text!("pinned model", "指定されたモデル")));
        assert!(matches!(routed.hold, Some((AgentBackend::Codex, _, Cause::Paused))));
        Ok(())
    }

    #[test]
    fn a_role_fallback_serves_heavier_work_only_as_a_lower_tier() {
        let project = crate::test_support::TestDir::new();
        let selection = |model: &str| AgentSelection::from_model(Some(model.into()), None);
        let workspace = |pacing: bool| {
            let app = Workspace::new(project.path().into(), "127.0.0.1:0".into(),
                project.path().join("state"), std::sync::Arc::new(crate::Hub::new()));
            std::fs::write(project.path().join("fuzukue.toml"), format!("[delegate]\nusage_pacing = {pacing}\n")).unwrap();
            app.delegates.set_test_admission(crate::delegate::admission::Scheduler::new(
                crate::delegate::admission::Config::load(project.path(), Default::default()).unwrap()));
            {
                let mut settings = app.agent_settings.lock().unwrap();
                // The ordered list leaves the role fallback as the only other model.
                settings.tiers.models.insert(Tier::Standard,
                    vec![TierModel { selection: selection("gpt-6.2-sol"), cost_weight: None }]);
                settings.fallbacks.insert("worker".into(), selection("claude-haiku-5-5"));
            }
            app.usage.update_codex(&serde_json::json!({
                "primary": {"usedPercent": 96, "windowDurationMins": 300, "resetsAt": crate::usage::now() + 3600},
            }));
            app
        };
        let route = |app: &Workspace, text: &str| {
            let mut route = Route::new(app, "fixture", "worker", selection("gpt-6.2-sol"), false,
                classify(text, Some(Tier::Standard), &TierRequest::default()));
            route.sensitive |= sensitive(text, &TierRequest::default());
            route.plan(app, None)
        };
        let app = workspace(true);
        let routed = route(&app, "Update the notes");
        assert_eq!(routed.model.selection.model.as_deref(), Some("claude-haiku-5-5"));
        assert_eq!(routed.decision.tier, Tier::Light);
        let lowered = harness_text!("lowered to the light tier", "段階を light に下げた");
        assert!(routed.note.is_some_and(|note| note.contains(lowered)));

        let risky = route(&app, "Check the security notes");
        assert!(risky.hold.is_some());
        assert_eq!(risky.model.selection.model.as_deref(), Some("gpt-6.2-sol"));

        let unpaced = route(&workspace(false), "Update the notes");
        assert!(unpaced.hold.is_some());
        assert_eq!(unpaced.decision.tier, Tier::Standard);
    }

    #[test]
    fn retry_caps_are_monotone() {
        assert_eq!(next_tier(Tier::Light, 0, 0), None);
        assert_eq!(next_tier(Tier::Light, 0, 2), Some(Tier::Standard));
        assert_eq!(next_tier(Tier::Standard, 1, 2), Some(Tier::Heavy));
        assert_eq!(next_tier(Tier::Standard, 1, 1), None);
        assert_eq!(next_tier(Tier::Heavy, 2, 99), None);
    }
}
