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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoId { id: i64 }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoText { text: String }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoEdit { id: i64, text: String }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoState { id: i64, state: String, evidence: Option<String> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoList { #[serde(default)] include_done: bool }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoSpec { id: i64, spec: String, waiting: bool }

pub(crate) fn call(server: &Server, thread: &str, name: &str, args: Value) -> Result<Value> {
    let store = &server.store;
    match name {
        "todo_list" => {
            let input: TodoList = serde_json::from_value(args)?;
            Ok(serde_json::to_value(store.todo_list(thread, input.include_done)?)?)
        }
        "todo_add" => {
            let input: TodoText = serde_json::from_value(args)?;
            let id = store.todo_add(thread, &input.text)?;
            server.announce_changes();
            Ok(json!({"id": id}))
        }
        "todo_edit" => {
            let input: TodoEdit = serde_json::from_value(args)?;
            store.todo_edit(thread, input.id, &input.text)?;
            server.announce_changes();
            Ok(json!({"updated": true}))
        }
        "todo_set_state" => {
            let input: TodoState = serde_json::from_value(args)?;
            store.todo_state(thread, input.id, &input.state, input.evidence.as_deref())?;
            server.announce_changes();
            Ok(json!({"updated": true}))
        }
        "todo_set_spec" => {
            let input: TodoSpec = serde_json::from_value(args)?;
            store.todo_spec(thread, input.id, &input.spec, input.waiting)?;
            server.announce_changes();
            Ok(json!({"updated": true}))
        }
        "todo_remove" => {
            let input: TodoId = serde_json::from_value(args)?;
            store.todo_remove(thread, input.id)?;
            server.announce_changes();
            Ok(json!({"removed": true}))
        }
        "delegate" => {
            let spec: Delegate = serde_json::from_value(args)?;
            check_text(&spec.instruction)?;
            let route = server.settings.workspace(spec.workspace.as_deref())?;
            if let Some(generation) = &spec.generation {
                ensure!(generation.is_valid(), "Invalid document generation paths or main document");
                let turn = store.active_turn(thread)?.context("No active desk turn")?;
                ensure!(
                    route.writable && !matches!(turn.permission_mode,
                        fuzukue_server_protocol::PermissionMode::Confirm | fuzukue_server_protocol::PermissionMode::Plan),
                    "Document generation requires a writable workspace and permission mode"
                );
            }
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
        tool("consult", "Consult a strong independent model read-only before new or changed features and for important design forks. Include the question, relevant decisions and known code facts. Returns advice, not an authorization to act.", json!({"question":string}), &["question"], true),
        tool("todo_list", "List this thread's open TODOs. Set include_done to read history.", json!({"include_done":{"type":"boolean"}}), &[], true),
        tool("todo_add", "Add actionable work from the conversation without asking first. Check the existing list to avoid duplicates. Human-only checks belong in chat, not this list.", json!({"text":string}), &["text"], false),
        tool("todo_edit", "Edit a TODO in this thread.", json!({"id":{"type":"integer"},"text":string}), &["id","text"], false),
        tool("todo_set_state", "Set a TODO to todo, doing, or done. Mark done only after verification and supply a short evidence note.", json!({"id":{"type":"integer"},"state":{"type":"string","enum":["todo","doing","done"]},"evidence":string}), &["id","state"], false),
        tool("todo_set_spec", "Store the short agreed specification and whether the item awaits the user's answer.", json!({"id":{"type":"integer"},"spec":string,"waiting":{"type":"boolean"}}), &["id","spec","waiting"], false),
        tool("todo_remove", "Remove a TODO only when explicitly requested by the user; completing work uses todo_set_state instead.", json!({"id":{"type":"integer"}}), &["id"], false),
        tool(
            "delegate",
            "Queue a project job and return its job ID immediately. Use the configured workspace, model, effort, and skills unless you need to select them. Finish the current turn normally. A later turn will report the outcome.",
            json!({
                 "instruction":string,"workspace":string,"skills":{"type":"array","items":string},
                 "model":string,"effort":string,
                 "generation":{"type":"object","properties":{
                     "paths":{"type":"array","items":string,"minItems":1,"maxItems":32},
                     "main_path":string,
                     "main_explicit":{"type":"boolean"}
                 },"required":["paths"],"additionalProperties":false}
             }),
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
