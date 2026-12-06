use super::{
    agent, AgentInput, AgentInputReceipt, AgentPermissionRevision, AgentPermissions, AgentProgress,
    AgentMcpConnection, AgentRequest, AgentResult, AgentStatus,
};
use crate::{now, CommandSession, Error, EventCursor, Job, JobId, Receipt, RequestId, SkillSnapshot};
use tokio::sync::watch;

// These entry points require a CommandSession created for the authenticated user.
// Give agent-facing tools narrower capabilities instead of a CommandSession.
impl CommandSession {
    pub async fn check_codex_settings(
        &self, model: String, effort: Option<String>, fast: bool,
    ) -> Result<String, Error> {
        self.call(move |core, _actor| core.check_codex_settings(model, effort, fast)).await
    }

    pub async fn submit_agent(
        &self,
        request: RequestId,
        input: AgentRequest,
    ) -> Result<Receipt<Job>, Error> {
        self.call(move |core, actor| core.submit_agent(actor, &request, input))
            .await
    }

    pub async fn submit_agent_scoped(
        &self,
        request: RequestId,
        input: AgentRequest,
        connection: AgentMcpConnection,
    ) -> Result<Receipt<Job>, Error> {
        self.call(move |core, actor| core.submit_agent_scoped(actor, &request, input, Some(connection))).await
    }

    /// Submit a job with its pinned skills and an optional job-scoped MCP connection.
    pub async fn submit_agent_with_skills(
        &self,
        request: RequestId,
        input: AgentRequest,
        skills: SkillSnapshot,
        connection: Option<AgentMcpConnection>,
    ) -> Result<Receipt<Job>, Error> {
        self.call(move |core, actor| {
            core.submit_agent_with_skills(actor, &request, input, skills, connection)
        })
        .await
    }

    pub async fn reconcile_agent_submission(
        &self,
        request: RequestId,
        input: AgentRequest,
        cancel_pending: bool,
    ) -> Result<Option<Receipt<Job>>, Error> {
        self.call(move |core, actor| core.reconcile_agent_submission(actor, &request, input, cancel_pending)).await
    }

    pub async fn send_agent_input(
        &self,
        request: RequestId,
        job: JobId,
        input: AgentInput,
    ) -> Result<Receipt<AgentInputReceipt>, Error> {
        self.call(move |core, actor| core.send_agent_input(actor, &request, &job, input))
            .await
    }

    pub async fn set_agent_permissions(
        &self,
        request: RequestId,
        job: JobId,
        permissions: AgentPermissions,
    ) -> Result<Receipt<AgentPermissionRevision>, Error> {
        self.call(move |core, actor| core.set_agent_permissions(actor, &request, &job, permissions))
            .await
    }

    pub async fn agent_status(&self, job: JobId) -> Result<AgentStatus, Error> {
        self.call(move |core, actor| core.agent_status(actor, &job))
            .await
    }

    /// Replay committed progress strictly after a cursor, then wait for updates.
    pub fn agent_events(&self, job: JobId, after: Option<EventCursor>) -> AgentSubscription {
        AgentSubscription {
            session: self.clone(),
            changes: self.changes(),
            job,
            after,
            full_replay: false,
            done: false,
        }
    }

    pub async fn agent_result(&self, job: JobId) -> Result<AgentResult, Error> {
        let mut changes = self.changes();
        loop {
            changes.borrow_and_update();
            let job = job.clone();
            match self
                .call(move |core, actor| core.agent_result(actor, &job))
                .await
            {
                Err(Error::Pending) => changes.changed().await.map_err(|_| Error::Unavailable)?,
                result => return result,
            }
        }
    }
}

pub struct AgentSubscription {
    session: CommandSession,
    changes: watch::Receiver<()>,
    job: JobId,
    after: Option<EventCursor>,
    full_replay: bool,
    done: bool,
}

impl AgentSubscription {
    pub(crate) fn require_full_replay(mut self, required: bool) -> Self {
        self.full_replay = required;
        self
    }

    pub async fn next(&mut self) -> Result<Option<AgentProgress>, Error> {
        while !self.done {
            self.changes.borrow_and_update();
            let job = self.job.clone();
            let after = self.after;
            let full_replay = self.full_replay;
            let progress = self
                .session
                .call(move |core, actor| {
                    let runtime = core.inner.lock()?;
                    let entry = runtime.state.job(actor, &job)?;
                    let saved = agent(entry)?;
                    let len = saved.events.len();
                    let expired = entry
                        .result
                        .as_ref()
                        .is_some_and(|result| result.expires_at.0 <= now().0);
                    let next = match after {
                        Some(EventCursor(cursor)) if cursor == 0 || cursor > len as u64 => {
                            return Err(Error::InvalidCursor)
                        }
                        Some(EventCursor(cursor)) if expired && cursor < len as u64 => {
                            return Err(Error::CursorExpired)
                        }
                        Some(EventCursor(cursor)) => cursor as usize,
                        None if expired && full_replay => return Err(Error::CursorExpired),
                        None if expired => len - 1,
                        None => 0,
                    };
                    if let Some(event) = saved.events.get(next) {
                        return Ok(Some(AgentProgress {
                            cursor: EventCursor(next as u64 + 1),
                            event: event.clone(),
                        }));
                    }
                    if entry.job.state.is_terminal() {
                        Ok(None)
                    } else {
                        Err(Error::Pending)
                    }
                })
                .await;
            match progress {
                Ok(Some(progress)) => {
                    self.after = Some(progress.cursor);
                    return Ok(Some(progress));
                }
                Ok(None) => self.done = true,
                Err(Error::Pending) => self
                    .changes
                    .changed()
                    .await
                    .map_err(|_| Error::Unavailable)?,
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }
}
