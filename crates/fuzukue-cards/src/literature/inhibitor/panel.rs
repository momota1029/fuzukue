//! An observed detail carries its own locator. The search trail also covers
//! negative findings, which must never be turned into observed values.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

use super::model::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Tocris {
    pub product: String,
    pub page: String,
    pub locator: String,
    pub verified: bool,
}

impl Tocris {
    pub fn validate(&self) -> Result<()> {
        line(&self.product)?;
        line(&self.page)?;
        url(&self.page)?;
        line(&self.locator)
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Contrast {
    pub drug: String,
    pub treated: String,
    pub control: String,
    pub minute: i32,
}

impl Contrast {
    pub fn validate(&self) -> Result<()> {
        line(&self.drug)?;
        line(&self.treated)?;
        line(&self.control)?;
        ensure!(
            self.treated != self.control && self.control != self.drug,
            "comparison requires distinct treated and control groups"
        );
        Ok(())
    }

    pub fn display(&self) -> String {
        format!(
            "{}を使った「{}」と対照の「{}」を、誘導開始から {:+} 分の時点で比べます。",
            self.drug, self.treated, self.control, self.minute
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Detail {
    text: String,
    locator: String,
}

macro_rules! details {
    ($($field:ident : $label:literal),+ $(,)?) => {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        pub(super) struct Panel {
            pub search: String,
            $(#[serde(default)] pub $field: Reading<Detail>,)+
        }

        impl Panel {
            pub fn fields(&self) -> impl Iterator<Item = (&'static str, &'static str, &Reading<Detail>)> {
                [$( (stringify!($field), $label, &self.$field), )+].into_iter()
            }
        }
    };
}

details! {
    question: "何を確かめたいのか",
    purpose: "この図の役割",
    groups: "どの群を比べるか",
    x_axis: "横軸",
    y_axis: "縦軸",
    values: "読み取れる値",
    units: "単位",
    symbols: "点・線・記号の意味",
    color_key: "色の意味",
    scale_reference: "尺度と基準",
    normalization: "何を基準に補正したか",
    sample_size: "標本数",
    statistics: "統計と誤差の読み方",
    cutoffs: "判定の境界",
    methods: "Methods で確かめたこと",
    results: "Results で確かめたこと",
    legend: "図の説明",
    supplement_figure: "補足図",
    supplement_table: "補足表",
    supplement_row: "補足表の行",
    observation: "図から直接わかること",
    interpretation: "著者の解釈",
    limitations: "ここからは言えないこと",
    oral: "口頭で伝えるなら",
}

impl Panel {
    fn validate(&self) -> Result<()> {
        line(&self.search)?;
        for (_, _, reading) in self.fields() {
            if let Some(detail) = reading.observed() {
                line(&detail.text)?;
                line(&detail.locator)?;
            }
        }
        Ok(())
    }

    pub fn display(&self, notes_allowed: bool) -> String {
        let mut rows = vec![format!("確認した範囲と手順　{}", self.search)];
        for (field, label, reading) in self.fields() {
            if field == "oral" && !notes_allowed {
                continue;
            }
            let detail = reading.show(|d| format!("{} ［{}］", d.text, d.locator));
            rows.push(format!("{label}　{detail}"));
        }
        rows.join("\n")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Metric {
    Log2FoldChange,
    FoldChange,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Deg {
    pub gene: String,
    pub comparison: Contrast,
    metric: Metric,
    effect: f64,
    pub direction: Direction,
    statistics: String,
    locator: String,
}

impl Deg {
    fn validate(&self) -> Result<()> {
        line(&self.gene)?;
        self.comparison.validate()?;
        line(&self.statistics)?;
        line(&self.locator)?;
        let baseline = match self.metric {
            Metric::Log2FoldChange => 0.0,
            Metric::FoldChange => {
                ensure!(self.effect >= 0.0, "negative fold change ratio");
                1.0
            }
        };
        ensure!(
            self.effect.is_finite()
                && match self.direction {
                    Direction::Increase => self.effect > baseline,
                    Direction::Decrease => self.effect < baseline,
                    _ => false,
                },
            "DEG direction contradicts effect"
        );
        Ok(())
    }

    pub fn display(&self) -> String {
        let metric = match self.metric {
            Metric::Log2FoldChange => "log2 fold change",
            Metric::FoldChange => "fold change",
        };
        format!(
            "{} は{}（{} を基準に {}、{:+} 分）。{} は {}。{} ［{}］",
            self.gene,
            self.direction.label(),
            self.comparison.control,
            self.comparison.treated,
            self.comparison.minute,
            metric,
            self.effect,
            self.statistics,
            self.locator
        )
    }
}

impl Evidence {
    pub fn validate_details(&self) -> Result<()> {
        if let Some(c) = &self.comparison {
            c.validate()?;
            ensure!(self.experiment.is_some(), "comparison needs an experiment");
        }
        if let Some(panel) = &self.panel {
            ensure!(
                present(&self.location.panel).is_some() && self.comparison.is_some(),
                "panel needs figure, panel and comparison"
            );
            panel.validate()?;
        }
        if let Some(gene) = &self.gene {
            line(gene)?;
        }
        if let Some(search) = &self.deg_search {
            line(search)?;
        }
        if !matches!(self.deg, Reading::NotChecked) {
            ensure!(
                self.measure == Measure::Mrna
                    && self.deg_search.is_some()
                    && self.comparison.is_some(),
                "DEG needs mRNA evidence, comparison and search trail"
            );
        }
        if let Some(rows) = self.deg.observed() {
            ensure!(
                !rows.is_empty() && self.strength == Strength::Direct,
                "DEG requires direct measurements"
            );
            let mut genes = std::collections::BTreeSet::new();
            for row in rows {
                row.validate()?;
                ensure!(
                    self.comparison.as_ref() == Some(&row.comparison),
                    "DEG comparison mismatch"
                );
                ensure!(genes.insert(&row.gene), "duplicate DEG gene");
            }
            ensure!(
                self.gene.as_ref().is_none_or(|gene| genes.contains(gene)),
                "mRNA gene absent from DEG"
            );
        }
        Ok(())
    }
}
