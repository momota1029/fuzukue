//! Receipts from the transport and from the worker have different lifetimes.
use super::{Event, Remote};
use anyhow::{ensure, Result};
use serde_json::Value;
use tokio::{sync::broadcast, time::Interval};

/// Wake only the addressed worker. The tick also covers startup, permission
/// changes and a missed notification. Neither path cancels a framed read.
pub(super) async fn next_control(
    changes: &mut broadcast::Receiver<String>,
    tick: &mut Interval,
    job: &str,
) {
    loop {
        tokio::select! {
            _ = tick.tick() => return,
            signal = changes.recv() => match signal {
                Ok(id) if id != job => continue,
                _ => return,
            }
        }
    }
}

impl Remote {
    pub(super) fn track_instruction(&mut self, job: &str, receipt: &Value) -> Result<()> {
        let accepted: toryo_core::AgentInputReceipt =
            serde_json::from_value(receipt["accepted"].clone())?;
        ensure!(
            accepted.job.0 == job,
            "Worker input receipt for a different job"
        );
        let id = accepted.input.0;
        ensure!(id > 1, "Invalid follow-up input ID");
        if !self.pending_instructions.contains(&id) {
            self.pending_instructions.push(id);
        }
        Ok(())
    }

    pub(super) fn missing_instructions(&self) -> bool {
        !self.pending_instructions.is_empty() || !self.undelivered_instructions.is_empty()
    }

    pub(super) fn input_delivery(&mut self, job: &str, id: u64, delivery: &Value) -> Option<Event> {
        // Ignore the initial instruction, answers and approvals. Replayed events
        // and overlapping status polls must produce at most one update per ID.
        let index = self
            .pending_instructions
            .iter()
            .position(|&input| input == id)?;
        let state = match delivery["state"].as_str()? {
            "delivered" => "delivered",
            "undelivered" => {
                self.undelivered_instructions.push(id);
                "undelivered"
            }
            _ => return None,
        };
        self.pending_instructions.remove(index);
        Some(Event::Progress {
            text: format!("Worker {job} · follow-up {id} · {state}"),
            worker_report: None,
        })
    }

    pub(super) fn reconcile_inputs(&mut self, job: &str, status: &Value) -> Vec<Event> {
        if self.pending_instructions.is_empty()
            || status["job"]["id"].as_str() != self.job.as_deref()
        {
            return Vec::new();
        }
        self.pending_instructions
            .clone()
            .into_iter()
            .filter_map(|id| self.input_delivery(job, id, &status["inputs"][id.to_string()]))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{jobs::project_progress, store::Store};
    use serde_json::json;

    fn remote() -> Result<Remote> {
        Ok(serde_json::from_value(json!({
            "host":"host","request":"r","input":{},"job":"remote","output":""
        }))?)
    }

    #[test]
    fn delivery_matches_a_receipt_only_once_even_after_replay() -> Result<()> {
        let mut worker = remote()?;
        assert!(worker
            .track_instruction("remote", &json!({"accepted":{"job":"wrong","input":2}}))
            .is_err());
        worker.track_instruction("remote", &json!({"accepted":{"job":"remote","input":2}}))?;
        worker.track_instruction("remote", &json!({"accepted":{"job":"remote","input":4}}))?;
        let mut worker: Remote = serde_json::from_str(&serde_json::to_string(&worker)?)?;
        let accepted = json!({"type":"input","input":2,"delivery":{"state":"accepted"}});
        assert!(project_progress(&mut worker, "local", 1, &accepted)?
            .unwrap()
            .is_empty());
        let delivered = json!({"type":"input","input":2,"delivery":{"state":"delivered"}});
        assert_eq!(
            project_progress(&mut worker, "local", 2, &delivered)?
                .unwrap()
                .len(),
            1
        );
        assert!(project_progress(&mut worker, "local", 2, &delivered)?.is_none());
        let mut status = json!({"job":{"id":"other"},"inputs":{
            "2":{"state":"delivered"},"3":{"state":"undelivered"},"4":{"state":"delivered"}
        }});
        assert!(worker.reconcile_inputs("local", &status).is_empty());
        assert_eq!(worker.pending_instructions, [4]);
        status["job"]["id"] = json!("remote");
        assert_eq!(worker.reconcile_inputs("local", &status).len(), 1);
        assert!(!worker.missing_instructions());
        assert!(worker.reconcile_inputs("local", &status).is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn undelivered_or_unsent_change_keeps_todo_open_after_reconnect() -> Result<()> {
        for state in ["unsent", "accepted", "undelivered", "delivered"] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("db");
            let db = Store::open(&path)?;
            let thread = db.create("Thread")?.id;
            db.admit(&thread, "post", "Start A")?;
            let todo = db.todo_add(&thread, "A")?;
            let (id, _) = db.delegate(
                &thread,
                "workspace",
                &json!({"instruction":"A","closes":[todo]}),
                1,
            )?;
            let mut signals = db.subscribe_worker_controls();
            db.message_worker(&thread, &id, "Revise A")?;
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
            tick.tick().await;
            tokio::time::timeout(
                std::time::Duration::from_secs(1),
                next_control(&mut signals, &mut tick, &id),
            )
            .await?;
            let mut worker = remote()?;
            let job = db.active_workers()?.pop().unwrap();
            let (message, _) = db.next_worker_message(&id)?.unwrap();
            if state != "unsent" {
                worker
                    .track_instruction("remote", &json!({"accepted":{"job":"remote","input":2}}))?;
                db.worker_message_sent(&job, message, &serde_json::to_string(&worker)?)?;
            }
            drop(db);
            let db = Store::open(&path)?;
            let job = db.active_workers()?.pop().unwrap();
            assert_eq!(db.next_worker_message(&id)?.is_some(), state == "unsent");
            if let Some(saved) = &job.remote {
                worker = serde_json::from_str(saved)?;
                assert!(worker.missing_instructions());
                worker.input_delivery(&id, 2, &json!({"state":state}));
            }
            worker.input_closed = true;
            db.checkpoint_worker(&job, Some(&serde_json::to_string(&worker)?), &[])?;
            let status = serde_json::to_value(db.worker_status(&thread, Some(&id))?)?;
            let counts = &status[0]["followups"];
            assert_eq!(counts["unsent"], u64::from(state == "unsent"));
            assert_eq!(counts["pending"], u64::from(state == "accepted"));
            assert_eq!(counts["undelivered"], u64::from(state == "undelivered"));
            assert!(db.message_worker(&thread, &id, "Too late").is_err());
            db.finish_worker(&job, "completed", "A", None, None, None)?;
            let items = db.todo_list(&thread, false)?;
            assert_eq!(items.is_empty(), state == "delivered", "{state}");
            if let Some(item) = items.first() {
                assert!(item
                    .evidence
                    .as_deref()
                    .unwrap()
                    .contains("Follow-up delivery incomplete"));
            }
        }
        Ok(())
    }
}
