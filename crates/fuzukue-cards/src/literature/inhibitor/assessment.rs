use std::collections::BTreeMap;

use serde::Serialize;

use super::model::*;
use super::selection::Selection;

#[derive(Serialize)]
pub(super) struct Gap {
    pub scope: String,
    pub code: &'static str,
    pub field: &'static str,
}

pub(super) struct CheckedLink<'a> {
    pub link: Option<&'a Link>,
    pub trace_ready: bool,
    pub primary_match: bool,
}

pub(super) struct Assessment<'a> {
    pub selection: Selection<'a>,
    pub gaps: Vec<Gap>,
    pub links: BTreeMap<Step, CheckedLink<'a>>,
    pub mrna_ready: bool,
    pub phenotype_ready: bool,
}

pub(super) fn differing_rows<'a>(
    current: &'a [Row],
    reported: &'a [Row],
) -> impl Iterator<Item = (&'a Row, &'a Row)> {
    current
        .iter()
        .zip(reported)
        .filter(|(a, b)| a.comparable && b.comparable && a.display != b.display)
}

pub(super) fn fit(current: &Conditions, experiment: &Experiment) -> Fit {
    if let (Some(drug), Some(paper_drug)) = (
        current.drug.observed(),
        experiment.conditions.drug.observed(),
    ) {
        if drug != paper_drug {
            return Fit::Mismatched;
        }
    }
    let current = current.rows();
    let reported = experiment.conditions.rows();
    if experiment.fit == Fit::Matched {
        if !transfer_basis(&experiment.conditions) {
            return Fit::NotChecked;
        }
        if differing_rows(&current, &reported).next().is_some() {
            return Fit::Mismatched;
        }
        if reported.iter().chain(&current).any(|row| !row.comparable) {
            return Fit::NotChecked;
        }
    }
    if experiment.fit == Fit::Partial && !transfer_basis(&experiment.conditions) {
        return Fit::NotChecked;
    }
    experiment.fit
}

fn transfer_basis(conditions: &Conditions) -> bool {
    [
        &conditions.species,
        &conditions.cell,
        &conditions.cell_model,
        &conditions.drug,
        &conditions.final_concentration,
        &conditions.addition_stage,
    ]
    .into_iter()
    .all(|reading| reading.observed().is_some())
        && (conditions.addition_minute.observed().is_some()
            || conditions.addition_timing.observed().is_some())
        && conditions.continued_exposure.comparable()
        && conditions.wash_removal.comparable()
}

pub(super) fn experiment<'a>(source: &'a Source, evidence: &Evidence) -> Option<&'a Experiment> {
    let id = evidence.experiment.as_deref()?;
    source
        .experiments
        .iter()
        .find(|experiment| experiment.id == id)
}

impl<'a> Assessment<'a> {
    pub fn new(case: &'a Case, index: &EvidenceIndex<'a>) -> Self {
        let mut result = Self {
            selection: Selection::new(case),
            gaps: Vec::new(),
            links: BTreeMap::new(),
            mrna_ready: false,
            phenotype_ready: false,
        };
        let product_fields = [
            ("label", &case.product.label),
            ("manufacturer", &case.product.manufacturer),
            ("target", &case.product.target),
        ];
        for (key, _) in product_fields.iter().filter(|(_, value)| value.is_empty()) {
            result.gap("product", "missing_product_field", key);
        }
        let mut verified_label = false;
        for claim in &case.product.claims {
            if !index[claim.label_evidence.as_str()].1.verified {
                result.gap(
                    &claim.label_evidence,
                    "label_evidence_unverified",
                    "label_evidence",
                );
            } else {
                verified_label = true;
            }
            for (role, field) in [
                (Role::Background, "background"),
                (Role::Citation, "citations"),
            ] {
                if !claim.related_evidence.iter().any(|id| {
                    index
                        .get(id.as_str())
                        .is_some_and(|(source, evidence)| source.role == role && evidence.verified)
                }) {
                    result.gap(&claim.label_evidence, "claim_evidence_missing", field);
                }
            }
        }
        if !verified_label {
            result.gap("product", "verified_label_missing", "claims");
        }
        result.conditions("current", &case.current);
        match result.selection.primary.as_ref() {
            None => result.gap("report", "primary_evidence_missing", "sources"),
            Some(primary) => {
                let legacy = primary.exp.comparison.is_none();
                let fallback = primary.listing.is_none();
                let no_deg = !primary.evidence().any(|e| e.deg.observed().is_some());
                let no_pmid = present(&primary.source.pmid).is_none();
                let no_figure = !primary
                    .evidence()
                    .any(|e| present(&e.location.figure).is_some());
                if legacy {
                    result.gap("report", "legacy_comparison", "comparison");
                }
                if fallback {
                    result.gap("report", "listing_unconfirmed", "Tocris");
                }
                if no_deg {
                    result.gap("report", "deg_missing", "DEG");
                }
                if no_pmid {
                    result.gap("report", "pmid_missing", "PMID");
                }
                if no_figure {
                    result.gap("report", "figure_missing", "figure");
                }
            }
        }
        for source in &case.sources {
            if source.authors.is_empty() {
                result.gap(&source.id, "authors_missing", "authors");
            }
            if source.year.is_none() {
                result.gap(&source.id, "year_missing", "year");
            }
            if present(&source.url).is_none() {
                result.gap(&source.id, "url_missing", "url");
            }
            if source.kind == SourceKind::Primary
                && present(&source.doi).is_none()
                && present(&source.pmid).is_none()
            {
                result.gap(&source.id, "identifier_missing", "pmid_or_doi");
            }
            if source.evidence.is_empty() {
                result.gap(&source.id, "source_has_no_evidence", "evidence");
            }
            for exp in &source.experiments {
                let scope = format!("{}/{}", source.id, exp.id);
                let code = match fit(&case.current, exp) {
                    Fit::Matched => None,
                    Fit::Partial => Some("experiment_partial"),
                    Fit::Mismatched => Some("experiment_mismatched"),
                    Fit::NotChecked => Some("experiment_fit_unchecked"),
                };
                if let Some(code) = code {
                    result.gap(&scope, code, "fit");
                }
                result.conditions(&scope, &exp.conditions);
            }
            for evidence in &source.evidence {
                if !evidence.verified {
                    result.gap(&evidence.id, "evidence_unverified", "verified");
                }
                if let Some(exp) = experiment(source, evidence) {
                    if exp.comparison != evidence.comparison {
                        result.gap(&evidence.id, "comparison_mismatch", "comparison");
                    }
                    if exp.comparison.is_some()
                        && present(&evidence.location.figure).is_some()
                        && evidence.panel.is_none()
                    {
                        result.gap(&evidence.id, "panel_missing", "panel");
                    }
                }
                if let Some(panel) = &evidence.panel {
                    for (field, _, reading) in panel.fields() {
                        match reading {
                            Reading::NotChecked => {
                                result.gap(&evidence.id, "panel_unchecked", field)
                            }
                            Reading::Unreported => {
                                result.gap(&evidence.id, "panel_unreported", field)
                            }
                            Reading::NotApplicable
                                if matches!(field, "legend" | "groups" | "observation") =>
                            {
                                result.gap(&evidence.id, "panel_required", field)
                            }
                            _ => {}
                        }
                    }
                }
                if source.kind == SourceKind::Primary {
                    if present(&evidence.location.methods).is_none() {
                        result.gap(&evidence.id, "methods_missing", "methods");
                    }
                    if present(&evidence.location.results).is_none()
                        && present(&evidence.location.figure).is_none()
                    {
                        result.gap(&evidence.id, "results_missing", "results");
                    }
                    if evidence.experiment.is_none() {
                        result.gap(&evidence.id, "experiment_missing", "experiment");
                    }
                }
            }
        }

        let mut chain_ready = product_fields.iter().all(|(_, value)| !value.is_empty())
            && verified_label
            && transfer_basis(&case.current);
        let mut primary_match = false;
        for step in Step::ORDER {
            let link = case.report.links.iter().find(|link| link.step == step);
            let checked = result.check_link(case, index, step, link);
            chain_ready &= checked.trace_ready;
            primary_match |= checked.primary_match;
            result.links.insert(step, checked);
            if step == Step::Mrna {
                if let (Some(prediction), Some(primary)) =
                    (&case.report.mrna, &result.selection.primary)
                {
                    if !primary.prediction_supported(prediction) {
                        result.gap("report", "mrna_outcome_unconfirmed", "gene");
                    } else {
                        result.mrna_ready = chain_ready && primary_match;
                    }
                }
            }
        }
        result.phenotype_ready =
            result.mrna_ready && chain_ready && primary_match && case.report.phenotype.is_some();
        if !primary_match {
            result.gap("report", "no_comparable_primary_experiment", "links");
        }
        if case.report.mrna.is_none() {
            result.gap("report", "prediction_missing", "mrna");
        }
        if case.report.phenotype.is_none() {
            result.gap("report", "prediction_missing", "phenotype");
        }
        result
    }

    fn check_link(
        &mut self,
        case: &Case,
        index: &EvidenceIndex<'_>,
        step: Step,
        link: Option<&'a Link>,
    ) -> CheckedLink<'a> {
        let mut checked = CheckedLink {
            link,
            trace_ready: false,
            primary_match: false,
        };
        let Some(link) = link else {
            self.gap("report", "link_missing", step.key());
            return checked;
        };
        let cited: Vec<_> = link.evidence.iter().map(|id| index[id.as_str()]).collect();
        if link.strength == Strength::Unknown {
            self.gap("report", "link_unknown", step.key());
            return checked;
        }
        if cited.iter().any(|(_, e)| !e.verified) {
            self.gap("report", "link_has_unverified_evidence", step.key());
            return checked;
        }
        let Some(primary) = &self.selection.primary else {
            self.gap("report", "link_without_comparable_primary", step.key());
            return checked;
        };
        if !cited.iter().all(|(source, e)| primary.contains(source, e)) {
            self.gap("report", "link_outside_comparison", step.key());
            return checked;
        }
        if matches!(step, Step::Transcription | Step::Mrna) {
            if let Some(gene) = case.report.mrna.as_ref().and_then(|p| p.gene.as_ref()) {
                // An indirect mention must not supply the gene for an
                // unidentified direct measurement.
                if cited.iter().any(|(_, e)| {
                    if e.measure != step.measure() {
                        return false;
                    }
                    match &e.gene {
                        Some(measured) => measured != gene,
                        None => !e
                            .deg
                            .observed()
                            .is_some_and(|rows| rows.iter().any(|r| r.gene == *gene)),
                    }
                }) {
                    self.gap("report", "mrna_outcome_unconfirmed", step.key());
                    return checked;
                }
            }
        }
        checked.primary_match = cited
            .iter()
            .any(|(_, e)| e.measure == step.measure() && e.strength == Strength::Direct);
        checked.trace_ready =
            checked.primary_match && fit(&case.current, primary.exp) == Fit::Matched;
        if !checked.trace_ready {
            self.gap("report", "link_lacks_applicable_trace", step.key());
        }
        checked
    }

    fn conditions(&mut self, scope: &str, conditions: &Conditions) {
        for row in conditions.rows().into_iter().filter(|row| !row.comparable) {
            let code = if row.display == "記載なし" {
                "condition_unreported"
            } else {
                "condition_unchecked"
            };
            self.gap(scope, code, row.key);
        }
    }

    fn gap(&mut self, scope: &str, code: &'static str, field: &'static str) {
        self.gaps.push(Gap {
            scope: scope.into(),
            code,
            field,
        });
    }
}
