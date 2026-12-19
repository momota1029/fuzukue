mod fixture_github;

use fuzukue_server::service::FixtureEditorTabs;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use fuzukue_server_protocol::{
    negotiation::{self, Hello}, DocumentCreation, Event, EventBody as E, Pending, PromptKind, Request as Q, Response as R,
    ConversationBackend, ConversationModelOption, ConversationModelSelection, ModelRole, Thread, ThreadSummary,
};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum CaptureRequest {
    FixtureExpireEditorTab { tab: fuzukue_server_protocol::EditorTab },
    FixtureFinishDevelopment { thread_id: String },
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct State {
    next_id: u64,
    #[serde(default)]
    chat_defaults: fuzukue_server_protocol::ChatDefaults,
    threads: Vec<Thread>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rate_limits: Vec<fuzukue_server_protocol::rate_limits::RateLimits>,
    #[serde(default)]
    models: std::collections::HashMap<String, String>,
    #[serde(default)]
    role_models: std::collections::HashMap<String, std::collections::BTreeMap<ModelRole, ConversationModelSelection>>,
}

fn emit(t: &mut Thread, body: E) -> u64 {
    let cursor = t.events.len() as u64 + 1;
    t.events.push(Event { cursor, body });
    cursor
}
fn error(code: &str, message: &str) -> R {
    R::Error {
        code: code.into(),
        message: message.into(),
    }
}
fn fixture_role_models(s: &State, thread: Option<&str>, discover: bool) -> R {
    let global = s.role_models.get("");
    let defaults = ModelRole::ALL.into_iter().map(|role| {
        let selection = global.and_then(|settings| settings.get(&role)).cloned().unwrap_or_else(|| {
            ConversationModelSelection {
                automatic: false,
                fast: Default::default(),
                backend: Some(ConversationBackend::Codex),
                model: if role == ModelRole::Consult { "fixture-consult" } else { "fixture-model" }.into(),
                effort: None,
            }
        });
        (role, selection)
    }).collect();
    let mut overrides = thread.and_then(|thread| s.role_models.get(thread)).cloned().unwrap_or_default();
    if let Some(model) = thread.and_then(|thread| s.models.get(thread)) {
        overrides.entry(ModelRole::Front).or_insert_with(|| ConversationModelSelection {
            automatic: false,
            fast: Default::default(),
            backend: Some(ConversationBackend::Codex),
            model: model.clone(),
            effort: None,
        });
    }
    let catalog = discover.then(|| ["fixture-model", "fixture-consult"].into_iter().map(|model| {
        ConversationModelOption {
            supports_fast: model == "fixture-consult",
            backend: ConversationBackend::Codex,
            model: model.into(),
            label: model.into(),
            efforts: vec!["low".into(), "high".into()],
        }
    }).collect());
    R::RoleModelSettings { defaults, overrides, catalog }
}

fn handle(s: &mut State, q: Q) -> R {
    if let Some(response) = fixture_github::handle(&q) {
        return response;
    }
    match q {
        Q::GetRateLimits => R::RateLimits { providers: s.rate_limits.clone() },
        Q::ReconnectBackend { thread_id, .. } => R::Accepted { thread_id, cursor: 0 },
        Q::GetChatDefaults => R::ChatDefaults { settings: s.chat_defaults },
        Q::SetChatDefaults { default_permission_mode, max_active_jobs_per_thread, toryo_slots_per_workspace } => {
            if toryo_slots_per_workspace.is_some_and(|slots| {
                !fuzukue_server_protocol::TORYO_SLOTS_PER_WORKSPACE_RANGE.contains(&slots)
            }) {
                return error("invalid_request", "The workspace slot count must be between 1 and 8");
            }
            if let Some(limit) = max_active_jobs_per_thread {
                if !fuzukue_server_protocol::ACTIVE_JOB_LIMIT_RANGE.contains(&limit) {
                    return error("invalid_request", "The active job limit must be between 1 and 16");
                }
                s.chat_defaults.max_active_jobs_per_thread = limit;
            }
            if let Some(slots) = toryo_slots_per_workspace {
                s.chat_defaults.toryo_slots_per_workspace = slots;
            }
            if let Some(mode) = default_permission_mode {
                s.chat_defaults.default_permission_mode = mode;
            }
            R::ChatDefaults { settings: s.chat_defaults }
        }
        Q::GetRoleModelSettings { thread_id, discover } => fixture_role_models(s, thread_id.as_deref(), discover),
        Q::SetRoleModel { thread_id, role, selection } => {
            if let Some(thread) = thread_id.as_ref().filter(|_| role == ModelRole::Front) {
                if let Some(choice) = &selection {
                    s.models.insert(thread.clone(), choice.model.clone());
                } else {
                    s.models.remove(thread);
                }
            }
            let models = s.role_models.entry(thread_id.clone().unwrap_or_default()).or_default();
            if let Some(choice) = selection {
                models.insert(role, choice);
            } else {
                models.remove(&role);
            }
            fixture_role_models(s, thread_id.as_deref(), false)
        }
        Q::GetConversationModelChoices { thread_id } => R::ConversationModelChoices {
            models: vec!["fixture-model".into(), "fixture-consult".into()],
            model: s.models.get(&thread_id).cloned(),
            default: "fixture-model".into(),
            current: None,
            claude_image_limit: None,
        },
        Q::GetConversationModel { thread_id } => R::ConversationModel {
            model: s.models.get(&thread_id).cloned(),
            default: "fixture-model".into(),
        },
        Q::SetConversationModel { thread_id, model } => {
            let Some(thread) = s.threads.iter().find(|thread| thread.id == thread_id) else {
                return error("unknown_thread", "Unknown fixture thread");
            };
            if thread.active {
                return error("turn_active", "The fixture turn is active");
            }
            if let Some(model) = &model {
                s.models.insert(thread_id, model.clone());
            } else {
                s.models.remove(&thread_id);
            }
            R::ConversationModel { model, default: "fixture-model".into() }
        }
        Q::ListReferenceFolders => R::ReferenceFolders { folders: Vec::new() },
        Q::AddReferenceFolder { folder } => R::ReferenceFolders { folders: vec![folder] },
        Q::AddDevelopmentEnvironment { .. } => R::DevelopmentEnvironmentAdded,
        Q::ListGitHistory { skip, .. } => R::GitHistory {
            commits: (skip..400).take(128).map(|n| fuzukue_server_protocol::HistoryCommit {
                hash: format!("{n:07x}{:033x}", 0),
                subject: format!("Fixture commit {n}"),
                timestamp: 1_799_000_000 - n as i64 * 60,
            }).collect(),
            github_url: Some("https://github.com/example/dogfood".into()),
        },
        Q::GetChatModels => R::ChatModels { front: "fixture-model".into(), workers: Vec::new() },
        Q::GetResult {
            thread_id,
            result_id,
        } => {
            let linked = s.threads.iter().find(|t| t.id == thread_id).is_some_and(|t|
                t.events.iter().any(|e| matches!(&e.body, E::ResultLinked { result_id: id, .. } if id == &result_id))
            );
            if linked && (result_id == "fixture-result" || std::env::var_os("FUZUKUE_SHOT_RESEARCH").is_some()) {
                if let Some(t) = s.threads.iter().find(|t| t.id == thread_id) {
                    for event in &t.events {
                        if let E::Progress { worker_report: Some(fuzukue_server_protocol::WorkerReport::Outcome {
                            job_id, summary, evidence, outcome, ..
                        }), .. } = &event.body {
                            if job_id != &result_id || !evidence.iter().any(|e| e.kind == "brief_sha256") {
                                continue;
                            }
                            let digest = &evidence[0].id;
                            let instruction = t.events.iter().find_map(|e| match &e.body {
                                E::UserMessage { text, .. } if text.ends_with(digest) => Some(text),
                                _ => None,
                            });
                            return R::Result { result: serde_json::json!({
                                "requested":{"workspace":"guide", "permissions":{"mode":"ReadOnly","allow_network":false},
                                    "instruction":serde_json::json!({"command":instruction}).to_string()},
                                "outcome":"no_change", "job":{"job":digest, "end":{"Exit":0},
                                    "worker_reports":{"outcome":{"outcome":outcome,"summary":summary,"evidence":evidence}}}
                            }) };
                        }
                    }
                }
                let content = if std::env::var_os("FUZUKUE_SHOT_DESK_PATH").is_some()
                    || std::env::var("FUZUKUE_SHOT_RESEARCH").as_deref() == Ok("parallel") {
                    s.threads.iter().find(|t| t.id == thread_id).and_then(|t|
                        t.events.iter().find_map(|e| match &e.body {
                            E::Progress { worker_report: Some(fuzukue_server_protocol::WorkerReport::Outcome {
                                job_id, summary, ..
                            }), .. } if job_id == &result_id => Some(summary.as_str()),
                            _ => None,
                        })
                    )
                } else {
                    Some("Fixture result content")
                };
                R::Result {
                    result: serde_json::json!({"content": content}),
                }
            } else {
                error("not_found", "Result not found")
            }
        }
        Q::WatchOpenWork { thread_id } => R::OpenWork {
            thread_id,
            work: serde_json::json!({"todos": [], "jobs": []}),
        },
        Q::ListEditorTabs | Q::OpenEditorTab { .. } | Q::CloseEditorTab { .. }
        | Q::RestoreEditorTab { .. } | Q::SubscribeEditorTab { .. }
        | Q::WatchEditorTabOpenWork { .. } | Q::WatchEditorTabDrafts { .. }
        | Q::CloseEditorTabDraftSession { .. } | Q::SetEditorTabPinned { .. }
        | Q::EditorTabDraftCheck { .. } | Q::SyncEditorTabDrafts { .. } | Q::RecordEditorTabUse { .. } =>
            error("unsupported", "Editor tab lifecycle requires the regular server"),
        Q::ExternalEvent { thread_id, idempotency_key, text } => {
            let Ok(creation) = serde_json::from_str::<DocumentCreation>(&text) else {
                return error("invalid_request", "Invalid document creation fixture");
            };
            if creation.conversation_id != thread_id || creation.event_id != idempotency_key {
                return error("invalid_request", "Document creation fixture identity mismatch");
            }
            let Some(thread) = s.threads.iter_mut().find(|thread| thread.id == thread_id) else {
                return error("not_found", "Thread not found");
            };
            if !thread.events.iter().any(|event| matches!(&event.body,
                E::DocumentCreated { creation } if creation.event_id == idempotency_key
            )) {
                emit(thread, E::DocumentCreated { creation });
            }
            R::ExternalEventAccepted { thread_id }
        }
        Q::ListThreads => R::Threads {
            threads: s
                .threads
                .iter()
                .map(|t| ThreadSummary {
                    id: t.id.clone(),
                    title: t.title.clone(),
                    active: t.active,
                })
                .collect(),
        },
        Q::CreateThread { title } => {
            s.next_id += 1;
            let t = Thread {
                id: format!("thread-{}", s.next_id),
                title,
                active: false,
                pending: None,
                permission_mode: s.chat_defaults.default_permission_mode,
                events: vec![],
            };
            s.threads.push(t.clone());
            R::Thread { thread: t }
        }
        Q::RenameThread { thread_id, title } => {
            let title = title.trim();
            if title.is_empty() || title.contains(['\n', '\r', '\0']) {
                return error("invalid_request", "A single-line title is required");
            }
            let Some(thread) = s.threads.iter_mut().find(|thread| thread.id == thread_id) else {
                return error("not_found", "thread not found");
            };
            thread.title = title.to_owned();
            R::ThreadRenamed { thread_id, title: thread.title.clone() }
        }
        Q::SetPermissionMode { thread_id, mode } => match s.threads.iter_mut().find(|t| t.id == thread_id) {
            Some(t) if !t.active => {
                t.permission_mode = mode;
                let cursor = emit(t, E::PermissionModeChanged { mode });
                R::Accepted { thread_id, cursor }
            }
            Some(_) => error("busy", "Change permissions between desk turns"),
            None => error("not_found", "thread not found"),
        },
        // The keyboard-scroll fixture adds a local suffix and asks for the
        // preceding events. The small fixture history fits in one response.
        Q::GetThreadPage { thread_id, before: Some(before), pending_request: None } => {
            let Some(mut thread) = s.threads.iter().find(|t| t.id == thread_id).cloned() else {
                return error("not_found", "thread not found");
            };
            thread.events.retain(|event| event.cursor < before);
            R::ThreadPage { page: fuzukue_server_protocol::ThreadPage {
                thread, older: None, worker_context: Vec::new(),
                unopened_documents: Vec::new(), confirmed_post: None,
            } }
        }
        Q::GetThread { thread_id } | Q::GetThreadWithDocumentEvents { thread_id } => match s.threads.iter().find(|t| t.id == thread_id) {
            Some(t) => R::Thread { thread: t.clone() },
            None => error("not_found", "thread not found"),
        },
        Q::Hello { offer } => {
            let mut local = Hello::local(&[negotiation::PDF_BATCH, negotiation::LARGE_DOCUMENTS, negotiation::CONVERSATION_MODEL_CHOICES, negotiation::ROLE_MODEL_SETTINGS, negotiation::ROLE_MODEL_FAST, negotiation::CHAT_DEFAULTS, negotiation::TORYO_WORKSPACE_SLOTS]);
            if std::env::var_os("FUZUKUE_SHOT_CITATIONS").is_some() {
                local.capabilities.extend([negotiation::CITATIONS.to_owned(), negotiation::CITATION_LOCATIONS.to_owned(), negotiation::CITATION_LITERATURE.to_owned()]);
            }
            if std::env::var_os("FUZUKUE_SHOT_RESEARCH").is_some() {
                local.capabilities.push(negotiation::RESEARCH_DESK.to_owned());
                local.capabilities.push(negotiation::BREAK_CHAT.to_owned());
                local.capabilities.push(negotiation::PLAN_DISPATCH.to_owned());
                local.capabilities.push(negotiation::RESEARCH_OVERVIEW.to_owned());
            }
            match local.negotiate(&offer) {
                Some(ack) => R::HelloAck { ack },
                None => error(negotiation::INCOMPATIBLE_VERSION, negotiation::UPDATE_REQUIRED),
            }
        }
        Q::ListAttachments { .. } => R::Attachments { attachments: Vec::new() },
        Q::BeginAttachment { .. } | Q::AppendAttachment { .. } | Q::FinishAttachment
        | Q::ReadAttachment { .. } | Q::RemoveAttachment { .. } =>
            error("unsupported", "Attachments require the regular server"),
        Q::Subscribe { .. } => error(
            "invalid_request",
            "subscribe requires a dedicated connection",
        ),
        other => {
            let id = match &other {
                Q::PostMessage { thread_id, .. }
                | Q::Answer { thread_id, .. }
                | Q::Approve { thread_id, .. }
                | Q::Cancel { thread_id } => thread_id,
                _ => return error("unsupported", "Request requires the regular server"),
            };
            let Some(t) = s.threads.iter_mut().find(|t| &t.id == id) else {
                return error("not_found", "thread not found");
            };
            match other {
                Q::PostMessage {
                    client_request_id,
                    text,
                    ..
                } => {
                    if client_request_id.is_empty() {
                        return error("invalid_request", "client_request_id is required");
                    }
                    if let Some(e) = t.events.iter().find(|e| matches!(&e.body, E::UserMessage { client_request_id: id, .. } if id == &client_request_id)) {
                        return match &e.body {
                            E::UserMessage { text: old, .. } if old == &text => R::Accepted { thread_id: t.id.clone(), cursor: e.cursor },
                            _ => error("conflict", "client_request_id already used with different text")
                        };
                    }
                    if t.active {
                        return error("busy", "thread already has an active turn");
                    }
                    let cursor = emit(
                        t,
                        E::UserMessage {
                            client_request_id,
                            text: text.clone(),
                            attachments: Vec::new(),
                            regenerates: None,
                        },
                    );
                    t.active = true;
                    if matches!(text.as_str(), "Review the example" | "Any progress?") && t.title == "Delegated review" {
                        delegation_fixture(t, &text);
                        return R::Accepted { thread_id: t.id.clone(), cursor };
                    }
                    emit(
                        t,
                        E::JobLinked {
                            toryo_host: "fixture".into(),
                            workspace: Some("sample".into()),
                            job_id: format!("job-{}-{}", t.id, cursor),
                        },
                    );
                    emit(
                        t,
                        E::Progress {
                            text: "Fixture started".into(),
                            worker_report: None,
                        },
                    );
                    emit(
                        t,
                        E::ReplyDelta {
                            text: "Fixture reply: ".into(),
                            document_edit: None,
                        },
                    );
                    emit(t, E::ReplyDelta { text: text.clone(), document_edit: None });
                    if text.contains("[question]") {
                        let id = format!("question-{}", cursor);
                        t.pending = Some(Pending {
                            id: id.clone(),
                            kind: PromptKind::Question,
                        });
                        emit(
                            t,
                            E::Question {
                                prompt_id: id,
                                text: "Continue?".into(),
                            },
                        );
                    } else if text.contains("[approval]") {
                        let id = format!("approval-{}", cursor);
                        t.pending = Some(Pending {
                            id: id.clone(),
                            kind: PromptKind::Approval,
                        });
                        emit(
                            t,
                            E::Approval {
                                prompt_id: id,
                                text: "Approve fixture action?".into(),
                            },
                        );
                    } else {
                        finish(t, cursor, "completed");
                    }
                    R::Accepted {
                        thread_id: t.id.clone(),
                        cursor,
                    }
                }
                Q::Answer {
                    prompt_id, text, ..
                } => {
                    if !matches!(&t.pending, Some(p) if p.id == prompt_id && p.kind == PromptKind::Question)
                    {
                        return error("conflict", "question is not pending");
                    }
                    t.pending = None;
                    let cursor = emit(t, E::Answered { prompt_id, text });
                    finish(t, cursor, "completed");
                    R::Accepted {
                        thread_id: t.id.clone(),
                        cursor,
                    }
                }
                Q::Approve {
                    prompt_id,
                    approved,
                    ..
                } => {
                    if !matches!(&t.pending, Some(p) if p.id == prompt_id && p.kind == PromptKind::Approval)
                    {
                        return error("conflict", "approval is not pending");
                    }
                    t.pending = None;
                    let cursor = emit(
                        t,
                        E::ApprovalDecided {
                            prompt_id,
                            approved,
                        },
                    );
                    finish(t, cursor, if approved { "completed" } else { "denied" });
                    R::Accepted {
                        thread_id: t.id.clone(),
                        cursor,
                    }
                }
                Q::Cancel { .. } => {
                    if !t.active {
                        return error("conflict", "no active turn");
                    }
                    t.pending = None;
                    t.active = false;
                    let cursor = emit(
                        t,
                        E::TurnFinished {
                            outcome: "cancelled".into(),
                        },
                    );
                    R::Accepted {
                        thread_id: t.id.clone(),
                        cursor,
                    }
                }
                _ => unreachable!(),
            }
        }
    }
}
fn delegation_fixture(thread: &mut Thread, text: &str) {
    const JOB: &str = "job-a7b1c83d";
    let starting = text == "Review the example";
    if starting {
        emit(thread, E::WorkerStatus {
            job_id: JOB.into(), workspace: "sample".into(), status: "running".into(),
            title: Some("Review the example".into()), model: Some("fixture-model".into()),
        });
    }
    let reply = if starting { "I queued the review." } else { "The review is running." };
    emit(thread, E::ReplyDelta { text: reply.into(), document_edit: None });
    emit(thread, E::TurnFinished { outcome: "completed".into() });
    if starting {
        emit(thread, E::Progress {
            text: "Checking the example (2/3)".into(),
            worker_report: Some(fuzukue_server_protocol::WorkerReport::Milestone {
                job_id: JOB.into(),
                event_id: "fixture-milestone".into(),
                message: "Checking the example".into(),
                step: Some(2),
                total: Some(3),
            }),
        });
    } else {
        emit(thread, E::Progress {
            text: "Worker outcome: unreported".into(),
            worker_report: Some(fuzukue_server_protocol::WorkerReport::Outcome {
                job_id: JOB.into(),
                outcome: "unreported".into(),
                summary: String::new(),
                evidence: Vec::new(),
                reason: None,
            }),
        });
        emit(thread, E::WorkerStatus {
            job_id: JOB.into(), workspace: "sample".into(), status: "unreported".into(),
            title: None, model: None,
        });
        emit(thread, E::ResultLinked {
            toryo_host: "fixture".into(), job_id: JOB.into(), result_id: "fixture-result".into(),
        });
        emit(thread, E::WorkerEvent {
            job_id: JOB.into(), status: "unreported".into(), text: "Worker outcome: unreported.".into(), prompt_id: None,
        });
        emit(thread, E::ReplyDelta { text: "The review has no reported outcome.".into(), document_edit: None });
        emit(thread, E::TurnFinished { outcome: "completed".into() });
    }
    thread.active = false;
}

fn finish(t: &mut Thread, _cursor: u64, outcome: &str) {
    if outcome == "completed" {
        let job_id = t
            .events
            .iter()
            .rev()
            .find_map(|e| match &e.body {
                E::JobLinked { job_id, .. } => Some(job_id.clone()),
                _ => None,
            })
            .unwrap();
        emit(
            t,
            E::ResultLinked {
                toryo_host: "fixture".into(),
                job_id,
                result_id: if t.events.iter().any(|e| matches!(&e.body, E::UserMessage { text, .. } if text.contains("[missing-result]"))) {
                    "missing-result".into()
                } else {
                    "fixture-result".into()
                },
            },
        );
    }
    t.active = false;
    emit(
        t,
        E::TurnFinished {
            outcome: outcome.into(),
        },
    );
}
fn persist(path: &Path, s: &State) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = fs::File::create(&tmp)?;
    serde_json::to_writer(&mut f, s)?;
    f.flush()?;
    f.sync_all()?;
    fs::rename(tmp, path)?;
    Ok(())
}
fn send(w: &mut TcpStream, response: &R) -> io::Result<()> {
    serde_json::to_writer(&mut *w, response)?;
    w.write_all(b"\n")?;
    w.flush()
}
fn subscriber_closed(stream: &mut TcpStream, wait: Duration) -> io::Result<bool> {
    use std::io::Read as _;

    stream.set_read_timeout(Some(wait))?;
    match stream.read(&mut [0]) {
        Ok(_) => Ok(true),
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            Ok(false)
        }
        Err(err) => Err(err),
    }
}

fn client(
    mut stream: TcpStream,
    state: Arc<Mutex<State>>,
    path: PathBuf,
    tabs: Arc<FixtureEditorTabs>,
    event_interval: Duration,
) -> io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    while reader.read_line(&mut line)? != 0 {
        if let Ok(CaptureRequest::FixtureFinishDevelopment { thread_id }) = serde_json::from_str(&line) {
            let language = std::env::var("FUZUKUE_SHOT_DEVELOPMENT").map_err(io::Error::other)?;
            let mut s = state.lock().unwrap();
            let thread = tabs.development_finish(&language, &thread_id).map_err(io::Error::other)?;
            let current = s.threads.iter_mut().find(|t| t.id == thread_id)
                .ok_or_else(|| io::Error::other("Missing development thread"))?;
            *current = thread.clone();
            persist(&path, &s)?;
            return send(&mut stream, &R::Thread { thread });
        }
        if let Ok(CaptureRequest::FixtureExpireEditorTab { tab }) = serde_json::from_str(&line) {
            send(&mut stream, &tabs.expire_for_capture(tab).map_err(io::Error::other)?)?;
            line.clear();
            continue;
        }
        let q: Q = match serde_json::from_str(&line) {
            Ok(q) => q,
            Err(e) => {
                send(&mut stream, &error("invalid_request", &e.to_string()))?;
                line.clear();
                continue;
            }
        };
        if let Q::WriteDocument { document_id, operation_id, .. } = &q {
            if let Some(path) = std::env::var_os("FUZUKUE_SHOT_SAVE_OUTCOME") {
                // The headless editor scenario can supply a single recovery receipt.
                match fs::read(&path) {
                    Ok(bytes) if fs::remove_file(path).is_ok() => {
                        let outcome = serde_json::from_slice(&bytes)?;
                        send(&mut stream, &R::DocumentWrite {
                            document_id: document_id.clone(),
                            operation_id: operation_id.clone(),
                            outcome,
                        })?;
                        line.clear();
                        continue;
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err),
                }
            }
        }
        if let Q::WatchOpenWork { thread_id } = &q {
            if std::env::var_os("FUZUKUE_SHOT_PLAN").is_some() {
                let work = tabs.open_work_fixture(thread_id.clone()).map_err(io::Error::other)?;
                return send(&mut stream, &work);
            }
        }
        if let Some(response) = tabs.dispatch(&q).map_err(io::Error::other)? {
            send(&mut stream, &response)?;
            line.clear();
            continue;
        }
        if let Q::WatchFile { document_id, revision } = q {
            let mut previous = Some(revision);
            loop {
                let current = tabs.file_revision(&document_id).map_err(io::Error::other)?;
                if current != previous {
                    send(&mut stream, &R::FileChanged {
                        document_id: document_id.clone(),
                        revision: current.clone(),
                    })?;
                    previous = current;
                }
                if subscriber_closed(&mut stream, Duration::from_secs(1))? {
                    return Ok(());
                }
            }
        }
        if let Q::WatchEditorTabDrafts { window_id } = &q {
            if let Some(id) = window_id {
                tabs.register_draft_window(id).map_err(io::Error::other)?;
            }
            send(&mut stream, &R::EditorTabDraftSession)?;
            while !subscriber_closed(&mut stream, Duration::from_millis(100))? {}
            return Ok(());
        }
        if let Q::CloseEditorTabDraftSession { window_id } = &q {
            tabs.close_draft_window(window_id).map_err(io::Error::other)?;
            return send(&mut stream, &R::EditorTabDraftSessionClosed);
        }
        if let Q::WatchEditorTabOpenWork { tab, thread_id } = &q {
            if !tabs.has_thread(tab, thread_id).map_err(io::Error::other)? {
                return send(&mut stream, &error("tab_closed", "The editor view is no longer available"));
            }
            if std::env::var_os("FUZUKUE_SHOT_DEVELOPMENT").is_some() {
                let mut previous = None;
                while tabs.has_thread(tab, thread_id).map_err(io::Error::other)? {
                    let work = tabs.open_work_fixture(thread_id.clone()).map_err(io::Error::other)?;
                    let encoded = serde_json::to_string(&work)?;
                    if previous.as_ref() != Some(&encoded) {
                        send(&mut stream, &work)?;
                        previous = Some(encoded);
                    }
                    if subscriber_closed(&mut stream, Duration::from_millis(100))? { break; }
                }
                return Ok(());
            }
            send(&mut stream, &R::OpenWork {
                thread_id: thread_id.clone(),
                work: serde_json::json!({"todos": [], "jobs": []}),
            })?;
            while tabs.has_thread(tab, thread_id).map_err(io::Error::other)?
                && !subscriber_closed(&mut stream, Duration::from_millis(100))? {}
            return Ok(());
        }
        let subscription = match &q {
            Q::Subscribe { thread_id, after } => Some((thread_id, *after, None)),
            Q::SubscribeEditorTab { tab, thread_id, after }
            | Q::SubscribeEditorTabWithDocumentEvents { tab, thread_id, after } => {
                Some((thread_id, *after, Some(tab)))
            }
            _ => None,
        };
        if let Some((thread_id, mut after, tab)) = subscription {
            if let Some(tab) = tab {
                if !tabs.has_thread(tab, thread_id).map_err(io::Error::other)? {
                    return send(&mut stream, &error("tab_closed", "The editor view is no longer available"));
                }
            }
            loop {
                if let Some(tab) = tab {
                    if !tabs.has_thread(tab, thread_id).map_err(io::Error::other)? {
                        return Ok(());
                    }
                }
                let batch = {
                    let s = state.lock().unwrap();
                    let Some(t) = s.threads.iter().find(|t| &t.id == thread_id) else {
                        send(&mut stream, &error("not_found", "thread not found"))?;
                        return Ok(());
                    };
                    if after > t.events.len() as u64 {
                        send(
                            &mut stream,
                            &error("invalid_cursor", "cursor is ahead of history"),
                        )?;
                        return Ok(());
                    }
                    t.events
                        .iter()
                        .filter(|e| e.cursor > after)
                        .cloned()
                        .collect::<Vec<_>>()
                };
                for event in batch {
                    after = event.cursor;
                    send(
                        &mut stream,
                        &R::Event {
                            thread_id: thread_id.clone(),
                            event,
                        },
                    )?;
                    if !event_interval.is_zero() && subscriber_closed(&mut stream, event_interval)?
                    {
                        return Ok(());
                    }
                }
                if subscriber_closed(&mut stream, Duration::from_millis(100))? {
                    return Ok(());
                }
            }
        }
        let mut s = state.lock().unwrap();
        let mut next = s.clone();
        let creating = matches!(q, Q::CreateThread { .. });
        // Stop the editor's first handoff before admission. A read can
        // confirm the question exists, but only another click may post it.
        static INTERRUPTED_POST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if std::env::var_os("FUZUKUE_SHOT_MANUSCRIPT_COMMENTS").is_some()
            && matches!(&q, Q::ResearchDesk {
                action: fuzukue_server_protocol::research_desk::ResearchAction::Post { .. }, ..
            })
            && !INTERRUPTED_POST.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            return Ok(());
        }
        // Drop the first handoff receipt after committing its worker. The
        // capture must recover it by reading the linked user message alone.
        static LOST_PLAN_RECEIPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        // Exercise both sides of the admission boundary with the real outbox.
        static BREAK_ATTEMPT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let drop_break_receipt = if std::env::var_os("FUZUKUE_SHOT_BREAK").is_some() && matches!(&q,
            Q::ResearchDesk { action: fuzukue_server_protocol::research_desk::ResearchAction::TakeBreak { .. }, .. })
        {
            match BREAK_ATTEMPT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) {
                0 => return Ok(()),
                1 => true,
                _ => false,
            }
        } else { false };
        let drop_plan_receipt = matches!(&q, Q::ResearchDesk {
            action: fuzukue_server_protocol::research_desk::ResearchAction::DispatchStep { .. }, ..
        }) && !LOST_PLAN_RECEIPT.swap(true, std::sync::atomic::Ordering::Relaxed);
        let drop_receipt = matches!(&q, Q::ResearchDesk {
            action: fuzukue_server_protocol::research_desk::ResearchAction::Post { .. }, ..
        }) && next.threads.iter().all(|t| t.events.is_empty());
        let response = if let (Ok(language), Q::PostMessage { thread_id, client_request_id, text, .. }) =
            (std::env::var("FUZUKUE_SHOT_DEVELOPMENT"), &q)
        {
            let (response, thread) = tabs.development_post(&language, thread_id, client_request_id, text)
                .map_err(io::Error::other)?;
            if let Some(current) = next.threads.iter_mut().find(|t| &t.id == thread_id) {
                *current = thread;
            }
            response
        } else if let Q::ResearchOverview { after, through } = q {
            if std::env::var_os("FUZUKUE_SHOT_RESEARCH").is_none() {
                error("unsupported_capability", "Research fixture disabled")
            } else {
                tabs.overview_fixture(after, through).map_err(io::Error::other)?
            }
        } else if let Q::ResearchDesk { thread_id, action } = q {
            if std::env::var_os("FUZUKUE_SHOT_RESEARCH").is_none() {
                error("unsupported_capability", "Research fixture disabled")
            } else if matches!(action, fuzukue_server_protocol::research_desk::ResearchAction::List { .. })
                && std::env::var_os("FUZUKUE_SHOT_DESK_CONTROL")
                    .is_some_and(|root| std::path::Path::new(&root).join("offline").exists())
            {
                // Keep dropping refreshes after the lost post receipt until
                // the headless client has observed the disconnected state.
                return Ok(());
            } else {
                let (response, thread) = tabs.research_fixture(thread_id, action).map_err(io::Error::other)?;
                if let Some(thread) = thread {
                    if let Some(existing) = next.threads.iter_mut().find(|t| t.id == thread.id) {
                        *existing = thread;
                    }
                }
                response
            }
        } else if matches!(q, Q::PostDocumentEdit { .. }) {
            for thread in &next.threads {
                tabs.sync_thread(thread).map_err(io::Error::other)?;
            }
            let (response, thread) = tabs.post_edit(&q, next.chat_defaults.default_permission_mode)
                .map_err(io::Error::other)?;
            if let Some(thread) = thread {
                if let Some(existing) = next.threads.iter_mut().find(|existing| existing.id == thread.id) {
                    *existing = thread;
                } else {
                    next.threads.push(thread);
                }
            }
            response
        } else {
            handle(&mut next, q)
        };
        if creating {
            if let R::Thread { thread } = &response {
                tabs.sync_thread(thread).map_err(io::Error::other)?;
                if std::env::var_os("FUZUKUE_SHOT_PLAN").is_some() {
                    tabs.seed_chat_todo(&thread.id).map_err(io::Error::other)?;
                }
            }
        }
        if let R::ExternalEventAccepted { thread_id } = &response {
            if let Some(thread) = next.threads.iter().find(|thread| &thread.id == thread_id) {
                tabs.sync_thread(thread).map_err(io::Error::other)?;
            }
        }
        if !matches!(response, R::Error { .. } | R::HelloAck { .. } | R::ConversationModelChoices { .. }) {
            if let Err(e) = persist(&path, &next) {
                send(&mut stream, &error("storage", &e.to_string()))?;
                line.clear();
                continue;
            }
            *s = next;
        }
        // The manuscript fixture also loses the first save receipt. A
        // retry must use the original ID, even across a client restart.
        static LOST_SAVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if std::env::var_os("FUZUKUE_SHOT_MANUSCRIPT_COMMENTS").is_some()
            && matches!(response, R::ResearchQuestionSaved { .. })
            && !LOST_SAVE.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            return Ok(());
        }
        if (drop_plan_receipt || drop_break_receipt) && matches!(response, R::Accepted { .. }) {
            return Ok(());
        }
        if drop_receipt && matches!(response, R::Accepted { .. }) {
            if let Some(root) = std::env::var_os("FUZUKUE_SHOT_DESK_CONTROL") {
                std::fs::write(std::path::Path::new(&root).join("offline"), "")?;
            }
            return Ok(());
        }
        send(&mut stream, &response)?;
        line.clear();
    }
    Ok(())
}
fn main() -> anyhow::Result<()> {
    match std::env::args_os().nth(1).as_deref().and_then(std::ffi::OsStr::to_str) {
        #[cfg(unix)]
        Some("research-harness") => return fuzukue_server::research_cli(std::env::args_os().skip(2)),
        #[cfg(unix)]
        Some("mail") => return fuzukue_server::mail_cli(&std::env::args().skip(2).collect::<Vec<_>>()),
        Some("pdf-audit") => return fuzukue_server::pdf_audit_cli(std::env::args_os().skip(2)),
        Some("--build-id") => {
            println!("{}", fuzukue_server_protocol::update::BUILD_ID);
            return Ok(());
        }
        Some("serve") => return fuzukue_server::service::run(),
        Some("workspace") => return fuzukue_server::service::run_workspace(std::env::args_os().skip(2)),
        #[cfg(windows)]
        Some("native-serve") => {
            let args: Vec<_> = std::env::args_os().skip(2).collect();
            let [root] = args.as_slice() else {
                anyhow::bail!("Usage: fuzukue-server native-serve INSTALL_ROOT");
            };
            return fuzukue_server::service::run_native(std::path::Path::new(root));
        }
        #[cfg(windows)]
        Some(operation @ ("native-drain" | "native-force-stop" | "native-revert")) => {
            let args: Vec<_> = std::env::args_os().skip(2).collect();
            let [root] = args.as_slice() else {
                anyhow::bail!("Expected the opted-in installation root");
            };
            return fuzukue_server::service::request_stop(std::path::Path::new(root), operation);
        }
        #[cfg(windows)]
        Some("native-fingerprint" | "native-init" | "native-migrate") => {
            return fuzukue_server::service::enroll(std::env::args_os().skip(1).collect());
        }
        #[cfg(windows)]
        Some("native-start-menu") => {
            let args: Vec<_> = std::env::args_os().skip(2).collect();
            let [root] = args.as_slice() else {
                anyhow::bail!("Usage: fuzukue-server native-start-menu INSTALL_ROOT");
            };
            return toryo_core::update_channel::handoff::install_start_menu(std::path::Path::new(root));
        }
        #[cfg(windows)]
        Some("native-opt-in") => {
            use std::path::Path;
            use toryo_core::update_channel::handoff::enable_native_orchestration;

            let args: Vec<_> = std::env::args_os().skip(2).collect();
            let [root, probe, feed @ ..] = args.as_slice() else {
                anyhow::bail!("Usage: fuzukue-server native-opt-in INSTALL_ROOT RECOVERY_FIXTURE [FEED]");
            };
            anyhow::ensure!(feed.len() <= 1, "expected at most one feed path");
            return enable_native_orchestration(
                Path::new(root),
                feed.first().map(Path::new),
                Path::new(probe),
            );
        }
        Some("remote-enrollment") => return fuzukue_server::remote_enrollment::command(std::env::args_os().skip(2)),
        _ => {}
    }
    fixture()?;
    Ok(())
}

fn fixture() -> io::Result<()> {
    let path = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "fuzukue-server-fixture.json".into()),
    );
    let state: State = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => State::default(),
        Err(e) => return Err(e),
    };
    let mut tabs = FixtureEditorTabs::open(&path).map_err(io::Error::other)?;
    if let Some(root) = std::env::var_os("FUZUKUE_SERVER_FIXTURE_DOCUMENTS").filter(|root| !root.is_empty()) {
        tabs = tabs.with_files(&path.with_extension("toryo"), Path::new(&root)).map_err(io::Error::other)?;
    }
    let tabs = Arc::new(tabs);
    for thread in &state.threads {
        tabs.sync_thread(thread).map_err(io::Error::other)?;
    }
    let address =
        std::env::var("FUZUKUE_SERVER_FIXTURE_ADDRESS").unwrap_or_else(|_| "127.0.0.1:7878".into());
    let event_interval = std::env::var("FUZUKUE_SERVER_FIXTURE_EVENT_INTERVAL_MS")
        .ok()
        .map(|value| value.parse::<u64>())
        .transpose()
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?
        .map(Duration::from_millis)
        .unwrap_or_default();
    let listener = TcpListener::bind(&address)?;
    eprintln!(
        "fixture listening on {}; state: {}",
        listener.local_addr()?,
        path.display()
    );
    let state = Arc::new(Mutex::new(state));
    for stream in listener.incoming() {
        let stream = stream?;
        let state = state.clone();
        let path = path.clone();
        let tabs = tabs.clone();
        thread::spawn(move || {
            let _ = client(stream, state, path, tabs, event_interval);
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn post(s: &mut State, id: &str, key: &str, text: &str) -> R {
        handle(
            s,
            Q::PostMessage {
                thread_id: id.into(),
                client_request_id: key.into(),
                attachment_ids: Vec::new(),
                text: text.into(),
            },
        )
    }
    #[test]
    fn wire_reconnect_replays_persisted_events() {
        use std::net::TcpListener;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("wire.json");
        let tabs = Arc::new(FixtureEditorTabs::open(&path).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(State::default()));
        let saved = path.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let state = state.clone();
                let path = saved.clone();
                let tabs = tabs.clone();
                thread::spawn(move || {
                    let _ = client(stream.unwrap(), state, path, tabs, Duration::ZERO);
                });
            }
        });
        let mut commands = TcpStream::connect(addr).unwrap();
        commands
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(commands.try_clone().unwrap());
        fn request(w: &mut TcpStream, r: &mut BufReader<TcpStream>, q: &Q) -> R {
            serde_json::to_writer(&mut *w, q).unwrap();
            w.write_all(b"\n").unwrap();
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap()
        }
        let R::Thread { thread } = request(
            &mut commands,
            &mut reader,
            &Q::CreateThread {
                title: "wire".into(),
            },
        ) else {
            panic!()
        };
        let id = thread.id;
        let ack = request(
            &mut commands,
            &mut reader,
            &Q::PostMessage {
                thread_id: id.clone(),
                client_request_id: "wire-1".into(),
                attachment_ids: Vec::new(),
                text: "[question]".into(),
            },
        );
        assert!(matches!(ack, R::Accepted { cursor: 1, .. }));
        let restored: State = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(restored.threads[0].active);
        let mut sub = TcpStream::connect(addr).unwrap();
        sub.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        serde_json::to_writer(
            &mut sub,
            &Q::Subscribe {
                thread_id: id.clone(),
                after: 2,
            },
        )
        .unwrap();
        sub.write_all(b"\n").unwrap();
        let mut sub_reader = BufReader::new(sub);
        let mut line = String::new();
        sub_reader.read_line(&mut line).unwrap();
        let R::Event { event, .. } = serde_json::from_str(&line).unwrap() else {
            panic!()
        };
        assert_eq!(event.cursor, 3);
        drop(sub_reader);
        let prompt = restored.threads[0].pending.as_ref().unwrap().id.clone();
        assert!(matches!(
            request(
                &mut commands,
                &mut reader,
                &Q::Answer {
                    thread_id: id,
                    prompt_id: prompt,
                    text: "yes".into()
                }
            ),
            R::Accepted { .. }
        ));
        let restored: State = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(!restored.threads[0].active);
        assert!(matches!(
            restored.threads[0].events.last().unwrap().body,
            E::TurnFinished { .. }
        ));
        let _ = fs::remove_file(path);
    }
    #[test]
    fn retry_busy_and_prompt_flow() {
        let mut s = State::default();
        let R::Thread { thread } = handle(
            &mut s,
            Q::CreateThread {
                title: "test".into(),
            },
        ) else {
            panic!()
        };
        let id = thread.id;
        assert!(matches!(
            post(&mut s, &id, "a", "[question]"),
            R::Accepted { cursor: 1, .. }
        ));
        assert!(matches!(
            post(&mut s, &id, "a", "[question]"),
            R::Accepted { cursor: 1, .. }
        ));
        assert!(
            matches!(post(&mut s, &id, "a", "other"), R::Error { code, .. } if code == "conflict")
        );
        assert!(matches!(post(&mut s, &id, "b", "other"), R::Error { code, .. } if code == "busy"));
        let prompt = s.threads[0].pending.as_ref().unwrap().id.clone();
        assert!(matches!(
            handle(
                &mut s,
                Q::Answer {
                    thread_id: id.clone(),
                    prompt_id: prompt,
                    text: "yes".into()
                }
            ),
            R::Accepted { .. }
        ));
        assert!(!s.threads[0].active);
        assert!(s.threads[0]
            .events
            .iter()
            .any(|e| matches!(e.body, E::ResultLinked { .. })));
        let json = serde_json::to_string(&s).unwrap();
        let restored: State = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.threads[0].events.len(), s.threads[0].events.len());
        assert!(matches!(
            post(&mut s, &id, "b", "[approval]"),
            R::Accepted { .. }
        ));
        assert!(matches!(
            handle(&mut s, Q::Cancel { thread_id: id }),
            R::Accepted { .. }
        ));
        assert!(!s.threads[0].active);
    }
}
