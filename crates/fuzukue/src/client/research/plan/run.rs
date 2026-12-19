//! Persist reservations before I/O. Only an explicit dispatch starts the pump.
//! Reopening a plan reconciles admitted jobs, never retransmits a reservation.
use super::*;
use crate::research::{transport, Request, Response};
use fuzukue_server_protocol::{
    research_desk::{PlanDispatch, ResearchAction, ResearchEvent},
    EditorTabTarget, EventBody as E, WorkRole, WorkerReport,
};
use serde_json::{json, Value};

pub(in crate::research) const MAX_BATCH: usize = 4;
const PARALLEL: usize = 2;

#[derive(Clone, Default)]
pub(in crate::research) struct Selection {
    pub steps: Vec<usize>,
    pub role: WorkRole,
    pub thread: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::research) enum Phase {
    Queued,
    Sending,
    Accepted,
    Working,
    Waiting,
    Stopping,
    Cancelled,
    Failed,
    Missing,
    Complete,
}

impl Phase {
    pub fn active(self) -> bool {
        matches!(
            self,
            Self::Sending | Self::Accepted | Self::Working | Self::Waiting | Self::Stopping
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "run-queued",
            Self::Sending => "run-uncertain",
            Self::Accepted => "research-accepted",
            Self::Working => "research-working",
            Self::Waiting => "research-waiting",
            Self::Stopping => "run-stopping",
            Self::Cancelled => "research-cancelled",
            Self::Failed => "research-failed",
            Self::Missing => "run-missing",
            Self::Complete => "run-complete",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::research) struct Attempt {
    pub revision: u64,
    pub step: String,
    pub thread: String,
    pub dispatch: PlanDispatch,
    pub phase: Phase,
    pub cursor: Option<u64>,
    pub job: Option<String>,
    pub progress: String,
    pub artifact: Option<Artifact>,
    pub memo: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::research) struct Artifact {
    pub remote: String,
    pub body: String,
    pub digest: String,
}

pub(in crate::research) fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text))
}

impl Step {
    pub fn can_queue(&self) -> bool {
        !self.accepted()
            && self.review != Review::Submitted
            && self.attempt.as_ref().is_none_or(|a| {
                matches!(a.phase, Phase::Failed | Phase::Cancelled | Phase::Missing)
                    || matches!(self.review, Review::Returned(_))
            })
    }
}

impl Plan {
    pub fn queued(&self) -> bool {
        self.steps
            .iter()
            .any(|s| s.attempt.as_ref().is_some_and(|a| a.phase == Phase::Queued))
    }

    pub fn return_to_planning(&mut self) {
        self.approved = false;
        // No transmission can have occurred for a queued reservation. Keep
        // admitted and uncertain IDs for cancellation or reconciliation.
        for a in self.steps.iter_mut().filter_map(|s| s.attempt.as_mut()) {
            if a.phase == Phase::Queued {
                a.phase = Phase::Cancelled;
            }
        }
    }

    pub fn pending(&self) -> bool {
        self.steps
            .iter()
            .filter_map(|s| s.attempt.as_ref())
            .any(|a| a.phase.active() || a.phase == Phase::Queued)
    }

    // Walk backwards through the plan's topological order. Verify only
    // accepted predecessors and the current output, including indirect edges.
    pub fn proofs(&self, targets: &[usize]) -> Vec<(usize, Attempt)> {
        let mut needed = targets
            .iter()
            .map(|i| &self.steps[*i].id)
            .collect::<HashSet<_>>();
        let mut proofs = Vec::new();
        for (i, s) in self.steps.iter().enumerate().rev() {
            if needed.contains(&s.id) {
                needed.extend(&s.after);
                if let Some(a) = s.attempt.as_ref().filter(|a| {
                    a.phase == Phase::Complete && !matches!(s.review, Review::Returned(_))
                }) {
                    proofs.push((i, a.clone()));
                }
            }
        }
        proofs.reverse();
        proofs
    }

    pub fn can_send(&self, i: usize) -> bool {
        self.approved
            && !self.stale
            && self
                .steps
                .get(i)
                .is_some_and(|s| self.ready(s) && s.can_queue())
    }

    pub fn reserve(&mut self, batch: &[(usize, Attempt)]) -> Result<()> {
        ensure!(!self.pending() && (1..=MAX_BATCH).contains(&batch.len()));
        let mut seen = HashSet::new();
        for (i, a) in batch {
            ensure!(
                seen.insert(*i)
                    && self.can_send(*i)
                    && a.step == self.steps[*i].id
                    && a.phase == Phase::Queued
                    && self.revision == a.revision
            );
            if let Some(role) = self.book_role(*i) {
                let brief = a
                    .brief()
                    .ok_or_else(|| anyhow::anyhow!("Missing section brief"))?;
                ensure!(
                    batch.len() == 1
                        && a.dispatch.destination.role == role
                        && brief["textbook"] == self.book_brief(*i)?
                        && brief["excerpts"] == json!([])
                );
            }
        }
        for (i, a) in batch {
            let s = &mut self.steps[*i];
            // A failed revision request must leave the previous proposal editable.
            s.retain_draft();
            s.review = Review::Open;
            s.evidence.clear();
            s.attempt = Some(a.clone());
        }
        Ok(())
    }

    pub fn start_wave(&mut self) -> Vec<Attempt> {
        if !self.approved || self.stale {
            return vec![];
        }
        let active = self
            .steps
            .iter()
            .filter_map(|s| s.attempt.as_ref())
            .filter(|a| a.phase.active())
            .count();
        let mut slots = PARALLEL.saturating_sub(active);
        let mut wave = Vec::new();
        for i in 0..self.steps.len() {
            if !self.ready(&self.steps[i]) {
                continue;
            }
            let Some(a) = self.steps[i].attempt.as_mut() else {
                continue;
            };
            if a.phase == Phase::Queued
                && slots > 0
                && active + wave.len() < a.dispatch.destination.limit as usize
            {
                a.phase = Phase::Sending;
                wave.push(a.clone());
                slots -= 1;
            }
        }
        wave
    }
}

// Ranges are 1-based inclusive lines. Keep the selected terminators, including
// CRLF, so the consent preview and the bytes in the request agree.
fn excerpt(text: &str, range: &str) -> Result<String> {
    let (start, end) = range.split_once('-').unwrap_or((range, range));
    let (start, end) = (start.trim().parse::<usize>()?, end.trim().parse::<usize>()?);
    ensure!(start > 0 && start <= end && end - start < 100);
    let rows = text
        .split_inclusive('\n')
        .skip(start - 1)
        .take(end - start + 1)
        .collect::<Vec<_>>();
    ensure!(rows.len() == end - start + 1);
    let quote = rows.concat();
    ensure!(valid(&quote) && !quote.contains('\0'));
    Ok(quote)
}

pub(super) async fn read_material(address: SocketAddr, material: &Material) -> Result<String> {
    match &material.resource {
        Resource::File { file } => {
            let saved = match file.read_text(address).await {
                Err(e)
                    if e.downcast_ref::<crate::document_content::ReadResponseError>()
                        .is_some_and(|e| e.code == "file_too_large") =>
                {
                    file.read_view_text(address, "Invalid material range")
                        .await?
                }
                result => result?,
            };
            // Both readers verify the content hash. A range read is view-only.
            ensure!(saved.revision == material.version);
            Ok(saved.text)
        }
        Resource::Memo { id } => {
            let Response::Memo { memo } = crate::wire::command(
                address,
                &Request::GetMemo {
                    memo_id: id.clone(),
                },
            )
            .await?
            else {
                anyhow::bail!("Unavailable memo")
            };
            ensure!(memo.id == *id && memo.revision.to_string() == material.version);
            Ok(memo.text)
        }
        _ => anyhow::bail!("A folder is not an excerpt"),
    }
}

pub(super) async fn prepare(
    address: SocketAddr,
    plan: &Plan,
    selection: Selection,
    ranges: Vec<String>,
) -> Result<Vec<(usize, Attempt)>> {
    ensure!(
        plan.approved
            && !plan.pending()
            && (1..=MAX_BATCH).contains(&selection.steps.len())
            && !selection.thread.is_empty()
            && ranges.len() == plan.materials.len()
    );
    for &i in &selection.steps {
        ensure!(plan.can_send(i));
        if let Some(role) = plan.book_role(i) {
            ensure!(
                selection.steps.len() == 1
                    && selection.role == role
                    && ranges.iter().all(String::is_empty)
            );
        }
    }
    textbook::verify_passages(address, plan, &selection.steps).await?;
    let thread = selection.thread;
    let response = transport::write(
        address,
        &thread,
        ResearchAction::PlanDestination {
            role: selection.role,
        },
    )
    .await
    .map_err(|_| anyhow::anyhow!("Missing proposal capability"))?;
    let Response::PlanDestination {
        thread_id,
        destination,
    } = response
    else {
        anyhow::bail!("No worker")
    };
    ensure!(thread_id == thread && destination.role == selection.role && destination.limit > 0);
    let mut excerpts = Vec::new();
    for (i, (m, range)) in plan.materials.iter().zip(ranges).enumerate() {
        ensure!(m.resource.check(address).await.as_ref() == Some(&m.version));
        if range.is_empty() {
            continue;
        }
        let text = excerpt(&read_material(address, m).await?, &range)?;
        excerpts.push(json!({"source":i+1,"lines":range,"text":text}));
    }
    let mut batch = Vec::new();
    for i in selection.steps {
        ensure!(plan.can_send(i));
        let step = &plan.steps[i];
        let request_id = format!("plan-{}", new_id());
        let mut data = json!({
            "goal":plan.artifact, "step":step.title, "output":step.output, "criteria":step.criteria,
            "excerpts":excerpts, "request":request_id, "revision":plan.revision,
        });
        let brief = if step.section.is_some() {
            data["textbook"] = plan.book_brief(i)?;
            serde_json::to_string(&data)?
        } else {
            serde_json::to_string_pretty(&data)?
        };
        let instruction = instruction(&brief);
        ensure!(instruction.len() <= 12 * 1024 && !instruction.contains('\0'));
        batch.push((
            i,
            Attempt {
                revision: plan.revision,
                step: step.id.clone(),
                thread: thread.clone(),
                dispatch: PlanDispatch {
                    request_id,
                    destination: destination.clone(),
                    instruction,
                },
                phase: Phase::Queued,
                cursor: None,
                job: None,
                progress: String::new(),
                artifact: None,
                memo: None,
            },
        ));
    }
    Ok(batch)
}

pub(super) fn instruction(brief: &str) -> String {
    format!("Draft for review\n{brief}\nReturn the draft (up to 8192 UTF-8 bytes) as the outcome summary. Include one evidence reference of kind brief_sha256 with this ID\n{}",digest(brief))
}

impl Attempt {
    pub fn brief(&self) -> Option<Value> {
        let (raw, _) = self
            .dispatch
            .instruction
            .strip_prefix("Draft for review\n")?
            .split_once("\nReturn the draft ")?;
        if instruction(raw) != self.dispatch.instruction {
            return None;
        }
        let brief: Value = serde_json::from_str(raw).ok()?;
        (brief["request"] == self.dispatch.request_id && brief["revision"] == self.revision)
            .then_some(brief)
    }

    pub fn evidence(&self) -> Option<String> {
        let a = self.artifact.as_ref()?;
        Some(format!(
            "{} · #{} · {} · SHA-256 {}",
            self.thread,
            self.cursor?,
            self.job.as_ref()?,
            a.digest
        ))
    }

    pub async fn send(&mut self, address: SocketAddr) -> Result<()> {
        let stop = self.phase == Phase::Stopping;
        let action = if stop {
            ResearchAction::CancelStep {
                request_id: self.dispatch.request_id.clone(),
            }
        } else {
            ensure!(self.phase == Phase::Sending);
            ResearchAction::DispatchStep {
                dispatch: self.dispatch.clone(),
            }
        };
        let Ok(Response::Accepted { thread_id, cursor }) =
            transport::write(address, &self.thread, action).await
        else {
            anyhow::bail!("Unconfirmed")
        };
        ensure!(thread_id == self.thread && self.cursor.is_none_or(|c| c == cursor));
        if stop && cursor == 0 {
            self.phase = Phase::Cancelled;
            return Ok(());
        }
        ensure!(cursor > 0);
        self.cursor = Some(cursor);
        if !stop {
            self.phase = Phase::Working;
        }
        Ok(())
    }

    // Read only this handoff, including every page. No progress or completion
    // from a later question, a different worker or a partial read can leak in.
    pub async fn refresh(&mut self, address: SocketAddr) -> Result<()> {
        let mut after = 0;
        let mut history = vec![];
        loop {
            let action = ResearchAction::Get {
                question_id: self.dispatch.request_id.clone(),
                after,
            };
            let response = transport::write(address, &self.thread, action).await;
            if self.cursor.is_some()
                && matches!(&response, Ok(Response::Error { code, .. }) if code == "not_found")
            {
                self.phase = Phase::Missing;
                self.artifact = None;
                return Ok(());
            }
            let Ok(Response::ResearchQuestion {
                thread_id,
                question,
                events,
                has_more,
            }) = response
            else {
                anyhow::bail!("No handoff")
            };
            ensure!(
                thread_id == self.thread
                    && question.question_id == self.dispatch.request_id
                    && !events.is_empty()
                    && history.len() < 8192
            );
            for link in events {
                ensure!(link.event.cursor > after);
                after = link.event.cursor;
                history.push(link);
            }
            ensure!(
                after <= question.latest_cursor && has_more == (after < question.latest_cursor)
            );
            if !has_more {
                break;
            }
        }
        let Some((remote, report)) = self.observe(history)? else {
            return Ok(());
        };
        let result_id = self.job.clone().unwrap();
        let response = crate::wire::command(
            address,
            &Request::GetResult {
                thread_id: self.thread.clone(),
                result_id,
            },
        )
        .await?;
        let Response::Result { result } = response else {
            // An explicit unavailable/withdrawn result cannot be evidence.
            // Transport errors above remain recoverable without resubmission.
            self.phase = Phase::Missing;
            return Ok(());
        };
        if let Some(artifact) = self.verify(&result, &remote, &report) {
            self.progress.clear();
            self.artifact = Some(artifact);
            self.phase = Phase::Complete;
        } else {
            self.phase = Phase::Missing;
        }
        Ok(())
    }

    fn observe(&mut self, events: Vec<ResearchEvent>) -> Result<Option<(String, Value)>> {
        let mut iter = events.into_iter();
        let first = iter
            .next()
            .ok_or_else(|| anyhow::anyhow!("Missing handoff"))?;
        let cursor = first.handoff_cursor;
        ensure!(
            cursor == first.event.cursor
                && cursor > 0
                && self.cursor.is_none_or(|c| c == cursor)
                && first.revision == 1
                && matches!(first.event.body, E::UserMessage {
                client_request_id,text,attachments,regenerates:None
            } if client_request_id == self.dispatch.request_id && text == self.dispatch.instruction && attachments.is_empty())
        );
        let mut result = None;
        let mut report = None;
        let mut phase = Phase::Working;
        let mut job = None;
        let mut progress = String::new();
        for link in iter {
            if link.handoff_cursor != cursor {
                continue;
            }
            ensure!(link.revision == 1);
            let Some(local) = link.job_id else { continue };
            ensure!(!local.is_empty() && job.get_or_insert(local.clone()) == &local);
            match link.event.body {
                E::WorkerStatus { job_id, status, .. } if job_id == local => {
                    phase = match status.as_str() {
                        "completed" => Phase::Complete,
                        "cancelled" => Phase::Cancelled,
                        "queued" => Phase::Accepted,
                        "running" => Phase::Working,
                        "approval" | "question" => Phase::Waiting,
                        "unreported" | "stale" => Phase::Missing,
                        _ => Phase::Failed,
                    };
                }
                E::WorkerPrompt { text, .. } => {
                    phase = Phase::Waiting;
                    progress = text;
                }
                E::WorkerAnswered { .. } => {
                    phase = Phase::Working;
                    progress.clear();
                }
                E::Progress {
                    worker_report:
                        Some(WorkerReport::Milestone {
                            job_id,
                            message,
                            step,
                            total,
                            ..
                        }),
                    ..
                } if job_id == local => {
                    phase = Phase::Working;
                    progress = match step.zip(total) {
                        Some((i, n)) if n > 0 && i <= n => format!("{i}/{n} · {message}"),
                        _ => message,
                    };
                }
                E::Progress {
                    worker_report:
                        Some(WorkerReport::Outcome {
                            job_id,
                            outcome,
                            summary,
                            evidence,
                            reason,
                        }),
                    ..
                } if job_id == local => {
                    ensure!(report.is_none());
                    if let Some(reason) = reason {
                        progress = reason;
                    }
                    report = Some(json!({"outcome":outcome,"summary":summary,"evidence":evidence}));
                }
                E::ResultLinked {
                    job_id,
                    result_id,
                    toryo_host,
                } => {
                    ensure!(
                        result_id == local
                            && toryo_host == self.dispatch.destination.host
                            && !job_id.is_empty()
                            && result.is_none()
                    );
                    result = Some(job_id);
                }
                _ => {}
            }
        }
        ensure!(job.is_some() && (self.job.is_none() || self.job == job));
        self.job = job;
        self.cursor = Some(cursor);
        self.progress = progress;
        if phase == Phase::Complete {
            if let Some(pair) = result.zip(report) {
                return Ok(Some(pair));
            }
            phase = Phase::Missing;
        }
        if self.phase != Phase::Stopping || !phase.active() {
            self.phase = phase;
        }
        Ok(None)
    }

    // Match the persisted Toryo receipt as well as the worker's event.
    // The digest establishes which brief was used, never scientific correctness.
    fn verify(&self, result: &Value, remote: &str, report: &Value) -> Option<Artifact> {
        let job = &result["job"];
        let actual = &job["worker_reports"]["outcome"];
        let request = &result["requested"];
        let message: Value = serde_json::from_str(request["instruction"].as_str()?).ok()?;
        let body = actual["summary"].as_str()?;
        self.brief()?;
        let key = self.dispatch.instruction.lines().last()?;
        if job["job"] != remote
            || job["end"] != json!({"Exit":0})
            || job["changed"] == true
            || result["outcome"] != "no_change"
            || request["workspace"] != self.dispatch.destination.project
            || request["permissions"]["mode"] != "ReadOnly"
            || request["permissions"]["allow_network"] != false
            || request["attachments"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
            || result["input_receipts"]
                .as_object()
                .is_some_and(|items| !items.is_empty())
            || result["commands"]
                .as_array()
                .is_some_and(|commands| commands.len() > 1)
            || message != json!({"command":self.dispatch.instruction})
            || !valid(body)
            || body.contains('\0')
            || !matches!(actual["outcome"].as_str(), Some("succeeded" | "no_change"))
            || actual["evidence"] != json!([{"kind":"brief_sha256","id":key}])
            || ["outcome", "evidence", "summary"]
                .iter()
                .any(|k| actual[*k] != report[*k])
        {
            return None;
        }
        Some(Artifact {
            remote: remote.into(),
            body: body.into(),
            digest: digest(body),
        })
    }

    pub async fn adopt(&self, address: SocketAddr, text: &str) -> Result<String> {
        let artifact = self
            .artifact
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Missing artifact"))?;
        ensure!(
            self.phase == Phase::Complete
                && self.memo.is_none()
                && digest(&artifact.body) == artifact.digest
        );
        let Response::EditorTabChanged { tab: Some(tab) } = crate::wire::command(
            address,
            &Request::CreateMemo {
                client_request_id: if text == artifact.body {
                    format!("adopt-{}", self.dispatch.request_id)
                } else {
                    format!(
                        "adopt-{}",
                        digest(&format!("{}:{text}", self.dispatch.request_id))
                    )
                },
            },
        )
        .await?
        else {
            anyhow::bail!("Missing draft")
        };
        let EditorTabTarget::Memo { memo_id } = tab.target.clone() else {
            anyhow::bail!("Wrong tab")
        };
        // On a lost receipt CreateMemo returns the original opening. Revision
        // zero can never overwrite an edited, closed or reopened draft.
        let Response::Memo { memo } = crate::wire::command(
            address,
            &Request::SaveMemo {
                tab,
                expected_revision: 0,
                text: text.to_owned(),
            },
        )
        .await?
        else {
            anyhow::bail!("Draft changed")
        };
        ensure!(memo.id == memo_id && memo.revision == 1 && memo.text == text);
        Ok(memo_id)
    }
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
