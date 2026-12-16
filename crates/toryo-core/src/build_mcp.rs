//! Job-scoped worker reports and optional owner-selected tests.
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

pub(crate) const REPORT_INSTRUCTIONS: &str = "Call report_milestone at meaningful milestones. \
Call report_outcome exactly once when you finish the job, before your final response, including \
when no changes were needed (no_change) or work failed (failed, with a reason). Use a unique \
request_id for each report and reuse it if you retry that report. Give a short summary and an \
evidence list of {kind, id} references, or an empty list when no evidence is available.";

#[derive(Clone)]
struct BuildTool {
    // Cloned by every request for one job attempt. Other jobs keep their
    // independent build slots and candidate verification is never skipped.
    running: Arc<tokio::sync::Mutex<()>>,
    inner: Arc<Inner>,
    entry: JobEntry,
    test: TestSpec,
    stop: StopToken,
    allow_network: bool,
}

#[derive(Clone)]
struct WorkerTools {
    inner: Arc<Inner>,
    job: JobId,
    build: Option<BuildTool>,
    bearer: String,
}

pub(crate) struct Server {
    pub connection: AgentMcpConnection,
    pub tools: Vec<String>,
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
        test: Option<&TestSpec>,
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
        let build = test.map(|test| BuildTool {
            running: Arc::default(),
            inner: run.inner.clone(),
            entry: run.entry.clone(),
            test: test.clone(),
            stop: run.stop.clone(),
            allow_network: command.grant.permissions.allow_network,
        });
        let tools = tool_catalog(test)
            .into_iter()
            .map(|tool| tool["name"].as_str().expect("tool name").to_owned())
            .collect();
        let state = WorkerTools {
            inner: run.inner.clone(),
            job: run.entry.job.id.clone(),
            build,
            bearer: bearer.clone(),
        };
        let app = Router::new().route("/mcp", post(handle)).with_state(state);
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            connection: AgentMcpConnection { url, bearer },
            tools,
            task,
        })
    }
}

fn tool_catalog(test: Option<&TestSpec>) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name":"report_milestone",
            "description":"Record a meaningful milestone for this job attempt. Supply both step and total or omit both.",
            "inputSchema":{"type":"object","additionalProperties":false,
                "required":["request_id","message"],"properties":{
                    "request_id":{"type":"string","minLength":1},"message":{"type":"string","minLength":1},
                    "step":{"type":"integer","minimum":0},"total":{"type":"integer","minimum":0}
                }}
        }),
        json!({
            "name":"report_outcome",
            "description":"Record the final outcome for this job attempt. Failed requires a reason.",
            "inputSchema":{"type":"object","additionalProperties":false,
                "required":["request_id","outcome","summary","evidence"],"properties":{
                    "request_id":{"type":"string","minLength":1},
                    "outcome":{"type":"string","enum":["succeeded","failed","no_change","cancelled"]},
                    "summary":{"type":"string","minLength":1},"reason":{"type":"string"},
                    "commit_subject":{"type":"string","description":"For saved changes, propose a concise English Git commit subject in the imperative, up to 72 characters. An explicit delegated commit message takes precedence."},
                    "evidence":{"type":"array","items":{"type":"object","additionalProperties":false,
                        "required":["kind","id"],"properties":{"kind":{"type":"string","minLength":1},"id":{"type":"string","minLength":1}}}}
                }}
        }),
    ];
    if let Some(test) = test {
        tools.push(json!({"name":"run_tests",
            "description":format!(
                "Run the owner-selected tests on a copy of this job's current files in the shared build environment. \
                 Command timeout is {} ms, excluding the build queue and source copy.", test.timeout
            ),
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false}}));
    }
    tools
}

#[test]
fn run_tests_discloses_the_pinned_timeout_without_an_override() {
    let test = TestSpec {
        argv: vec!["check".into()],
        timeout: 600,
    };
    assert!(!tool_catalog(None).iter().any(|tool| tool["name"] == "run_tests"));
    let tools = tool_catalog(Some(&test));
    let tool = tools.iter().find(|tool| tool["name"] == "run_tests").unwrap();
    assert!(tool["description"].as_str().unwrap().contains("600 ms"));
    assert_eq!(tool["inputSchema"]["properties"], json!({}));
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
}

async fn handle(
    State(tools): State<WorkerTools>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        != Some(&tools.bearer)
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(id) = input.get("id") else {
        return StatusCode::ACCEPTED.into_response();
    };
    let result = match (input["method"].as_str(), input["params"]["name"].as_str()) {
        (Some("initialize"), _) => json!({
            "protocolVersion":input["params"]["protocolVersion"], "capabilities":{"tools":{}},
            "serverInfo":{"name":"toryo","version":env!("CARGO_PKG_VERSION")}
        }),
        (Some("ping"), _) => json!({}),
        (Some("tools/list"), _) => {
            json!({"tools":tool_catalog(tools.build.as_ref().map(|build| &build.test))})
        }
        (Some("tools/call"), Some(name @ ("report_milestone" | "report_outcome"))) => {
            let name = name.to_owned();
            let args = input["params"]["arguments"].clone();
            let report = tokio::task::spawn_blocking(move || {
                tools.inner.record_worker_report(&tools.job, &name, &args)
            })
            .await
            .unwrap_or_else(|_| Err(Error::Unavailable.into()));
            let (failed, content) = match report {
                Ok(()) => (false, json!({"accepted":true})),
                Err(error) => (true, json!({"code":error.code(),"message":error.to_string()})),
            };
            json!({"content":[{"type":"text","text":content.to_string()}],"isError":failed})
        }
        (Some("tools/call"), Some("run_tests")) if tools.build.is_some() => {
            run_tests(tools.build.expect("run_tests is enabled")).await
        }
        _ => return Json(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unknown MCP operation"}})).into_response(),
    };
    Json(json!({"jsonrpc":"2.0","id":id,"result":result})).into_response()
}

fn admit_test(running: Arc<tokio::sync::Mutex<()>>) -> Result<tokio::sync::OwnedMutexGuard<()>, Value> {
    // A second call could see different files. Never reuse a pass from the
    // first one, or enqueue another copy while the first call still runs.
    running.try_lock_owned().map_err(|_| json!({"isError":true, "content":[{"type":"text","text":
        "Tests are already running for this job. Wait for that result. If files changed, run tests again afterwards."}]}))
}

#[test]
fn duplicate_test_skips_only_the_same_inflight_job() {
    let running: Arc<tokio::sync::Mutex<()>> = Arc::default();
    let guard = admit_test(running.clone()).unwrap();
    let duplicate = admit_test(running.clone()).unwrap_err();
    assert_eq!(duplicate["isError"], true);
    assert!(admit_test(Arc::default()).is_ok());
    drop(guard);
    assert!(admit_test(running).is_ok());
}

async fn run_tests(tool: BuildTool) -> Value {
    let guard = match admit_test(tool.running.clone()) {
        Ok(guard) => guard,
        Err(message) => return message,
    };
    let inner = tool.inner.clone();
    let job = tool.entry.job.id.clone();
    let task = tokio::task::spawn_blocking(move || {
        // A disconnected client must not release the slot mid-build.
        let _guard = guard;
        let dir = tool.inner.store.job(&tool.entry);
        let report = tool.inner.test_tree(
            &tool.entry,
            &dir.join("work"),
            &dir.join("tests"),
            &tool.test,
            &tool.stop,
            tool.allow_network,
        ).map(|(report, _copy)| report);
        let result = match &report {
            Ok(report) => (!report.passed, json!(report).to_string()),
            Err(error) => (true, error.to_string()),
        };
        tool.inner.record_configured_test(&tool.entry.job.id, report.ok())?;
        Ok::<_, Error>(result)
    }).await;
    let (failed, message) = match task {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => (true, error.to_string()),
        Err(error) => {
            let _ = tokio::task::spawn_blocking(move || inner.record_configured_test(&job, None)).await;
            (true, error.to_string())
        }
    };
    json!({"content":[{"type":"text","text":message}],"isError":failed})
}
