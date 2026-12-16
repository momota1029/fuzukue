//! Select once. Reports, assessment and lectures share the same membership test.
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

use super::assessment::fit;
use super::model::*;
use super::panel::Contrast;

#[derive(Serialize)]
pub(super) struct Selection<'a> {
    pub primary: Option<Primary<'a>>,
    pub reason: &'static str,
    pub candidates: Vec<Candidate<'a>>,
}

#[derive(Serialize)]
pub(super) struct Primary<'a> {
    source_id: &'a str,
    experiment_id: &'a str,
    comparison: Option<&'a Contrast>,
    use_evidence: &'a str,
    pub listing: Option<String>,
    #[serde(skip)]
    pub source: &'a Source,
    #[serde(skip)]
    pub exp: &'a Experiment,
    #[serde(skip)]
    pub anchor: &'a Evidence,
}

#[derive(Serialize)]
pub(super) struct Candidate<'a> {
    pub source_id: &'a str,
    pub experiment_id: &'a str,
    pub reason: String,
}

fn listing(source: &Source, drug: &str) -> Option<String> {
    let listing = source.tocris.as_ref()?;
    let section = match source.role {
        Role::Background => "Background References",
        Role::Citation => "Citations",
        _ => return None,
    };
    let path = listing.page.strip_prefix("https://")?;
    let (host, rest) = path.split_once('/')?;
    if !matches!(host, "www.tocris.com" | "tocris.com")
        || !rest.strip_prefix("products/").is_some_and(|slug| {
            !slug.is_empty() && !slug.starts_with(['?', '#', '/']) && !slug.contains("..")
        })
    {
        return None;
    }
    (listing.verified && listing.product == drug).then(|| {
        format!(
            "Tocris {} ／ {} ／ {} ／ {}",
            listing.product, listing.page, section, listing.locator
        )
    })
}

fn located(e: &Evidence) -> bool {
    e.verified
        && e.location.traceable()
        && (present(&e.location.results).is_some() || present(&e.location.figure).is_some())
}

fn supported(e: &Evidence, exp: &Experiment) -> bool {
    if e.experiment.as_ref() != Some(&exp.id) || e.comparison != exp.comparison || !located(e) {
        return false;
    }
    if exp.comparison.is_none() {
        return true;
    }
    present(&e.location.methods).is_some()
        && (present(&e.location.figure).is_none()
            || e.panel.as_ref().is_some_and(|panel| {
                panel.legend.observed().is_some()
                    && panel.groups.observed().is_some()
                    && panel.observation.observed().is_some()
            }))
}

impl<'a> Primary<'a> {
    pub fn contains(&self, source: &Source, e: &Evidence) -> bool {
        self.source.id == source.id && supported(e, self.exp)
    }

    pub fn evidence(&self) -> impl Iterator<Item = &'a Evidence> + '_ {
        self.source
            .evidence
            .iter()
            .filter(|e| supported(e, self.exp))
    }

    pub fn description(&self) -> String {
        let comparison = self.comparison.map_or_else(
            || {
                "旧形式の単一実験です。群と時点は条件欄の範囲に限り、個別の照合はできません。"
                    .to_owned()
            },
            Contrast::display,
        );
        format!(
            "主論文は「{}」です。［{}／{}］{}\n薬剤を使った箇所　{} ［{}］",
            self.source.title,
            self.source.id,
            self.exp.id,
            comparison,
            self.anchor.location.display(),
            self.anchor.id
        )
    }

    // The cited endpoints were checked by check_link. Also check the
    // direction against every usable DEG row, including uncited rows.
    pub fn prediction_supported(&self, prediction: &Prediction) -> bool {
        let Some(gene) = &prediction.gene else {
            return self.comparison.is_none();
        };
        matches!(prediction.direction, Direction::Uncertain)
            || self
                .evidence()
                .flat_map(|e| e.deg.observed())
                .flatten()
                .filter(|row| row.gene == *gene)
                .all(|row| row.direction == prediction.direction)
    }
}

fn candidate<'a>(
    case: &Case,
    source: &'a Source,
    exp: &'a Experiment,
) -> Result<Primary<'a>, &'static str> {
    let c = &exp.conditions;
    let drug = c.drug.observed().ok_or("薬剤を使った記録がない")?;
    if Some(drug) != case.current.drug.observed()
        || drug
            != case
                .product
                .compound
                .as_ref()
                .unwrap_or(&case.product.label)
    {
        return Err("製品・今回・文献の薬剤が一致しない");
    }
    if exp.fit == Fit::NotChecked
        || (exp.comparison.is_none()
            && !matches!(fit(&case.current, exp), Fit::Matched | Fit::Partial))
    {
        return Err("条件が不一致、または適用に必要な条件が未確認");
    }
    let anchor = if let Some(comparison) = &exp.comparison {
        if comparison.drug != *drug
            || Some(&comparison.control) != c.control.observed()
            || !c
                .sampling_minutes
                .observed()
                .is_some_and(|times| times.contains(&comparison.minute))
            || !c
                .addition_minute
                .observed()
                .is_some_and(|&time| time <= comparison.minute)
        {
            return Err("薬剤・対照・添加時刻・採取時刻を比較条件と照合できない");
        }
        source
            .evidence
            .iter()
            .find(|e| exp.use_evidence.as_ref() == Some(&e.id))
    } else {
        // No implicit comparison inside a source that has started identifying arms.
        if exp.use_evidence.is_some()
            || source
                .evidence
                .iter()
                .any(|e| e.experiment.as_ref() == Some(&exp.id) && e.comparison.is_some())
        {
            return Err("実験の比較指定がない");
        }
        let qualitative = matches!(c.sampling_minutes, Reading::NotApplicable)
            && c.sampling.observed().is_some()
            && exp.fit == Fit::Matched;
        let single = c.sampling_minutes.observed().is_some_and(|times| {
            times.len() == 1 && c.addition_minute.observed().is_some_and(|&t| t <= times[0])
        });
        let matched_control = c
            .control
            .observed()
            .is_some_and(|value| Some(value) == case.current.control.observed() && value != drug);
        if !(single || qualitative)
            || !(matched_control || (qualitative && matches!(c.control, Reading::NotApplicable)))
        {
            return Err("旧形式では対照群と単一の採取時点を特定できない");
        }
        source
            .evidence
            .iter()
            .filter(|e| {
                supported(e, exp)
                    && e.strength == Strength::Direct
                    && present(&e.location.methods).is_some()
            })
            .min_by_key(|e| (e.measure != Measure::TargetActivity, &e.id))
    }
    .filter(|e| {
        supported(e, exp)
            && e.strength == Strength::Direct
            && present(&e.location.methods).is_some()
    })
    .ok_or("同じ比較での薬剤使用と測定を Methods・結果・図説明から確認できない")?;

    let mut directions = BTreeMap::new();
    for row in source
        .evidence
        .iter()
        .filter(|e| supported(e, exp))
        .flat_map(|e| e.deg.observed())
        .flatten()
    {
        if directions
            .insert(&row.gene, row.direction)
            .is_some_and(|prior| prior != row.direction)
        {
            return Err("同じ遺伝子の DEG の方向が矛盾している");
        }
    }
    Ok(Primary {
        source_id: &source.id,
        experiment_id: &exp.id,
        use_evidence: &anchor.id,
        comparison: exp.comparison.as_ref(),
        listing: listing(source, drug),
        source,
        exp,
        anchor,
    })
}

impl<'a> Selection<'a> {
    pub fn new(case: &'a Case) -> Self {
        let mut candidates = Vec::new();
        let mut eligible = Vec::new();
        for source in case
            .sources
            .iter()
            .filter(|s| s.kind == SourceKind::Primary)
        {
            for exp in &source.experiments {
                let reason = match candidate(case, source, exp) {
                    Err(why) => format!("対象外。{why}。"),
                    Ok(p) => {
                        let assessed = fit(&case.current, exp);
                        let measurements = p
                            .evidence()
                            .filter(|e| e.strength == Strength::Direct)
                            .map(|e| e.measure.label())
                            .collect::<BTreeSet<_>>()
                            .len();
                        let deg = p.evidence().any(|e| e.deg.observed().is_some());
                        let panels = p
                            .evidence()
                            .filter_map(|e| e.panel.as_ref())
                            .filter(|panel| {
                                panel.fields().all(|(_, _, reading)| reading.comparable())
                            })
                            .count();
                        let reason = format!(
                            "{}。条件は{}。直接測定は {} 種類、DEG は{}、確認済みの図は {} 点。",
                            p.listing.as_deref().unwrap_or("Tocris の掲載箇所は未確認"),
                            assessed.label(),
                            measurements,
                            if deg { "あり" } else { "未確認" },
                            panels
                        );
                        let rank = (
                            p.listing.is_some(),
                            match assessed {
                                Fit::Matched => 3,
                                Fit::Partial => 2,
                                Fit::Mismatched => 1,
                                Fit::NotChecked => 0,
                            },
                            deg,
                            measurements,
                            panels,
                        );
                        eligible.push((rank, p));
                        reason
                    }
                };
                candidates.push(Candidate {
                    source_id: &source.id,
                    experiment_id: &exp.id,
                    reason,
                });
            }
        }
        if eligible.len() > 1 {
            for (_, p) in &eligible {
                if p.comparison.is_none() {
                    if let Some(item) = candidates.iter_mut().find(|item| {
                        item.source_id == p.source_id && item.experiment_id == p.experiment_id
                    }) {
                        item.reason.push_str("旧形式の候補が競合するため対象外。");
                    }
                }
            }
            eligible.retain(|(_, p)| p.comparison.is_some());
        }
        // Stable input order resolves an otherwise exact tie.
        eligible.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
        let primary = eligible.into_iter().next().map(|(_, p)| p);
        let reason = match &primary {
            None => "主論文は保留です。同じ薬剤を使った一次研究で、一つの比較に絞れる根拠が足りません。",
            Some(p) if p.listing.is_some() => "同じ薬剤を使った一次研究のうち、Tocris の製品ページで掲載箇所を確認できた論文を優先しました。",
            Some(_) => "条件を満たす候補で Tocris の掲載を確認できなかったため、薬剤使用を確認できた一次研究から選びました。",
        };
        Self {
            primary,
            reason,
            candidates,
        }
    }

    pub fn description(&self) -> String {
        let mut body = self.reason.to_string();
        if let Some(p) = &self.primary {
            body.push('\n');
            body.push_str(&p.description());
        }
        body
    }
}
