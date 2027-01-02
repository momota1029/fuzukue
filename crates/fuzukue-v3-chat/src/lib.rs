//! One chat turn. Development requires server-selected writable roots. The caller owns history, pending proposals and their approval.
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{DEFAULT_READ_WORKERS, MAX_WORKERS};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, OnceCell, Semaphore},
    task::JoinSet,
};

mod bridge;
pub use bridge::{
    destination, pdf_figure_size, pdf_preview, project_component, serve_tex_pdf, tex_sync, Bridge,
    Desktop, Project, TexExport,
};
mod agents;
mod coordination;
pub use coordination::Coordination;
mod adaptive;
pub use adaptive::continuation;
mod codex;
mod demo;
mod fast;
mod quality;
pub use agents::{prepare, route, PendingMerge};
pub use fuzukue_v3::FastMode;
mod isolated;
pub use isolated::{integrate_topic, topic_head};
mod models;
pub use models::Model;
mod providers;
pub mod router;
pub use providers::claude_path;
mod steering;
pub use steering::{Delivery, Steering};
mod workspace;
pub use workspace::{serve_workspace, InboxFile};

/// A research log appends paragraphs to a manuscript body, never to a slide deck.
pub fn supports_journal(source: &str) -> bool {
    source.lines().any(|line| line.trim() == "...") && !demo::slides(source)
}

#[derive(Serialize, Deserialize)]
pub struct References {
    pub skill: String,
    pub notes: Vec<String>,
    pub materials: BTreeMap<String, String>,
    pub kind: String,
}

const WORKERS: usize = DEFAULT_READ_WORKERS as usize;
const MAX_INPUT: usize = 384 * 1024;

/// Clones share the process budget across concurrent conversations.
#[derive(Clone)]
pub struct Config {
    metadata: adaptive::Shared,
    auto: Option<Arc<adaptive::ContextPolicy>>,
    plan: adaptive::Plan,
    speed: Option<fast::Policy>,
    coordination: Option<Coordination>,
    tools: Vec<String>,
    supervised: bool,
    handover: Option<String>,
    router: router::Session,
    live: bool,
    recovery: Option<PathBuf>,
    areas: Vec<String>,
    bulletin: String,
    topic: Option<String>,
    team_context: String,
    peers: Vec<(String, String)>,
    steering: Option<Steering>,
    permission: fuzukue_v3::PermissionMode,
    roots: Vec<(String, PathBuf)>,
    local_cli: bool,
    apps: Option<PathBuf>,
    development: Vec<(String, PathBuf)>,
    bridge: Arc<Bridge>,
    actions: Arc<std::sync::Mutex<Vec<fuzukue_v3::Suggestion>>>,
    saves: Arc<std::sync::Mutex<Vec<fuzukue_v3::Suggestion>>>,
    inbox: Arc<BTreeMap<String, InboxFile>>,
    attached: Arc<Vec<String>>,
    journal: bool,
    memory: Arc<str>,
    guide: Option<Arc<str>>,
    models: Arc<models::Models>,
    executable: Option<PathBuf>,
    cli_options: Arc<OnceCell<codex::CliOptions>>,
    slots: Arc<Semaphore>,
    extra_slots: Option<Arc<Semaphore>>,
    read_workers: u8,
    selector_limit: Duration,
}

impl Config {
    pub fn with_router(mut self, home: &std::path::Path, space: &str) -> Self {
        self.router = router::Session::open(home, space);
        self
    }

    pub fn for_chat(mut self, file: &str) -> Self {
        self.router = self.router.for_chat(file);
        self
    }

    pub fn router_settings(
        &self,
        file: &str,
        manage: bool,
        shared: bool,
        revision: &str,
        action: fuzukue_v3::router::RouterAction,
    ) -> Result<fuzukue_v3::router::RouterState> {
        self.router
            .clone()
            .for_chat(file)
            .settings(manage, shared, revision, action)
    }
    /// Server-owned private storage for patches that could not be promoted.
    pub fn with_recovery(mut self, dir: PathBuf) -> Self {
        self.recovery = Some(dir);
        self
    }

    pub fn with_bulletin(mut self, areas: Vec<String>, bulletin: String) -> Self {
        self.areas = areas;
        self.bulletin = bulletin;
        self
    }

    /// Supplied only by a validated desktop reservation. The prompt can
    /// neither select a topic branch nor nominate a different provider.
    pub fn with_team(
        mut self,
        topic: String,
        context: String,
        peers: Vec<(String, String)>,
    ) -> Self {
        self.topic = Some(topic);
        self.team_context = context;
        self.peers = peers;
        self
    }
    fn isolated(self) -> Self {
        Self {
            metadata: self.metadata,
            auto: self.auto,
            plan: self.plan,
            speed: self.speed,
            coordination: self.coordination,
            tools: self.tools,
            supervised: self.supervised,
            handover: self.handover,
            router: self.router,
            live: self.live,
            recovery: self.recovery,
            areas: self.areas,
            bulletin: self.bulletin,
            topic: self.topic,
            team_context: self.team_context,
            peers: self.peers,
            guide: self.guide,
            slots: self.slots,
            extra_slots: self.extra_slots,
            cli_options: self.cli_options,
            models: self.models,
            executable: self.executable,
            ..Self::demo()
        }
    }

    /// Budget routing never adds a provider or drops verification.
    pub fn conserve(&self, run: &mut fuzukue_v3::AgentRun) {
        if run.workers == 0 {
            return;
        }
        run.workers = 1;
        run.economy = true;
        if let Some(model) = run.candidates.iter().find(|model| {
            **model != run.reviewer
                && (!model.starts_with("openrouter:") || !self.router.restricted())
                && providers::available(model, self.executable.is_some(), &self.router)
        }) {
            run.model = model.clone();
            run.effort.clear();
            run.fast = false;
            run.candidates.clear();
        }
    }

    /// Set once on the server before cloning this config for any turn.
    pub fn with_slots(mut self, slots: usize) -> Result<Self> {
        ensure!(
            (1..=16).contains(&slots),
            "FUZUKUE_AGENT_SLOTS must be 1..16"
        );
        self.slots = Arc::new(Semaphore::new(slots));
        self.extra_slots = None;
        Ok(self)
    }

    // Share the original pool across ordinary turns. Only explicitly enlarged
    // teams can reach the extra pool. A configured server cap replaces both.
    fn worker_slots(&self, index: usize) -> &Arc<Semaphore> {
        if index >= WORKERS {
            if let Some(extra) = &self.extra_slots {
                return extra;
            }
        }
        &self.slots
    }

    pub fn supports_read_workers(&self) -> bool {
        self.executable.is_some()
    }

    pub fn with_read_workers(mut self, limit: Option<u8>) -> Result<Self> {
        if let Some(n) = limit {
            ensure!(
                self.supports_read_workers() && (2..=MAX_WORKERS).contains(&n),
                "調査の分担には Codex と 2〜{MAX_WORKERS} 人の上限が必要です"
            );
            self.read_workers = n;
        }
        Ok(self)
    }

    /// One fresh handle per visible turn, never part of a shared profile.
    pub fn with_steering(mut self, steering: Steering) -> Self {
        self.steering = Some(steering);
        self
    }

    pub fn with_access(
        mut self,
        mode: fuzukue_v3::PermissionMode,
        roots: Vec<(String, PathBuf)>,
    ) -> Self {
        self.permission = mode;
        self.roots = roots;
        self
    }
    pub fn with_local_cli(mut self, enabled: bool, apps: Option<PathBuf>) -> Self {
        self.local_cli = enabled;
        self.apps = apps;
        self
    }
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
        self,
        default: String,
        effort: String,
        rules: Vec<(String, String, String)>,
    ) -> Self {
        self.with_model_policy(
            Model::new(default, effort, false),
            rules
                .into_iter()
                .map(|(when, id, effort)| (when, Model::new(id, effort, false)))
                .collect(),
        )
    }

    pub fn with_model_policy(mut self, default: Model, rules: Vec<(String, Model)>) -> Self {
        self.models = Arc::new(models::Models { default, rules });
        self
    }

    fn with_model(self, model: Model) -> Self {
        self.with_model_policy(model, vec![])
    }

    pub fn with_development(mut self, roots: Vec<(String, PathBuf)>) -> Self {
        self.development = roots;
        self
    }
    pub fn with_bridge(mut self, bridge: Bridge) -> Self {
        self.bridge = Arc::new(bridge);
        self
    }
    pub fn with_inbox(mut self, inbox: BTreeMap<String, InboxFile>, names: Vec<String>) -> Self {
        self.inbox = Arc::new(inbox);
        self.attached = Arc::new(names);
        self
    }

    pub fn with_journal(mut self, enabled: bool) -> Self {
        self.journal = enabled;
        self
    }

    pub fn with_memory(mut self, memory: String) -> Self {
        self.memory = memory.into();
        self
    }

    // Choose built-in reference text once from the current request. Never
    // interpret history, attachments or a worker's assignment as a help command.
    fn prepare_input(&mut self, input: &Input) -> Result<Option<Output>> {
        validate(input)?;
        if self.attached.is_empty()
            && input
                .references
                .as_ref()
                .is_none_or(|r| r.materials.is_empty())
        {
            let demo = !self.live && input.references.is_none() && input.documents.is_empty();
            if let Some(reply) = fuzukue_v3::guide::answer(&input.message, demo) {
                return Ok(Some(agents::answer(reply.to_owned())));
            }
        }
        if self.live {
            self.guide = fuzukue_v3::guide::reference(&input.message).map(Arc::from);
        }
        Ok(None)
    }

    fn add_guide(&self, packet: &mut serde_json::Value) {
        if let Some(guide) = &self.guide {
            packet["fuzukue_guide"] = serde_json::json!(guide.as_ref());
        }
    }

    /// Deterministic local example. Never invokes an external program.
    pub fn demo() -> Self {
        Self {
            metadata: Default::default(),
            auto: None,
            plan: Default::default(),
            speed: None,
            coordination: None,
            tools: vec![],
            supervised: false,
            handover: None,
            router: Default::default(),
            live: false,
            recovery: None,
            areas: vec![],
            bulletin: String::new(),
            topic: None,
            team_context: String::new(),
            peers: vec![],
            steering: None,
            permission: fuzukue_v3::PermissionMode::Confirm,
            roots: vec![],
            local_cli: false,
            apps: None,
            development: vec![],
            bridge: Default::default(),
            actions: Default::default(),
            saves: Default::default(),
            inbox: Default::default(),
            attached: Default::default(),
            journal: false,
            memory: Arc::from(""),
            guide: None,
            models: Default::default(),
            executable: None,
            cli_options: Arc::default(),
            slots: Arc::new(Semaphore::new(WORKERS)),
            extra_slots: Some(Arc::new(Semaphore::new(MAX_WORKERS as usize - WORKERS))),
            read_workers: DEFAULT_READ_WORKERS,
            selector_limit: Duration::from_secs(15),
        }
    }

    /// The caller must supply the absolute path to a trusted Codex CLI.
    pub fn codex(path: PathBuf) -> Self {
        Self {
            live: true,
            executable: Some(path),
            ..Self::demo()
        }
    }

    /// Live server without Codex. Require explicit provider selection.
    pub fn external_only() -> Self {
        Self {
            live: true,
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
    Routing(fuzukue_v3::routing::Trace),
    Check(String),
    Charge(u64),
    Measured(fuzukue_v3::Measurement),
    Reassigned(usize, Model),
    Usage {
        input: u64,
        output: u64,
    },
    /// The coordinator is listening for additional user input.
    Steering(bool),
    /// Codex acknowledged this specific turn. The caller records the
    /// message before acknowledging the desktop.
    Supplement(Delivery),
    /// One model for the whole turn. Empty means the CLI default.
    Model(String),
    Tuning {
        effort: String,
        fast: bool,
    },
    /// Empty for a direct answer. All worker indices are zero-based.
    Plan(Vec<String>),
    Assign(Vec<fuzukue_v3::Worker>),
    /// Replace the visible draft only. Never add it to history.
    Draft(String),
    /// A public intermediate message, never a partial structured response.
    Progress(fuzukue_v3::ChatUpdate),
    Started(usize),
    Activity {
        detail: String,
        failed: bool,
    },
    Finished(usize, String),
    Synthesizing,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Output {
    /// Host-side changes for bound projects without a local callback.
    pub saves: Vec<fuzukue_v3::Suggestion>,
    pub suggestions: Vec<fuzukue_v3::Suggestion>,
    /// A plain-text notebook entry. Never interpreted as code.
    pub note: String,
    pub reply: String,
    /// Proposed full replacements for input documents. No filesystem writes.
    pub edits: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    #[serde(default)]
    note: String,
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
    #[serde(default)]
    note: String,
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
pub async fn run(mut config: Config, input: Input, tx: mpsc::Sender<Event>) -> Result<Output> {
    config.models.validate()?;
    if let Some(answer) = config.prepare_input(&input)? {
        return Ok(answer);
    }
    run_prepared(config, input, tx).await
}

async fn run_prepared(config: Config, input: Input, tx: mpsc::Sender<Event>) -> Result<Output> {
    let actions = Arc::new(std::sync::Mutex::new(Vec::new()));
    let saves = Arc::new(std::sync::Mutex::new(Vec::new()));
    let config = Config {
        saves: saves.clone(),
        actions: actions.clone(),
        ..config
    };
    let mut output = execute(config, Arc::new(input), tx).await?;
    output.saves = std::mem::take(&mut *saves.lock().unwrap());
    output.suggestions = std::mem::take(&mut *actions.lock().unwrap());
    Ok(output)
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
        let limit = if path == "manuscript.yu" {
            fuzukue_v3::MANUSCRIPT_BYTES
        } else {
            1024 * 1024
        };
        ensure!(text.len() <= limit, "Document is too large");
        size = size.saturating_add(path.len());
    }
    ensure!(size <= MAX_INPUT, "Chat input exceeds 384 KiB");
    Ok(())
}

fn supplement_query(input: &Input) -> Result<Option<&str>> {
    if input
        .references
        .as_ref()
        .is_none_or(|r| r.kind != "reading")
    {
        return Ok(None);
    }
    // Only an explicit unquoted command, never a prior turn, a skill or a file.
    let Some(query) = input
        .message
        .lines()
        .next()
        .and_then(|s| s.strip_prefix("/supplement "))
    else {
        return Ok(None);
    };
    let query = query.trim();
    ensure!(
        !query.is_empty()
            && query.len() <= 512
            && !query.chars().any(char::is_control)
            && !query.contains("://"),
        "Specify a public title or DOI after /supplement"
    );
    Ok(Some(query))
}

async fn execute(
    mut config: Config,
    mut input: Arc<Input>,
    tx: mpsc::Sender<Event>,
) -> Result<Output> {
    let planning = config.permission == fuzukue_v3::PermissionMode::Plan;
    let short = config.speed.is_some() && (config.plan.quick || config.light_input(&input));
    config = config.short_call(short);
    if config.development.is_empty() && !planning {
        if input.references.is_none() {
            if let Some(output) = bridge::command::direct(&config, &input.message, &tx).await? {
                return Ok(output);
            }
        }
        if let Some(output) = codex::harness::quick(&input, config.permission.automatic()) {
            return Ok(output);
        }
    }
    config.journal &= input
        .references
        .as_ref()
        .is_some_and(|r| r.kind == "research")
        && input
            .documents
            .get("manuscript.yu")
            .is_none_or(|text| supports_journal(text));
    config.journal &= !planning;
    if let Some(path) = config
        .executable
        .as_deref()
        .filter(|_| config.models.configured())
    {
        let model = models::select(&config, path, &input, &tx).await;
        let _ = tx.send(Event::Model(model.id.clone())).await;
        if !model.effort.is_empty() || model.fast {
            let _ = tx
                .send(Event::Tuning {
                    effort: model.effort.clone(),
                    fast: config.fast(model.fast),
                })
                .await;
        }
        config = config.with_model(model);
    }
    if !config.development.is_empty() {
        let path = config
            .executable
            .as_ref()
            .context("Use Codex for development")?;
        let names = config
            .development
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let _ = tx
            .send(Event::Plan(vec![format!(
                "{} · {}",
                std::env::consts::OS,
                names
            )]))
            .await;
        let _ = tx.send(Event::Started(0)).await;
        let reply = codex::develop(&config, path, &input, &tx, false).await?;
        let _ = tx.send(Event::Finished(0, String::new())).await;
        return Ok(Output {
            reply,
            edits: Default::default(),
            note: String::new(),
            saves: vec![],
            suggestions: vec![],
        });
    }
    // Only the dedicated public-query pass has web search. It has no
    // workspace, chat history, task reports, profile memory or app prompt.
    if let Some(query) = supplement_query(&input)? {
        let executable = config
            .executable
            .as_ref()
            .context("Supplement search needs Codex")?;
        let public = Input {
            message: query.to_owned(),
            documents: BTreeMap::new(),
            references: None,
            history: vec![],
        };
        let finding: Report =
            codex::invoke(&config, executable, &public, codex::Stage::Supplement, None).await?;
        ensure!(
            !finding.report.trim().is_empty() && finding.report.len() <= 16384,
            "Missing or oversized search result"
        );
        let turn = Arc::get_mut(&mut input).context("shared input")?;
        let references = turn.references.as_mut().context("reading")?;
        references
            .materials
            .insert("web/supplements".into(), finding.report);
    }
    if config.permission.automatic() && !planning && !config.journal {
        quality::investigate(&mut config, &input, &tx).await?;
    }
    if let Some(path) = config
        .executable
        .as_ref()
        .filter(|_| config.permission.automatic() || planning)
    {
        // Only this coordinator holds the original execution grant.
        let result = codex::invoke(&config, path, &input, codex::Stage::Act, Some(&tx)).await?;
        let result = if planning {
            result
        } else {
            quality::audit(&config, &input, path, result, &tx).await?
        };
        return complete(&config, &input, result);
    }
    if planning {
        return Ok(Output {
            reply: "プランのみ。対象と変更箇所を確認し、編集後に保存結果を照合します。デモではファイルを変更しません。".into(),
            saves: vec![], suggestions: vec![], edits: Default::default(), note: String::new(),
        });
    }
    let plan = match config.executable.as_ref() {
        Some(path) => {
            let stage = codex::Stage::Plan {
                maximum: config.read_workers,
            };
            codex::invoke(&config, path, &input, stage, Some(&tx)).await?
        }
        None => demo::plan(&input, config.journal),
    };
    ensure!(
        plan.tasks.len() <= usize::from(config.read_workers)
            && plan
                .tasks
                .iter()
                .all(|task| !task.trim().is_empty() && task.len() <= 1024),
        "Invalid worker plan"
    );
    let _ = tx.send(Event::Plan(plan.tasks.clone())).await;
    if plan.tasks.is_empty() {
        ensure!(!plan.reply.trim().is_empty(), "Empty chat reply");
        ensure!(plan.note.len() <= 16384, "Research entry too long");
        return Ok(Output {
            saves: vec![],
            suggestions: vec![],
            note: if config.journal {
                plan.note
            } else {
                String::new()
            },
            reply: plan.reply,
            edits: BTreeMap::new(),
        });
    }

    if let Some(handle) = &config.steering {
        handle.extend(&mut Arc::get_mut(&mut input).context("shared input")?.message);
    }
    let mut workers = JoinSet::new();
    for (index, task) in plan.tasks.iter().cloned().enumerate() {
        let mut config = config
            .clone()
            .short_call(short && plan.tasks.len() == 1 && fast::short(&task));
        if config.plan.team {
            if let Some(worker) = config.plan.worker.clone() {
                config = config.with_model(worker);
                config.plan.ultra = false;
            }
        }
        let input = Arc::clone(&input);
        let tx = tx.clone();
        if config.executable.is_none() {
            let _ = tx.send(Event::Started(index)).await;
        }
        workers.spawn(async move {
            let report: Report = match config.executable.as_ref() {
                Some(path) => {
                    codex::invoke(
                        &config,
                        path,
                        &input,
                        codex::Stage::Worker { index, task: &task },
                        Some(&tx),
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
    let quick = config.plan.quick;
    let config = config.short_call(quick);
    if config.speed.is_some() && config.models.default.fast {
        let _ = tx
            .send(Event::Tuning {
                effort: config.models.default.effort.clone(),
                fast: config.fast(true),
            })
            .await;
    }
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
                Some(&tx),
            )
            .await?
        }
        None => demo::synthesize(&input, &reports, config.permission.automatic()),
    };
    let result = if let Some(path) = config.executable.as_deref() {
        quality::audit(&config, &input, path, result, &tx).await?
    } else {
        result
    };
    complete(&config, &input, result)
}

fn complete(config: &Config, input: &Input, result: Synthesis) -> Result<Output> {
    ensure!(!result.reply.trim().is_empty(), "Empty chat reply");
    if config.permission == fuzukue_v3::PermissionMode::Plan {
        return Ok(Output {
            reply: result.reply,
            saves: vec![],
            suggestions: vec![],
            edits: Default::default(),
            note: String::new(),
        });
    }
    ensure!(result.note.len() <= 16384, "Research entry too long");
    let journal = config.journal && result.edits.is_empty();
    let mut edits = BTreeMap::new();
    for edit in result.edits {
        ensure!(
            input.documents.contains_key(&edit.path),
            "Unknown document in proposal"
        );
        if let Some(key) = fuzukue_v3::skills::Skill::by_path(&edit.path) {
            key.validate(&edit.text)?;
        }
        ensure!(
            edits.insert(edit.path, edit.text).is_none(),
            "Duplicate document in proposal"
        );
    }
    edits.retain(|name, text| input.documents[name] != *text);
    Ok(Output {
        saves: vec![],
        suggestions: vec![],
        note: if journal { result.note } else { String::new() },
        reply: result.reply,
        edits,
    })
}

#[cfg(test)]
mod tests;
