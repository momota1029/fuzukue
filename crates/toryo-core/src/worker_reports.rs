use crate::store::JobEntry;
use crate::{Error, Inner, JobEnd, JobId, JobState, RequestId};
use serde::{Deserialize, Serialize};

/// A worker-reported milestone, in acceptance order within its job attempt.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MilestoneReport {
    pub request_id: RequestId,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
}

/// An identifier supplied by the worker as evidence for its outcome.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutcomeEvidence {
    pub kind: String,
    pub id: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerOutcomeKind {
    Succeeded,
    Failed,
    NoChange,
    Cancelled,
    Unreported,
}

/// The worker's stated outcome or a fallback recorded at termination.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkerOutcome {
    pub outcome: WorkerOutcomeKind,
    pub summary: String,
    pub evidence: Vec<OutcomeEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_subject: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkerReports {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub milestones: Vec<MilestoneReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<WorkerOutcome>,
}

impl WorkerReports {
    pub(crate) fn is_empty(&self) -> bool {
        self.milestones.is_empty() && self.outcome.is_none()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Journal {
    reports: WorkerReports,
    // Includes any new request ID that successfully repeated the same outcome.
    outcome_requests: Vec<RequestId>,
    // Keep old keys for replay without making an earlier command's report
    // the outcome of a correction that has just started.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    superseded: Vec<(Vec<RequestId>, WorkerOutcome)>,
}

impl Journal {
    pub(crate) fn commit_subject(&self) -> Option<&str> {
        self.reports.outcome.as_ref()?.commit_subject.as_deref()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.reports.is_empty() && self.superseded.is_empty()
    }

    pub(crate) fn begin_followup(&mut self) {
        if let Some(outcome) = self.reports.outcome.take() {
            self.superseded.push((std::mem::take(&mut self.outcome_requests), outcome));
        }
    }

    pub(crate) fn outcome_kind(&self) -> Option<WorkerOutcomeKind> {
        self.reports.outcome.as_ref().map(|report| report.outcome)
    }

    pub(crate) fn finish(&mut self, end: JobEnd, state: JobState) {
        self.reports
            .outcome
            .get_or_insert_with(|| fallback(end, state));
    }

    fn contains_request(&self, id: &str) -> bool {
        self.reports
            .milestones
            .iter()
            .any(|item| item.request_id.0 == id)
            || self.outcome_requests.iter().any(|item| item.0 == id)
            || self.superseded.iter().any(|(ids, _)| ids.iter().any(|item| item.0 == id))
    }

    fn record(&mut self, report: Report, state: JobState) -> Result<bool, ReportError> {
        let id = report.id();
        if let Some(saved) = self
            .reports
            .milestones
            .iter()
            .find(|item| &item.request_id == id)
        {
            return match &report {
                Report::Milestone(item) if saved == item => Ok(false),
                _ => Err(ReportError::IdempotencyConflict),
            };
        }
        if let Some((_, saved)) = self.superseded.iter().find(|(ids, _)| ids.contains(id)) {
            return match &report {
                Report::Outcome(_, item) if saved == item => Ok(false),
                _ => Err(ReportError::IdempotencyConflict),
            };
        }
        if self.outcome_requests.contains(id) {
            return match &report {
                Report::Outcome(_, item) if self.reports.outcome.as_ref() == Some(item) => {
                    Ok(false)
                }
                _ => Err(ReportError::IdempotencyConflict),
            };
        }
        report.validate()?;
        if let Report::Outcome(id, item) = &report {
            if let Some(saved) = &self.reports.outcome {
                if self.outcome_requests.is_empty() || saved != item {
                    return Err(ReportError::OutcomeAlreadyReported);
                }
                self.outcome_requests.push(id.clone());
                return Ok(true);
            }
        }
        if state != JobState::Running {
            return Err(ReportError::JobNotRunning);
        }
        match report {
            Report::Milestone(item) => self.reports.milestones.push(item),
            Report::Outcome(id, item) => {
                self.reports.outcome = Some(item);
                self.outcome_requests.push(id);
            }
        }
        Ok(true)
    }
}

impl JobEntry {
    pub(crate) fn worker_reports(&self) -> WorkerReports {
        let mut reports = self.worker_reports.reports.clone();
        if let Some(result) = &self.result {
            // Terminal records written by older Toryo versions have no journal.
            reports
                .outcome
                .get_or_insert_with(|| fallback(result.end, self.job.state));
        }
        reports
    }
}

fn fallback(end: JobEnd, state: JobState) -> WorkerOutcome {
    let (outcome, summary) = if end == JobEnd::Cancelled || state == JobState::Cancelling {
        (
            WorkerOutcomeKind::Cancelled,
            "Job was cancelled before the worker reported an outcome.",
        )
    } else {
        (
            WorkerOutcomeKind::Unreported,
            "Worker did not report an outcome.",
        )
    };
    WorkerOutcome {
        outcome,
        summary: summary.into(),
        evidence: Vec::new(),
        reason: None,
        commit_subject: None,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OutcomeArguments {
    request_id: RequestId,
    outcome: WorkerOutcomeKind,
    summary: String,
    evidence: Vec<OutcomeEvidence>,
    reason: Option<String>,
    commit_subject: Option<String>,
}

enum Report {
    Milestone(MilestoneReport),
    Outcome(RequestId, WorkerOutcome),
}

impl Report {
    fn parse(tool: &str, arguments: &serde_json::Value) -> Result<Self, ReportError> {
        Ok(match tool {
            "report_milestone" => Self::Milestone(MilestoneReport::deserialize(arguments)?),
            "report_outcome" => {
                let OutcomeArguments {
                    request_id,
                    outcome,
                    summary,
                    evidence,
                    reason,
                    commit_subject,
                } = OutcomeArguments::deserialize(arguments)?;
                Self::Outcome(
                    request_id,
                    WorkerOutcome {
                        outcome,
                        summary,
                        evidence,
                        reason,
                        commit_subject,
                    },
                )
            }
            _ => unreachable!("only report tools reach the report parser"),
        })
    }

    fn id(&self) -> &RequestId {
        match self {
            Self::Milestone(item) => &item.request_id,
            Self::Outcome(id, _) => id,
        }
    }

    fn validate(&self) -> Result<(), ReportError> {
        if self.id().0.trim().is_empty() {
            return Err(ReportError::InvalidArguments(
                "request_id must be nonempty".into(),
            ));
        }
        let invalid = match self {
            Self::Milestone(item) => {
                if item.message.trim().is_empty() {
                    Some("message must be nonempty")
                } else {
                    match (item.step, item.total) {
                        (None, None) => None,
                        (Some(step), Some(total)) if step <= total => None,
                        _ => {
                            Some("supply both step and total with 0 <= step <= total, or omit both")
                        }
                    }
                }
            }
            Self::Outcome(_, item) => {
                if item.outcome == WorkerOutcomeKind::Unreported {
                    Some("unreported is reserved for Toryo")
                } else if item.summary.trim().is_empty() {
                    Some("summary must be nonempty")
                } else if item.outcome == WorkerOutcomeKind::Failed
                    && item
                        .reason
                        .as_ref()
                        .is_none_or(|reason| reason.trim().is_empty())
                {
                    Some("failed requires a nonempty reason")
                } else if item
                    .evidence
                    .iter()
                    .any(|e| e.kind.trim().is_empty() || e.id.trim().is_empty())
                {
                    Some("evidence requires a nonempty kind and id")
                } else {
                    None
                }
            }
        };
        match invalid {
            Some(message) => Err(ReportError::InvalidArguments(message.into())),
            None => Ok(()),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ReportError {
    #[error("{0}")]
    InvalidArguments(String),
    #[error("request_id was already used with different content")]
    IdempotencyConflict,
    #[error("an outcome is already recorded for this job attempt")]
    OutcomeAlreadyReported,
    #[error("the job is no longer accepting reports")]
    JobNotRunning,
    #[error(transparent)]
    Toryo(#[from] Error),
}

impl ReportError {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::InvalidArguments(_) => "invalid_arguments",
            Self::IdempotencyConflict => "idempotency_conflict",
            Self::OutcomeAlreadyReported => "outcome_already_reported",
            Self::JobNotRunning => "job_not_running",
            Self::Toryo(_) => "report_unavailable",
        }
    }
}

impl From<serde_json::Error> for ReportError {
    fn from(error: serde_json::Error) -> Self {
        Self::InvalidArguments(error.to_string())
    }
}

impl Inner {
    pub(crate) fn record_worker_report(
        &self,
        job: &JobId,
        command: crate::AgentInputId,
        tool: &str,
        arguments: &serde_json::Value,
    ) -> Result<(), ReportError> {
        let mut runtime = self.lock()?;
        let journal = &runtime
            .state
            .jobs
            .get(job)
            .ok_or(ReportError::JobNotRunning)?
            .worker_reports;
        let report = Report::parse(tool, arguments).map_err(|error| {
            if arguments["request_id"]
                .as_str()
                .is_some_and(|id| journal.contains_request(id))
            {
                ReportError::IdempotencyConflict
            } else {
                error
            }
        })?;
        // A handler from an earlier command can outlive its MCP listener.
        let active = runtime.state.jobs[job].agent.as_ref().and_then(|agent| agent.active);
        if active.map(|(id, _)| id) != Some(command) && !journal.contains_request(&report.id().0) {
            return Err(ReportError::JobNotRunning);
        }
        let mut state = runtime.state.clone();
        let entry = state
            .jobs
            .get_mut(job)
            .expect("job looked up under the same lock");
        if entry.worker_reports.record(report, entry.job.state)? {
            self.commit(&mut runtime, state)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{agent::AgentProgress, local::Response};
    use serde_json::json;

    #[test]
    fn milestone_progress_requires_a_bounded_pair() {
        for (steps, valid) in [
            (json!({}), true),
            (json!({"step": 0, "total": 0}), true),
            (json!({"step": 3, "total": 3}), true),
            (json!({"step": 4, "total": 3}), false),
            (json!({"step": -1, "total": 3}), false),
            (json!({"step": 0, "total": -1}), false),
            (json!({"step": 0}), false),
            (json!({"total": 0}), false),
        ] {
            let mut args = json!({"request_id": "same", "message": "progress"});
            args.as_object_mut()
                .unwrap()
                .extend(steps.as_object().unwrap().clone());
            let mut journal = Journal::default();
            let result = Report::parse("report_milestone", &args)
                .and_then(|report| journal.record(report, JobState::Running));
            assert_eq!(result.is_ok(), valid, "{steps}: {result:?}");
        }
    }

    #[test]
    fn request_ids_and_outcome_are_retained_together() {
        let outcome = |id, kind| {
            Report::parse(
                "report_outcome",
                &json!({
                    "request_id": id, "outcome": kind, "summary": "completed", "evidence": [],
                }),
            )
            .unwrap()
        };
        let mut journal = Journal::default();
        assert!(journal
            .record(outcome("end", "no_change"), JobState::Running)
            .unwrap());
        assert!(journal
            .record(outcome("alias", "no_change"), JobState::Running)
            .unwrap());
        journal.finish(JobEnd::Exit(1), JobState::Running);
        let mut restored: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
        assert!(!restored
            .record(outcome("end", "no_change"), JobState::Failed)
            .unwrap());
        assert!(!restored
            .record(outcome("alias", "no_change"), JobState::Failed)
            .unwrap());
        assert!(matches!(
            restored.record(outcome("alias", "cancelled"), JobState::Failed),
            Err(ReportError::IdempotencyConflict)
        ));
        assert_eq!(
            restored.reports.outcome.unwrap().outcome,
            WorkerOutcomeKind::NoChange
        );
    }

    #[test]
    fn superseded_outcome_replay_cannot_complete_a_followup() {
        let report = |key, summary| Report::parse("report_outcome", &json!({
            "request_id":key, "outcome":"succeeded", "summary":summary, "evidence":[],
        })).unwrap();
        let mut journal = Journal::default();
        assert!(journal.record(report("old", "first"), JobState::Running).unwrap());
        journal.begin_followup();
        let mut journal: Journal = serde_json::from_value(serde_json::to_value(journal).unwrap()).unwrap();
        assert!(!journal.record(report("old", "first"), JobState::Running).unwrap());
        assert!(matches!(journal.record(report("old", "different"), JobState::Running),
            Err(ReportError::IdempotencyConflict)));
        assert_eq!(journal.outcome_kind(), None);
        assert!(journal.record(report("new", "second"), JobState::Running).unwrap());
        assert_eq!(journal.reports.outcome.unwrap().summary, "second");
    }

    #[test]
    fn old_local_frames_parse_and_legacy_readers_ignore_reports() {
        let frame = json!({"type":"result","value":{
            "job":"job-1","end":{"Exit":0},"output":"None","artifacts":[],
            "changed":null,"execution":null,"expires_at":1234
        }});
        let Response::Result(mut result) = serde_json::from_value(frame.clone()).unwrap() else {
            panic!("expected the legacy result frame");
        };
        assert!(result.worker_reports.is_empty());
        assert_eq!(
            serde_json::to_value(Response::Result(result.clone())).unwrap(),
            frame
        );
        result.worker_reports.outcome = Some(fallback(JobEnd::Exit(0), JobState::Running));

        #[derive(Deserialize)]
        #[serde(tag = "type", content = "value", rename_all = "snake_case")]
        enum LegacyResponse {
            Result { job: JobId, end: JobEnd },
        }
        let wire = serde_json::to_value(Response::Result(result)).unwrap();
        let LegacyResponse::Result { job, end } = serde_json::from_value(wire).unwrap();
        assert_eq!(job, JobId::from("job-1"));
        assert_eq!(end, JobEnd::Exit(0));

        let old_event = json!({"type":"agent_progress","value":{
            "cursor":1,"event":{"type":"state","state":"Running","slot":null}
        }});
        let response: Response = serde_json::from_value(old_event.clone()).unwrap();
        assert!(matches!(
            response,
            Response::AgentProgress(AgentProgress { .. })
        ));
        assert_eq!(serde_json::to_value(response).unwrap(), old_event);
    }
}
