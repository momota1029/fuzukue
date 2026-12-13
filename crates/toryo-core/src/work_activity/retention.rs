use crate::{
    git, store::JobEntry, ActorId, AgentEvent, ArtifactKind, Error, Inner, JobId, Time, ToryoCore,
};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    path::Path,
    time::Duration,
};

pub(crate) const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);
pub const EXPIRY_BATCH: usize = 128;

fn expiry(entry: &JobEntry) -> Option<Time> {
    if !entry.job.state.is_terminal() {
        return None;
    }
    // Older installations used the same seven-day period for results.
    entry
        .work_activity_expires_at
        .or_else(|| entry.result.as_ref().map(|result| result.expires_at))
}

impl ToryoCore {
    pub(crate) fn work_activity_expiry(
        &self,
        actor: &ActorId,
        jobs: &[JobId],
    ) -> Result<BTreeMap<JobId, Time>, Error> {
        if jobs.len() > EXPIRY_BATCH {
            return Err(Error::InvalidInput);
        }
        let runtime = self.inner.lock()?;
        Ok(jobs
            .iter()
            .filter_map(|job| {
                let entry = runtime.state.job(actor, job).ok()?;
                Some((job.clone(), expiry(entry)?))
            })
            .collect())
    }
}

impl Inner {
    pub(crate) fn purge_work_activity(&self, now: Time) -> Result<(), Error> {
        let mut runtime = self.lock()?;
        let due: Vec<_> = runtime
            .state
            .jobs
            .iter()
            .filter(|(_, entry)| {
                entry.agent.is_some()
                    && !entry.work_activity_output_purged
                    && expiry(entry).is_some_and(|deadline| deadline.0 <= now.0)
            })
            .map(|(id, _)| id.clone())
            .collect();
        if due.is_empty() {
            return Ok(());
        }

        let mut state = runtime.state.clone();
        let mut changed = false;
        for id in due {
            let entry = state.jobs.get_mut(&id).expect("known job");
            let directory = self.store.job(entry);
            match purge_output(entry, &directory, now) {
                Ok(()) => {
                    entry.work_activity_output_purged = true;
                    changed = true;
                }
                Err(error) => {
                    eprintln!("toryo work activity retention for {}: {error}", id.0);
                    *entry = runtime.state.jobs[&id].clone();
                }
            }
        }
        if changed {
            self.commit(&mut runtime, state)?;
        }
        Ok(())
    }
}

fn purge_output(entry: &mut JobEntry, directory: &Path, now: Time) -> Result<(), Error> {
    let agent = entry.agent.as_mut().expect("agent job");
    let mut codex_deltas = false;
    for event in agent.events.edit() {
        let AgentEvent::Native {
            method, details, ..
        } = event
        else {
            continue;
        };
        let Some(fields) = details.as_object_mut() else {
            continue;
        };
        match method.as_str() {
            "item/commandExecution/outputDelta" => {
                codex_deltas |= fields.remove("delta").is_some();
            }
            "claude/stream" => {
                if matches!(
                    fields.get("type").and_then(|kind| kind.as_str()),
                    Some("shell_started" | "shell_result")
                ) {
                    fields.remove("command");
                    fields.remove("content");
                }
            }
            _ => {}
        }
    }

    // The initial implementation also copied Codex deltas into the stdout artifact.
    if codex_deltas {
        if let Some(file) = git::open_regular(directory, Path::new("stdout"))? {
            scrub_legacy_log(BufReader::new(file), directory)?;
            if let Some(stdout) = entry.result.as_mut().and_then(|result| {
                result.artifacts.iter_mut().find(|artifact| {
                    artifact.kind == ArtifactKind::Stdout && artifact.expires_at.0 > now.0
                })
            }) {
                let mut file =
                    git::open_regular(directory, Path::new("stdout"))?.ok_or(Error::Unavailable)?;
                (stdout.size, stdout.sha256) = git::hash_file(&mut file)?;
            }
        }
    }
    Ok(())
}

fn scrub_legacy_log(mut input: impl BufRead, directory: &Path) -> Result<(), Error> {
    let mut replacement = tempfile::NamedTempFile::new_in(directory)?;
    let mut changed = false;
    let mut line = Vec::new();
    while input.read_until(b'\n', &mut line)? > 0 {
        if serde_json::from_slice::<serde_json::Value>(&line)
            .is_ok_and(|frame| frame["method"] == "item/commandExecution/outputDelta")
        {
            // Keep byte offsets and preserve the pre-existing stdout records.
            let body = line.len() - usize::from(line.ends_with(b"\n"));
            line[..body].fill(b' ');
            changed = true;
        }
        replacement.write_all(&line)?;
        line.clear();
    }
    // Windows needs the original stdout handle closed before replacing it.
    drop(input);
    if changed {
        replacement.as_file().sync_all()?;
        replacement
            .persist(directory.join("stdout"))
            .map_err(|error| error.error)?;
        crate::store::sync_directory(directory)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{agent::AgentEntry, AgentInputId, JobState};
    use serde_json::json;
    use std::fs;

    #[test]
    fn running_work_purges_only_added_output_at_the_deadline() -> Result<(), Error> {
        let temp = tempfile::tempdir()?;
        let core = ToryoCore::open(temp.path())?;
        let mut entry: JobEntry = serde_json::from_value(json!({
            "job":{"id":"job","ws":"workspace","actor":"owner","placement":"Auto","state":"Succeeded",
                   "input":{"id":"version","ws":"workspace","source":"Registered","expires_at":0}},
            "command":{"argv":[],"cwd":[46],"mode":"ReadOnly","placement":"Auto","timeout":0},
            "directory":"job",
            "work_activity_expires_at":2000,
        })).expect("valid saved job fixture");
        let request = serde_json::from_value(json!({
            "workspace":"workspace","snapshot":"version","adapter":"codex","model":"fixture",
            "instruction":"test","permissions":{"mode":"ReadOnly"},
        }))
        .expect("valid agent request fixture");
        let native = |method: &str, details| AgentEvent::Native {
            command: AgentInputId(1),
            method: method.into(),
            details,
        };
        let mut agent = AgentEntry::new(request, "fixture".into());
        agent.events = vec![
            native("item/started", json!({"item":{"command":"cargo test"}})),
            native(
                "item/commandExecution/outputDelta",
                json!({"itemId":"one","delta":"fixture-codex-output"}),
            ),
            native(
                "claude/stream",
                json!({"type":"shell_result","id":"two","command":"fixture-failed-cmd","content":"fixture-claude-output","is_error":true}),
            ),
        ].into();
        entry.agent = Some(agent);
        let directory = core.inner.store.job(&entry);
        fs::create_dir(&directory)?;
        let baseline = "{\"method\":\"item/started\",\"params\":{}}\n";
        let old_delta = "{\"method\":\"item/commandExecution/outputDelta\",\"params\":{\"delta\":\"fixture-codex-output\"}}\n";
        fs::write(directory.join("stdout"), format!("{baseline}{old_delta}"))?;

        let job = entry.job.id.clone();
        let actor = entry.job.actor.clone();
        let mut runtime = core.inner.lock()?;
        let mut state = runtime.state.clone();
        state.jobs.insert(job.clone(), entry);
        core.inner.commit(&mut runtime, state)?;
        drop(runtime);

        assert!(core
            .work_activity_expiry(&"other".into(), std::slice::from_ref(&job))?
            .is_empty());
        assert_eq!(
            core.work_activity_expiry(&actor, std::slice::from_ref(&job))?[&job],
            Time(2000)
        );
        core.inner.purge_work_activity(Time(1999))?;
        let file = temp.path().join("state.json");
        assert!(fs::read_to_string(&file)?.contains("fixture-claude-output"));

        core.inner.purge_work_activity(Time(2000))?;
        let state: crate::store::State = serde_json::from_slice(&fs::read(file)?)?;
        let entry = state.job(&actor, &job)?;
        assert_eq!(entry.job.state, JobState::Succeeded);
        assert!(entry.work_activity_output_purged);
        let events = &entry.agent.as_ref().unwrap().events;
        let rendered = serde_json::to_string(events)?;
        for removed in [
            "fixture-codex-output",
            "fixture-claude-output",
            "fixture-failed-cmd",
        ] {
            assert!(!rendered.contains(removed));
        }
        assert!(rendered.contains("cargo test"));
        assert!(rendered.contains("is_error"));
        assert_eq!(
            events.len(),
            4,
            "the three fixture events and terminal state keep their positions"
        );
        let stdout = fs::read_to_string(directory.join("stdout"))?;
        assert!(stdout.starts_with(baseline));
        assert!(!stdout.contains("fixture-codex-output"));
        Ok(())
    }
}
