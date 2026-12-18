//! Bind exactly one real worker to a research handoff. Commit the question,
//! turn, queue entry and closed desk turn together so a crash cannot launch
//! a second front desk request or leave a posted but unqueued instruction.
use super::*;
use fuzukue_server_protocol::research_desk::PlanDispatch;

impl Store {
    pub(crate) fn plan_permission(&self, thread: &str) -> Result<PermissionMode> {
        self.read(|conn| permission_mode(conn, thread))
    }

    pub(crate) fn dispatch_step(&self, thread: &str, step: &PlanDispatch) -> Result<Admission> {
        let id = &step.request_id;
        let dest = &step.destination;
        let spec = serde_json::json!({
            "instruction":step.instruction, "workspace":dest.workspace,
            "role":dest.role, "proposal":dest,
        });
        self.write(|tx| {
            if title(tx, thread)?.is_none() {
                return Ok(Admission::Missing);
            }
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM research_plan_stops WHERE thread_id=?1 AND request_id=?2)",
                params![thread, id], |r| r.get::<_, bool>(0),
            )? || permission_mode(tx, thread)? != dest.permission {
                return Ok(Admission::Conflict);
            }
            if lookup(tx, thread, id)?.is_some() {
                // Neither an ordinary question nor a differently scoped job
                // can be replayed as this dispatch.
                let cursor: Option<i64> = tx.query_row(
                    "SELECT j.origin FROM worker_jobs j JOIN turns t
                     ON t.thread_id=j.thread_id AND t.cursor=j.origin
                     JOIN research_handoffs h USING(thread_id,cursor)
                     WHERE j.thread_id=?1 AND t.request_id=?2 AND h.question_id=?2
                     AND j.workspace=?3 AND j.spec=?4",
                    params![thread,id,dest.workspace,serde_json::to_string(&spec)?],
                    |r| r.get(0),
                ).optional()?;
                return Ok(cursor.map_or(Admission::Conflict, |c| Admission::Replay(c as u64)));
            }
            if desk_busy(tx, thread)? {
                return Ok(Admission::Busy);
            }
            let content = QuestionContent {
                text: step.instruction.clone(), open_points: vec![], sources: vec![],
                reviewed_through: 0, archived: false,
            };
            tx.execute("INSERT INTO research_questions VALUES (?1, ?2, 1, ?3)",
                params![thread, id, serde_json::to_string(&content)?])?;
            let admission = admit_message(tx, thread, id, &step.instruction, &[], Some((id, 1)))?;
            let Admission::New(origin) = admission else { bail!("Request ID collision") };
            jobs::delegate_tx(tx, thread, &dest.workspace, &spec, dest.limit, true, Some(dest.selection.model.clone()))?;
            tx.execute("UPDATE turns SET finished=1 WHERE thread_id=?1 AND cursor=?2", params![thread, origin as i64])?;
            let end = append(tx, thread, &EventBody::TurnFinished { outcome: "completed".into() })?;
            link_turn(tx, thread, origin as i64, origin as i64, end)?;
            Ok(admission)
        })
    }

    // A stop may race a lost dispatch receipt. Keep a tombstone even if
    // cancellation arrived first. Never cancel another turn in the chat.
    pub(crate) fn cancel_step(&self, thread: &str, id: &str) -> Result<u64> {
        self.write(|tx| {
            tx.execute("INSERT OR IGNORE INTO research_plan_stops VALUES (?1, ?2)", params![thread, id])?;
            let job = tx.query_row(
                "SELECT j.id,j.origin,j.outcome IS NULL FROM worker_jobs j JOIN turns t
                 ON j.thread_id=t.thread_id AND j.origin=t.cursor
                 WHERE j.thread_id=?1 AND t.request_id=?2 AND json_type(j.spec,'$.proposal')='object'",
                params![thread,id], |r| Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,bool>(2)?)),
            ).optional()?;
            let Some((job, cursor, active)) = job else { return Ok(0) };
            if active {
                jobs::cancel_tx(tx, thread, &job)?;
            }
            Ok(cursor as u64)
        })
    }
}
