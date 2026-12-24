//! Manuscript synchronization and the optional math records in a v1 map.
//! Keep the original JSON for saving and verification by the converter.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TexSide {
    Tex,
    Yumark,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum TexCommand {
    Status,
    Follow {
        version: String,
    },
    Sync {
        #[serde(default)]
        ticket: Option<String>,
        #[serde(default)]
        choices: Vec<TexSide>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TexConflict {
    pub left: String,
    pub right: String,
    pub tex: String,
    pub yumark: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TexReport {
    Unpaired,
    Tracked {
        version: String,
        changed: Vec<String>,
        missing: Vec<String>,
        local: bool,
    },
    Conflict {
        ticket: String,
        conflicts: Vec<TexConflict>,
    },
    Clean,
    Applied {
        outgoing: bool,
    },
}

#[derive(Deserialize)]
pub struct MathReport {
    pub definitions: Vec<Definition>,
    pub formulas: Vec<Formula>,
}

#[derive(Deserialize)]
pub struct Definition {
    pub name: String,
    pub yu_name: String,
    pub arity: u8,
    #[serde(flatten)]
    pub span: Span,
    pub uses: Vec<MacroUse>,
}

#[derive(Deserialize)]
pub struct Formula {
    pub item: usize,
    pub kind: String,
    #[serde(flatten)]
    pub span: Span,
    pub uses: Vec<MacroUse>,
    pub reason: Option<String>,
}

#[derive(Deserialize)]
pub struct MacroUse {
    pub name: String,
    #[serde(flatten)]
    pub span: Span,
}

/// Absolute, half-open UTF-8 byte ranges in the two documents.
#[derive(Deserialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub yu_start: usize,
    pub yu_end: usize,
}

impl Formula {
    /// The proposal contains the original text of each item, not the entire TeX file.
    pub fn original<'a>(&self, items: &'a [Value]) -> Option<&'a str> {
        let item = items.get(self.item)?;
        let base = usize::try_from(item["start"].as_u64()?).ok()?;
        let range = self.span.start.checked_sub(base)?..self.span.end.checked_sub(base)?;
        item["original"].as_str()?.get(range)
    }
}

/// Compact feedback for the proposing model. The full source stays in the review.
#[derive(Serialize)]
pub struct MathSummary<'a> {
    pub formulas: usize,
    pub converted: usize,
    pub literal: usize,
    pub definitions: usize,
    pub uses: usize,
    pub kinds: BTreeMap<&'a str, usize>,
    pub reasons: BTreeMap<&'a str, usize>,
}

impl MathReport {
    pub fn from_map(map: &Value) -> serde_json::Result<Option<Self>> {
        map.get("math").map(Self::deserialize).transpose()
    }

    pub fn summary(&self) -> MathSummary<'_> {
        let mut summary = MathSummary {
            formulas: self.formulas.len(),
            converted: 0,
            literal: 0,
            definitions: self.definitions.len(),
            uses: self.definitions.iter().map(|d| d.uses.len()).sum(),
            kinds: BTreeMap::new(),
            reasons: BTreeMap::new(),
        };
        for formula in &self.formulas {
            *summary.kinds.entry(&formula.kind).or_default() += 1;
            summary.uses += formula.uses.len();
            if let Some(reason) = &formula.reason {
                summary.literal += 1;
                *summary.reasons.entry(reason).or_default() += 1;
            } else {
                summary.converted += 1;
            }
        }
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn summary_distinguishes_formula_occurrences_from_warnings_and_item_counts() {
        assert!(MathReport::from_map(&json!({"version":1}))
            .unwrap()
            .is_none());
        let usage = json!({"name":"X","start":1,"end":3,"yu_start":8,"yu_end":13});
        let formula = json!({"item":0,"kind":"inline","start":104,"end":108,
            "yu_start":8,"yu_end":13,"uses":[usage]});
        let literal = json!({"item":0,"kind":"display","start":108,"end":120,
            "yu_start":14,"yu_end":29,"uses":[],"reason":"unsupported syntax"});
        let map = json!({"items":[{"start":100,"original":"式 $\\X$"}],"math":{
            "definitions":[{"name":"Y","yu_name":"texmY","arity":1,"start":0,"end":7,
                "yu_start":0,"yu_end":7,"uses":[usage]}],
            "formulas":[formula,literal,literal]}});
        let report = MathReport::from_map(&map).unwrap().unwrap();
        let items = map["items"].as_array().unwrap();
        assert_eq!(report.formulas[0].original(items), Some("$\\X$"));
        assert_eq!(report.formulas[1].original(items), None);
        assert_eq!(
            json!(report.summary()),
            json!({
                "formulas":3,"converted":1,"literal":2,"definitions":1,"uses":2,
                "kinds":{"inline":1,"display":2},"reasons":{"unsupported syntax":2}
            })
        );
    }
}
