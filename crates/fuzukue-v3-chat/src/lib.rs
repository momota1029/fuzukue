//! One read-only chat turn. The caller owns history, pending proposals and their approval.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, Semaphore},
    task::JoinSet,
    time::timeout,
};

mod codex;
mod demo;
mod models;
mod workspace;
pub use workspace::serve_workspace;
#[derive(Serialize, Deserialize)]
pub struct References {
    pub skill: String,
    pub notes: Vec<String>,
    pub materials: BTreeMap<String, String>,
    pub kind: String,
}

const WORKERS: usize = 4;
const TURN_LIMIT: Duration = Duration::from_secs(180);
const MAX_INPUT: usize = 384 * 1024;

/// Clones share the process budget across concurrent conversations.
#[derive(Clone)]
pub struct Config {
    memory: Arc<str>,
    models: Arc<models::Models>,
    executable: Option<PathBuf>,
    slots: Arc<Semaphore>,
    process_limit: Duration,
}

impl Config {
    /// Rules are ordered pairs of (condition, model ID). An empty default
    /// preserves the local CLI's choice. Clones keep the same process budget.
    pub fn with_models(self, default: String, rules: Vec<(String, String)>) -> Self {
        self.with_preferences(
            default,
            String::new(),
            rules
                .into_iter()
                .map(|(when, name)| (when, name, String::new()))
                .collect(),
        )
    }

    pub fn with_preferences(
        mut self,
        default: String,
        effort: String,
        rules: Vec<(String, String, String)>,
    ) -> Self {
        self.models = Arc::new(models::Models {
            default,
            effort,
            rules,
        });
        self
    }

    pub fn with_memory(mut self, memory: String) -> Self {
        self.memory = memory.into();
        self
    }
    /// Deterministic local example. Never invokes an external program.
    pub fn demo() -> Self {
        Self {
            memory: Arc::from(""),
            models: Default::default(),
            executable: None,
            slots: Arc::new(Semaphore::new(WORKERS)),
            process_limit: Duration::from_secs(75),
        }
    }

    /// The caller must supply the absolute path to a trusted Codex CLI.
    pub fn codex(path: PathBuf) -> Self {
        Self {
            executable: Some(path),
            ..Self::demo()
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub references: Option<References>,
    pub message: String,
    /// Oldest first, each pair is a user message and the corresponding reply.
    pub history: Vec<(String, String)>,
    /// Workspace-relative names and their snapshots, selected by the caller.
    pub documents: BTreeMap<String, String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// One model for the whole turn. Empty means the CLI default.
    Model(String),
    Effort(String),
    /// Empty for a direct answer. All worker indices are zero-based.
    Plan(Vec<String>),
    Started(usize),
    Finished(usize, String),
    Synthesizing,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Output {
    pub reply: String,
    /// Proposed full replacements for input documents. No filesystem writes.
    pub edits: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    reply: String,
    tasks: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    report: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Synthesis {
    reply: String,
    edits: Vec<Edit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    path: String,
    text: String,
}

/// Drain the channel concurrently or drop its receiver. Closing the progress
/// stream does not cancel the turn. Dropping the future cancels all workers.
pub async fn run(config: Config, input: Input, tx: mpsc::Sender<Event>) -> Result<Output> {
    validate(&input)?;
    config.models.validate()?;
    timeout(TURN_LIMIT, execute(config, Arc::new(input), tx))
        .await
        .context("Chat turn exceeded its time limit")?
}

fn validate(input: &Input) -> Result<()> {
    ensure!(!input.message.trim().is_empty(), "A message is required");
    ensure!(
        input.history.len() <= 128 && input.documents.len() <= 16,
        "Too many messages or documents"
    );
    let mut size = input.message.len();
    for (question, answer) in &input.history {
        size = size
            .saturating_add(question.len())
            .saturating_add(answer.len());
    }
    for (path, text) in &input.documents {
        ensure!(
            path.len() <= 1024
                && !path.contains(['\\', ':'])
                && !path.chars().any(char::is_control)
                && path.split('/').all(|part| !matches!(part, "" | "." | "..")),
            "Expected a relative document name"
        );
        ensure!(text.len() <= 1024 * 1024, "Document exceeds 1 MiB");
        size = size.saturating_add(path.len());
    }
    ensure!(size <= MAX_INPUT, "Chat input exceeds 384 KiB");
    Ok(())
}

async fn execute(mut config: Config, input: Arc<Input>, tx: mpsc::Sender<Event>) -> Result<Output> {
    if let Some(path) = config
        .executable
        .as_deref()
        .filter(|_| config.models.configured())
    {
        let (name, effort) = models::select(&config, path, &input).await;
        let _ = tx.send(Event::Model(name.clone())).await;
        if !effort.is_empty() {
            let _ = tx.send(Event::Effort(effort.clone())).await;
        }
        config = config.with_preferences(name, effort, vec![]);
    }
    let plan = match config.executable.as_ref() {
        Some(path) => codex::invoke(&config, path, &input, codex::Stage::Plan).await?,
        None => demo::plan(&input),
    };
    ensure!(
        plan.tasks.len() <= WORKERS
            && plan
                .tasks
                .iter()
                .all(|task| !task.trim().is_empty() && task.len() <= 1024),
        "Invalid worker plan"
    );
    let _ = tx.send(Event::Plan(plan.tasks.clone())).await;
    if plan.tasks.is_empty() {
        ensure!(!plan.reply.trim().is_empty(), "Empty chat reply");
        return Ok(Output {
            reply: plan.reply,
            edits: BTreeMap::new(),
        });
    }

    let mut workers = JoinSet::new();
    for (index, task) in plan.tasks.iter().cloned().enumerate() {
        let config = config.clone();
        let input = Arc::clone(&input);
        let _ = tx.send(Event::Started(index)).await;
        workers.spawn(async move {
            let report: Report = match config.executable.as_ref() {
                Some(path) => {
                    codex::invoke(
                        &config,
                        path,
                        &input,
                        codex::Stage::Worker { index, task: &task },
                    )
                    .await?
                }
                None => demo::worker(&input, index),
            };
            ensure!(
                !report.report.trim().is_empty() && report.report.len() <= 8192,
                "Invalid worker report"
            );
            Ok::<_, anyhow::Error>((index, report.report))
        });
    }

    let mut reports = vec![String::new(); plan.tasks.len()];
    while let Some(result) = workers.join_next().await {
        let (index, report) = match result.context("Chat worker interrupted").and_then(|r| r) {
            Ok(report) => report,
            Err(error) => {
                workers.shutdown().await;
                return Err(error);
            }
        };
        reports[index] = report.clone();
        let _ = tx.send(Event::Finished(index, report)).await;
    }

    let _ = tx.send(Event::Synthesizing).await;
    let result: Synthesis = match config.executable.as_ref() {
        Some(path) => {
            codex::invoke(
                &config,
                path,
                &input,
                codex::Stage::Synthesize {
                    tasks: &plan.tasks,
                    reports: &reports,
                },
            )
            .await?
        }
        None => demo::synthesize(&input, &reports),
    };
    ensure!(!result.reply.trim().is_empty(), "Empty chat reply");
    let mut edits = BTreeMap::new();
    for edit in result.edits {
        ensure!(
            input.documents.contains_key(&edit.path),
            "Unknown document in proposal"
        );
        ensure!(
            edits.insert(edit.path, edit.text).is_none(),
            "Duplicate document in proposal"
        );
    }
    edits.retain(|name, text| input.documents[name] != *text);
    Ok(Output {
        reply: result.reply,
        edits,
    })
}

#[cfg(test)]
mod tests;
