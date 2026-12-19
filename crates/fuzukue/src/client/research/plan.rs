//! One local plan per stable desk group. Approval and dispatch are separate.
//! Attempts reference server-owned jobs and never own TODOs or source files.
use super::{new_id, pins, Card, Resource};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
};

mod textbook;
pub(super) use textbook::*;
mod control;
mod run;
pub(super) use run::*;
mod editor;
#[cfg(all(target_os = "linux", feature = "headless-shot"))]
mod shot;
pub(super) use editor::*;
#[cfg(test)]
mod tests;

const MAX_STEPS: usize = 64;
const MAX_TEXT: usize = 8192;
pub(super) const MAX_IMPORT: usize = 64 * 1024;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    pub revision: u64,
    pub artifact: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub book: Option<Book>,
    pub materials: Vec<Material>,
    pub steps: Vec<Step>,
    pub approved: bool,
    pub stale: bool,
    pub request: Option<Question>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Question {
    pub thread: String,
    pub id: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Material {
    pub resource: Resource,
    pub version: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Step {
    pub id: String,
    pub title: String,
    pub output: String,
    pub criteria: String,
    pub after: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<Section>,
    pub link: Option<Card>,
    // A direct chat TODO needs no pinned question. For existing question
    // and result links the thread still comes exclusively from the card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_thread: Option<String>,
    pub todo: Option<i64>,
    pub evidence: String,
    pub review: Review,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<Attempt>,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Review {
    #[default]
    Open,
    Submitted,
    Returned(String),
    Accepted(String),
    Outdated,
}

impl Step {
    pub fn new(title: String, output: String, criteria: String, after: Vec<String>) -> Self {
        Self {
            id: new_id(),
            title,
            output,
            criteria,
            after,
            section: None,
            link: None,
            todo_thread: None,
            todo: None,
            evidence: String::new(),
            review: Review::Open,
            attempt: None,
        }
    }

    pub fn thread(&self) -> Option<&str> {
        match self.link.as_ref() {
            Some(Card::Question { thread, .. } | Card::Result { thread, .. }) => Some(thread),
            None => self.todo_thread.as_deref(),
            _ => None,
        }
    }

    pub fn accepted(&self) -> bool {
        matches!(self.review, Review::Accepted(_))
    }

    fn retain_draft(&mut self) {
        if let Some(section) = &mut self.section {
            if let Some(original) = self.attempt.as_ref().and_then(|a| a.artifact.as_ref()) {
                if section.draft.is_empty() {
                    section.draft.clone_from(&original.body);
                }
            }
        }
    }

    fn invalidate(&mut self) {
        // Keep an uncertain or running ID reachable for reconciliation and stop.
        if !self.attempt.as_ref().is_some_and(|a| a.phase.active()) {
            self.retain_draft();
            self.attempt = None;
        }
        if !self.evidence.is_empty() {
            self.review = Review::Outdated;
        }
    }
}

fn valid(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= MAX_TEXT
}

impl Plan {
    fn validate(&self) -> Result<()> {
        self.validate_book()?;
        ensure!(valid(&self.artifact) && self.steps.len() <= MAX_STEPS);
        ensure!(!self.approved || !self.steps.is_empty() && !self.stale);
        ensure!(self
            .request
            .as_ref()
            .is_none_or(|q| valid(&q.thread) && valid(&q.id)));
        for (i, source) in self.materials.iter().enumerate() {
            ensure!(valid(&source.version) && !matches!(source.resource, Resource::Folder { .. }));
            ensure!(!self.materials[..i]
                .iter()
                .any(|m| m.resource.same(&source.resource)));
        }
        // The visible order is a topological order, even while drafting.
        let mut ids = HashSet::new();
        for step in &self.steps {
            ensure!([&step.id, &step.title, &step.output, &step.criteria]
                .into_iter()
                .all(|s| valid(s)));
            let mut edges = HashSet::new();
            ensure!(step
                .after
                .iter()
                .all(|dep| ids.contains(dep) && edges.insert(dep)));
            ensure!(ids.insert(&step.id));
            ensure!(!matches!(step.link, Some(Card::Resource { .. })));
            if step.todo_thread.is_some() {
                ensure!(step.link.is_none() && step.todo.is_some());
            }
            if let Some(id) = step.todo {
                ensure!(id > 0 && step.thread().is_some_and(valid));
            }
            if let Some(a) = &step.attempt {
                ensure!(
                    a.step == step.id
                        && a.revision > 0
                        && a.revision <= self.revision
                        && valid(&a.thread)
                        && a.dispatch.instruction.len() <= 12 * 1024
                );
                let brief = a.brief().ok_or_else(|| anyhow::anyhow!("Invalid brief"))?;
                ensure!(
                    brief["goal"] == self.artifact
                        && brief["step"] == step.title
                        && brief["output"] == step.output
                        && brief["criteria"] == step.criteria
                );
                ensure!((a.phase == Phase::Complete) == a.artifact.is_some());
                if let Some(output) = &a.artifact {
                    ensure!(valid(&output.body) && digest(&output.body) == output.digest);
                    ensure!(a.job.is_some() && a.cursor.is_some());
                }
                if !matches!(step.review, Review::Open | Review::Outdated) {
                    ensure!(step.proof().as_ref() == Some(&step.evidence));
                }
                ensure!(a.memo.is_none() || step.accepted());
            }
            match &step.review {
                Review::Open => ensure!(step.evidence.is_empty()),
                Review::Outdated => ensure!(valid(&step.evidence)),
                state => {
                    ensure!(!self.stale && self.ready(step) && valid(&step.evidence));
                    if let Review::Accepted(note) | Review::Returned(note) = state {
                        ensure!(valid(note));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn ready(&self, step: &Step) -> bool {
        step.after
            .iter()
            .all(|id| self.steps.iter().any(|s| &s.id == id && s.accepted()))
    }

    pub fn next(&self) -> Option<usize> {
        // Surface decisions and revisions before untouched independent steps.
        // Within a priority keep the author's order.
        self.steps
            .iter()
            .enumerate()
            .filter(|(_, step)| !step.accepted() && self.ready(step))
            .min_by_key(|(_, step)| match &step.review {
                Review::Submitted => 0,
                Review::Returned(_) => 1,
                _ if !step.text().is_empty() => 2,
                _ => 3,
            })
            .map(|(i, _)| i)
    }

    pub fn mark_stale(&mut self) {
        self.approved = false;
        self.stale = true;
        for step in &mut self.steps {
            step.invalidate();
        }
    }

    pub fn set_goal(&mut self, artifact: String, materials: Vec<Material>) {
        if self.artifact != artifact || self.materials != materials {
            self.mark_stale();
            // A proposal for an earlier brief can still be opened in Questions.
            self.request = None;
            self.artifact = artifact;
            if self.materials != materials {
                for section in self
                    .steps
                    .iter_mut()
                    .filter_map(|step| step.section.as_mut())
                {
                    section.passages.clear();
                }
            }
            self.materials = materials;
        }
        self.stale = false;
    }

    pub fn edit(&mut self, index: usize, mut step: Step) -> Result<()> {
        ensure!(index <= self.steps.len());
        if let Some(old) = self.steps.get(index) {
            step.id = old.id.clone();
            step.evidence = old.evidence.clone();
            step.review = old.review.clone();
            step.attempt = old.attempt.clone();
            if old == &step {
                return Ok(());
            }
            self.steps[index] = step;
            self.reopen(index)?;
        } else {
            self.steps.push(step);
        }
        self.approved = false;
        self.validate()
    }

    pub fn reopen(&mut self, index: usize) -> Result<()> {
        ensure!(index < self.steps.len());
        let mut changed = HashSet::new();
        for (i, step) in self.steps.iter_mut().enumerate().skip(index) {
            if i == index || step.after.iter().any(|id| changed.contains(id)) {
                changed.insert(step.id.clone());
                step.invalidate();
            }
        }
        Ok(())
    }

    pub fn remove(&mut self, index: usize) -> Result<()> {
        self.reopen(index)?;
        let id = self.steps.remove(index).id;
        for step in &mut self.steps {
            step.after.retain(|dep| dep != &id);
        }
        self.approved = false;
        Ok(())
    }

    pub fn can_swap(&self, a: usize, b: usize) -> bool {
        let (i, j) = (a.min(b), a.max(b));
        j < self.steps.len() && j - i == 1 && !self.steps[j].after.contains(&self.steps[i].id)
    }

    pub fn approve(&mut self) -> Result<()> {
        ensure!(!self.stale && !self.steps.is_empty());
        self.validate()?;
        self.approved = true;
        Ok(())
    }

    pub fn submit(&mut self, index: usize, evidence: String) -> Result<()> {
        let step = self
            .steps
            .get(index)
            .ok_or_else(|| anyhow::anyhow!("unknown step"))?;
        ensure!(valid(&evidence) && self.approved && self.ready(step));
        ensure!(!step.accepted() && step.review != Review::Submitted);
        if step.section.is_some() || step.attempt.is_some() {
            ensure!(
                step.attempt
                    .as_ref()
                    .is_none_or(|a| a.phase == Phase::Complete)
                    && step.proof().as_ref() == Some(&evidence)
            );
        }
        self.steps[index].evidence = evidence;
        self.steps[index].review = Review::Submitted;
        Ok(())
    }

    pub fn review(&mut self, index: usize, note: String, accept: bool) -> Result<()> {
        ensure!(
            self.approved
                && valid(&note)
                && self
                    .steps
                    .get(index)
                    .is_some_and(|s| s.review == Review::Submitted)
        );
        self.steps[index].review = if accept {
            Review::Accepted(note)
        } else {
            Review::Returned(note)
        };
        Ok(())
    }
}

// Only prose and one-based, backwards references enter the plan from chat.
// In particular no IDs, URLs to fetch, approval, TODO or review state.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    title: String,
    output: String,
    criteria: String,
    after: Vec<usize>,
    #[serde(default)]
    requires: Option<String>,
    #[serde(default)]
    teaches: Option<String>,
    #[serde(default)]
    cards: Option<String>,
}

fn parse_proposal(raw: &str) -> Result<Vec<Step>> {
    parse_steps(raw, false)
}

fn parse_steps(raw: &str, book: bool) -> Result<Vec<Step>> {
    ensure!(raw.len() <= MAX_IMPORT);
    let text = raw.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(text);
    let items: Vec<Proposal> = serde_json::from_str(text)?;
    ensure!(!items.is_empty() && items.len() <= MAX_STEPS);
    let mut steps: Vec<Step> = Vec::new();
    for item in items {
        let mut after = vec![];
        for n in item.after {
            ensure!(n > 0 && n <= steps.len() && !after.contains(&steps[n - 1].id));
            after.push(steps[n - 1].id.clone());
        }
        ensure!(valid(&item.title) && valid(&item.criteria) && valid(&item.output));
        let mut step = Step::new(item.title, item.output, item.criteria, after);
        if book {
            let s = Section {
                requires: item.requires.unwrap_or_default(),
                teaches: item.teaches.unwrap_or_default(),
                cards: item.cards.unwrap_or_default(),
                ..Default::default()
            };
            ensure!([&s.requires, &s.teaches, &s.cards]
                .iter()
                .all(|v| v.len() <= 1024));
            step.section = Some(s);
        } else {
            ensure!(item.requires.is_none() && item.teaches.is_none() && item.cards.is_none());
        }
        steps.push(step);
    }
    Ok(steps)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    schema: u32,
    group: String,
    plan: Plan,
}

pub(super) struct Store {
    layout: PathBuf,
    path: PathBuf,
    pub group: String,
}

impl Store {
    pub fn new(root: &Path, address: SocketAddr, group: &str) -> Self {
        let layout = pins::path(root, address);
        let hash = Sha256::digest(format!("{address}\n{group}"));
        Self {
            path: layout.with_file_name(format!("plan-{hash:x}.json")),
            layout,
            group: group.to_owned(),
        }
    }

    pub fn exists(&self) -> bool {
        self.path.try_exists().unwrap_or(true)
    }

    pub fn read(&self) -> Result<Plan> {
        match fs::read(&self.path) {
            Ok(bytes) => {
                let saved: Saved = serde_json::from_slice(&bytes)?;
                ensure!(saved.schema == 1 && saved.group == self.group && saved.plan.revision > 0);
                saved.plan.validate()?;
                Ok(saved.plan)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Plan::default()),
            Err(e) => Err(e.into()),
        }
    }

    // Compare under the pin lock, including membership of any newly selected
    // links. An old client can edit pins without erasing a plan or its reviews.
    pub fn save(&self, mut plan: Plan) -> Result<Plan> {
        plan.validate()?;
        let _lock = pins::lock_layout(&self.layout)?;
        let layout = pins::read(&self.layout)?;
        let group = layout
            .groups
            .iter()
            .find(|g| g.id == self.group)
            .ok_or_else(|| anyhow::anyhow!("missing group"))?;
        let old = self.read()?;
        ensure!(plan.revision == old.revision, "concurrent edit");
        for material in &plan.materials {
            ensure!(plan.stale || group.cards.contains(&material.resource.clone().into()));
        }
        for step in &plan.steps {
            if let Some(link) = &step.link {
                ensure!(
                    group.cards.contains(link)
                        || old
                            .steps
                            .iter()
                            .any(|s| s.id == step.id && s.link.as_ref() == Some(link))
                );
            }
        }
        plan.revision = plan
            .revision
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("revision overflow"))?;
        crate::preferences::save(
            &self.path,
            &Saved {
                schema: 1,
                group: self.group.clone(),
                plan: plan.clone(),
            },
        )?;
        Ok(plan)
    }
}
