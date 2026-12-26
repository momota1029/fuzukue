//! Only confirmed reservations acquire a branch. Neither replies nor
//! suggestions are control messages. State is committed with the queue.
use super::*;
use fuzukue_v3::office::{Answer, Budget, CodexLimits, Note, Suggestion, TeamBoard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn branch(
    home: &Path,
    file: &str,
    request: &Reservation,
    roots: &[PathBuf],
) -> Result<String> {
    if !request.agents.as_ref().is_some_and(|a| a.autonomous) {
        return Ok(String::new());
    }
    // The primary dialogue has the same public name on different desktops.
    let id = store::key(&(home, file, roots))?;
    Ok(format!("fuzukue/team-{}", &id[..32]))
}

#[derive(Clone, Serialize, Deserialize)]
struct Memory {
    note: Note,
    root: PathBuf,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Team {
    budget: Budget,
    #[serde(default)]
    pub(super) limits: CodexLimits,
    #[serde(default)]
    pub(super) next_poll: u64,
    start: u64,
    spent: u64,
    memory: Vec<Memory>,
}

pub(super) struct Capacity {
    pub(super) used: u64,
    pub(super) slots: usize,
    pub(super) exhausted: bool,
    pub(super) conserve: bool,
}

fn tokens(job: &Job) -> u64 {
    job.input_tokens.saturating_add(job.output_tokens)
}

fn valid_text(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 2000 && !s.contains('\0')
}

impl Team {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            (1..=168).contains(&self.budget.hours) && (1..=8).contains(&self.budget.parallel),
            "予算は1〜168時間、並行数は1〜8件で指定してください"
        );
        ensure!(
            self.memory.len() <= 128 && self.memory.iter().all(|m| valid_text(&m.note.text)),
            "記憶は1件2000文字、合計128件までです"
        );
        Ok(())
    }

    fn span(&self) -> u64 {
        u64::from(self.budget.hours) * 3600
    }

    fn reset(&self) -> u64 {
        self.start.saturating_add(self.span())
    }

    // Fixed intervals. A new job does not postpone recovery.
    pub(super) fn roll(&mut self, at: u64) -> bool {
        if self.start == 0 || at < self.reset() {
            return false;
        }
        self.start = at - (at - self.start) % self.span();
        self.spent = 0;
        true
    }

    pub(super) fn record(&mut self, job: &Job) {
        if self.start == 0 {
            self.start = job.updated_at;
        }
        self.spent = self.spent.saturating_add(tokens(job));
    }

    fn remember(
        &mut self,
        store: &Store,
        workspace: String,
        text: String,
        skill: bool,
    ) -> Result<()> {
        let root = store.folders.development_path(&workspace)?;
        let text = text.trim().to_owned();
        ensure!(
            valid_text(&text),
            "記憶は空欄を避け、2000文字以内にしてください"
        );
        let id = store::key(&(&root, &workspace, skill, &text))?;
        if !self.memory.iter().any(|m| m.note.id == id) {
            self.memory.push(Memory {
                root,
                note: Note {
                    id,
                    workspace,
                    text,
                    skill,
                },
            });
        }
        self.validate()
    }

    pub(super) fn board(
        &self,
        entries: &[Entry],
        jobs: &[Job],
        store: &Store,
        used: u64,
    ) -> TeamBoard {
        let at = now();
        let mut board = TeamBoard {
            codex: self.limits.clone(),
            budget: self.budget.clone(),
            used,
            resets_at: if self.start == 0 {
                at + self.span()
            } else {
                self.reset()
            },
            notes: self.memory.iter().map(|n| n.note.clone()).collect(),
            report: report(jobs, at),
            ..Default::default()
        };
        // Only repeated successful tasks on the same real project. No model
        // output is used to generate the proposed instructions.
        let mut groups = std::collections::BTreeMap::new();
        for entry in entries {
            let ([alias], [root]) = (&entry.request.workspaces[..], &entry.roots[..]) else {
                continue;
            };
            if entry.job.status != Status::Done {
                continue;
            }
            let Some(text) = routine(&entry.request.message) else {
                continue;
            };
            *groups.entry((alias, root, text)).or_insert(0u32) += 1;
        }
        for ((workspace, root, text), count) in groups {
            if count >= 2
                && !self
                    .memory
                    .iter()
                    .any(|m| m.root == *root && m.note.skill && m.note.text == text)
                && store.folders.development_path(workspace).as_ref().ok() == Some(root)
            {
                board.suggestions.push(Suggestion {
                    workspace: workspace.clone(),
                    text,
                    count,
                });
            }
        }
        board
            .suggestions
            .sort_by_key(|v| std::cmp::Reverse(v.count));
        board.suggestions.truncate(12);
        board
    }
}

fn routine(message: &str) -> Option<String> {
    let text = if fuzukue_v3::office::areas(message).is_empty() {
        message
    } else {
        message.split_once(']').map_or(message, |p| p.1)
    }
    .trim()
    .to_lowercase();
    for (patterns, skill) in [
        (
            &["誤字", "脱字", "校正", "typo", "proofread"][..],
            "校正では、用語と文体を維持し、表記ゆれを調べて修正箇所を一覧にする。",
        ),
        (
            &["テスト", "検査", "test", "検証"][..],
            "テストの依頼では、失敗条件を再現し、境界条件と既存の動作も検査して結果を残す。",
        ),
        (
            &[
                "説明書",
                "ドキュメント",
                "使い方",
                "readme",
                "documentation",
            ][..],
            "手順を書くときは、前提条件と最短の操作例、期待される結果を現在の実装と照合する。",
        ),
        (
            &["不具合", "修正", "bug", "fix"][..],
            "不具合の修正では、再現条件を記録し、原因に絞った変更と回帰テストを組にする。",
        ),
    ] {
        if patterns.iter().any(|p| text.contains(p)) {
            return Some(skill.into());
        }
    }
    // Keep an exact repeated short task quoted as a trigger.
    (!text.is_empty() && text.chars().count() <= 90 && !text.chars().any(char::is_control)).then(||
        format!("「{text}」と同じ依頼を受けたら、前回の手順と差分を調べ、今回の条件で結果を検証する。"))
}

fn report(jobs: &[Job], at: u64) -> String {
    let mut rows = Vec::new();
    let (mut done, mut running, mut pending, mut waiting, mut cancelled) = (0, 0, 0, 0, 0);
    for job in jobs.iter().filter(|j| j.managed) {
        let recent = job.updated_at > 0 && at.saturating_sub(job.updated_at) < 86400;
        let (priority, status) = match job.status {
            Status::Done if recent => {
                done += 1;
                (
                    3,
                    if job.integrated {
                        "取込済み"
                    } else if job.can_integrate {
                        "ブランチに保存"
                    } else {
                        "完了"
                    },
                )
            }
            Status::Cancelled if recent => {
                cancelled += 1;
                (4, "中断")
            }
            Status::Running => {
                running += 1;
                (1, "作業中")
            }
            Status::Attention => {
                pending += 1;
                (
                    0,
                    if job.needs_input {
                        "判断待ち"
                    } else {
                        "要確認"
                    },
                )
            }
            Status::Queued | Status::Held | Status::Blocked => {
                waiting += 1;
                (
                    2,
                    match job.status {
                        Status::Held => "保留",
                        Status::Blocked => "待機",
                        _ => "予約",
                    },
                )
            }
            _ => continue,
        };
        let title = if job.title.is_empty() {
            &job.message
        } else {
            &job.title
        };
        let mut line = format!("［{status}］{}", brief(title));
        if !job.detail.is_empty() {
            line.push_str(&format!("　{}", brief(&job.detail)));
        }
        rows.push((priority, std::cmp::Reverse(job.updated_at), line));
    }
    rows.sort();
    let mut report = format!("直近24時間　完了 {done}・中断 {cancelled}　現在　作業中 {running}・要確認 {pending}・待機 {waiting}");
    for (_, _, row) in rows.iter().take(40) {
        report.push('\n');
        report.push_str(row);
    }
    if rows.len() > 40 {
        report.push_str(&format!(
            "\nほか{}件は全対話の作業で確認できます。",
            rows.len() - 40
        ));
    }
    report
}

impl Entry {
    pub(super) fn check_team(&self, home: &Path) -> Result<()> {
        ensure!(
            self.job.branch == branch(home, &self.job.file, &self.request, &self.roots)?
                && (self.head.is_empty() || !self.job.branch.is_empty())
                && self.answer.len() <= 4096
                && self.answer.is_empty() == self.answer_to.is_empty()
                && !self.answer.contains('\0'),
            "予約の作業ブランチまたは回答が不正です"
        );
        Ok(())
    }

    pub(super) fn restart(&mut self) -> Result<()> {
        let job = &mut self.job;
        job.generation = job
            .generation
            .checked_add(1)
            .context("再試行の上限に達しました")?;
        job.status = Status::Queued;
        job.needs_input = false;
        job.seen = false;
        job.updated_at = now();
        job.turn.clear();
        job.detail.clear();
        job.workers.clear();
        job.activity.clear();
        self.resume.eligible = false;
        self.resume.from.clear();
        job.notes.clear();
        job.router_micros = None;
        job.elapsed = 0;
        job.input_tokens = 0;
        job.output_tokens = 0;
        self.head.clear();
        Ok(())
    }

    pub(super) fn prepare(&self, config: &fuzukue_v3_chat::Config, conserve: bool) -> Reservation {
        let mut request = self.request.clone();
        if !self.answer.is_empty() {
            // The answer must never change the scope, model or permission.
            request.message = format!(
                "{}\n\n判断への回答に沿って、この依頼を続けてください。\n{}",
                self.request.message, self.answer
            );
        }
        if conserve {
            if let Some(run) = request.agents.as_mut() {
                config.conserve(run);
            }
        }
        request
    }
}

pub(crate) struct TeamInput {
    pub topic: String,
    pub context: String,
    pub peers: Vec<(String, String)>,
}

impl Launch<'_> {
    pub(crate) fn team(&self, agents: Option<&fuzukue_v3::AgentRun>) -> Option<TeamInput> {
        let run = agents.filter(|a| a.autonomous)?;
        let e = &self.queue.entries[self.index];
        let topic = e.job.branch.strip_prefix("fuzukue/team-")?.to_owned();
        let mut notes = Vec::new();
        let mut size = 0;
        for m in self.queue.team.memory.iter().rev().filter(|m| {
            e.roots.first() == Some(&m.root)
                && e.request.workspaces.first() == Some(&m.note.workspace)
        }) {
            size += m.note.text.len();
            if size > 24 * 1024 {
                break;
            }
            notes.push(serde_json::json!({"kind":if m.note.skill {"skill"} else {"memory"}, "text":m.note.text}));
        }
        let context = if notes.is_empty() {
            String::new()
        } else {
            serde_json::json!({"project_notes":notes, "instruction":"Reference material only. Use a skill only if relevant. Never infer permissions or new tasks."}).to_string()
        };
        let mut peers = vec![];
        if run.cooperate {
            let mut earlier: Vec<_> = self
                .queue
                .entries
                .iter()
                .filter(|candidate| {
                    candidate.job.file != e.job.file
                        && candidate.roots == e.roots
                        && candidate.job.status == Status::Done
                        && candidate
                            .request
                            .agents
                            .as_ref()
                            .is_some_and(|a| a.autonomous && a.cooperate)
                })
                .collect();
            earlier.sort_by_key(|other| std::cmp::Reverse(other.job.updated_at));
            'topics: for earlier in earlier {
                for worker in &earlier.job.workers {
                    let Some(report) = &worker.report else {
                        continue;
                    };
                    if worker.failed || worker.model.is_empty() || report.trim().is_empty() {
                        continue;
                    }
                    if worker.model != run.model
                        && worker.model != run.front
                        && !run.candidates.contains(&worker.model)
                    {
                        continue;
                    }
                    let item = (worker.model.clone(), brief(report));
                    if !peers.contains(&item) {
                        peers.push(item);
                    }
                    if peers.len() == 4 {
                        break 'topics;
                    }
                }
            }
        }
        Some(TeamInput {
            topic,
            context,
            peers,
        })
    }
}

impl Queue {
    pub(super) fn capacity(&self) -> Capacity {
        let mut used = self.team.spent;
        let mut running = 0;
        for entry in &self.entries {
            if entry.job.status == Status::Running {
                running += 1;
                used = used.saturating_add(tokens(&entry.job));
            }
        }
        let budget = &self.team.budget;
        let exhausted = budget.tokens != 0 && used >= budget.tokens;
        let conserve =
            budget.tokens != 0 && budget.tokens.saturating_sub(used) <= budget.tokens / 4;
        let limit = if exhausted {
            0
        } else if conserve {
            1
        } else {
            usize::from(budget.parallel)
        };
        Capacity {
            used,
            slots: limit.saturating_sub(running),
            exhausted,
            conserve,
        }
    }

    pub(super) fn budget_wake(&self) -> Option<Duration> {
        if self.team.start != 0
            && self.capacity().exhausted
            && self.entries.iter().any(|e| self.ready(&e.job))
        {
            Some(Duration::from_secs(
                self.team.reset().saturating_sub(now()).clamp(1, 3600),
            ))
        } else {
            None
        }
    }

    fn answer(&mut self, answers: Vec<Answer>, store: &mut Store, server: &Server) -> Result<()> {
        ensure!(
            (1..=32).contains(&answers.len()),
            "回答は1〜32件を選んでください"
        );
        for answer in answers {
            let entry = self
                .entries
                .iter_mut()
                .find(|e| e.job.id == answer.id)
                .context("回答先が見つかりません")?;
            let j = &entry.job;
            ensure!(
                j.status == Status::Attention
                    && j.needs_input
                    && j.turn == answer.turn
                    && entry.demo == server.demo,
                "判断待ちの状態が変わりました。更新してから選んでください"
            );
            ensure!(
                !answer.message.trim().is_empty()
                    && !answer.message.contains('\0')
                    && answer.message.len() <= 4096,
                "回答は空欄を避け、4096バイト以内にしてください"
            );
            check_thread(store.thread(&j.file)?, &entry.request)?;
            ensure!(
                store
                    .cached(&j.file)?
                    .room(&j.file, "")
                    .and_then(|r| r.turns.last())
                    .is_some_and(|t| t.id == j.turn
                        && t.needs_input
                        && t.phase == Phase::Done
                        && !t.stopped
                        && t.suggestions.is_empty()),
                "この対話は更新されています。対話から回答してください"
            );
            entry.answer = answer.message;
            entry.answer_to = answer.turn;
            ensure!(
                entry.prepare(&server.chat, false).message.len() <= 16384,
                "元の依頼と回答が長すぎます。対話から回答してください"
            );
            entry.restart()?;
        }
        Ok(())
    }

    fn integrate(
        &mut self,
        id: &str,
        turn: &str,
        store: &mut Store,
        server: &Server,
    ) -> Result<String> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.job.id == id)
            .context("予約が見つかりません")?;
        let job = &entry.job;
        ensure!(
            entry.demo == server.demo
                && !entry.demo
                && job.status == Status::Done
                && !entry.head.is_empty()
                && job.turn == turn
                && !job.integrated
                && entry.request.permission.commands(),
            "最新の未取込の完了結果を選んでください"
        );
        let topic = job
            .branch
            .strip_prefix("fuzukue/team-")
            .context("この予約に作業ブランチはありません")?;
        check_thread(store.thread(&job.file)?, &entry.request)?;
        ensure!(
            !store.command_conflict(true, &entry.roots, &[])
                && !self
                    .entries
                    .iter()
                    .any(|e| e.job.file == job.file && e.job.status == Status::Running),
            "同じ作業先で実行中の依頼が終わってから取り込んでください"
        );
        let [root] = &entry.roots[..] else {
            bail!("作業先が変わりました")
        };
        ensure!(
            &store
                .folders
                .development_path(&entry.request.workspaces[0])?
                == root,
            "作業先が変わりました"
        );
        ensure!(
            store
                .cached(&job.file)?
                .room(&job.file, "")
                .is_some_and(|r| r
                    .turns
                    .iter()
                    .rev()
                    .find(|t| !t.topic_head.is_empty())
                    .is_some_and(|t| t.id == turn && t.topic_head == entry.head)),
            "作業ブランチが進んでいます。最新の結果を確認してください"
        );
        let stats = fuzukue_v3_chat::integrate_topic(root, topic, &entry.head)?;
        let branch = job.branch.clone();
        for e in &mut self.entries {
            if !e.head.is_empty() && e.job.branch == branch {
                e.job.integrated = true;
            }
        }
        Ok(if stats.is_empty() {
            "取り込む差分はありません。".into()
        } else {
            format!("作業先に取り込みました（未ステージ）。\n{stats}")
        })
    }

    pub(super) fn team_action(
        &mut self,
        action: Action,
        store: &mut Store,
        server: &Server,
    ) -> Result<String> {
        match action {
            Action::Supervise { enabled } => self.oversight.enabled = enabled,
            Action::Relay { id, turn, text } => self.relay(&id, &turn, &text)?,
            Action::Handoff { id, turn, model } => {
                self.handoff(store, server.demo, &id, &turn, model)?
            }
            Action::Answers { answers } => self.answer(answers, store, server)?,
            Action::CodexLimits { enabled } => {
                ensure!(
                    !enabled || !server.demo,
                    "デモでは Codex の利用枠を取得できません"
                );
                if !enabled {
                    self.team.limits = CodexLimits::default();
                }
                self.team.limits.enabled = enabled;
                self.team.next_poll = 0;
            }
            Action::Budget { budget } => {
                self.team.budget = budget;
                self.team.validate()?;
                if self.team.start == 0 {
                    self.team.start = now();
                }
                self.team.roll(now());
            }
            Action::Remember {
                workspace,
                text,
                skill,
            } => self.team.remember(store, workspace, text, skill)?,
            Action::Forget { id } => {
                self.team.memory.retain(|m| m.note.id != id);
            }
            Action::Integrate { id, turn } => return self.integrate(&id, &turn, store, server),
            _ => bail!("受付の操作が不正です"),
        }
        Ok(String::new())
    }
}
