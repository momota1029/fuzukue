//! Durable tail of native agent events since the last state.json checkpoint.
//! The runtime mutex serializes appends, checkpoints and cursor publication.
use super::*;
use std::io::{BufRead, Seek, SeekFrom};

pub(super) struct NativeLog(File);

impl NativeLog {
    pub(super) fn open(root: &Path, state: &mut State) -> Result<Self, Error> {
        let mut options = OpenOptions::new();
        options.create(true).read(true).write(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(root.join("native-events.jsonl"))?;
        if !file.metadata()?.is_file() {
            return Err(Error::Unavailable);
        }
        sync_directory(root)?;
        let mut reader = BufReader::new(&file);
        let mut line = Vec::new();
        let mut offset = 0;
        while reader.read_until(b'\n', &mut line)? != 0 {
            if !line.ends_with(b"\n") {
                // An interrupted append was never published. Only the final
                // unterminated line is disposable. Reject corrupt records.
                file.set_len(offset)?;
                file.sync_all()?;
                break;
            }
            let (job, after, event): (JobId, usize, AgentEvent) = serde_json::from_slice(&line)?;
            let agent = state
                .jobs
                .get_mut(&job)
                .and_then(|entry| entry.agent.as_mut())
                .ok_or(Error::Unavailable)?;
            if !matches!(event, AgentEvent::Native { .. }) || after > agent.events.len() {
                return Err(Error::Unavailable);
            }
            // A crash between replacing state.json and clearing the log can
            // leave an already checkpointed prefix. Never replay it twice.
            if after == agent.events.len() {
                agent.events.push(event);
            }
            offset += line.len() as u64;
            line.clear();
        }
        Ok(Self(file))
    }

    pub(super) fn checkpointed(&self) -> io::Result<()> {
        if self.0.metadata()?.len() > 0 {
            self.0.set_len(0)?;
            self.0.sync_all()?;
        }
        Ok(())
    }
}

impl Store {
    pub(crate) fn append_native(
        &self,
        job: &JobId,
        after: usize,
        event: &AgentEvent,
    ) -> Result<(), Error> {
        debug_assert!(matches!(event, AgentEvent::Native { .. }));
        let mut line = serde_json::to_vec(&(job, after, event))?;
        line.push(b'\n');
        let mut file = &self.native.0;
        // Windows append-only handles cannot truncate after a checkpoint.
        // The runtime lock excludes other writers across seek + write.
        file.seek(SeekFrom::End(0))?;
        file.write_all(&line)?;
        file.sync_data()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::AgentEntry;
    use serde_json::json;

    fn job(id: &str) -> JobEntry {
        let mut entry: JobEntry = serde_json::from_value(json!({
            "job":{"id":id,"ws":"ws","actor":"owner","placement":"Auto","state":"Running",
                   "input":{"id":"snapshot","ws":"ws","source":"Registered","expires_at":0}},
            "command":{"argv":[],"cwd":[46],"mode":"ReadOnly","placement":"Auto","timeout":0},
            "directory":id
        }))
        .unwrap();
        entry.agent = Some(AgentEntry::new(
            serde_json::from_value(json!({
                "workspace":"ws","snapshot":"snapshot","adapter":"codex","model":"fixture",
                "instruction":"test","permissions":{"mode":"ReadOnly"}
            }))
            .unwrap(),
            "fixture".into(),
        ));
        entry
    }

    fn delta(text: &str) -> AgentEvent {
        AgentEvent::Native {
            command: AgentInputId(1),
            method: "item/agentMessage/delta".into(),
            details: json!({"delta": text}),
        }
    }

    #[test]
    fn streaming_only_appends_until_a_report_checkpoints_the_events() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let core = ToryoCore::open(root)?;
        let mut entry = job("demo");
        let agent = entry.agent.as_mut().unwrap();
        agent.active = Some((AgentInputId(1), serde_json::from_value(json!({
            "revision":1,"permissions":{"mode":"ReadOnly"}
        }))?));
        let id = &entry.job.id;
        let stop = StopToken::default();
        let run = agent::AgentRun {
            inner: &core.inner,
            entry: &entry,
            stop: &stop,
            investigation: None,
            conversation: None,
        };
        let mut state = State::default();
        state.jobs.insert(id.clone(), entry.clone());
        let mut runtime = core.inner.lock()?;
        core.inner.commit(&mut runtime, state)?;
        let before = runtime.state.clone();
        drop(runtime);
        let snapshot = root.join("state.json");
        let baseline = fs::read(&snapshot)?;
        let cursor = core.agent_status(&entry.job.actor, id)?.cursor.0;
        for _ in 0..8 {
            run.native(delta("stream"))?;
        }
        assert_eq!(
            core.agent_status(&entry.job.actor, id)?.cursor.0,
            cursor + 8
        );
        assert_eq!(fs::read(&snapshot)?, baseline);
        assert_eq!(serde_json::to_vec(&before)?, baseline);
        core.inner
            .record_worker_report(
                id,
                AgentInputId(1),
                "report_milestone",
                &json!({
                    "request_id":"step", "message":"finished"
                }),
            )
            .unwrap();
        let saved: State = serde_json::from_slice(&fs::read(snapshot)?)?;
        let job = &saved.jobs[id];
        assert_eq!(job.agent.as_ref().unwrap().events.len() as u64, cursor + 8);
        assert_eq!(job.worker_reports().milestones.len(), 1);
        assert!(fs::read(root.join("native-events.jsonl"))?.is_empty());
        Ok(())
    }

    #[test]
    fn native_events_survive_interruption_and_checkpoint_exactly_once() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let snapshot = root.join("state.json");
        let tail = root.join("native-events.jsonl");
        let (store, mut state) = Store::open(root)?;
        let a = JobId::from("a");
        let b = JobId::from("b");
        state.jobs.insert(a.clone(), job("a"));
        state.jobs.insert(b.clone(), job("b"));
        store.save(&state)?;
        let baseline = fs::read(&snapshot)?;
        let n = state.jobs[&a].agent.as_ref().unwrap().events.len();
        store.append_native(&a, n, &delta("one\n二"))?;
        store.append_native(&b, n, &delta("other"))?;
        store.append_native(&a, n + 1, &delta("three"))?;
        assert_eq!(fs::read(&snapshot)?, baseline);
        drop(store);

        // Only a torn final line may be discarded. Replay then append using
        // the recovered cursor, without a checkpoint in between.
        let complete = fs::read(&tail)?;
        OpenOptions::new()
            .append(true)
            .open(&tail)?
            .write_all(b"[\"a\",")?;
        let (store, state) = Store::open(root)?;
        assert_eq!(fs::read(&tail)?, complete);
        let events = &state.jobs[&a].agent.as_ref().unwrap().events;
        assert_eq!(&events[n..], &[delta("one\n二"), delta("three")]);
        assert_eq!(
            state.jobs[&b].agent.as_ref().unwrap().events[n],
            delta("other")
        );
        store.append_native(&a, n + 2, &delta("four"))?;
        drop(store);

        let (store, state) = Store::open(root)?;
        let stale = fs::read(&tail)?;
        store.save(&state)?;
        assert!(fs::read(&tail)?.is_empty());
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&snapshot)?)?;
        assert_eq!(
            json["jobs"]["a"]["agent"]["events"][n + 2]["details"]["delta"],
            "four"
        );
        drop(store);
        // Simulate a crash immediately after the snapshot was renamed.
        fs::write(&tail, stale)?;
        let (_store, state) = Store::open(root)?;
        assert_eq!(state.jobs[&a].agent.as_ref().unwrap().events.len(), n + 3);
        Ok(())
    }

    #[test]
    fn corrupt_complete_records_and_cursor_gaps_are_not_silently_discarded() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let (store, mut state) = Store::open(root)?;
        state.jobs.insert("a".into(), job("a"));
        store.save(&state)?;
        store.append_native(&"a".into(), 100, &delta("gap"))?;
        drop(store);
        assert!(Store::open(root).is_err());
        fs::write(root.join("native-events.jsonl"), b"bad JSON\n")?;
        assert!(Store::open(root).is_err());
        Ok(())
    }
}
