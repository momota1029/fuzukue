//! Only locally authenticated catalog entries may become execution parameters.
//! A routing decision conveys no filesystem, provider, network or Git permission.
use crate::{fast, Config, Event, Input, Model};
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{
    routing::{Crew, Family, Improve, Pace, Routing, Trace, LEVELS},
    AgentRun, FastMode, ModelOption,
};
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::{mpsc::Sender, Mutex};

#[derive(Default)]
pub(crate) struct Metadata {
    auth: Option<SystemTime>,
    rows: Option<(Instant, Vec<ModelOption>)>,
    limits: Option<(Instant, Option<u8>)>,
}
fn account_stamp() -> Option<SystemTime> {
    std::env::var_os("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|s| std::path::PathBuf::from(s).join(".codex")))?
        .join("auth.json")
        .metadata()
        .ok()?
        .modified()
        .ok()
}

impl Config {
    pub async fn refresh_models(&self, force: bool) -> Result<Vec<ModelOption>> {
        let mut meta = self.metadata.lock().await;
        let auth = account_stamp();
        if meta.auth != auth {
            *meta = Metadata {
                auth,
                ..Default::default()
            };
        }
        if !force {
            if let Some((at, rows)) = &meta.rows {
                if at.elapsed() < Duration::from_secs(600) {
                    return Ok(rows.clone());
                }
            }
        }
        let result = self.catalog().await;
        if let Ok(rows) = &result {
            meta.rows = Some((Instant::now(), rows.clone()));
        }
        result
    }
    async fn remaining(&self) -> Option<u8> {
        let mut meta = self.metadata.lock().await;
        if let Some((at, n)) = meta.limits {
            if at.elapsed() < Duration::from_secs(120) {
                return n;
            }
        }
        let n = tokio::time::timeout(Duration::from_secs(2), self.codex_limits())
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|l| if l.blocked { Some(0) } else { l.remaining });
        meta.limits = Some((Instant::now(), n));
        n
    }
    pub fn with_routing(
        mut self,
        prefs: Routing,
        feedback: Vec<(String, String)>,
        previous: Option<Trace>,
        background: bool,
    ) -> Self {
        self.auto = Some(Arc::new(ContextPolicy {
            prefs,
            feedback,
            previous,
            background,
        }));
        self
    }
}
pub(crate) type Shared = Arc<Mutex<Metadata>>;
pub(crate) struct ContextPolicy {
    prefs: Routing,
    feedback: Vec<(String, String)>,
    previous: Option<Trace>,
    background: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Task {
    name: &'static str,
    family: Family,
    effort: &'static str,
    bulk: bool,
}
fn has(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| s.contains(w))
}
fn norm(s: &str) -> String {
    s.trim()
        .trim_end_matches(['。', '.', '!', '！', '?', '？'])
        .trim()
        .to_ascii_lowercase()
}
pub fn continuation(message: &str) -> bool {
    follow(&norm(message))
}
fn follow(s: &str) -> bool {
    // Accept the same continuation in informal Japanese.
    let s = s.strip_suffix("くれや").unwrap_or(s);
    matches!(
        s,
        "続けて"
            | "続き"
            | "続けておいて"
            | "続けておいてくれ"
            | "続けてくれ"
            | "続きをやって"
            | "そのまま進めて"
            | "続けてください"
            | "その調子で"
            | "進めてくれ"
            | "続けてね"
            | "続行"
            | "もう一度"
            | "そのまま"
            | "その続き"
            | "続きをお願い"
            | "続けろ"
            | "お願い"
            | "進めて"
            | "それで"
            | "continue"
            | "keep going"
            | "go on"
            | "again"
            | "本当にそうか"
            | "本当に"
            | "ここ違うよ"
            | "やり直して"
    )
}
fn dog(s: &str) -> bool {
    has(
        s,
        &[
            "ドッグフード",
            "ドッグフーディング",
            "dogfood",
            "dog food",
            "使いながら直",
            "使いながらガンガン直",
            "使いながらどんどん直",
            "使いながら改善",
            "使って直",
            "使って改善",
            "直しながら",
            "修正しながら使",
        ],
    )
}
fn classify(s: &str, app: &str, heavy: bool) -> Task {
    use Family::*;
    let bulk = heavy
        || fast::large_workload(s)
        || has(
            s,
            &["一括", "全章", "全件", "バックグラウンド", "batch", "bulk"],
        );
    let (name, family, effort) = if has(
        s,
        &[
            "反例",
            "counterexample",
            "データ消失",
            "破損",
            "重大な不具合",
            "難しい証明",
        ],
    ) {
        ("反例・重大な不具合", Astra, "max")
    } else if dog(s) {
        ("実操作と改修", Astra, "xhigh")
    } else if has(
        s,
        &[
            "外せ",
            "仮定",
            "定理",
            "命題",
            "補題",
            "証明",
            "数学",
            "論理",
            "査読",
            "仮説",
            "量化",
            "proof",
            "prove",
            "theorem",
            "conjecture",
            "lemma",
            "assumption",
            "研究課題",
            "論文の構成",
            "数式",
            "誤りを検",
            "論文を検",
            "論文の検討",
            "根拠",
            "必要条件",
            "十分条件",
            "公理",
            "誤証明",
            "論文の精査",
            "論文を批",
            "批判的",
        ],
    ) {
        ("数学・論証", Astra, "xhigh")
    } else if has(
        s,
        &[
            "設計",
            "不具合",
            "原因",
            "複雑",
            "障害",
            "競合",
            "アーキテクチャ",
            "改善案",
            "全てを改善",
            "全面",
            "根本",
            "再発",
            "壊れ",
            "デバッグ",
            "debug",
            "regression",
            "refactor",
            "architecture",
            "整合性",
            "復元",
            "セキュリティ",
        ],
    ) {
        ("設計・調査", Astra, "xhigh")
    } else if !bulk
        && matches!(
            s,
            "ありがとう"
                | "どうも"
                | "こんにちは"
                | "こんばんは"
                | "おはよう"
                | "やあ"
                | "hi"
                | "thanks"
                | "hello"
                | "進捗は"
                | "今どこまで"
        )
    {
        ("挨拶・進捗", Luna, "low")
    } else if has(s, &["文体を", "著者の", "作風", "主張を", "専門書"]) {
        ("専門的な改稿", Astra, "high")
    } else if has(
        s,
        &[
            "実装",
            "コード",
            "機能を追加",
            "バグ",
            "プログラム",
            "implement",
            "fix the",
            "ビルド",
        ],
    ) || app == "development"
    {
        ("実装", Sol, "high")
    } else if has(
        s,
        &["画面", "スクショ", "図表", "画像", "screenshot", "diagram"],
    ) {
        ("画面・図表", Terra, "high")
    } else if has(
        s,
        &[
            "執筆",
            "書いて",
            "書き直",
            "推敲",
            "読みやすく",
            "翻訳",
            "作文",
            "書け",
            "メールを",
            "文案",
            "英文",
            "和訳",
            "英訳",
            "改稿",
            "書き換え",
            "原稿",
            "下書き",
            "文章",
            "rewrite",
            "write ",
            "translate",
            "draft",
            "revise",
            "解説",
            "章を",
        ],
    ) {
        if matches!(app, "book" | "research") || has(s, &["論文", "専門的な推敲"]) {
            ("専門執筆", Astra, "xhigh")
        } else {
            ("執筆・翻訳", Sol, "high")
        }
    } else if s.chars().count() < 80
        && has(
            s,
            &[
                "句読点",
                "表記統一",
                "表記を統一",
                "誤字",
                "脱字",
                "typo",
                "punctuation",
            ],
        )
    {
        ("校正", Luna, if bulk { "high" } else { "medium" })
    } else if has(
        s,
        &[
            "抽出",
            "一覧に",
            "分類",
            "索引語",
            "書誌整理",
            "ファイル名の整理",
            "extract",
            "classify",
        ],
    ) {
        ("抽出・分類", Luna, "high")
    } else if app == "research"
        || app == "book" && has(s, &["直", "確認", "説明", "正し", "合って"])
        || has(
            s,
            &[
                "正しい",
                "成り立",
                "妥当",
                "成りた",
                "間違",
                "本当に",
                "ここ違う",
                "やり直し",
            ],
        )
    {
        ("再検討", Astra, "xhigh")
    } else if bulk
        || s.chars().count() > 350
        || has(
            s,
            &["アイデア", "考えて", "整理", "直して", "改善", "詳しく"],
        )
    {
        ("相談・整理", Sol, "high")
    } else {
        ("相談・要約", Sol, "medium")
    };
    Task {
        name,
        family,
        effort,
        bulk,
    }
}
// Only a known, unambiguous release grammar is sortable. Ignore preview ids,
// aliases, dates and other families. Provider migration metadata takes priority.
fn version(id: &str, family: Family) -> Option<(u32, u32)> {
    let (v, f) = id.strip_prefix("gpt-")?.split_once('-')?;
    if !f.eq_ignore_ascii_case(match family {
        Family::Astra => "astra",
        Family::Sol => "sol",
        Family::Terra => "terra",
        Family::Luna => "luna",
        _ => return None,
    }) {
        return None;
    }
    let (a, b) = v.split_once('.').unwrap_or((v, "0"));
    if [a, b]
        .iter()
        .any(|v| v.is_empty() || v.len() > 3 || !v.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some((a.parse().ok()?, b.parse().ok()?))
}
fn latest<'a>(
    rows: &'a [ModelOption],
    family: Family,
    image: bool,
    avoid: Option<&str>,
) -> Option<&'a ModelOption> {
    let valid = |m: &&ModelOption| {
        version(&m.model, family).is_some()
            && Some(m.model.as_str()) != avoid
            && (!image || m.modalities.iter().any(|t| t == "image"))
    };
    rows.iter().filter(valid).max_by_key(|r| {
        let retired = r.upgrade.as_deref().is_some_and(|next| {
            rows.iter()
                .filter(valid)
                .any(|m| m.model == next && next != r.model)
        });
        (!retired, version(&r.model, family), r.is_default)
    })
}
fn choice(row: &ModelOption, wanted: &str) -> Model {
    let ok = |e: &str| row.efforts.iter().any(|v| v == e);
    let effort = if ok(wanted) {
        wanted
    } else if let Some(i) = LEVELS.iter().position(|&v| v == wanted) {
        LEVELS[i..]
            .iter()
            .chain(LEVELS[..i].iter().rev())
            .copied()
            .find(|v| ok(v))
            .unwrap_or("")
    } else {
        ""
    };
    Model::new(row.model.clone(), effort.into(), row.supports_fast)
}
#[derive(Clone, Default)]
pub(crate) struct Plan {
    pub monitor: Option<Model>,
    pub worker: Option<Model>,
    pub quick: bool,
    pub ultra: bool,
    pub improve: Improve,
    pub team: bool,
    pub solo: bool,
    pub adaptive: bool,
    pub blocked: bool,
    pub batch: bool,
}
impl Config {
    pub(crate) async fn adapt(
        &mut self,
        input: &Input,
        run: &mut AgentRun,
        tx: &Sender<Event>,
    ) -> Result<()> {
        let Some(policy) = self.auto.clone() else {
            return Ok(());
        };
        let prefs = &policy.prefs;
        if self.executable.is_none()
            || prefs.family == Family::Fixed
            || !run.model.is_empty()
            || !run.front.is_empty()
            || !run.reviewer.is_empty()
            || !run.candidates.is_empty()
            || !self.models.rules.is_empty()
        {
            return Ok(());
        }
        let msg = norm(&input.message);
        let app = input.references.as_ref().map_or("", |r| r.kind.as_str());
        let prior = if follow(&msg) {
            input
                .history
                .iter()
                .rev()
                .map(|(m, _)| norm(m))
                .find(|m| !follow(m) && !m.starts_with('/') && !m.starts_with("作業記録"))
        } else {
            None
        };
        let effective = prior.as_deref().unwrap_or(&msg);
        let correction = has(
            &msg,
            &[
                "ここ違う",
                "本当に",
                "やり直し",
                "まだ直",
                "また同じ",
                "間違って",
            ],
        );
        let mut task = classify(effective, app, policy.background);
        let mut improve = prefs.improve;
        if follow(&msg) {
            if let Some(p) = &policy.previous {
                if improve == Improve::Off {
                    improve = p.improve;
                }
                if prior.is_none() && p.task != task.name {
                    task = classify("再発", app, false);
                }
            }
        }
        if dog(&msg) && improve == Improve::Off {
            improve = Improve::Repair;
        }
        let dog = improve != Improve::Off;
        let mut family = if prefs.family == Family::Auto {
            task.family
        } else {
            prefs.family
        };
        let mut effort = task.effort;
        if correction || dog || matches!(prefs.crew, Crew::Lead | Crew::Direct) {
            if prefs.family == Family::Auto {
                family = Family::Astra;
            }
            if effort != "max" {
                effort = "xhigh"
            }
        }
        let image = self.attached.iter().any(|n| {
            self.inbox
                .get(&format!("inbox/{n}"))
                .is_some_and(|v| v.mime.starts_with("image/"))
        });
        if image && family != Family::Astra && prefs.family == Family::Auto {
            family = Family::Terra;
            effort = "high";
        }
        let rows = match self.refresh_models(false).await {
            Ok(rows) if !rows.is_empty() => rows,
            _ => {
                let _ = tx
                    .send(Event::Routing(Trace {
                        task: task.name.into(),
                        reason: "一覧を取得できず保存済み設定で続行".into(),
                        ..Default::default()
                    }))
                    .await;
                return Ok(());
            }
        };
        let mut reason = if correction {
            "再指摘を再検討"
        } else if prior.is_some() {
            "前の作業を継続"
        } else {
            "系列の最新版"
        }
        .to_owned();
        let latest_for = |f| latest(&rows, f, image, None);
        let mut row = latest_for(family)
            .or_else(|| {
                reason = "必要な機能に対応する代替候補".into();
                latest_for(Family::Astra).or_else(|| {
                    rows.iter().find(|r| {
                        r.is_default && (!image || r.modalities.iter().any(|m| m == "image"))
                    })
                })
            })
            .context("利用可能なモデルを確認できません。モデル一覧を更新してください")?;
        if prefs.adaptive
            && prefs.family == Family::Auto
            && !matches!(prefs.crew, Crew::Direct | Crew::Lead)
            && !dog
            && policy
                .feedback
                .iter()
                .filter(|(kind, id)| kind == task.name && id == &row.model)
                .count()
                >= 2
        {
            if let Some(better) = latest_for(Family::Astra)
                .filter(|m| m.model != row.model)
                .or_else(|| latest(&rows, family, image, Some(&row.model)))
            {
                row = better;
                reason = "同じ種類の再指摘が続いたため一時変更".into();
                if effort != "max" {
                    effort = "xhigh";
                }
            }
        }
        if !prefs.effort.is_empty() {
            effort = &prefs.effort;
        }
        let selected = choice(row, effort);
        if !prefs.effort.is_empty() {
            ensure!(
                selected.effort == prefs.effort,
                "{} は指定した推論 {} に非対応です",
                row.model,
                prefs.effort
            );
        }
        let remaining = if prefs.quota {
            self.remaining().await
        } else {
            None
        };
        let blocked = prefs.pace == Pace::Save || remaining.is_some_and(|n| n < 15);
        let interactive = !task.bulk
            && !policy.background
            && self.development.is_empty()
            && input.message.chars().count() <= 220
            && !has(
                effective,
                &[
                    "ビルド",
                    "一括",
                    "全体",
                    "長期",
                    "一章",
                    "全て",
                    "全文",
                    "大量",
                    "build",
                    "batch",
                    "全ファイル",
                ],
            );
        let quick = interactive
            && !blocked
            && (fast::short(effective)
                || matches!(prefs.pace, Pace::Interactive)
                || remaining.is_some_and(|n| n >= 35)
                || has(&msg, &["急ぎ", "今すぐ", "至急", "urgent"]));
        let ultra = run.workers == 0
            && prefs.ultrafast
            && row.ultrafast
            && quick
            && has(&msg, &["急ぎ", "今すぐ", "至急", "urgent"])
            && remaining.is_some_and(|n| n >= 50);
        if blocked {
            reason.push_str("・通常速度を優先");
        }
        let monitor = latest_for(Family::Astra)
            .map(|r| choice(r, if effort == "max" { "max" } else { "xhigh" }));
        let worker = latest_for(Family::Sol).map(|r| choice(r, "high"));
        let special = matches!(effort, "ultra" | "persistent");
        let solo = prefs.family != Family::Auto
            || matches!(prefs.crew, Crew::Solo | Crew::Direct)
            || improve == Improve::Astra
            || special;
        if solo && run.workers > 0 {
            run.workers = 1;
        }
        let team = !solo
            && prefs.family == Family::Auto
            && monitor.is_some()
            && worker.is_some()
            && (prefs.crew == Crew::Lead
                || dog
                || run.workers > 0
                || matches!(task.name, "専門執筆" | "数学・論証" | "設計・調査")
                    && has(
                        effective,
                        &[
                            "改訂",
                            "章を",
                            "全体",
                            "全面",
                            "全文",
                            "一括",
                            "執筆",
                            "一通り",
                            "大規模",
                            "複数",
                            "全て",
                        ],
                    ));
        let mut team_label = String::new();
        if team {
            let lead = monitor.clone().unwrap();
            let exec = worker.clone().unwrap();
            if run.workers > 0 {
                run.model = exec.id.clone();
                run.effort = exec.effort.clone();
                run.fast = exec.fast;
                run.front = lead.id.clone();
                run.front_effort = lead.effort;
                run.front_fast = lead.fast;
                run.reviewer = lead.id;
                run.reviewer_effort = run.front_effort.clone();
                run.reviewer_fast = lead.fast;
                run.verify = true;
                run.guidance=if improve == Improve::Observe {"不便と再現手順を記録し、アプリは変更せず本来の仕事だけを進める。"} else if dog {"実操作の不便を再現し、修正後に同じ操作を再試行して元の目的へ戻る。テストの無効化、公開、実データの変更は禁止。"}else{"独立した実装だけ分担し、統合後の検査結果と未確認事項を報告する。"}.into();
                team_label = format!("{} 実装・Astra 検査", exec.id);
            } else {
                team_label = format!("{} 調査・Astra 統合", exec.id);
            }
        }
        let ultra = ultra && !team;
        self.plan = Plan {
            monitor,
            worker,
            quick,
            ultra,
            improve,
            team,
            solo,
            adaptive: prefs.adaptive,
            blocked,
            batch: task.bulk || policy.background,
        };
        let selected = if team && run.workers == 0 && version(&selected.id, Family::Astra).is_none()
        {
            self.plan.monitor.clone().unwrap()
        } else {
            selected
        };
        self.models = Arc::new(crate::models::Models {
            default: selected,
            rules: vec![],
        });
        let _ = tx
            .send(Event::Routing(Trace {
                task: task.name.into(),
                reason,
                team: team_label,
                improve,
                ultra,
                ..Default::default()
            }))
            .await;
        Ok(())
    }
    pub(crate) fn ultrafast(&self) -> bool {
        self.plan.ultra
            && self
                .speed
                .as_ref()
                .is_some_and(|s| *s.mode.lock().unwrap() == FastMode::Auto)
    }
}
impl Plan {
    pub fn improvement_prompt(&self) -> &'static str {
        match self.improve {
            Improve::Off=>"",
            Improve::Observe=>" Record reproducible friction and proposed checks separately. Observation mode grants no permission to modify the application. Continue the original job.\n",
            mode=>if mode==Improve::Repair {
                " Within the explicitly requested scope, fix blockers while using the app. Record a failing operation, use a disposable copy and synthetic data, retest that operation after the change, report evidence or remaining gaps, then resume the original job. Do not deploy or publish. Do not expand permissions.\n"
            }else{
                " Within the user's authorized scope, actively improve the app while completing the original job. Keep the manuscript and application changes separate. Use synthetic inputs in an isolated candidate. Capture baseline steps, build and repeat the same interaction, including restart and restore where relevant. Verify independently and return to the main task. Stop after two failed repairs. Preserve the stable build, report gaps, never publish or install without an explicit request.\n"
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: &str) -> ModelOption {
        ModelOption {
            model: id.into(),
            label: id.into(),
            supports_fast: true,
            efforts: vec!["high".into(), "xhigh".into()],
            modalities: vec!["text".into()],
            ultrafast: false,
            is_default: false,
            upgrade: None,
        }
    }
    #[test]
    fn catalog_order_older_generations_and_features() {
        let mut rows = [
            "gpt-6.9-sol",
            "gpt-6.10-sol",
            "gpt-6.12-sol-preview",
            "gpt-7-astra",
        ]
        .map(row);
        rows[0].modalities.push("image".into());
        assert_eq!(latest(&rows, Family::Sol, false, None), Some(&rows[1]));
        assert_eq!(latest(&rows, Family::Sol, true, None), Some(&rows[0]));
        assert_eq!(choice(&rows[0], "max").effort, "xhigh");
        rows[1].upgrade = Some(rows[0].model.clone());
        assert_eq!(latest(&rows, Family::Sol, false, None), Some(&rows[0]));
    }
    #[test]
    fn short_math_and_long_prose_are_not_routine_cleanup() {
        for (s, app, family, effort) in [
            ("こんにちは", "", Family::Luna, "low"),
            ("使いながらガンガン直して", "", Family::Astra, "xhigh"),
            ("反例は", "", Family::Astra, "max"),
            ("この仮定、外せる", "", Family::Astra, "xhigh"),
            ("読みやすくして", "book", Family::Astra, "xhigh"),
            ("記事を書いて", "studio", Family::Sol, "high"),
            ("画面を見て", "", Family::Terra, "high"),
            ("誤字を直して", "book", Family::Luna, "medium"),
            ("書誌整理", "research", Family::Luna, "high"),
            ("定理の証明を改稿", "studio", Family::Astra, "xhigh"),
        ] {
            let task = classify(s, app, false);
            assert_eq!((task.family, task.effort), (family, effort), "{s}");
        }
    }
}

/// Only disclose a locally computed category to a custom rule selector.
pub fn prior_kind(input: &Input) -> Option<&'static str> {
    if !follow(&norm(&input.message)) {
        return None;
    }
    let previous = input
        .history
        .iter()
        .rev()
        .map(|(m, _)| norm(m))
        .find(|m| !follow(m) && !m.starts_with('/') && !m.starts_with("作業記録"))?;
    Some(
        classify(
            &previous,
            input.references.as_ref().map_or("", |r| r.kind.as_str()),
            false,
        )
        .name,
    )
}
