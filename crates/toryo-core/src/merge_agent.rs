use crate::store::WorkspaceEntry;
use crate::*;
use std::io::Read;
use std::path::Path;

impl ToryoCore {
    /// Start at most one isolated repair for a failed trial. A repeat returns its current status.
    pub fn repair(&self, actor: &ActorId, id: &str) -> Result<QueueItem, Error> {
        let (item, mut input) = {
            let rt = self.inner.lock()?;
            let item = rt.state.queue.get(id).ok_or(Error::NotFound)?;
            let job = rt.state.job(actor, &item.job)?;
            if item.repair_job.is_some() {
                return Ok(item.clone());
            }
            if !item.can_repair() {
                return Err(Error::InvalidInput);
            }
            (
                item.clone(),
                job.agent
                    .as_ref()
                    .ok_or(Error::InvalidInput)?
                    .request
                    .clone(),
            )
        };
        let Some(trial) = item.attempts.last() else {
            let mut returned = item;
            returned.status = QueueStatus::Returned;
            self.record_queue(&returned)?;
            return Ok(returned);
        };
        let merge = excerpt(&trial.log_directory.join("merge.stdout"))?;
        let tests = trial
            .test
            .as_ref()
            .map(|r| format!("{}\n{}\n{}", r.outcome, r.stdout, r.stderr))
            .unwrap_or_default();
        input.developer_instructions = Some(format!(
            "You are the merge agent for {}. Resolve only this integration conflict or test failure. Preserve both intended changes when compatible. Use the job-scoped run_tests tool. Do not change the test to hide a failure. If the requirements conflict, intent is unclear, or a large redesign is needed, write the reason to {} and stop.",
            item.id, handback(&item)
        ));
        input.instruction = format!(
            "The working copy is the retained trial of {} into {}. The original implementation request was:\n{}\n\nGit merge report:\n{}\nTrial test output:\n{}",
            item.job.0, item.target, input.instruction, merge, tests
        );
        input.snapshot = SnapshotId(format!("{}-{}", item.id, trial.git.commit.0));
        input.plan = false;
        input.mcp_tools = None;
        input.mcp_auto_approve.clear();
        input.permissions = AgentPermissions {
            mode: Mode::Writable,
            allow_network: false,
        };
        let request = RequestId(format!("merge-agent-{}", item.id));
        self.submit_configured_agent(
            actor,
            &request,
            input,
            Default::default(),
            None,
            Some(item.test.clone()),
            Some((id, &trial.git.commit)),
            None,
            None,
        )?;
        Ok(self.inner.lock()?.state.queue[id].clone())
    }

    /// Collect a finished job without holding the build lease or waiting for an active agent.
    pub(crate) fn collect_repair(
        &self,
        ws: &WorkspaceEntry,
        item: &mut QueueItem,
    ) -> Result<bool, Error> {
        let id = item.repair_job.as_ref().ok_or(Error::InvalidInput)?;
        let entry = self.inner.lock()?.state.job(&ws.owner, id)?.clone();
        let Some(result) = &entry.result else {
            return Ok(false);
        };
        let trial = item.attempts.last().ok_or(Error::InvalidInput)?;
        let directory = self.inner.store.job(&entry).join("output");
        let marker = handback(item);
        let reason = if result.end != JobEnd::Exit(0) {
            Some(format!("Merge agent {} ended with {:?}.", id.0, result.end))
        } else if let Some(file) = git::open_regular(&directory, Path::new(&marker))? {
            let mut bytes = Vec::new();
            file.take(8192).read_to_end(&mut bytes)?;
            Some(format!(
                "Merge agent returned this to the implementer: {}",
                String::from_utf8_lossy(&bytes)
            ))
        } else {
            let commit = self.inner.store.published(&entry)?.commit;
            let diff = git::command(&ws.workspace.root)
                .args([
                    "diff",
                    "--quiet",
                    "--no-ext-diff",
                    &trial.git.commit.0,
                    &commit.0,
                ])
                .output()?;
            match diff.status.code() {
                Some(0) => Some("Merge agent left the failed trial unchanged.".into()),
                Some(1) => {
                    item.resolution = Some(commit.clone());
                    None
                }
                _ => return Err(Error::InvalidRoot),
            }
        };
        if let Some(reason) = reason {
            item.status = QueueStatus::Returned;
            item.message = reason;
            self.record_queue(item)?;
            return Ok(false);
        }
        item.status = QueueStatus::Pending;
        self.record_queue(item)?;
        Ok(true)
    }
}

fn handback(item: &QueueItem) -> String {
    format!(".toryo-return-{}.md", item.id)
}

fn excerpt(path: &Path) -> Result<String, Error> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(8192)
        .read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
