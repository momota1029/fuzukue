//! Reconstruct the checkpoint from the authoritative transcript.
use super::*;
use fuzukue_v3_chat::{Config, Coordination};

#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Resume {
    started: u64,
    pub(super) eligible: bool,
    pub(super) selected: Option<String>,
    pub(super) from: String,
    revision: Option<String>,
}

fn interrupted(t: &Turn) -> bool {
    (t.stopped || t.phase == Phase::Failed)
        && !t.phase.active()
        && t.suggestions.is_empty()
        && !t.needs_input
}

impl Resume {
    pub(super) fn capture(&mut self, job: &mut Job, turn: &Turn, now: u64) {
        if self.started != 0 {
            job.elapsed = now.saturating_sub(self.started);
        }
        self.eligible = interrupted(turn);
        let mut lines = vec![format!("{} 回目　{}", job.attempts.max(1), job.detail)];
        if !job.paths.is_empty() {
            lines.push(format!("範囲　{}", brief(&job.paths.join(", "))));
        }
        if !job.branch.is_empty() {
            lines.push(job.branch.clone());
        }
        for w in job.workers.iter().take(6) {
            let state = if w.failed {
                "失敗"
            } else if w.report.is_some() {
                "報告あり"
            } else if w.started && job.status == Status::Running {
                "作業中"
            } else if w.started {
                "未確認"
            } else {
                "未着手"
            };
            lines.push(format!("{}（{}） {}", w.model, state, w.task));
            if let Some(report) = w.report.as_ref().filter(|s| !s.is_empty()) {
                lines.push(report.clone());
            }
        }
        for event in job.activity.iter().rev().take(3).rev() {
            if event != &job.detail {
                lines.push(event.clone());
            }
        }
        if self.eligible {
            lines.push("再開時は現状と差分を照合し、未完了分だけを実行。既に行った外部操作は繰り返さない。作業コピー内だけの変更は未反映の可能性あり。".into());
        }
        job.checkpoint = lines.join("\n");
    }
}

impl Entry {
    fn choices(&self) -> Vec<String> {
        let Some(run) = &self.request.agents else {
            return vec![String::new()];
        };
        std::iter::once(&run.model)
            .chain(&run.candidates)
            .filter(|m| run.reviewer.is_empty() || **m != run.reviewer)
            .cloned()
            .collect()
    }

    pub(super) fn check_resume(&self) -> Result<()> {
        ensure!(
            self.resume
                .selected
                .as_ref()
                .is_none_or(|m| self.choices().contains(m))
                && (self.resume.from.is_empty()
                    || (self.resume.selected.is_some() && self.resume.from.starts_with("office/"))),
            "引き継ぎ先が元の依頼と一致しません"
        );
        Ok(())
    }

    fn latest_interrupted(&self, store: &mut Store) -> bool {
        !self.demo
            && self.resume.eligible
            && matches!(self.job.status, Status::Attention | Status::Cancelled)
            && !self.job.turn.is_empty()
            && store
                .cached(&self.job.file)
                .ok()
                .and_then(|d| d.room(&self.job.file, ""))
                .and_then(|r| r.turns.last())
                .is_some_and(|t| t.id == self.job.turn && interrupted(t))
    }

    pub(super) fn decorate(&self, job: &mut Job, store: &mut Store) {
        job.permission = self.request.permission;
        job.original_models = self.choices();
        if let Some(run) = &self.request.agents {
            for model in [&run.front, &run.reviewer] {
                if !model.is_empty() && !job.original_models.contains(model) {
                    job.original_models.push(model.clone());
                }
            }
        }
        if let Some(run) = &self.request.agents {
            job.tools.clone_from(&run.tools);
        }
        if self.latest_interrupted(store) {
            job.handoff = self.choices();
        }
        if let Some(room) = &self.live {
            job.can_relay = job.status == Status::Running;
            job.notes = room.notes();
        }
    }

    fn revision(&self) -> Result<Option<String>> {
        if let Some(topic) = self.job.branch.strip_prefix("fuzukue/team-") {
            return fuzukue_v3_chat::topic_head(
                self.roots.first().context("作業先がありません")?,
                topic,
            );
        }
        Ok(None)
    }

    pub(super) fn claim_attempt(&mut self, previous: Option<&Turn>) -> Result<()> {
        if !self.resume.from.is_empty() {
            ensure!(
                previous.is_some_and(|t| t.id == self.resume.from && interrupted(t))
                    && self.revision()? == self.resume.revision,
                "対話または作業ブランチが更新されたため引き継ぎを中止しました"
            );
        }
        self.resume.from.clear();
        self.resume.revision = None;
        self.resume.started = team::now();
        self.resume.eligible = false;
        self.job.attempts = self.job.attempts.saturating_add(1);
        self.job.checkpoint.clear();
        Ok(())
    }
}

impl Queue {
    pub(super) fn handoff(
        &mut self,
        store: &mut Store,
        demo: bool,
        id: &str,
        turn: &str,
        model: String,
    ) -> Result<()> {
        let entry = self
            .entries
            .iter_mut()
            .find(|e| e.job.id == id)
            .context("予約が見つかりません")?;
        ensure!(
            !demo
                && entry.job.turn == turn
                && entry.latest_interrupted(store)
                && entry.choices().contains(&model),
            "中断した最新の作業と許可済みの処理役を選んでください"
        );
        check_thread(store.thread(&entry.job.file)?, &entry.request)?;
        for (alias, path) in entry.request.workspaces.iter().zip(&entry.roots) {
            ensure!(
                store.folders.development_path(alias)? == *path,
                "作業先の場所が変わりました"
            );
        }
        entry.resume.revision = entry.revision()?;
        if !entry.answer.is_empty() {
            entry.answer_to = turn.into();
        }
        entry.restart()?;
        entry.job.model = model.clone();
        entry.resume.selected = Some(model);
        entry.resume.from = turn.into();
        Ok(())
    }

    pub(super) fn relay(&self, id: &str, turn: &str, text: &str) -> Result<()> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.job.id == id && e.job.turn == turn && e.job.status == Status::Running)
            .context("最新の作業を選んでください")?;
        entry
            .live
            .as_ref()
            .context("話題間の相談が無効です")?
            .participant("desktop")
            .publish(text)
    }

    pub(super) fn check_duplicate(&self, request: &Reservation, roots: &[PathBuf]) -> Result<()> {
        if self.oversight.enabled && !roots.is_empty() {
            ensure!(!self.entries.iter().any(|e|matches!(e.job.status,Status::Running|Status::Held|Status::Queued)
                && e.roots==roots && e.request.message.trim()==request.message.trim()
                && e.request.after==request.after && (request.file.is_empty() || request.file==e.job.file || !e.job.paths.is_empty())),
                "同じ作業先で同じ依頼が進行中または待機中です。依頼の範囲を分けるか、作業一覧を確認してください");
        }
        Ok(())
    }
    pub(super) fn prepare_job(
        &mut self,
        index: usize,
        config: &Config,
        conserve: bool,
    ) -> Reservation {
        let e = &self.entries[index];
        let mut request = e.prepare(config, conserve && e.resume.selected.is_none());
        if let (Some(model), Some(run)) = (&e.resume.selected, &mut request.agents) {
            if run.model != *model {
                run.effort.clear();
                run.fast = false;
            }
            run.model.clone_from(model);
            run.candidates.clear();
            if conserve {
                config.conserve(run);
            }
        } else if !conserve {
            self.oversight.rank(&e.roots, &mut request);
        }
        if let Some(key) = audience(&request) {
            let link = self
                .entries
                .iter()
                .find(|peer| {
                    peer.job.status == Status::Running
                        && peer.live.is_some()
                        && peer.roots == e.roots
                        && peer.job.file != e.job.file
                        && peer.audience == key
                })
                .and_then(|peer| peer.live.clone())
                .unwrap_or_default();
            let member = link.participant(&e.job.id);
            self.entries[index].live = Some(member);
            self.entries[index].audience = key;
        }
        request
    }
}

// Compare effective grants after the budget and any explicit handoff.
fn audience(request: &Reservation) -> Option<Vec<String>> {
    let a = request
        .agents
        .as_ref()
        .filter(|a| a.autonomous && a.cooperate)?;
    let mut ids = a.candidates.clone();
    ids.push(a.model.clone());
    ids.extend(
        [&a.front, &a.reviewer]
            .into_iter()
            .filter(|id| !id.is_empty())
            .cloned(),
    );
    ids.sort();
    ids.dedup();
    Some(ids)
}

impl Launch<'_> {
    pub(crate) fn supervision(&self) -> (bool, Option<Coordination>) {
        let entry = &self.queue.entries[self.index];
        (self.queue.oversight.enabled, entry.live.clone())
    }
    pub(crate) fn handover(&self) -> Option<String> {
        let e = &self.queue.entries[self.index];
        (!e.resume.from.is_empty()).then(|| e.job.checkpoint.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_v3::{AgentRun, PermissionMode};

    fn entry(id: &str, root: &str, model: &str, share: bool) -> Entry {
        let request = Reservation {
            id: id.into(),
            workspaces: vec!["example".into()],
            message: format!("[{id}] test"),
            permission: PermissionMode::Auto,
            agents: Some(AgentRun {
                workers: 1,
                model: model.into(),
                autonomous: true,
                cooperate: share,
                candidates: vec!["smaller".into()],
                ..Default::default()
            }),
            ..Default::default()
        };
        Entry {
            request,
            job: Job {
                id: id.into(),
                file: format!(":dialogue:{id}"),
                turn: format!("office/{id}"),
                status: Status::Running,
                ..Default::default()
            },
            roots: vec![root.into()],
            demo: false,
            answer: String::new(),
            answer_to: String::new(),
            head: String::new(),
            resume: Resume::default(),
            live: None,
            audience: vec![],
        }
    }

    #[test]
    fn live_worker_messages_require_matching_effective_grants_and_root() -> Result<()> {
        let mut q = Queue {
            entries: vec![
                entry("a", "/work", "one", true),
                entry("b", "/work", "one", true),
                entry("c", "/other", "one", true),
                entry("d", "/work", "two", true),
                entry("e", "/work", "one", false),
                entry("f", "/work", "one", true),
            ],
            ..Default::default()
        };
        q.entries[5].resume.selected = Some("smaller".into());
        for index in 0..q.entries.len() {
            q.prepare_job(index, &Config::demo(), false);
        }
        q.entries[0]
            .live
            .as_ref()
            .unwrap()
            .publish("interface agreed")?;
        q.relay("b", "office/b", "continue")?;
        let log = q.entries[1].live.as_ref().unwrap().notes();
        assert_eq!(log.len(), 2);
        assert_eq!(q.entries[0].live.as_ref().unwrap().notes(), log);
        for i in [2, 3, 5] {
            assert!(q.entries[i].live.as_ref().unwrap().notes().is_empty());
        }
        assert!(q.relay("e", "office/e", "denied").is_err());
        assert!(q.relay("a", "office/b", "stale").is_err());
        let saved = serde_json::to_string(&q)?;
        assert!(!saved.contains("interface agreed"));
        Ok(())
    }

    #[test]
    fn handover_must_still_target_the_last_interrupted_attempt() -> Result<()> {
        let mut e = entry("a", "/work", "one", true);
        e.resume.from = e.job.turn.clone();
        e.resume.selected = Some("smaller".into());
        e.check_resume()?;
        let mut t = Turn {
            id: "office/new".into(),
            phase: Phase::Failed,
            ..Default::default()
        };
        assert!(e.claim_attempt(Some(&t)).is_err());
        t.id = e.job.turn.clone();
        t.phase = Phase::Done;
        assert!(e.claim_attempt(Some(&t)).is_err());
        assert_eq!(e.job.attempts, 0);
        t.phase = Phase::Failed;
        e.claim_attempt(Some(&t))?;
        assert_eq!(e.job.attempts, 1);
        e.resume.selected = Some("claude:unlisted".into());
        assert!(e.check_resume().is_err());
        Ok(())
    }
}
