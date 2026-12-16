use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::sync::LazyLock;

use anyhow::{ensure, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::panel::{Contrast, Deg, Panel, Tocris};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Case {
    pub version: u8,
    pub title: String,
    pub sample_id: Option<String>,
    pub run_id: Option<String>,
    pub product: Product,
    pub current: Conditions,
    #[serde(default)]
    pub sources: Vec<Source>,
    #[serde(default)]
    pub report: Report,
    #[serde(default)]
    pub glossary: Vec<Term>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Product {
    pub label: String,
    pub compound: Option<String>,
    pub manufacturer: String,
    pub target: String,
    #[serde(default)]
    pub claims: Vec<Claim>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Claim {
    pub statement: String,
    pub label_evidence: String,
    #[serde(default)]
    pub related_evidence: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Reading<T> {
    Observed { value: T },
    Unreported,
    NotChecked,
    NotApplicable,
}

impl<T> Default for Reading<T> {
    fn default() -> Self {
        Self::NotChecked
    }
}

impl<T> Reading<T> {
    pub fn observed(&self) -> Option<&T> {
        match self {
            Self::Observed { value } => Some(value),
            _ => None,
        }
    }

    pub fn comparable(&self) -> bool {
        matches!(self, Self::Observed { .. } | Self::NotApplicable)
    }

    pub fn show(&self, format: impl FnOnce(&T) -> String) -> String {
        match self {
            Self::Observed { value } => format!("確認済み：{}", format(value)),
            Self::Unreported => "記載なし".into(),
            Self::NotChecked => "未確認".into(),
            Self::NotApplicable => "該当なし".into(),
        }
    }
}

macro_rules! conditions {
    (text { $($field:ident : $label:literal),+ $(,)? }
     minutes { $($minute:ident : $time:literal),+ $(,)? }) => {
        #[derive(Default, Deserialize, Serialize)]
        #[serde(default, deny_unknown_fields)]
        pub(super) struct Conditions {
            $(pub $field: Reading<String>,)+
            $(pub $minute: Reading<i32>,)+
            pub sampling_minutes: Reading<Vec<i32>>,
        }

        impl Conditions {
            pub fn rows(&self) -> Vec<Row> {
                vec![
                    $(Row::new(stringify!($field), $label, &self.$field, String::clone),)+
                    $(Row::new(stringify!($minute), $time, &self.$minute, |n| {
                        if stringify!($minute) == "duration_minutes" {
                            format!("{n} 分")
                        } else {
                            format!("{n:+} 分")
                        }
                    }),)+
                    Row::new("sampling_minutes", "採取時刻", &self.sampling_minutes, |times| {
                        times.iter().map(|n| format!("{n:+} 分")).collect::<Vec<_>>().join("、")
                    }),
                ]
            }

            fn validate(&self) -> Result<()> {
                $(if let Some(value) = self.$field.observed() {
                    line(value).context(stringify!($field))?;
                })+
                if let Some(times) = self.sampling_minutes.observed() {
                    ensure!(!times.is_empty() && times.windows(2).all(|w| w[0] < w[1]),
                        "sampling_minutes must be nonempty and strictly increasing");
                }
                if let (Some(addition), Some(removal)) =
                    (self.addition_minute.observed(), self.removal_minute.observed())
                {
                    ensure!(removal >= addition, "removal_minute precedes addition_minute");
                    if let Some(duration) = self.duration_minutes.observed() {
                        ensure!(i64::from(*removal) - i64::from(*addition) == i64::from(*duration),
                            "duration_minutes contradicts addition and removal times");
                    }
                }
                ensure!(!self.duration_minutes.observed().is_some_and(|value| *value < 0),
                    "duration_minutes must be nonnegative");
                Ok(())
            }
        }
    };
}

conditions! {
    text {
        species: "種", tissue: "組織", cell: "細胞", cell_model: "細胞株名／初代細胞",
        drug: "薬剤", supplier: "供給元", solvent: "溶媒", stock: "ストック濃度",
        final_concentration: "最終濃度", medium: "培地", serum: "血清",
        density: "細胞密度", control: "対照", addition_stage: "添加段階",
        addition_timing: "添加時期（定性的な記載）", stimulus: "刺激", wash_removal: "洗浄・除去の操作", replating: "播き直しの操作",
        sampling: "採取内容", continued_exposure: "継続曝露",
    }
    minutes {
        addition_minute: "添加時刻", duration_minutes: "曝露時間（長さ）",
        stimulus_minute: "刺激時刻", removal_minute: "洗浄・除去時刻",
        replating_minute: "播き直し時刻",
    }
}

pub(super) struct Row {
    pub key: &'static str,
    pub label: &'static str,
    pub display: String,
    pub comparable: bool,
}

impl Row {
    fn new<T>(
        key: &'static str,
        label: &'static str,
        reading: &Reading<T>,
        format: impl FnOnce(&T) -> String,
    ) -> Self {
        Self {
            key,
            label,
            display: reading.show(format),
            comparable: reading.comparable(),
        }
    }
}

impl Conditions {
    pub fn relative_to_stimulus(&self) -> String {
        if let (Some(addition), Some(stimulus)) = (
            self.addition_minute.observed(),
            self.stimulus_minute.observed(),
        ) {
            return format!(
                "{:+} 分（刺激を 0 分とした添加時刻）",
                i64::from(*addition) - i64::from(*stimulus)
            );
        }
        if matches!(self.stimulus_minute, Reading::NotApplicable)
            || matches!(self.addition_minute, Reading::NotApplicable)
        {
            return "該当なし".into();
        }
        "算出不可（添加・刺激時刻を参照）".into()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Role {
    Product,
    Background,
    Citation,
    Basic,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Self::Product => "製品情報",
            Self::Background => "Background",
            Self::Citation => "Citations",
            Self::Basic => "関連する基礎研究",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum SourceKind {
    Manufacturer,
    Primary,
    Secondary,
}

impl SourceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Manufacturer => "製造元資料",
            Self::Primary => "一次研究",
            Self::Secondary => "二次資料",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Rights {
    Permitted,
    Restricted,
    Unverified,
}

impl Rights {
    pub fn label(self) -> &'static str {
        match self {
            Self::Permitted => "原文・訳文の収録可",
            Self::Restricted => "原文・訳文の収録制限あり",
            Self::Unverified => "原文・訳文の収録権限未確認",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Source {
    pub id: String,
    pub role: Role,
    pub tocris: Option<Tocris>,
    pub kind: SourceKind,
    pub title: String,
    #[serde(default)]
    pub authors: Vec<String>,
    pub year: Option<u16>,
    pub pmid: Option<String>,
    pub doi: Option<String>,
    pub url: Option<String>,
    pub provenance: String,
    pub rights: Rights,
    pub rights_note: Option<String>,
    #[serde(default)]
    pub experiments: Vec<Experiment>,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Fit {
    Matched,
    Partial,
    Mismatched,
    NotChecked,
}

impl Fit {
    pub fn label(self) -> &'static str {
        match self {
            Self::Matched => "一致",
            Self::Partial => "一部一致",
            Self::Mismatched => "不一致",
            Self::NotChecked => "適用可能性未確認",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Experiment {
    pub id: String,
    pub title: String,
    pub fit: Fit,
    pub comparison: Option<Contrast>,
    pub use_evidence: Option<String>,
    pub fit_reason: Option<String>,
    #[serde(default)]
    pub conditions: Conditions,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Location {
    pub figure: Option<String>,
    pub panel: Option<String>,
    pub methods: Option<String>,
    pub results: Option<String>,
    pub other: Option<String>,
}

impl Location {
    pub fn display(&self) -> String {
        let mut refs = Vec::new();
        if let Some(figure) = present(&self.figure) {
            refs.push(match present(&self.panel) {
                Some(panel) => format!("Figure {figure}（パネル {panel}）"),
                None => format!("Figure {figure}"),
            });
        }
        for (label, field) in [
            ("Methods", &self.methods),
            ("Results", &self.results),
            ("参照箇所", &self.other),
        ] {
            if let Some(text) = present(field) {
                refs.push(format!("{label} {text}"));
            }
        }
        refs.join("／")
    }

    pub fn traceable(&self) -> bool {
        present(&self.figure).is_some() || present(&self.methods).is_some()
    }

    fn validate(&self) -> Result<()> {
        optional_lines([
            &self.figure,
            &self.panel,
            &self.methods,
            &self.results,
            &self.other,
        ])?;
        ensure!(
            present(&self.panel).is_none() || present(&self.figure).is_some(),
            "panel requires figure"
        );
        ensure!(!self.display().is_empty(), "evidence requires a location");
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Measure {
    Label,
    TargetActivity,
    Pathway,
    Protein,
    Transcription,
    Mrna,
    Differentiation,
}

impl Measure {
    pub fn label(self) -> &'static str {
        match self {
            Self::Label => "製品表示",
            Self::TargetActivity => "標的活性",
            Self::Pathway => "下流経路の応答",
            Self::Protein => "タンパク質量・状態",
            Self::Transcription => "転写の応答",
            Self::Mrna => "mRNA 量",
            Self::Differentiation => "分化の表現型",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Strength {
    Direct,
    Indirect,
    Inference,
    Unknown,
}

impl Strength {
    pub fn label(self) -> &'static str {
        match self {
            Self::Direct => "直接",
            Self::Indirect => "間接",
            Self::Inference => "推論",
            Self::Unknown => "不明",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Evidence {
    pub id: String,
    pub experiment: Option<String>,
    pub location: Location,
    pub comparison: Option<Contrast>,
    pub panel: Option<Panel>,
    pub gene: Option<String>,
    #[serde(default)]
    pub deg: Reading<Vec<Deg>>,
    pub deg_search: Option<String>,
    pub measure: Measure,
    pub strength: Strength,
    pub verified: bool,
    pub summary: Option<String>,
    pub lecture_notes: Option<String>,
    #[serde(default)]
    pub blocks: Vec<Block>,
}

impl Evidence {
    pub fn may_reproduce(&self, source: &Source) -> bool {
        self.verified && source.rights == Rights::Permitted
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Block {
    pub original: String,
    pub translation: String,
    pub translation_notes: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Step {
    TargetActivity,
    Pathway,
    Transcription,
    Mrna,
    Differentiation,
}

impl Step {
    pub const ORDER: [Self; 5] = [
        Self::TargetActivity,
        Self::Pathway,
        Self::Transcription,
        Self::Mrna,
        Self::Differentiation,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::TargetActivity => "target_activity",
            Self::Pathway => "pathway",
            Self::Transcription => "transcription",
            Self::Mrna => "mrna",
            Self::Differentiation => "differentiation",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::TargetActivity => "阻害剤 → 標的活性",
            Self::Pathway => "標的活性 → 下流経路",
            Self::Transcription => "下流経路 → 転写",
            Self::Mrna => "転写 → mRNA 量",
            Self::Differentiation => "mRNA 量 → 分化の表現型",
        }
    }

    pub fn measure(self) -> Measure {
        match self {
            Self::TargetActivity => Measure::TargetActivity,
            Self::Pathway => Measure::Pathway,
            Self::Transcription => Measure::Transcription,
            Self::Mrna => Measure::Mrna,
            Self::Differentiation => Measure::Differentiation,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Link {
    pub step: Step,
    pub strength: Strength,
    pub reasoning: Option<String>,
    #[serde(default)]
    pub evidence: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Report {
    #[serde(default)]
    pub links: Vec<Link>,
    pub mrna: Option<Prediction>,
    pub phenotype: Option<Prediction>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Direction {
    Increase,
    Decrease,
    NoClearChange,
    Uncertain,
}

impl Direction {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Increase => "増加方向",
            Self::Decrease => "減少方向",
            Self::NoClearChange => "明確な変化なしの予想",
            Self::Uncertain => "方向は不確実",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Prediction {
    pub outcome: String,
    pub gene: Option<String>,
    pub direction: Direction,
    pub rationale: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Term {
    pub term: String,
    pub definition: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
}

pub(super) type EvidenceIndex<'a> = BTreeMap<&'a str, (&'a Source, &'a Evidence)>;

pub(super) fn present(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|s| !s.trim().is_empty())
}

pub(super) fn identifier(value: &str) -> Result<()> {
    ensure!(
        (1..=80).contains(&value.len())
            && value.as_bytes()[0].is_ascii_alphanumeric()
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "expected an ASCII identifier (1–80 letters, digits, hyphens or underscores)"
    );
    let upper = value.to_ascii_uppercase();
    ensure!(
        !matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !(upper.len() == 4
                && (upper.starts_with("COM") || upper.starts_with("LPT"))
                && upper.as_bytes()[3].is_ascii_digit()),
        "reserved identifier"
    );
    Ok(())
}

fn text(value: &str) -> Result<()> {
    static HTML: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)<(?:/?[a-z][a-z0-9:-]*(?:\s[^>]*)?/?|![^>]*)>").unwrap());
    ensure!(
        !value.trim().is_empty()
            && !value.chars().any(|c| c != '\n' && c.is_control())
            && !HTML.is_match(value),
        "expected nonempty plain text without HTML or control characters"
    );
    Ok(())
}

pub(super) fn line(value: &str) -> Result<()> {
    text(value)?;
    ensure!(
        value.len() <= 4096 && value.trim() == value && !value.contains('\n'),
        "expected a trimmed single line within 4096 UTF-8 bytes"
    );
    Ok(())
}

fn optional_lines<const N: usize>(fields: [&Option<String>; N]) -> Result<()> {
    for field in fields.into_iter().filter_map(present) {
        line(field)?;
    }
    Ok(())
}

pub(super) fn url(value: &str) -> Result<()> {
    static URL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^https?://([a-z0-9-]+(?:\.[a-z0-9-]+)*\.?)(?::([0-9]{1,5}))?(?:[/?#][^\s\\<>]*)?$"
    ).unwrap()
    });
    let parts = URL
        .captures(value)
        .context("expected an HTTP(S) URL without credentials")?;
    let host = parts[1].trim_end_matches('.');
    let last = host.rsplit('.').next().unwrap_or("");
    let numeric_host =
        last.bytes().all(|b| b.is_ascii_digit()) || last.to_ascii_lowercase().starts_with("0x");
    ensure!(
        (!numeric_host || host.parse::<Ipv4Addr>().is_ok())
            && host.len() <= 253
            && host
                .split('.')
                .all(|part| part.len() <= 63 && !part.starts_with('-') && !part.ends_with('-'))
            && parts
                .get(2)
                .is_none_or(|port| port.as_str().parse::<u16>().is_ok())
            && !value.chars().any(char::is_control),
        "invalid HTTP(S) host or port"
    );
    Ok(())
}

impl Case {
    pub fn validate(&self) -> Result<EvidenceIndex<'_>> {
        ensure!(self.version == 1, "expected inhibitor case version 1");
        line(&self.title).context("title")?;
        optional_lines([&self.sample_id, &self.run_id]).context("case identifiers")?;
        // The template leaves these fields blank until the label is checked.
        for value in [
            &self.product.label,
            &self.product.manufacturer,
            &self.product.target,
        ] {
            if !value.is_empty() {
                line(value).context("product")?;
            }
        }
        if let Some(compound) = &self.product.compound {
            line(compound)?;
        }
        self.current.validate().context("current conditions")?;
        ensure!(
            self.sources
                .iter()
                .map(|source| source.experiments.len())
                .sum::<usize>()
                <= 128,
            "too many experiments for one study (limit: 128)"
        );
        let mut index = EvidenceIndex::new();
        let mut sources = BTreeSet::new();
        for source in &self.sources {
            identifier(&source.id)?;
            ensure!(sources.insert(source.id.as_str()), "duplicate source ID");
            source
                .validate(&mut index)
                .with_context(|| format!("source {}", source.id))?;
        }

        for claim in &self.product.claims {
            text(&claim.statement).context("manufacturer claim")?;
            let (source, evidence) = index
                .get(claim.label_evidence.as_str())
                .context("unknown label evidence")?;
            ensure!(
                source.kind == SourceKind::Manufacturer && evidence.measure == Measure::Label,
                "label_evidence must point to manufacturer label evidence"
            );
            let related = references(&index, &claim.related_evidence)?;
            ensure!(
                related
                    .iter()
                    .all(|(source, _)| source.role != Role::Product),
                "related_evidence must refer to Background, Citations or basic research"
            );
        }

        let mut steps = BTreeSet::new();
        for link in &self.report.links {
            ensure!(steps.insert(link.step), "duplicate report link");
            let cited = references(&index, &link.evidence)?;
            if link.strength != Strength::Unknown {
                text(present(&link.reasoning).context("graded link requires reasoning")?)?;
                ensure!(!cited.is_empty(), "graded link requires evidence");
                ensure!(
                    cited
                        .iter()
                        .any(|(_, evidence)| evidence.location.traceable()),
                    "graded link requires a Figure or Methods locator"
                );
            } else if let Some(reasoning) = present(&link.reasoning) {
                text(reasoning)?;
            }
            if link.strength == Strength::Direct {
                ensure!(
                    cited
                        .iter()
                        .any(|(source, evidence)| source.kind == SourceKind::Primary
                            && evidence.verified
                            && evidence.strength == Strength::Direct
                            && evidence.experiment.is_some()
                            && evidence.measure == link.step.measure()
                            && evidence.location.traceable()),
                    "direct link requires verified direct primary evidence for the endpoint"
                );
            }
        }
        for prediction in [&self.report.mrna, &self.report.phenotype]
            .into_iter()
            .flatten()
        {
            line(&prediction.outcome)?;
            if let Some(gene) = &prediction.gene {
                line(gene)?;
            }
            text(&prediction.rationale)?;
        }
        let mut terms = BTreeSet::new();
        for term in &self.glossary {
            text(&term.definition)?;
            for label in std::iter::once(&term.term).chain(&term.aliases) {
                line(label)?;
                ensure!(
                    terms.insert(label.to_lowercase()),
                    "duplicate glossary term or alias"
                );
            }
        }
        Ok(index)
    }
}

impl Source {
    fn validate<'a>(&'a self, index: &mut EvidenceIndex<'a>) -> Result<()> {
        line(&self.title)?;
        line(&self.provenance)?;
        if let Some(listing) = &self.tocris {
            listing.validate()?;
        }
        ensure!(
            (self.role == Role::Product) == (self.kind == SourceKind::Manufacturer),
            "product role and manufacturer kind must be used together"
        );
        optional_lines([&self.pmid, &self.doi, &self.rights_note, &self.url])?;
        if let Some(url_text) = present(&self.url) {
            url(url_text)?;
        }
        if let Some(pmid) = present(&self.pmid) {
            ensure!(
                pmid.bytes().all(|b| b.is_ascii_digit()),
                "PMID must be numeric"
            );
        }
        if let Some(doi) = present(&self.doi) {
            ensure!(
                doi.split_once('/').is_some_and(|(prefix, suffix)| prefix
                    .strip_prefix("10.")
                    .is_some_and(
                        |digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
                    )
                    && !suffix.is_empty()
                    && !doi.chars().any(char::is_whitespace)),
                "expected a DOI, without a URL"
            );
        }
        ensure!(
            self.year.is_none_or(|year| (1000..=9999).contains(&year)),
            "expected a four-digit year"
        );
        for author in &self.authors {
            line(author)?;
        }
        let mut experiments = BTreeSet::new();
        for experiment in &self.experiments {
            identifier(&experiment.id)?;
            ensure!(
                experiments.insert(experiment.id.as_str()),
                "duplicate experiment ID within source"
            );
            line(&experiment.title)?;
            if experiment.fit != Fit::NotChecked {
                line(
                    present(&experiment.fit_reason)
                        .context("assessed experiment needs a fit_reason")?,
                )?;
            } else {
                optional_lines([&experiment.fit_reason])?;
            }
            experiment.conditions.validate()?;
            if let Some(comparison) = &experiment.comparison {
                comparison.validate()?;
            }
            if let Some(id) = &experiment.use_evidence {
                identifier(id)?;
                ensure!(
                    self.evidence
                        .iter()
                        .any(|e| e.id == *id && e.experiment.as_ref() == Some(&experiment.id)),
                    "use_evidence must refer to this experiment"
                );
            }
        }
        for evidence in &self.evidence {
            identifier(&evidence.id)?;
            ensure!(
                index.insert(&evidence.id, (self, evidence)).is_none(),
                "duplicate evidence ID"
            );
            evidence.location.validate()?;
            evidence.validate_details()?;
            if let Some(experiment) = &evidence.experiment {
                ensure!(
                    experiments.contains(experiment.as_str()),
                    "unknown experiment for evidence"
                );
            }
            ensure!(
                matches!(evidence.strength, Strength::Direct | Strength::Indirect),
                "evidence strength must be direct or indirect"
            );
            ensure!(
                (evidence.measure == Measure::Label) == (self.kind == SourceKind::Manufacturer),
                "label evidence belongs to manufacturer sources"
            );
            if evidence.verified {
                text(
                    present(&evidence.summary)
                        .context("verified evidence requires an own-words summary")?,
                )?;
            }
            if evidence.may_reproduce(self) {
                if let Some(notes) = present(&evidence.lecture_notes) {
                    text(notes)?;
                }
                if !evidence.blocks.is_empty() {
                    ensure!(
                        present(&self.rights_note).is_some(),
                        "reproduced blocks require a rights_note"
                    );
                }
                for block in &evidence.blocks {
                    text(&block.original)?;
                    text(&block.translation)?;
                    let paragraphs =
                        |value: &str| value.split("\n\n").filter(|p| !p.trim().is_empty()).count();
                    ensure!(paragraphs(&block.original) == paragraphs(&block.translation),
                        "original and translation must have aligned paragraphs within each argument block");
                    if let Some(notes) = present(&block.translation_notes) {
                        text(notes)?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn references<'a>(
    index: &EvidenceIndex<'a>,
    ids: &[String],
) -> Result<Vec<(&'a Source, &'a Evidence)>> {
    let mut seen = BTreeSet::new();
    ids.iter()
        .map(|id| {
            ensure!(seen.insert(id), "duplicate evidence reference");
            index
                .get(id.as_str())
                .copied()
                .context("unknown evidence reference")
        })
        .collect()
}
