//! One change-sequenced projection per question. No chat replay on a Home read.
use super::*;
use fuzukue_server_protocol::{
    research_desk::{Activity, OverviewPage, OverviewRow, OVERVIEW_PAGE},
    EventBody as E, Response, WorkerReport as W,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Projection {
    activity: Activity,
    // Only unfinished actors. Worker IDs are local, never remote result IDs.
    turns: BTreeMap<i64, String>,
    jobs: BTreeMap<String, String>,
    prompts: BTreeMap<String, (i64, Option<String>)>,
    reply: String,
}

fn brief(text: &str) -> String {
    text.chars().take(180).collect()
}

impl Projection {
    fn apply(&mut self, cursor: i64, handoff: i64, turn: i64, job: Option<String>, body: E) {
        let a = &mut self.activity;
        a.latest = cursor as u64;
        if cursor == turn {
            self.turns.insert(turn, "accepted".into());
            self.reply.clear();
            if self.jobs.is_empty() {
                a.progress.clear();
            }
            if cursor == handoff {
                a.status.clear();
            }
        }
        let mut worker = None;
        match body {
            E::Progress {
                worker_report:
                    Some(W::Milestone {
                        job_id,
                        message,
                        step,
                        total,
                        ..
                    }),
                ..
            } => {
                worker = Some((job.unwrap_or(job_id), "running".into()));
                a.progress = match step.zip(total) {
                    Some((n, d)) if d > 0 && n <= d => format!("{n}/{d}  {}", brief(&message)),
                    _ => brief(&message),
                };
            }
            E::Progress {
                worker_report:
                    Some(W::Outcome {
                        job_id,
                        outcome,
                        summary,
                        evidence,
                        ..
                    }),
                ..
            } => {
                worker = Some((job.unwrap_or(job_id), outcome));
                a.evidence += evidence.len();
                if !summary.trim().is_empty() {
                    a.outcome = brief(&summary);
                }
            }
            E::WorkerStatus { job_id, status, .. } | E::WorkerEvent { job_id, status, .. } => {
                worker = Some((job.unwrap_or(job_id), status));
            }
            E::Question { prompt_id, text } | E::Approval { prompt_id, text } => {
                self.prompts.insert(prompt_id, (turn, None));
                a.progress = brief(&text);
            }
            E::WorkerPrompt {
                prompt_id,
                text,
                job_id,
                ..
            } => {
                self.prompts
                    .insert(prompt_id, (turn, Some(job.unwrap_or(job_id))));
                a.progress = brief(&text);
            }
            E::Answered { prompt_id, .. }
            | E::ApprovalDecided { prompt_id, .. }
            | E::WorkerAnswered { prompt_id, .. }
            | E::PromptClosed { prompt_id }
            | E::AutoApproved {
                prompt_id: Some(prompt_id),
                ..
            } => {
                self.prompts.remove(&prompt_id);
            }
            E::Progress {
                worker_report: Some(W::BackendDisconnected { .. }),
                ..
            } => {
                self.turns.insert(turn, "disconnected".into());
            }
            E::Progress {
                text,
                worker_report: None,
            } if job.is_none() => {
                self.turns.insert(turn, "running".into());
                a.progress = brief(&text);
            }
            E::ReplyDelta { text, .. } => {
                self.turns.insert(turn, "running".into());
                self.reply.extend(
                    text.chars()
                        .take(180usize.saturating_sub(self.reply.chars().count())),
                );
            }
            E::TurnFinished { outcome } => {
                self.turns.remove(&turn);
                self.prompts.retain(|_, (t, j)| *t != turn || j.is_some());
                if !matches!(a.status.as_str(), "failed" | "undelivered" | "cancelled") {
                    a.status = outcome;
                }
                if !self.reply.is_empty() {
                    a.outcome = std::mem::take(&mut self.reply);
                }
            }
            E::ResultLinked { result_id, .. } => {
                a.results += 1;
                a.last_result = Some((handoff as u64, result_id));
            }
            _ => {}
        }
        if let Some((id, status)) = worker {
            match status.as_str() {
                "completed" | "succeeded" | "no_change" | "cancelled" | "failed"
                | "undelivered" => {
                    self.prompts
                        .retain(|_, (_, owner)| owner.as_ref() != Some(&id));
                    self.jobs.remove(&id);
                    if !matches!(a.status.as_str(), "failed" | "undelivered" | "cancelled") {
                        a.status = status;
                    }
                }
                _ => {
                    self.jobs.insert(id, status);
                }
            }
        }
    }

    fn summary(mut self) -> Activity {
        let a = &mut self.activity;
        for status in self
            .turns
            .iter()
            .filter(|(turn, _)| {
                !self
                    .prompts
                    .values()
                    .any(|(t, j)| t == *turn && j.is_none())
            })
            .map(|(_, s)| s)
            .chain(
                self.jobs
                    .iter()
                    .filter(|(id, _)| !self.prompts.values().any(|(_, j)| j.as_ref() == Some(*id)))
                    .map(|(_, s)| s),
            )
        {
            match status.as_str() {
                "running" => a.running += 1,
                "queued" | "draft" | "accepted" => a.accepted += 1,
                "approval" | "question" | "waiting" => a.waiting += 1,
                _ => a.status = status.clone(),
            }
        }
        a.waiting += self.prompts.len();
        self.activity
    }
}

pub(super) fn init(tx: &Transaction<'_>) -> Result<()> {
    // Triggers keep the dirty bit even if the database is reopened by a v1-only
    // writer. The first upgrade folds historic links once, in cursor order.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS research_overview (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            thread_id TEXT NOT NULL, question_id TEXT NOT NULL,
            state TEXT, dirty INTEGER NOT NULL DEFAULT 0,
            UNIQUE(thread_id, question_id)
         );
         CREATE TABLE IF NOT EXISTS research_generation (id TEXT PRIMARY KEY);
         INSERT INTO research_generation SELECT hex(randomblob(16))
            WHERE NOT EXISTS(SELECT 1 FROM research_generation);
         CREATE TRIGGER IF NOT EXISTS research_new AFTER INSERT ON research_questions BEGIN
            INSERT INTO research_overview(thread_id,question_id) VALUES(new.thread_id,new.question_id);
         END;
         CREATE TRIGGER IF NOT EXISTS research_edit AFTER UPDATE ON research_questions BEGIN
            INSERT INTO research_overview(thread_id,question_id,state,dirty)
            SELECT thread_id,question_id,state,dirty FROM research_overview
            WHERE thread_id=new.thread_id AND question_id=new.question_id
            ON CONFLICT(thread_id,question_id) DO UPDATE SET seq=excluded.seq;
         END;
         CREATE TRIGGER IF NOT EXISTS research_title AFTER UPDATE OF title ON threads
         WHEN old.title <> new.title BEGIN
            INSERT INTO research_overview(thread_id,question_id,state,dirty)
            SELECT thread_id,question_id,state,dirty FROM research_overview WHERE thread_id=new.id
            ON CONFLICT(thread_id,question_id) DO UPDATE SET seq=excluded.seq;
         END;
         CREATE TRIGGER IF NOT EXISTS research_dirty AFTER INSERT ON research_events BEGIN
            UPDATE research_overview SET dirty=1 WHERE thread_id=new.thread_id
             AND question_id=(SELECT question_id FROM research_handoffs
                WHERE thread_id=new.thread_id AND cursor=new.handoff_cursor);
         END;
         CREATE INDEX IF NOT EXISTS research_dirty_index ON research_overview(dirty) WHERE dirty=1;
         INSERT OR IGNORE INTO research_overview(thread_id,question_id,dirty)
            SELECT thread_id,question_id,1 FROM research_questions
            WHERE NOT EXISTS(SELECT 1 FROM research_overview);"
    )?;
    let dirty = tx
        .prepare("SELECT thread_id,question_id FROM research_overview WHERE dirty=1")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (thread, id) in dirty {
        let mut state = Projection::default();
        let mut stmt = tx.prepare_cached(
            "SELECT e.cursor,e.handoff_cursor,e.turn_cursor,e.job_id,v.body
            FROM research_handoffs h JOIN research_events e ON e.thread_id=h.thread_id AND e.handoff_cursor=h.cursor
            JOIN events v ON v.thread_id=e.thread_id AND v.cursor=e.cursor
            WHERE h.thread_id=?1 AND h.question_id=?2 ORDER BY e.cursor",
        )?;
        let mut rows = stmt.query(params![thread, id])?;
        while let Some(r) = rows.next()? {
            state.apply(
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                serde_json::from_str(&r.get::<_, String>(4)?)?,
            );
        }
        put(tx, &thread, &id, state)?;
    }
    Ok(())
}

fn put(tx: &Transaction<'_>, thread: &str, id: &str, state: Projection) -> Result<()> {
    tx.prepare_cached(
        "INSERT OR REPLACE INTO research_overview(thread_id,question_id,state) VALUES(?1,?2,?3)",
    )?
    .execute(params![thread, id, serde_json::to_string(&state)?])?;
    Ok(())
}

fn decode(value: Option<String>) -> Result<Projection> {
    Ok(value
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default())
}

pub(super) fn linked(tx: &Transaction<'_>, thread: &str, cursor: i64) -> Result<()> {
    let mut stmt = tx.prepare_cached(
        "SELECT h.question_id,o.state,e.handoff_cursor,e.turn_cursor,e.job_id,v.body
        FROM research_events e JOIN research_handoffs h ON h.thread_id=e.thread_id AND h.cursor=e.handoff_cursor
        JOIN research_overview o ON o.thread_id=h.thread_id AND o.question_id=h.question_id
        JOIN events v ON v.thread_id=e.thread_id AND v.cursor=e.cursor
        WHERE e.thread_id=?1 AND e.cursor=?2",
    )?;
    let mut rows = stmt.query(params![thread, cursor])?;
    if let Some(r) = rows.next()? {
        let mut state = decode(r.get(1)?)?;
        state.apply(
            cursor,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            serde_json::from_str(&r.get::<_, String>(5)?)?,
        );
        put(tx, thread, &r.get::<_, String>(0)?, state)?;
    }
    Ok(())
}

impl Store {
    pub(crate) fn research_overview(&self, after: u64, through: Option<u64>) -> Result<Response> {
        self.read(|conn| {
            let tx = conn.unchecked_transaction()?;
            let (generation, high) = tx.query_row(
                "SELECT id, coalesce((SELECT max(seq) FROM research_overview), 0)
                 FROM research_generation",
                [],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)),
            )?;
            let through = through.unwrap_or(high);
            if through > high || after > through {
                return Ok(Response::Error {
                    code: "conflict".into(),
                    message: "Refresh the overview".into(),
                });
            }
            // Same conversation visibility as ListThreads. No document joins.
            let mut stmt = tx.prepare_cached(
                "SELECT o.seq,t.id,t.title,q.question_id,q.content,o.state,o.dirty
                 FROM research_overview o JOIN threads t ON t.id=o.thread_id
                 JOIN research_questions q ON q.thread_id=o.thread_id AND q.question_id=o.question_id
                 WHERE o.seq>?1 AND o.seq<=?2 ORDER BY o.seq LIMIT ?3",
            )?;
            let mut data = stmt.query(params![after as i64, through as i64, OVERVIEW_PAGE as i64 + 1])?;
            let mut rows = Vec::new();
            let mut has_more = false;
            while let Some(r) = data.next()? {
                if rows.len() == OVERVIEW_PAGE {
                    has_more = true;
                    break;
                }
                anyhow::ensure!(!r.get::<_, bool>(6)?, "Pending research projection");
                let content: QuestionContent = serde_json::from_str(&r.get::<_, String>(4)?)?;
                let activity = decode(r.get(5)?)?.summary();
                let thread_id: String = r.get(1)?;
                let mut sources: Vec<_> = content.sources.iter()
                    .filter(|s| s.scope() == thread_id)
                    .map(|s| s.source().to_owned())
                    .collect();
                sources.sort();
                sources.dedup();
                rows.push(OverviewRow {
                    sequence: r.get::<_, i64>(0)? as u64,
                    thread_id,
                    title: brief(&r.get::<_, String>(2)?),
                    question_id: r.get(3)?,
                    text: brief(&content.text),
                    sources,
                    archived: content.archived,
                    unseen: activity.latest > content.reviewed_through,
                    activity,
                });
            }
            Ok(Response::ResearchOverview {
                page: OverviewPage { generation, through, rows, has_more },
            })
        })
    }
}

#[test]
fn finishing_one_worker_retains_parallel_work_and_the_earlier_result() {
    let mut state = Projection::default();
    for (cursor, id) in [(2, "one"), (3, "two")] {
        state.apply(
            cursor,
            1,
            1,
            Some(id.into()),
            E::Progress {
                text: "checking".into(),
                worker_report: Some(W::Milestone {
                    job_id: "remote".into(),
                    event_id: "step".into(),
                    message: "checking".into(),
                    step: Some(2),
                    total: Some(4),
                }),
            },
        );
    }
    state.apply(
        4,
        1,
        1,
        None,
        E::TurnFinished {
            outcome: "completed".into(),
        },
    );
    let current = decode(Some(serde_json::to_string(&state).unwrap()))
        .unwrap()
        .summary();
    assert_eq!(current.running, 2);
    assert_eq!(current.progress, "2/4  checking");
    state.apply(
        5,
        1,
        1,
        Some("one".into()),
        E::Progress {
            text: "done".into(),
            worker_report: Some(W::Outcome {
                job_id: "remote".into(),
                outcome: "succeeded".into(),
                summary: "first".into(),
                reason: None,
                evidence: vec![fuzukue_server_protocol::WorkerEvidence {
                    kind: "check".into(),
                    id: "private-check".into(),
                }],
            }),
        },
    );
    state.apply(
        6,
        1,
        1,
        Some("one".into()),
        E::ResultLinked {
            toryo_host: "fixture".into(),
            job_id: "remote".into(),
            result_id: "artifact".into(),
        },
    );
    state.apply(
        7,
        7,
        7,
        None,
        E::UserMessage {
            client_request_id: "followup".into(),
            text: "next".into(),
            attachments: vec![],
            regenerates: None,
        },
    );
    let current = state.summary();
    assert_eq!(current.running, 1);
    assert_eq!(current.accepted, 1);
    assert_eq!(current.evidence, 1);
    assert!(!serde_json::to_string(&current)
        .unwrap()
        .contains("private-check"));
    assert_eq!(current.outcome, "first");
    assert_eq!(current.last_result, Some((1, "artifact".into())));
}
