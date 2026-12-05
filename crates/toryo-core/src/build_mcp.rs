//! Single-job, single-tool MCP endpoint. The submitted argv is fixed by the owner.
#[cfg(all(windows, test))]
mod windows_tests;

use crate::agent::{AgentCommand, AgentRun};
use crate::store::JobEntry;
use crate::*;
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use rand::Rng;
use serde_json::{json, Value};
use tokio::net::TcpListener;

#[derive(Clone)]
struct BuildTool {
    inner: Arc<Inner>,
    entry: JobEntry,
    test: TestSpec,
    stop: StopToken,
    allow_network: bool,
    bearer: String,
}

pub(crate) struct Server {
    pub connection: AgentMcpConnection,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    pub(crate) async fn bind(
        run: &AgentRun<'_>,
        command: &AgentCommand,
        test: &TestSpec,
    ) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| e.to_string())?;
        let url = format!(
            "http://{}/mcp",
            listener.local_addr().map_err(|e| e.to_string())?
        );
        let bearer = format!(
            "{:032x}{:032x}",
            rand::thread_rng().gen::<u128>(),
            rand::thread_rng().gen::<u128>()
        );
        let state = BuildTool {
            inner: run.inner.clone(),
            entry: run.entry.clone(),
            test: test.clone(),
            stop: run.stop.clone(),
            allow_network: command.grant.permissions.allow_network,
            bearer: bearer.clone(),
        };
        let app = Router::new().route("/mcp", post(handle)).with_state(state);
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            connection: AgentMcpConnection { url, bearer },
            task,
        })
    }
}

async fn handle(
    State(tool): State<BuildTool>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        != Some(&tool.bearer)
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(id) = input.get("id") else {
        return StatusCode::ACCEPTED.into_response();
    };
    let result = match input["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion":input["params"]["protocolVersion"], "capabilities":{"tools":{}},
            "serverInfo":{"name":"toryo","version":env!("CARGO_PKG_VERSION")}
        }),
        Some("ping") => json!({}),
        Some("tools/list") => json!({"tools":[{"name":"run_tests",
            "description":"Run the owner-selected tests on a copy of this job's current files in the shared build environment.",
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false}}]}),
        Some("tools/call") if input["params"]["name"] == "run_tests" => {
            let inner = tool.inner.clone();
            let job = tool.entry.job.id.clone();
            let report = tokio::task::spawn_blocking(move || {
                let dir = tool.inner.store.job(&tool.entry);
                tool.inner.test_tree(&tool.entry, &dir.join("work"), &dir.join("tests"), &tool.test, &tool.stop, tool.allow_network)
            }).await;
            let (failed, message) = match report {
                Ok(Ok(report)) => {
                    let result = (!report.passed, json!(report).to_string());
                    match inner.record_configured_test(&job, Some(report)) {
                        Ok(()) => result,
                        Err(error) => (true, error.to_string()),
                    }
                }
                error => {
                    let _ = inner.record_configured_test(&job, None);
                    let message = match error {
                        Ok(Err(error)) => error.to_string(),
                        Err(error) => error.to_string(),
                        Ok(Ok(_)) => unreachable!("build report handled above"),
                    };
                    (true, message)
                }
            };
            json!({"content":[{"type":"text","text":message}],"isError":failed})
        }
        _ => return Json(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unknown MCP operation"}})).into_response()
    };
    Json(json!({"jsonrpc":"2.0","id":id,"result":result})).into_response()
}
