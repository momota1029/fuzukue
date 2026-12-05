use super::{Delegate, catalog};
use crate::service::Server;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobId {
    job_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    job_id: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    prompt_id: String,
    text: String,
}

pub(crate) fn call(server: &Server, thread: &str, name: &str, args: Value) -> Result<Value> {
    let store = &server.store;
    match name {
        "delegate" => {
            let spec: Delegate = serde_json::from_value(args)?;
            check_text(&spec.instruction)?;
            let route = server.settings.workspace(spec.workspace.as_deref())?;
            let available = catalog(server, route)?;
            for skill in &spec.skills {
                ensure!(
                    available.contains_key(skill),
                    "Unknown project skill {skill}"
                );
            }
            let (id, created) = store.delegate(
                thread,
                route.name(),
                &serde_json::to_value(&spec)?,
                server.settings.max_active_jobs_per_thread,
            )?;
            if created {
                server.announce_changes();
            }
            Ok(json!({"job_id":id, "created":created}))
        }
        "list_jobs" => Ok(serde_json::to_value(store.worker_status(thread, None)?)?),
        "job_status" => {
            let JobId { job_id } = serde_json::from_value(args)?;
            let job = store
                .worker_status(thread, Some(&job_id))?
                .pop()
                .context("Unknown job in this thread")?;
            Ok(serde_json::to_value(job)?)
        }
        "message_worker" => {
            let Message { job_id, text } = serde_json::from_value(args)?;
            check_text(&text)?;
            store.message_worker(thread, &job_id, &text)?;
            server.notify_jobs();
            Ok(json!({"job_id":job_id, "queued":true}))
        }
        "answer_worker" => {
            let Answer { prompt_id, text } = serde_json::from_value(args)?;
            check_text(&text)?;
            ensure!(
                matches!(
                    store.answer_worker(thread, &prompt_id, &text)?,
                    crate::store::Action::Accepted(_)
                ),
                "No matching open worker question in this thread"
            );
            server.announce_changes();
            Ok(json!({"prompt_id":prompt_id, "accepted":true}))
        }
        "cancel_job" => {
            let JobId { job_id } = serde_json::from_value(args)?;
            store.cancel_worker(thread, &job_id)?;
            server.notify_jobs();
            Ok(json!({"job_id":job_id, "cancellation_requested":true}))
        }
        _ => bail!("Unknown front desk tool"),
    }
}

fn check_text(text: &str) -> Result<()> {
    ensure!(
        !text.trim().is_empty() && text.len() <= 64 * 1024,
        "Supply 1 to 65536 bytes of text"
    );
    Ok(())
}

pub(crate) fn definitions() -> Vec<Value> {
    let string = json!({"type":"string"});
    let tool = |name: &str,
                description: &str,
                properties: Value,
                required: &[&str],
                read_only: bool| {
        json!({
            "name":name, "description":description,
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
            "annotations":{"readOnlyHint":read_only,"destructiveHint":name == "cancel_job","openWorldHint":false}
        })
    };
    vec![
        tool(
            "delegate",
            "Queue a project job and return its job ID immediately. Use the configured workspace, model, effort, and skills unless you need to select them. Finish the current turn normally. A later turn will report the outcome.",
            json!({"instruction":string,"workspace":string,"skills":{"type":"array","items":string},"model":string,"effort":string}),
            &["instruction"],
            false,
        ),
        tool(
            "list_jobs",
            "List delegated jobs in the current thread.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "job_status",
            "Get a delegated job's state and open prompts.",
            json!({"job_id":string}),
            &["job_id"],
            true,
        ),
        tool(
            "message_worker",
            "Send a follow-up instruction to a running or queued job. Toryo can process it after the current worker turn.",
            json!({"job_id":string,"text":string}),
            &["job_id", "text"],
            false,
        ),
        tool(
            "answer_worker",
            "Answer an open worker question using the prompt ID. Native approvals use the user's approval card.",
            json!({"prompt_id":string,"text":string}),
            &["prompt_id", "text"],
            false,
        ),
        tool(
            "cancel_job",
            "Request cancellation of an active delegated job.",
            json!({"job_id":string}),
            &["job_id"],
            false,
        ),
    ]
}
