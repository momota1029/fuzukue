//! Recipes may describe selections and dependencies, never executable code or file paths.
use super::*;

pub(super) fn template(name: &str) -> Result<&'static str> {
    Ok(match name {
        "reading" => {
            r#"# Collect claims and their direct evidence. Narrow the scope with query or ids.
version = 1
limit = 50

[[steps]]
id = "claims"
op = "select"
kind = "claim"
# query = "geometry"

[[steps]]
id = "records"
op = "follow"
from = "claims"
direction = "outgoing"
kind = "record"

[[steps]]
id = "reading"
op = "union"
inputs = ["claims", "records"]
"#
        }
        "trace" => {
            r#"# Follow an explicit citation from manuscript to method to literature.
version = 1
limit = 50

[[steps]]
id = "writing"
op = "select"
kind = "writing"

[[steps]]
id = "method"
op = "follow"
from = "writing"
direction = "outgoing"
kind = "method"

[[steps]]
id = "sources"
op = "follow"
from = "method"
direction = "outgoing"

[[steps]]
id = "all"
op = "union"
inputs = ["writing", "method", "sources"]
"#
        }
        "review" => {
            r#"# Stop for an explicit selection. No model call or change to the reviews ledger.
version = 1
limit = 50
max_reviews = 1

[[steps]]
id = "stale"
op = "select"
review = "stale"

[[steps]]
id = "findings"
op = "select"
review = "findings"

[[steps]]
id = "check"
op = "union"
inputs = ["stale", "findings"]

[[steps]]
id = "chosen"
op = "review"
from = "check"
model = "auto"
task = "更新された根拠や指摘を確認し、今回読み直す項目を選ぶ"
"#
        }
        _ => bail!("expected reading, trace or review"),
    })
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Recipe {
    version: u8,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default = "default_reviews")]
    pub max_reviews: usize,
    pub steps: Vec<Step>,
}

fn default_limit() -> usize {
    50
}
fn default_reviews() -> usize {
    3
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Step {
    pub id: String,
    pub op: String,
    pub from: Option<String>,
    pub inputs: Option<Vec<String>>,
    pub when: Option<String>,
    pub unless: Option<String>,
    pub direction: Option<String>,
    pub status: Option<String>,
    pub task: Option<String>,
    pub model: Option<String>,
    scope: Option<String>,
    kind: Option<String>,
    query: Option<String>,
    review: Option<String>,
    class: Option<String>,
    impacted: Option<bool>,
    ids: Option<BTreeSet<String>>,
}

impl Step {
    pub fn deps(&self) -> impl Iterator<Item = &String> {
        self.from
            .iter()
            .chain(self.inputs.iter().flatten())
            .chain(&self.when)
            .chain(&self.unless)
    }

    fn validate(&self, names: &BTreeSet<String>, scopes: &BTreeMap<String, String>) -> Result<()> {
        let filter = self.scope.is_some()
            || self.kind.is_some()
            || self.query.is_some()
            || self.review.is_some()
            || self.class.is_some()
            || self.impacted.is_some()
            || self.ids.is_some();
        ensure!(
            valid_name(&self.id) && !names.contains(&self.id),
            "duplicate or invalid step ID"
        );
        ensure!(
            self.deps().all(|d| names.contains(d)),
            "reference must name an earlier step"
        );
        ensure!(
            self.when.is_none() || self.unless.is_none(),
            "choose when or unless"
        );
        let op = self.op.as_str();
        let set = matches!(op, "union" | "intersect" | "difference");
        ensure!(
            set || matches!(op, "select" | "review" | "follow" | "filter"),
            "unsupported operation"
        );
        ensure!(
            self.from.is_some() == matches!(op, "filter" | "follow" | "review")
                && self.inputs.is_some() == set,
            "invalid inputs or from"
        );
        if let Some(inputs) = &self.inputs {
            ensure!(
                inputs.len() >= 2 && inputs.iter().collect::<BTreeSet<_>>().len() == inputs.len(),
                "expected at least two distinct inputs"
            );
        }
        ensure!(
            !filter || matches!(op, "select" | "filter" | "follow"),
            "unexpected filters"
        );
        ensure!(filter || op != "filter", "filter requires criteria");
        ensure!(
            self.scope.as_ref().is_none_or(|s| scopes.contains_key(s)),
            "missing scope, supply --also alias=Sibling"
        );
        ensure!(
            matches!(
                self.kind.as_deref(),
                None | Some(
                    "source"
                        | "record"
                        | "claim"
                        | "search"
                        | "section"
                        | "point"
                        | "method"
                        | "writing"
                        | "fingerprint"
                        | "ambiguous"
                )
            ),
            "unknown kind"
        );
        ensure!(
            matches!(
                self.review.as_deref(),
                None | Some("pass" | "stale" | "findings" | "unread")
            ),
            "unknown review"
        );
        ensure!(
            matches!(
                self.class.as_deref(),
                None | Some("gap" | "conflict" | "single" | "conditional" | "common")
            ),
            "unknown class"
        );
        ensure!(
            self.query
                .as_ref()
                .is_none_or(|s| !s.trim().is_empty() && s.len() <= 512),
            "invalid query"
        );
        if let Some(ids) = &self.ids {
            ensure!(
                (1..=200).contains(&ids.len())
                    && ids.iter().all(|v| index::split_reference(v).is_some()),
                "expected qualified IDs"
            );
        }
        if op == "follow" {
            ensure!(
                matches!(self.direction.as_deref(), Some("incoming" | "outgoing")),
                "expected incoming or outgoing"
            );
            ensure!(
                matches!(
                    self.status.as_deref(),
                    None | Some("current" | "changed" | "unknown" | "unanchored")
                ),
                "invalid link status"
            );
        } else {
            ensure!(
                self.direction.is_none() && self.status.is_none(),
                "only follow accepts direction/status"
            );
        }
        if op == "review" {
            ensure!(
                self.task.as_ref().is_some_and(|v| !v.trim().is_empty()
                    && v.len() <= 1024
                    && !v.chars().any(char::is_control)),
                "review task required"
            );
            ensure!(
                self.model
                    .as_deref()
                    .is_none_or(|m| (1..=80).contains(&m.len())
                        && m.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))),
                "invalid model hint"
            );
        } else {
            ensure!(
                self.task.is_none() && self.model.is_none(),
                "only review accepts task/model"
            );
        }
        Ok(())
    }

    pub fn matches(&self, key: &str, node: &catalog::Node) -> bool {
        let Some((scope, id)) = key.split_once('/') else {
            return false;
        };
        self.scope.as_deref().is_none_or(|s| s == scope)
            && self.ids.as_ref().is_none_or(|ids| ids.contains(id))
            && self.kind.as_ref().is_none_or(|k| k == &node.kind)
            && self
                .class
                .as_ref()
                .is_none_or(|c| Some(c) == node.class.as_ref())
            && self
                .review
                .as_ref()
                .is_none_or(|r| Some(r) == node.review.as_ref())
            && self.impacted.is_none_or(|v| v == node.impacted)
            && self.query.as_ref().is_none_or(|q| {
                let text = format!("{id} {} {}", node.title, node.search).to_lowercase();
                q.split_whitespace()
                    .all(|word| text.contains(&word.to_lowercase()))
            })
    }
}

impl Recipe {
    pub fn parse(text: &str, scopes: &BTreeMap<String, String>) -> Result<Self> {
        ensure!(text.len() <= 64 * 1024, "workflow exceeds 64 KiB");
        let recipe: Self = toml::from_str(text).context("invalid workflow TOML")?;
        ensure!(
            recipe.version == 1
                && (1..=32).contains(&recipe.steps.len())
                && (1..=200).contains(&recipe.limit)
                && recipe.max_reviews <= 8,
            "expected version 1, 1..32 steps, limit 1..200, max_reviews 0..8"
        );
        let mut names = BTreeSet::new();
        for step in &recipe.steps {
            step.validate(&names, scopes)
                .with_context(|| format!("invalid step {}", step.id))?;
            names.insert(step.id.clone());
        }
        ensure!(
            recipe.steps.iter().filter(|s| s.op == "review").count() <= recipe.max_reviews,
            "review budget exceeded"
        );
        Ok(recipe)
    }
}
