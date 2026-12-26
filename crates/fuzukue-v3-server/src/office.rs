//! Private desktop queue. The queue owns intent and ordering. The normal
//! dialogue transcript remains authoritative for work, results and usage.
//! Lock order is queue -> store -> running. Chat completion only signals us.
use super::{store, Server, Store, MAX_JOBS};
use anyhow::{bail, ensure, Context, Result};
use fuzukue_v3::{
    office::{Action, Board, Change, Job, Reservation, Status},
    ChatUpdate, CommandContext, Phase, Reply, Thread, Turn, DIALOGUE,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tokio::sync::Notify;

const MAX_ENTRIES: usize = 512;
const MAX_BYTES: usize = 24 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    // Keep the original payload unmodified for idempotent resubmission,
    // including the empty file before a new dialogue was allocated.
    request: Reservation,
    job: Job,
    demo: bool,
    roots: Vec<PathBuf>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Queue {
    entries: Vec<Entry>,
    // Acknowledged jobs are retired only when nothing depends on them.
    // Even after retirement, resending the same request cannot run it twice.
    retired: HashMap<String, String>,
    seen: HashMap<String, String>,
}

pub(super) struct Office {
    // A corrupt queue must neither execute nor prevent opening the editor.
    queue: Mutex<Result<Queue, String>>,
    wake: Notify,
}

impl Office {
    pub(super) fn open(home: &Path, desktop: bool) -> Self {
        let queue = if desktop {
            Queue::read(home).map_err(|e| format!("予約を読み込めません。{e:#}"))
        } else {
            Ok(Queue::default())
        };
        Self {
            queue: Mutex::new(queue),
            wake: Notify::new(),
        }
    }

    pub(super) fn wake_on_drop(&self) -> Wake<'_> {
        Wake(&self.wake)
    }
}

pub(super) struct Wake<'a>(&'a Notify);

impl Drop for Wake<'_> {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

fn brief(text: &str) -> String {
    let mut chars = text.trim().chars().filter(|c| !c.is_control());
    let mut out: String = chars.by_ref().take(160).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

pub(super) fn check_scope(
    commands: bool,
    agents: Option<&fuzukue_v3::AgentRun>,
    message: &str,
) -> Result<()> {
    // Never turn a malformed explicit restriction into an unrestricted run.
    if commands && message.trim_start().starts_with('[') {
        ensure!(
            agents.is_some_and(|run| run.workers > 0),
            "担当範囲を指定する場合は Git 作業の並列数を 1 以上にしてください"
        );
        ensure!(!fuzukue_v3::office::areas(message).is_empty(),
            "作業範囲を [src/a.rs, docs] のように相対パスで指定し、空白の後に依頼を入力してください");
    }
    Ok(())
}

pub(super) fn areas(agents: Option<&fuzukue_v3::AgentRun>, message: &str) -> Vec<String> {
    if agents.is_some_and(|a| a.workers > 0) {
        fuzukue_v3::office::areas(message)
    } else {
        Vec::new()
    }
}

fn progress(job: &mut Job, turn: &Turn) {
    job.workspaces.clone_from(&turn.workspaces);
    job.paths = areas(turn.agents.as_ref(), &turn.message);
    job.workers = turn
        .tasks
        .iter()
        .map(|task| fuzukue_v3::Worker {
            task: brief(&task.task),
            paths: task.paths.clone(),
            report: task.report.as_deref().map(brief),
            model: brief(&task.model),
            effort: brief(&task.effort),
            failed: task.failed,
            started: task.started,
        })
        .collect();
    job.needs_input = turn.needs_input && turn.phase == Phase::Done && !turn.stopped;
    job.input_tokens = turn.input_tokens;
    job.output_tokens = turn.output_tokens;
    if !turn.model.is_empty() {
        job.model = brief(&turn.model);
    }
    job.status = match turn.phase {
        _ if turn.stopped => Status::Cancelled,
        Phase::Failed | Phase::Proposed => Status::Attention,
        Phase::Done if job.needs_input || !turn.suggestions.is_empty() => Status::Attention,
        Phase::Done => Status::Done,
        _ => Status::Running,
    };
    job.detail = match turn.phase {
        Phase::Proposed => "変更案の確認待ち".into(),
        Phase::Done if !turn.suggestions.is_empty() => "提案の確認待ち".into(),
        Phase::Done | Phase::Failed => brief(&turn.reply),
        Phase::Synthesizing => "結果を統合中".into(),
        _ if !turn.tasks.is_empty() => {
            let done = turn.tasks.iter().filter(|t| t.report.is_some()).count();
            let current = turn
                .tasks
                .iter()
                .find(|t| t.started && t.report.is_none())
                .or_else(|| turn.tasks.last())
                .unwrap();
            format!("{done}/{}　{}", turn.tasks.len(), brief(&current.task))
        }
        _ => turn
            .progress
            .iter()
            .rev()
            .find_map(|step| match step {
                ChatUpdate::Message { text } => Some(brief(text)),
                _ => None,
            })
            .unwrap_or_else(|| "準備中".into()),
    };
}

#[derive(Default)]
pub(super) struct Summary {
    input: u64,
    output: u64,
    latest: Option<Job>,
}

pub(super) struct Claim {
    pub queued: bool,
    pub roots: Vec<PathBuf>,
    pub paths: Vec<String>,
}

impl Store {
    // Avoid loading or cloning all transcripts every time the board polls.
    // Store::commit invalidates just the affected summary.
    fn summary(&mut self, file: &str) -> Result<&Summary> {
        if !self.summaries.contains_key(file) {
            let mut summary = Summary::default();
            let room = self
                .cached(file)?
                .room(file, "")
                .context("対話が見つかりません")?;
            for turn in &room.turns {
                summary.input = summary.input.saturating_add(turn.input_tokens);
                summary.output = summary.output.saturating_add(turn.output_tokens);
            }
            if let Some(turn) = room.turns.last() {
                let mut job = Job {
                    id: format!("direct/{}", store::key(&(file, &turn.id))?),
                    file: file.into(),
                    turn: turn.id.clone(),
                    message: brief(&turn.message),
                    ..Job::default()
                };
                progress(&mut job, turn);
                summary.latest = Some(job);
            }
            self.summaries.insert(file.into(), summary);
        }
        Ok(&self.summaries[file])
    }

    // Keep the claim through final merge. A scoped, isolated checkout can
    // run alongside a disjoint one at the exact same workspace. Preserve
    // existing direct/direct behavior when neither request opts in.
    pub(super) fn command_conflict(
        &self,
        queued: bool,
        roots: &[PathBuf],
        paths: &[String],
    ) -> bool {
        self.command_roots.values().any(|active| {
            if !queued && !active.queued && paths.is_empty() && active.paths.is_empty() {
                return false;
            }
            roots.iter().any(|root| {
                active.roots.iter().any(|other| {
                    if root == other {
                        fuzukue_v3::office::overlap(paths, &active.paths)
                    } else {
                        root.starts_with(other) || other.starts_with(root)
                    }
                })
            })
        })
    }
}

fn validate(request: &Reservation, demo: bool) -> Result<()> {
    ensure!(
        !request.id.is_empty()
            && request.id.len() <= 128
            && !request.id.starts_with("direct/")
            && !request.id.chars().any(char::is_control)
            && !request.message.trim().is_empty()
            && request.message.len() <= 16384,
        "予約の本文または識別子を確認してください"
    );
    let commands = request.permission.commands();
    check_scope(commands, request.agents.as_ref(), &request.message)?;
    let roots = &request.workspaces;
    ensure!(
        commands != roots.is_empty()
            && roots.len() <= 8
            && roots
                .iter()
                .enumerate()
                .all(|(i, r)| !roots[..i].contains(r)),
        "コマンドの予約では作業先を明示してください。通常の対話では作業先を指定できません"
    );
    if let Some(run) = &request.agents {
        run.validate()?;
        ensure!(!demo, "デモではモデルを指定できません");
        if run.workers > 0 {
            ensure!(
                commands && roots.len() == 1,
                "並列開発には Git の作業先が 1 つ必要です"
            );
        } else if run.dedicated() {
            ensure!(!commands, "開発には Git の並列数を指定してください");
        }
    }
    Ok(())
}

fn check_thread(thread: &Thread, request: &Reservation) -> Result<()> {
    ensure!(
        !thread.archived && !thread.research,
        "アーカイブされていない通常の対話を選んでください"
    );
    if request.permission.commands() {
        ensure!(
            thread.development.as_ref() == Some(&request.workspaces),
            "予約した作業先が変わりました"
        );
    }
    Ok(())
}

impl Queue {
    fn read(home: &Path) -> Result<Self> {
        let path = home.join("office.json");
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        store::regular(&path, MAX_BYTES)?;
        let queue: Self = serde_json::from_slice(&fs::read(path)?)?;
        queue.check_graph()?;
        for entry in &queue.entries {
            validate(&entry.request, entry.demo)?;
            ensure!(
                entry.job.id == entry.request.id
                    && entry.job.managed
                    && fuzukue_v3::is_dialogue(&entry.job.file)
                    && (entry.request.file.is_empty() || entry.request.file == entry.job.file)
                    && !queue.retired.contains_key(&entry.job.id)
                    && entry.roots.len() == entry.request.workspaces.len()
                    && entry.job.status != Status::Blocked
                    && (entry.job.status != Status::Queued || entry.job.turn.is_empty()),
                "予約ファイルの形式が不正です"
            );
        }
        Ok(queue)
    }

    fn save(&self, home: &Path) -> Result<()> {
        self.stage(home)?.persist(home.join("office.json"))?;
        Ok(())
    }

    fn stage(&self, home: &Path) -> Result<tempfile::NamedTempFile> {
        let bytes = serde_json::to_vec(self)?;
        ensure!(bytes.len() <= MAX_BYTES, "予約一覧が上限に達しました");
        store::stage(&home.join("office.json"), &bytes)
    }

    fn check_graph(&self) -> Result<()> {
        ensure!(
            self.entries.len() <= MAX_ENTRIES,
            "完了した予約を確認してから追加してください"
        );
        let mut graph = HashMap::new();
        for entry in &self.entries {
            let job = &entry.job;
            ensure!(
                graph.insert(&job.id, &job.after).is_none(),
                "予約の識別子が重複しています"
            );
            ensure!(
                job.after.len() <= 32
                    && job
                        .after
                        .iter()
                        .enumerate()
                        .all(|(i, id)| !job.after[..i].contains(id)),
                "先行する予約は重複なく32件までです"
            );
        }
        ensure!(
            graph
                .values()
                .all(|after| after.iter().all(|id| graph.contains_key(id))),
            "先行する予約が見つかりません"
        );
        // Resolve roots in layers. Reject cycles before allocating any thread.
        let mut resolved = HashSet::new();
        while !graph.is_empty() {
            let count = graph.len();
            graph.retain(|id, after| {
                if after.iter().all(|dep| resolved.contains(dep)) {
                    resolved.insert(*id);
                    false
                } else {
                    true
                }
            });
            ensure!(graph.len() < count, "予約の先行関係が循環しています");
        }
        Ok(())
    }

    fn ready(&self, job: &Job) -> bool {
        job.status == Status::Queued
            && job.after.iter().all(|id| {
                self.entries
                    .iter()
                    .any(|e| &e.job.id == id && e.job.status == Status::Done)
            })
    }

    fn enqueue(&mut self, store: &mut Store, demo: bool, jobs: Vec<Reservation>) -> Result<()> {
        ensure!(
            (1..=32).contains(&jobs.len()),
            "1回に予約できるのは1〜32件です"
        );
        let mut new = vec![];
        let mut seen = HashSet::new();
        for request in jobs {
            validate(&request, demo)?;
            ensure!(
                seen.insert(request.id.clone()),
                "予約の識別子が重複しています"
            );
            if let Some(entry) = self.entries.iter().find(|e| e.request.id == request.id) {
                ensure!(
                    entry.request == request,
                    "同じ識別子で異なる予約が存在します"
                );
                continue;
            }
            if let Some(hash) = self.retired.get(&request.id) {
                ensure!(
                    store::key(&request)? == *hash,
                    "この予約の識別子は使用済みです"
                );
                continue;
            }
            let roots = request
                .workspaces
                .iter()
                .map(|alias| store.folders.development_path(alias))
                .collect::<Result<Vec<_>>>()?;
            let file = if request.file.is_empty() {
                let key = format!("{DIALOGUE}:{:032x}", rand::random::<u128>());
                ensure!(store.thread(&key).is_err(), "対話の識別子が重複しました");
                new.push(Thread {
                    key: key.clone(),
                    title: String::new(),
                    running: false,
                    archived: false,
                    research: false,
                    development: request
                        .permission
                        .commands()
                        .then(|| request.workspaces.clone()),
                    project: String::new(),
                    notebook: String::new(),
                });
                key
            } else {
                check_thread(store.thread(&request.file)?, &request)?;
                request.file.clone()
            };
            let job = Job {
                id: request.id.clone(),
                workspaces: request.workspaces.clone(),
                paths: areas(request.agents.as_ref(), &request.message),
                file,
                message: brief(&request.message),
                after: request.after.clone(),
                managed: true,
                status: if request.held {
                    Status::Held
                } else {
                    Status::Queued
                },
                model: request
                    .agents
                    .as_ref()
                    .map(|run| run.model.clone())
                    .unwrap_or_default(),
                ..Job::default()
            };
            self.entries.push(Entry {
                request,
                job,
                roots,
                demo,
            });
        }
        if self.entries.len() > MAX_ENTRIES {
            let required: HashSet<_> = self
                .entries
                .iter()
                .flat_map(|e| &e.job.after)
                .cloned()
                .collect();
            let mut remaining = Vec::new();
            for entry in self.entries.drain(..) {
                if entry.job.seen && !required.contains(&entry.job.id) {
                    self.retired
                        .insert(entry.job.id, store::key(&entry.request)?);
                } else {
                    remaining.push(entry);
                }
            }
            self.entries = remaining;
        }
        self.check_graph()?;
        // Check the complete batch and stage its bytes before publishing any
        // new dialogues. A queue is never visible before its target threads.
        let pending = self.stage(&store.home)?;
        if !new.is_empty() {
            store.publish_threads(&new)?;
        }
        pending.persist(store.home.join("office.json"))?;
        Ok(())
    }

    fn change(
        &mut self,
        id: &str,
        change: Change,
        store: &mut Store,
        server: &Server,
    ) -> Result<()> {
        if id.starts_with("direct/") {
            let job = self
                .board(store)
                .jobs
                .into_iter()
                .find(|j| j.id == id)
                .context("この対話の最新の依頼を選び直してください")?;
            match change {
                Change::Dismiss if job.status != Status::Running => {
                    self.seen.insert(job.file, job.turn);
                }
                Change::Cancel if job.status == Status::Running => server.abort_job(&job)?,
                _ => bail!("通常の依頼にはこの操作を使えません"),
            }
            return Ok(());
        }
        let i = self
            .entries
            .iter()
            .position(|e| e.job.id == id)
            .context("予約が見つかりません")?;
        let pending = |e: &Entry| matches!(e.job.status, Status::Queued | Status::Held);
        let waiting = pending(&self.entries[i]);
        let job = &mut self.entries[i].job;
        match change {
            Change::Up | Change::Down if waiting => {
                let target = if matches!(change, Change::Up) {
                    (0..i).rev().find(|&index| pending(&self.entries[index]))
                } else {
                    (i + 1..self.entries.len()).find(|&index| pending(&self.entries[index]))
                };
                if let Some(j) = target {
                    self.entries.swap(i, j);
                }
            }
            Change::After(after) if waiting => {
                job.after = after;
                self.check_graph()?;
            }
            Change::Hold if waiting => job.status = Status::Held,
            Change::Resume if waiting => job.status = Status::Queued,
            Change::Cancel if waiting => job.status = Status::Cancelled,
            Change::Cancel if job.status == Status::Running => server.abort_job(job)?,
            Change::Resolve if job.status == Status::Attention && job.needs_input => {
                let turns = &store
                    .cached(&job.file)?
                    .room(&job.file, "")
                    .context("対話が見つかりません")?
                    .turns;
                let original = turns
                    .iter()
                    .position(|t| {
                        t.id == job.turn
                            && t.needs_input
                            && t.phase == Phase::Done
                            && !t.stopped
                            && t.suggestions.is_empty()
                    })
                    .context("判断待ちの依頼が見つかりません")?;
                let response = turns[original + 1..]
                    .last()
                    .filter(|t| {
                        !t.id.starts_with("office/")
                            && t.permission.is_some()
                            && t.demo == Some(server.demo)
                            && !t.needs_input
                            && t.phase == Phase::Done
                            && !t.stopped
                            && t.suggestions.is_empty()
                    })
                    .context("同じ対話で判断を伝え、返答が完了してから解決してください")?;
                job.status = Status::Done;
                job.needs_input = false;
                job.seen = true;
                job.detail = brief(&response.reply);
            }
            Change::Retry if matches!(job.status, Status::Attention | Status::Cancelled) => {
                job.status = Status::Queued;
                job.needs_input = false;
                job.seen = false;
                job.turn.clear();
                job.detail.clear();
                job.workers.clear();
                job.input_tokens = 0;
                job.output_tokens = 0;
            }
            Change::Dismiss
                if matches!(
                    job.status,
                    Status::Done | Status::Cancelled | Status::Attention
                ) =>
            {
                job.seen = true;
            }
            _ => bail!("この状態では予約を変更できません。作業一覧を更新してください"),
        }
        Ok(())
    }

    fn refresh(&mut self, store: &mut Store) -> Result<()> {
        let mut changed = false;
        for entry in &mut self.entries {
            let job = &mut entry.job;
            if job.status != Status::Running {
                continue;
            }
            // Store::cached marks active transcripts from a previous server
            // as interrupted. A crash before the transcript appeared also
            // requires an explicit decision, even if no model was started.
            let turn = store
                .cached(&job.file)
                .ok()
                .and_then(|d| d.room(&job.file, ""))
                .and_then(|r| r.turns.iter().rev().find(|t| t.id == job.turn));
            if let Some(turn) = turn {
                progress(job, turn);
            } else {
                job.status = Status::Attention;
                job.detail =
                    "実行記録を確認できません。作業先を確認してから再試行してください。".into();
                job.turn.clear();
            }
            changed |= job.status != Status::Running;
        }
        if changed {
            self.save(&store.home)?;
        }
        Ok(())
    }

    fn board(&self, store: &mut Store) -> Board {
        let mut board = Board::default();
        for entry in &self.entries {
            let mut job = entry.job.clone();
            if let Ok(thread) = store.thread(&job.file) {
                job.title = thread.title.clone();
            }
            if job.status == Status::Queued {
                if !self.ready(&job) {
                    job.status = Status::Blocked;
                    job.detail = "先行する予約の完了待ち".into();
                } else if store.command_conflict(true, &entry.roots, &job.paths) {
                    job.detail = "作業先が空くのを待っています".into();
                }
            }
            board.jobs.push(job);
        }
        for thread in store.threads() {
            let Ok(summary) = store.summary(&thread.key) else {
                continue;
            };
            board.input_tokens = board.input_tokens.saturating_add(summary.input);
            board.output_tokens = board.output_tokens.saturating_add(summary.output);
            if let Some(latest) = &summary.latest {
                if latest.turn.starts_with("office/")
                    || latest.turn.starts_with("copy-")
                    || latest.turn.starts_with("adopt-")
                    || (thread.archived && latest.status != Status::Running)
                {
                    continue;
                }
                let mut job = latest.clone();
                job.title = thread.title;
                job.seen = self.seen.get(&thread.key) == Some(&job.turn);
                board.jobs.push(job);
            }
        }
        board
    }
}

// The dispatcher already holds the queue lock. Claim inside Ask while the
// store is locked, after all admission checks but BEFORE any model can run.
pub(super) struct Launch<'a> {
    queue: &'a mut Queue,
    index: usize,
}

impl Launch<'_> {
    pub(super) fn claim(self, store: &Store, paths: &[PathBuf], turn: &str) -> Result<()> {
        let entry = &mut self.queue.entries[self.index];
        check_thread(store.thread(&entry.job.file)?, &entry.request)?;
        ensure!(paths == entry.roots, "予約した作業先の場所が変わりました");
        entry.job.status = Status::Running;
        entry.job.turn = turn.into();
        self.queue.save(&store.home)
    }
}

impl Server {
    pub(super) fn idle(&self) -> bool {
        let guard = self.office.queue.lock().unwrap();
        self.jobs.available_permits() == MAX_JOBS
            && !guard.as_ref().is_ok_and(|queue| {
                queue
                    .entries
                    .iter()
                    .any(|e| e.job.status == Status::Running || queue.ready(&e.job))
            })
    }

    fn abort_job(&self, job: &Job) -> Result<()> {
        self.stop_turn((job.file.clone(), String::new(), job.turn.clone()), true)
    }

    pub(super) fn office(&self, key: &str, action: Action) -> Result<Reply> {
        ensure!(
            !key.is_empty() && self.desktop.as_deref() == Some(key),
            "作業一覧は起動した端末からのみ利用できます"
        );
        let mut reception = None;
        let mut board = {
            let mut guard = self.office.queue.lock().unwrap();
            let queue = guard.as_mut().map_err(|e| anyhow::anyhow!(e.clone()))?;
            let mut store = self.store.lock().unwrap();
            queue.refresh(&mut store)?;
            match action {
                Action::List => (),
                Action::Enqueue { .. } | Action::Change { .. } => {
                    let mut staged = queue.clone();
                    match action {
                        Action::Enqueue { jobs } => staged.enqueue(&mut store, self.demo, jobs)?,
                        Action::Change { id, change } => {
                            staged.change(&id, change, &mut store, self)?;
                            staged.save(&store.home)?;
                        }
                        _ => unreachable!(),
                    }
                    *queue = staged;
                    self.office.wake.notify_one();
                }
                action => reception = Some(action),
            }
            queue.board(&mut store)
        };
        if let Some(action) = reception {
            let _wake = self.office.wake_on_drop();
            self.reception(action, &mut board)?;
        }
        self.reception_usage(&mut board)?;
        Ok(Reply::Office { board })
    }

    pub(super) fn start_office(&self) {
        let server = self.clone();
        self.runtime.spawn(async move {
            loop {
                let worker = server.clone();
                if let Ok(Err(e)) = tokio::task::spawn_blocking(move || worker.dispatch()).await {
                    eprintln!("office: {e:#}");
                }
                server.office.wake.notified().await;
            }
        });
    }

    fn dispatch(&self) -> Result<()> {
        ensure!(self.desktop.is_some(), "desktop only");
        let mut guard = self.office.queue.lock().unwrap();
        let queue = guard.as_mut().map_err(|e| anyhow::anyhow!(e.clone()))?;
        queue.refresh(&mut self.store.lock().unwrap())?;
        for index in 0..queue.entries.len() {
            if self.jobs.available_permits() == 0 {
                break;
            }
            let entry = &queue.entries[index];
            if !queue.ready(&entry.job) {
                continue;
            }
            let request = entry.request.clone();
            let file = entry.job.file.clone();
            let result = if entry.demo != self.demo {
                Err(anyhow::anyhow!(
                    "デモと実行環境が切り替わりました。新しく予約してください"
                ))
            } else {
                let commands = request.permission.commands().then_some(CommandContext {
                    workspaces: request.workspaces,
                    apps: None,
                });
                self.ask(
                    request.agents,
                    request.permission,
                    commands,
                    false,
                    None,
                    None,
                    file,
                    None,
                    request.message,
                    format!("office/{:032x}", rand::random::<u128>()),
                    None,
                    vec![],
                    String::new(),
                    vec![],
                    vec![],
                    Default::default(),
                    String::new(),
                    Default::default(),
                    Some(Launch { queue, index }),
                )
            };
            if let Err(e) = result {
                let job = &mut queue.entries[index].job;
                job.status = Status::Attention;
                job.turn.clear();
                job.detail = brief(&format!("{e:#}"));
                queue.save(&self.store.lock().unwrap().home)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
