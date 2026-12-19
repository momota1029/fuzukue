use crate::{
    attachments,
    desk::{memory, Desk},
    jobs,
    remote_enrollment::{self, RemoteAuth},
    settings::{self, Settings},
    store::{
        documents::DocumentOutcome,
        tabs::{MemoSave, TabChange, TabOutcome},
        Action, Admission, ExternalEventAdmission, Store, Turn,
    },
};
use anyhow::{Context, Result};
use fuzukue_server_protocol::{
    ConversationModelSelection, DocumentEditContext, DocumentLocator, DocumentRoute, EditorTab,
    EventBody, FastMode, ModelRole, PermissionMode, Request, Response,
};
use fuzukue_server_protocol::negotiation::{self, Hello};
use fuzukue_server_protocol::research_desk::{ResearchAction, MAX_SAVE_BYTES};
use serde_json::Value;
use std::{
    collections::HashSet,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::{mpsc, watch, Notify, RwLock},
    task::JoinSet,
    time::{interval, sleep, MissedTickBehavior},
};

mod workspace_host;
pub use workspace_host::run_workspace;

mod chat_titles;
mod compaction;
pub(crate) mod client_updates;
mod document_edits;
mod yumark_images;
mod operator;
mod research;
mod fixture_research;
mod fixture_development;
pub(crate) mod paper;
pub(crate) mod ui;
#[cfg(windows)]
mod native;
mod tab_inactivity;
mod document_renames;
#[cfg(all(feature = "dev-relay", target_os = "linux"))]
mod dev_relay;

#[cfg(test)]
mod document_tests;
#[cfg(all(test, any(target_os = "linux", windows)))]
mod environment_tests;
#[cfg(test)]
mod protocol_tests;
#[cfg(test)]
mod tab_tests;
#[cfg(all(test, unix))]
mod desk_tool_tests;
#[cfg(all(test, unix))]
mod worker_tests;

const MAX_REQUEST: u64 = fuzukue_server_protocol::DOCUMENT_FRAME_BYTES as u64;

enum Access<'a> {
    Local,
    Network,
    Enrolled(&'a RemoteAuth, fuzukue_server_protocol::enrollment::Id),
    #[cfg(all(feature = "dev-relay", target_os = "linux"))]
    DevRelay(&'a crate::dev_handoff::Identity),
}

impl Access<'_> {
    fn check(&self) -> Result<()> {
        match self {
            Self::Local | Self::Network => Ok(()),
            Self::Enrolled(auth, id) => auth.check(*id),
            #[cfg(all(feature = "dev-relay", target_os = "linux"))]
            Self::DevRelay(device) => device.validate(),
        }
    }

    fn updates(&self) -> bool {
        matches!(self, Self::Local | Self::Network | Self::Enrolled(..))
    }
}

#[derive(Default, Clone, Copy)]
struct WorkCapabilities {
    orchestration: bool,
    followups: bool,
    activity: bool,
}

impl WorkCapabilities {
    fn project_jobs(self, work: &mut Value) {
        if !self.orchestration {
            for job in work.get_mut("jobs").and_then(Value::as_array_mut).into_iter().flatten() {
                if matches!(job["state"].as_str(), Some("waiting_dependency" | "dependency_held")) {
                    job["state"] = "queued".into();
                }
                if job["integration"]["status"] == "needs_rebase" {
                    job["integration"]["status"] = "stopped".into();
                }
                if let Some(integration) = job.get_mut("integration").and_then(Value::as_object_mut) {
                    integration.remove("conflicting_paths");
                }
            }
        }
    }
}

struct EventReplay {
    after: u64,
    document_events: bool,
    durable_replay: bool,
    desk_reply_preview: bool,
    include_work: bool,
}

fn compatible_event(event: &mut fuzukue_server_protocol::Event, document_events: bool, desk_reply_preview: bool) {
    if (!document_events && matches!(event.body, EventBody::DocumentCreated { .. }))
        || (!desk_reply_preview && matches!(event.body, EventBody::ReplyPreview { .. }))
    {
        // Old subscribers require contiguous cursors and cannot decode new event types.
        event.body = EventBody::Progress { text: String::new(), worker_report: None };
    }
}

async fn shutdown_signal() -> Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result?,
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}

pub struct Server {
    #[cfg(unix)]
    pub(crate) mail: Option<Arc<crate::mail::Store>>,
    #[cfg(unix)]
    pub(crate) grants: std::sync::Mutex<crate::folder_grants::Store>,
    pub home: PathBuf,
    pub settings: Settings,
    pub store: Store,
    pub desk: Desk,
    pub(crate) memory_mcp: toryo_core::AgentMcpConnection,
    changed: watch::Sender<()>,
    client_updates: client_updates::Updates,
    wake_jobs: Notify,
    draft_sessions: tab_inactivity::DraftSessions,
    document_paths: RwLock<()>,
    pub(crate) running_work_locks: crate::running_work::JobLocks,
}

pub fn run() -> Result<()> {
    #[cfg(all(feature = "dev-relay", target_os = "linux"))]
    if dev_relay::enabled() {
        anyhow::ensure!(!std::env::vars_os().any(|(name, _)| {
            let name = name.to_string_lossy();
            name.starts_with("FUZUKUE_UPDATE_") || name.starts_with("FUZUKUE_DOGFOOD_")
                || name == "FUZUKUE_REMOTE_ENROLLMENT"
        }), "Unexpected managed environment for Dev");
    }
    let _update_lease = fuzukue_server_protocol::update::runtime_lease()?;
    let home = std::path::absolute(settings::home_from_args()?)?;
    let _instance = fuzukue_server_protocol::resident::server_lease(&home)?;
    let settings = Settings::load(&home)?;
    run_service(home, settings, None)
}

#[cfg(windows)]
pub use native::{enroll, request_stop, run as run_native};

struct NativeService<'a> {
    root: &'a Path,
    publish_ready: &'a (dyn Fn(SocketAddr) -> Result<()> + Sync),
    check_workers: &'a (dyn Fn() -> Result<()> + Sync),
}

#[derive(Default)]
struct WorkerAttempts {
    tasks: JoinSet<(String, bool)>,
    failures: std::collections::HashMap<String, u32>,
    waiting_for: Option<String>,
    // During Dev shutdown a failed attempt keeps its claim until exit. Its
    // checkpoint remains runnable in the next process, without a retry loop
    // keeping this process alive after the user has closed the window.
    claimed: HashSet<String>,
}

impl WorkerAttempts {
    fn start(&mut self, server: &Arc<Server>, job: crate::store::WorkerJob, pause: &watch::Sender<bool>) {
        if !self.claimed.insert(job.id.clone()) {
            return;
        }
        let server = Arc::clone(server);
        let pause = pause.subscribe();
        let attempt = self.failures.get(&job.id).copied().unwrap_or(0).saturating_add(1);
        self.tasks.spawn(async move {
            if let Err(error) = jobs::run_worker(&server, &job, pause).await {
                // A live job can outlast a long outage. Keep its checkpoint
                // and report successive failures at exponentially spaced intervals.
                if attempt.is_power_of_two() {
                    eprintln!("fuzukue-server worker {} (attempt {attempt}): {error:#}", job.id);
                }
                sleep(Duration::from_secs(3)).await;
                return (job.id, true);
            }
            (job.id, false)
        });
    }

    fn finished(&mut self, id: &str, retry: bool, dev_shutdown: Option<&Path>) {
        if retry && dev_shutdown.is_some_and(Path::is_file) {
            eprintln!("fuzukue-server worker {id}: deferring retry until Dev restarts");
        } else {
            self.claimed.remove(id);
            if retry {
                let count = self.failures.entry(id.to_owned()).or_default();
                *count = count.saturating_add(1);
            } else {
                self.failures.remove(id);
            }
        }
    }

    fn drained(&self, store: &Store, paused: bool) -> Result<bool> {
        // Only deferred attempts can still have claims once every task joined.
        Ok(self.tasks.is_empty()
            && (paused || store.active_workers()?.iter().all(|job| self.claimed.contains(&job.id))))
    }

    // Called under the admission lock. A deferred retry is still work for
    // the remote idle vote, even when local shutdown may defer it until restart.
    fn report_wait(&mut self, probe: Option<&Path>, work: crate::store::PendingWork, desk_idle: bool) {
        use fuzukue_server_protocol::enrollment::dev;
        let id = self.claimed.iter().min().or(work.worker.as_ref());
        if self.waiting_for.as_ref() != id {
            if let Some(id) = id {
                eprintln!("fuzukue-server waiting for worker {id} before update or shutdown");
            }
            self.waiting_for = id.cloned();
        }
        if let Some(probe) = probe {
            if let Some(id) = id {
                dev::report_waiting(probe, id);
            } else if desk_idle && !work.external && !work.turns {
                dev::report_idle(probe);
            }
        }
    }
}

fn run_service(home: PathBuf, settings: Settings, native: Option<&NativeService<'_>>) -> Result<()> {
    let store = Store::open(&home.join("conversations.sqlite3"))?;
    store.recover_compactions()?;
    let (changed, _) = watch::channel(());
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let (listener, memory_mcp) = memory::bind().await?;
            let server = Arc::new(Server {
                #[cfg(unix)]
                mail: if settings.is_workspace_host() {
                    None
                } else {
                    crate::mail::Store::load(&home).unwrap_or_else(|_| {
                        eprintln!("Mail disabled: check mail.toml");
                        None
                    })
                },
                #[cfg(unix)]
                grants: std::sync::Mutex::new(crate::folder_grants::Store::load(&home)),
                home,
                settings,
                store,
                desk: Desk::default(),
                memory_mcp,
                changed,
                client_updates: Default::default(),
                wake_jobs: Notify::new(),
                draft_sessions: Default::default(),
                document_paths: RwLock::new(()),
                running_work_locks: Default::default(),
            });
            let result = tokio::select! {
                result = Arc::clone(&server).serve(native) => result,
                result = memory::serve(listener, Arc::clone(&server)) => result,
                () = server.sync_workspace_slots() => unreachable!("workspace slot sync runs for the service lifetime"),
            };
            server.desk.shutdown().await;
            result
        })
}

fn managed_tailnet_address(value: &str, port: u16) -> Result<SocketAddr> {
    let address = SocketAddr::from((value.parse::<Ipv4Addr>()?, port));
    anyhow::ensure!(
        fuzukue_server_protocol::update::operator::is_tailscale(address.ip()),
        "The managed tailnet listener requires a Tailscale IPv4 address"
    );
    Ok(address)
}

async fn accept_tailnet(
    address: SocketAddr,
    root: PathBuf,
    clients: mpsc::Sender<(TcpStream, Arc<RemoteAuth>)>,
) -> Result<()> {
    let mut reported = false;
    let (listener, auth) = loop {
        let prepare = async {
            let auth = RemoteAuth::load(root.clone(), address).await?;
            let listener = TcpListener::bind(address).await?;
            Ok::<_, anyhow::Error>((listener, Arc::new(auth)))
        };
        match prepare.await {
            Ok(ready) => break ready,
            Err(error) => {
                if !reported {
                    eprintln!("Waiting for authenticated Tailscale listener at {address}: {error:#}");
                    reported = true;
                }
                sleep(Duration::from_secs(2)).await;
            }
        }
    };
    forward_tailnet(listener, auth, clients).await
}

async fn forward_tailnet(
    listener: TcpListener,
    auth: Arc<RemoteAuth>,
    clients: mpsc::Sender<(TcpStream, Arc<RemoteAuth>)>,
) -> Result<()> {
    eprintln!("fuzukue-server listening on {}", listener.local_addr()?);
    while let Ok((stream, _)) = listener.accept().await {
        if clients.send((stream, Arc::clone(&auth))).await.is_err() {
            break;
        }
    }
    Ok(())
}

fn tailnet_listener(
    settings: &Settings,
    native: Option<&NativeService<'_>>,
) -> Result<Option<(SocketAddr, PathBuf)>> {
    if settings.is_workspace_host() {
        return Ok(None);
    }
    let address = std::env::var("FUZUKUE_DOGFOOD_TAILSCALE_LISTEN").ok();
    let root = match native {
        Some(native) => Some(remote_enrollment::native_enrollment_root(native.root)),
        None => std::env::var_os("FUZUKUE_REMOTE_ENROLLMENT").map(PathBuf::from),
    };
    let Some(root) = root else {
        if address.is_some() {
            anyhow::ensure!(settings.listen_address.is_loopback(), "Expected a loopback primary listener");
            eprintln!("The Tailscale listener requires FUZUKUE_REMOTE_ENROLLMENT.");
        }
        return Ok(None);
    };
    let installed_endpoint = if native.is_some() {
        remote_enrollment::configured_endpoint(&root)?
    } else {
        None
    };
    let address = match (installed_endpoint, address) {
        (Some(endpoint), _) => Some(endpoint),
        (None, Some(address)) => Some(managed_tailnet_address(&address, settings.port)?),
        (None, None) => None,
    };
    if address.is_some() {
        anyhow::ensure!(settings.listen_address.is_loopback(), "Expected a loopback primary listener");
    }
    Ok(address.map(|address| (address, root)))
}

impl Server {
    pub(crate) fn front_instructions(&self, cwd: &Path) -> Result<String> {
        let source = if self.settings.is_workspace_host() {
            workspace_host::SOURCE_INSTRUCTIONS
        } else {
            crate::desk::SOURCE_INSTRUCTIONS
        };
        let instructions = jobs::front_instructions(cwd, source)?;
        #[cfg(unix)]
        if self.mail_enabled() {
            return Ok(instructions + crate::mail::prompt());
        }
        Ok(instructions)
    }

    pub(crate) fn mail_enabled(&self) -> bool {
        #[cfg(unix)]
        { self.mail.is_some() }
        #[cfg(not(unix))]
        { false }
    }

    async fn sync_workspace_slots(&self) {
        // Routes may come online after the server or reconnect after a setting change.
        let mut failed = std::collections::HashSet::new();
        loop {
            let slots = self.settings.chat_defaults().toryo_slots_per_workspace;
            let mut updates = JoinSet::new();
            for route in self.settings.workspaces() {
                updates.spawn(async move {
                    let workspace = (!route.project_workspace.is_empty()).then_some(route.project_workspace.as_str());
                    let result = route.set_workspace_slots(workspace, true, slots).await;
                    (route.host, result)
                });
            }
            while let Some(update) = updates.join_next().await {
                let Ok((host, result)) = update else { continue };
                match result {
                    Ok(()) => { failed.remove(&host); }
                    Err(error) if failed.insert(host.clone()) => {
                        eprintln!("fuzukue-server set workspace slots on {host}: {error:#}");
                    }
                    Err(_) => {}
                }
            }
            tokio::select! {
                () = self.settings.workspace_slots_changed.notified() => {},
                () = sleep(Duration::from_secs(30)) => {},
            }
        }
    }

    async fn serve(self: Arc<Self>, native: Option<&NativeService<'_>>) -> Result<()> {
        let tailnet = match tailnet_listener(&self.settings, native) {
            Err(error) if native.is_some() => {
                eprintln!("Cannot configure the authenticated Tailscale listener: {error:#}");
                None
            }
            result => result?,
        };
        self.serve_with_tailnet(native, move |clients| async move {
            match tailnet {
                Some((address, root)) => accept_tailnet(address, root, clients).await,
                None => Ok(()),
            }
        }).await
    }

    async fn serve_with_tailnet<F>(
        self: Arc<Self>,
        native: Option<&NativeService<'_>>,
        listen_tailnet: impl FnOnce(mpsc::Sender<(TcpStream, Arc<RemoteAuth>)>) -> F,
    ) -> Result<()>
    where
        F: std::future::Future<Output = Result<()>> + Send + 'static,
    {
        anyhow::ensure!(!fuzukue_server_protocol::update::operator::is_tailscale(self.settings.listen_address.into()),
            "Use the authenticated listener for a Tailscale address");
        let listener =
            TcpListener::bind((self.settings.listen_address, self.settings.port)).await?;
        eprintln!("fuzukue-server listening on {}", listener.local_addr()?);
        let dev_probe = if native.is_none() && cfg!(all(feature = "dev-relay", target_os = "linux")) {
            std::env::var_os("FUZUKUE_DEV_IDLE").map(PathBuf::from)
        } else {
            None
        };
        let idle_hint = std::env::var_os("FUZUKUE_V2_IDLE").map(PathBuf::from);
        let idle_file = match native {
            Some(native) => Some(native.root.join("native-drain")),
            None => std::env::var_os("FUZUKUE_IDLE_SHUTDOWN_FILE").map(PathBuf::from),
        };
        let dev_shutdown = dev_probe.as_ref().and(idle_file.as_deref());
        let requests = Arc::new(RwLock::new(false));
        let operator = match native {
            Some(native) => Some(operator::Operator::local(native.root.to_owned())),
            None if self.settings.is_workspace_host() => None,
            None => operator::Operator::configured()?,
        };
        let operator_requests = Arc::clone(&requests);
        let serve_operator = async {
            if let Some(operator) = operator.clone() {
                operator.serve(operator_requests).await;
            }
            std::future::pending::<()>().await;
        };
        tokio::pin!(serve_operator);
        let mut connections = JoinSet::new();
        #[cfg(all(feature = "dev-relay", target_os = "linux"))]
        if !self.settings.is_workspace_host() && dev_relay::enabled() {
            anyhow::ensure!(native.is_none() && self.settings.listen_address == Ipv4Addr::LOCALHOST
                && self.settings.port == 0 && self.settings.client_update.is_none(),
                "Expected isolated Dev settings");
            let (server, requests) = (Arc::clone(&self), Arc::clone(&requests));
            connections.spawn(async move {
                if let Err(error) = dev_relay::start(server, requests).await {
                    eprintln!("Dev handoff failed: {error:#}");
                }
                Ok(())
            });
        }
        let (tailnet_clients, mut tailnet) = mpsc::channel(1);
        if let Some(native) = native {
            (native.publish_ready)(listener.local_addr()?)?;
        }
        connections.spawn(listen_tailnet(tailnet_clients));
        let remote_capacity = Arc::new(tokio::sync::Semaphore::new(64));
        if let Some(feed) = client_updates::Feed::configured(&self.settings) {
            let server = Arc::clone(&self);
            connections.spawn(async move { server.client_updates.watch_feed(feed).await });
        }
        let server = Arc::clone(&self);
        connections.spawn(async move {
            let mut clock = interval(Duration::from_secs(120));
            clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                clock.tick().await;
                if let Err(error) = crate::github::poll(&server).await {
                    eprintln!("fuzukue-server GitHub inbox: {error:#}");
                }
            }
        });
        let server = Arc::clone(&self);
        connections.spawn(async move {
            let mut retention = interval(Duration::from_secs(60));
            retention.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                retention.tick().await;
                if let Err(error) = server.maintain_running_work_cursors().await {
                    eprintln!("fuzukue-server running-work retention: {error:#}");
                }
            }
        });
        let mut jobs = JoinSet::new();
        let mut running = HashSet::new();
        let mut workers = WorkerAttempts::default();
        let (pause_workers, _) = watch::channel(false);
        let keep_toryo = native.is_none() && operator.is_some()
            && std::env::var_os("FUZUKUE_DOGFOOD_KEEP_TORYO").as_deref() == Some(std::ffi::OsStr::new("1"));
        let mut inactivity = interval(tab_inactivity::INTERVAL);
        inactivity.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut reminders = interval(Duration::from_secs(30));
        reminders.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut clock = interval(Duration::from_millis(250));
        clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let shutdown = shutdown_signal();
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                _ = &mut serve_operator => unreachable!(),
                client = listener.accept() => {
                    let (stream, peer) = client?;
                    let server = Arc::clone(&self);
                    let requests = Arc::clone(&requests);
                    connections.spawn(async move {
                        stream.set_nodelay(true)?;
                        let (input, output) = stream.into_split();
                        let access = if peer.ip().is_loopback() { Access::Local } else { Access::Network };
                        server.client_with_shutdown(input, output, &requests, access).await
                    });
                }
                Some((socket, auth)) = tailnet.recv() => {
                    if let Ok(permit) = Arc::clone(&remote_capacity).try_acquire_owned() {
                        let server = Arc::clone(&self);
                        let requests = Arc::clone(&requests);
                        connections.spawn(async move {
                            let _permit = permit;
                            socket.set_nodelay(true)?;
                            let (stream, id, peer, address) = tokio::time::timeout(
                                fuzukue_server_protocol::enrollment::IO_TIMEOUT,
                                auth.authenticate(socket),
                            ).await??;
                            let (input, mut output) = tokio::io::split(stream);
                            let result = tokio::select! {
                                result = auth.expires(id, peer, address) => result,
                                result = server.client_with_shutdown(input, &mut output, &requests, Access::Enrolled(&auth, id)) => result,
                            };
                            let closed = tokio::time::timeout(client_updates::WRITE_TIMEOUT, output.shutdown()).await;
                            result?;
                            closed??;
                            Ok(())
                        });
                    }
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
                _ = inactivity.tick() => {
                    let server = Arc::clone(&self);
                    let requests = Arc::clone(&requests);
                    connections.spawn(async move {
                        let stopping = requests.read().await;
                        if *stopping {
                            return Ok(());
                        }
                        if let Err(error) = server.close_inactive_editor_tabs().await {
                            eprintln!("fuzukue-server inactive tabs: {error:#}");
                        }
                        Ok(())
                    });
                }
                done = jobs.join_next(), if !jobs.is_empty() => {
                    let thread = done.context("Missing fuzukue-server job")??;
                    running.remove(&thread);
                    self.wake_jobs.notify_one();
                }
                done = workers.tasks.join_next(), if !workers.tasks.is_empty() => {
                    let (id, retry) = done.context("Missing fuzukue-server worker")??;
                    workers.finished(&id, retry, dev_shutdown);
                    self.wake_jobs.notify_one();
                }
                _ = reminders.tick() => {
                    if self.store.remind_worker_prompts(jobs::overview::now_ms())? {
                        self.wake_jobs.notify_one();
                    }
                }
                _ = clock.tick() => {
                    if let Some(native) = native {
                        if native.root.join("native-force-stop").is_file() {
                            return Ok(());
                        }
                        (native.check_workers)()?;
                    }
                    let probe = dev_probe.as_ref().filter(|file| file.is_file());
                    let update_pending = operator.as_ref().is_some_and(operator::Operator::pending);
                    let draining = idle_file.as_ref().is_some_and(|path| path.is_file()) || update_pending;
                    if probe.is_some() || draining {
                        // The update uses the relay mailbox, never a desk turn
                        // or an application request holding this same lock.
                        if let Ok(_gate) = requests.try_write() {
                            if let Ok(work) = self.store.pending_work(&running, &workers.claimed) {
                                workers.report_wait(probe.map(PathBuf::as_path), work, jobs.is_empty());
                            }
                        }
                    } else {
                        workers.waiting_for = None;
                    }
                    if let Some(path) = &idle_hint {
                        fuzukue_server_protocol::update::report_idle(path, || {
                            let Ok(_gate) = requests.try_write() else { return false };
                            jobs.is_empty() && workers.tasks.is_empty()
                                && self.store.active_turns().is_ok_and(|turns| turns.is_empty())
                                && self.store.active_workers().is_ok_and(|jobs| jobs.is_empty())
                        });
                    }
                    if update_pending && keep_toryo {
                        pause_workers.send_if_modified(|paused| !std::mem::replace(paused, true));
                    }
                    if draining {
                        if let Ok(mut stopping) = requests.try_write() {
                            if jobs.is_empty() && workers.tasks.is_empty() {
                                // Promote durable events before deciding whether the server is idle.
                                if self.store.admit_external_events()? {
                                    self.changed.send_replace(());
                                }
                                if self.store.active_turns()?.is_empty()
                                    && workers.drained(&self.store, *pause_workers.borrow())?
                                {
                                    *stopping = true;
                                    return Ok(());
                                }
                            }
                        }
                    }
                    if *pause_workers.borrow() {
                        self.wake_jobs.notify_one();
                        continue;
                    }
                    let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;
                    for schedule in &self.settings.recurring {
                        match self.store.schedule(&schedule.name, &schedule.text, schedule.interval_seconds, now) {
                            Ok(true) => { self.changed.send_replace(()); }
                            Ok(false) => {}
                            Err(error) => eprintln!("fuzukue-server schedule {}: {error:#}", schedule.name),
                        }
                    }
                    self.wake_jobs.notify_one();
                }
                _ = self.wake_jobs.notified() => {
                    let pending = self.store.pending_work(&running, &workers.claimed)?;
                    let admitted = pending.external && self.store.admit_external_events()?;
                    if admitted {
                        self.changed.send_replace(());
                    }
                    if let Err(error) = self.desk.release_closed(&self.store).await {
                        eprintln!("fuzukue-server tab cleanup: {error:#}");
                    }
                    let turns = if admitted || pending.turns { self.store.active_turns()? } else { Vec::new() };
                    for turn in turns {
                        if running.insert(turn.thread_id.clone()) {
                            let server = Arc::clone(&self);
                            let thread = turn.thread_id.clone();
                            jobs.spawn(async move {
                                if let Err(error) = jobs::run_desk(&server, turn).await {
                                    eprintln!("fuzukue-server turn in {thread}: {error:#}");
                                    sleep(Duration::from_secs(3)).await;
                                }
                                thread
                            });
                        }
                    }
                    if *pause_workers.borrow() || pending.worker.is_none() {
                        continue;
                    }
                    let limit = self.settings.chat_defaults().max_active_jobs_per_thread;
                    for job in self.store.dispatchable_workers(&workers.claimed, limit)? {
                        workers.start(&self, job, &pause_workers);
                    }
                }
                signal = &mut shutdown => return signal,
            }
        }
    }

    pub(crate) fn notify_jobs(&self) {
        self.wake_jobs.notify_one();
    }

    pub(crate) fn subscribe_changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub(crate) fn activity_changed(&self) {
        self.changed.send_replace(());
    }

    pub(crate) fn announce_changes(&self) {
        self.changed.send_replace(());
        self.notify_jobs();
    }

    pub fn checkpoint(
        &self,
        turn: &Turn,
        work: Option<&Value>,
        pending: Option<&str>,
        events: &[EventBody],
    ) -> Result<()> {
        self.store.checkpoint(turn, work, pending, events)?;
        if !events.is_empty() {
            self.changed.send_replace(());
        }
        Ok(())
    }

    #[cfg(test)]
    async fn client(
        &self,
        input: impl AsyncRead + Unpin,
        output: impl AsyncWrite + Unpin,
    ) -> Result<()> {
        self.client_with_shutdown(input, output, &RwLock::new(false), Access::Local).await
    }

    async fn client_with_shutdown(
        &self,
        input: impl AsyncRead + Unpin,
        mut output: impl AsyncWrite + Unpin,
        requests: &RwLock<bool>,
        access: Access<'_>,
    ) -> Result<()> {
        let mut input = BufReader::new(input);
        let mut status_nonce: Option<[u8; 32]> = None;
        let mut upload = None;
        let mut first = true;
        let mut durable_replay = false;
        let mut update_status = false;
        let mut client_push = false;
        let mut managed_update = false;
        let local = matches!(access, Access::Local);
        let operator = if local { operator::Operator::configured()? } else { None };
        let mut negotiated_documents = None;
        let mut writing = negotiation::WritingCapabilities::default();
        let mut thread_history_pages = false;
        let mut research_desk = false;
        let mut break_chat = false;
        let mut plan_dispatch = false;
        let mut overview = false;
        let mut file_stream = false;
        let mut pdf_batch = false;
        let mut create_file = false;
        let mut tab_work_events = false;
        let mut desk_papers = false;
        let mut desk_ui = false;
        let mut desk_yumark_app = false;
        let mut role_model_stream = false;
        let mut role_model_fast = false;
        let mut chat_title_updates = false;
        let mut desk_reply_preview = false;
        let mut work_caps = WorkCapabilities::default();
        loop {
            let mut frame = Vec::new();
            if (&mut input)
                .take(MAX_REQUEST)
                .read_until(b'\n', &mut frame)
                .await?
                == 0
            {
                return Ok(());
            }
            if !frame.ends_with(b"\n") {
                send(
                    &mut output,
                    error(
                        "invalid_request",
                        "Expected a complete request line of at most 1 MiB",
                    ),
                )
                .await?;
                return Ok(());
            }
            access.check()?;
            let can_negotiate = std::mem::replace(&mut first, false);
            let request = serde_json::from_slice::<Request>(&frame);
            let mut permit = Some(requests.read().await);
            if permit.as_deref() == Some(&true) {
                return send(&mut output, error("shutdown", "The supervisor is stopping"))
                    .await;
            }
            if matches!(request, Ok(Request::WatchEditorTabDrafts { .. }
                | Request::WatchOpenWork { .. } | Request::Subscribe { .. }
                | Request::WatchEditorTabOpenWork { .. } | Request::SubscribeEditorTab { .. }
                | Request::WatchConversationAlerts | Request::WatchClientUpdates { .. }
                | Request::SubscribeEditorTabWithDocumentEvents { .. } | Request::WatchFile { .. }))
            {
                // A long-lived read stream must not prevent the server from draining.
                permit.take();
            }
            match request {
                Ok(Request::ResearchOverview { .. }) if !overview || !research_desk => {
                    send(&mut output, error("unsupported_capability", "Negotiate the research overview first")).await?;
                }
                Ok(Request::ResearchDesk { .. }) if !research_desk => {
                    send(&mut output, error("unsupported_capability", "Negotiate research_desk_v1 first")).await?;
                }
                Ok(Request::ResearchDesk { ref action, .. }) if action.needs_break_chat() && !break_chat => {
                    send(&mut output, error("unsupported_capability", "Negotiate break_chat_v1 first")).await?;
                }
                Ok(Request::ResearchDesk { ref action, .. }) if action.needs_plan_dispatch() && !plan_dispatch => {
                    send(&mut output, error("unsupported_capability", "Negotiate plan_dispatch_v1 first")).await?;
                }
                Ok(Request::ResearchDesk { action: ResearchAction::Save { .. }, .. })
                    if frame.len() > MAX_SAVE_BYTES => {
                    send(&mut output, error("invalid_request", "Question save exceeds 16 KiB")).await?;
                }
                Ok(ref request) if !writing.large_documents
                    && request.writing_capability() == Some(negotiation::LARGE_DOCUMENTS) =>
                {
                    send(&mut output, error("unsupported_capability", "Negotiate large document editing first")).await?;
                }
                Ok(Request::RunningWorkChallenge) if local => {
                    let nonce = rand::random();
                    status_nonce = Some(nonce);
                    send(&mut output, Response::RunningWorkChallenge { nonce }).await?;
                }
                Ok(Request::RunningWorkStatus { query, proof }) if local => {
                    let response = match status_nonce.take() {
                        Some(nonce) if self.verify_running_work_proof(&nonce, &query, &proof).await.is_ok() => {
                            match self.running_work_status(None, query).await {
                                Ok(report) => Response::RunningWorkStatus { report },
                                Err(err) => error("running_work_status", &err.to_string()),
                            }
                        }
                        _ => error("unauthorized", "A valid Toryo owner proof is required"),
                    };
                    return send(&mut output, response).await;
                }
                Ok(Request::RunningWorkChallenge | Request::RunningWorkStatus { .. }) => {
                    return send(&mut output, error("unauthorized", "Status requires a loopback owner connection")).await;
                }
                Ok(Request::Hello { offer }) if can_negotiate => {
                    let mut capabilities = vec![
                        negotiation::DOCUMENT_EVENTS,
                        negotiation::DURABLE_REPLAY,
                        negotiation::UPDATE_STATUS,
                        negotiation::CLIENT_PUSH_UPDATE,
                        negotiation::CONVERSATION_MODEL_CHOICES,
                        negotiation::CONVERSATION_MODEL_SETTINGS,
                        negotiation::ROLE_MODEL_SETTINGS, negotiation::ROLE_MODEL_FAST,
                        negotiation::ROLE_MODEL_STREAM,
                        negotiation::CHAT_DEFAULTS, negotiation::TORYO_WORKSPACE_SLOTS,
                        negotiation::REGENERATE_REPLY,
                        negotiation::CONVERSATION_ALERTS,
                        negotiation::CHAT_TITLE_UPDATES,
                        negotiation::THREAD_HISTORY_PAGES,
                        negotiation::RESEARCH_DESK, negotiation::PLAN_DISPATCH, negotiation::BREAK_CHAT,
                        negotiation::RESEARCH_OVERVIEW,
                        negotiation::FILE_STREAM, negotiation::PDF_BATCH,
                        negotiation::CREATE_FILE_PROTOCOL,
                        negotiation::TAB_WORK_EVENTS, negotiation::DESK_PAPERS, negotiation::DESK_UI,
                        negotiation::DESK_YUMARK_APP, negotiation::DESK_REPLY_PREVIEW,
                        negotiation::CHAT_FOLLOWUPS,
                        negotiation::DESK_ACTIVITY, negotiation::JOB_ORCHESTRATION,
                    ];
                    if !access.updates() {
                        capabilities.retain(|&cap| !matches!(cap, negotiation::UPDATE_STATUS | negotiation::CLIENT_PUSH_UPDATE));
                    }
                    if local && operator.is_some() && std::env::var_os("FUZUKUE_DOGFOOD_KEEP_TORYO").is_none() {
                        capabilities.push(negotiation::MANAGED_UPDATE);
                    }
                    let Some(ack) = Hello::local(&capabilities).with_writing().negotiate(&offer) else {
                        return send(&mut output, error(negotiation::INCOMPATIBLE_VERSION, negotiation::UPDATE_REQUIRED)).await;
                    };
                    durable_replay = ack.supports(negotiation::DURABLE_REPLAY);
                    update_status = ack.supports(negotiation::UPDATE_STATUS);
                    client_push = ack.version >= 3 && ack.supports(negotiation::CLIENT_PUSH_UPDATE);
                    managed_update = client_push && ack.supports(negotiation::MANAGED_UPDATE);
                    negotiated_documents = Some(ack.supports(negotiation::DOCUMENT_EVENTS));
                    writing = ack.writing();
                    thread_history_pages = ack.supports(negotiation::THREAD_HISTORY_PAGES);
                    overview = ack.supports(negotiation::RESEARCH_OVERVIEW);
                    research_desk = ack.supports(negotiation::RESEARCH_DESK);
                    break_chat = ack.supports(negotiation::BREAK_CHAT);
                    plan_dispatch = ack.supports(negotiation::PLAN_DISPATCH);
                    file_stream = ack.supports(negotiation::FILE_STREAM);
                    pdf_batch = ack.supports(negotiation::PDF_BATCH);
                    create_file = ack.supports(negotiation::CREATE_FILE_PROTOCOL);
                    desk_papers = ack.supports(negotiation::DESK_PAPERS);
                    desk_ui = ack.supports(negotiation::DESK_UI);
                    desk_yumark_app = ack.supports(negotiation::DESK_YUMARK_APP);
                    tab_work_events = ack.supports(negotiation::TAB_WORK_EVENTS);
                    role_model_stream = ack.supports(negotiation::ROLE_MODEL_STREAM);
                    role_model_fast = ack.supports(negotiation::ROLE_MODEL_FAST);
                    desk_reply_preview = ack.supports(negotiation::DESK_REPLY_PREVIEW);
                    work_caps.followups = ack.supports(negotiation::CHAT_FOLLOWUPS);
                    work_caps.orchestration = ack.supports(negotiation::JOB_ORCHESTRATION);
                    work_caps.activity = ack.supports(negotiation::DESK_ACTIVITY);
                    chat_title_updates = ack.supports(negotiation::CHAT_TITLE_UPDATES);
                    send(&mut output, Response::HelloAck { ack }).await?;
                }
                Ok(Request::Hello { .. }) => {
                    return send(&mut output, error("invalid_request", "Hello must be the first request")).await;
                }
                Ok(Request::PostFromEditorTab { source, client_request_id, text, attachment_ids }) => {
                    if !desk_papers {
                        return send(&mut output, error("unsupported_capability", "Negotiate desk_papers first")).await;
                    }
                    let fuzukue_server_protocol::EditorTabTarget::Conversation { thread_id } = &source.target else {
                        return send(&mut output, error("invalid_request", "Expected a conversation tab")).await;
                    };
                    if !self.store.editor_tab_has_thread(&source, thread_id)? {
                        return send(&mut output, error("tab_closed", "The conversation tab has closed")).await;
                    }
                    let (response, new) = self.admit_post(thread_id.clone(), &client_request_id, &text, &attachment_ids, None)?;
                    if let (true, Response::Accepted { cursor, .. }) = (desk_ui && new, &response) {
                        let pending = self.desk.ui.listen(thread_id, *cursor, source.generation, desk_yumark_app);
                        self.announce_changes();
                        permit.take();
                        send(&mut output, response).await?;
                        return pending.serve(self, &access, client_request_id, &mut input, &mut output).await;
                    }
                    let pending = match &response {
                        Response::Accepted { cursor, .. } if new => {
                            let pending = self.desk.papers.listen(thread_id, *cursor, source.generation);
                            self.announce_changes();
                            Some(pending)
                        }
                        _ => None,
                    };
                    permit.take();
                    send(&mut output, response).await?;
                    if let Some(pending) = pending {
                        if let Some(document_id) = pending.wait(self, &mut input).await? {
                            access.check()?;
                            if self.store.editor_tab_has_thread(&source, thread_id)? {
                                send(&mut output, Response::PaperRequested { client_request_id, document_id }).await?;
                            }
                        }
                    }
                    return Ok(());
                }
                Ok(Request::WatchClientUpdates { client }) if client_push => {
                    return self.client_updates.subscribe(client, &mut input, &mut output).await;
                }
                Ok(Request::FetchClientUpdate { platform, sequence }) if client_push => {
                    // Keep the request guard through the final frame and TLS close.
                    let result = self.client_updates.send_artifact(platform, sequence, &mut output).await;
                    let closed = tokio::time::timeout(client_updates::WRITE_TIMEOUT, output.shutdown()).await;
                    result?;
                    closed??;
                    return Ok(());
                }
                Ok(Request::WatchClientUpdates { .. } | Request::FetchClientUpdate { .. }) => {
                    send(&mut output, error("unsupported_capability", "Negotiate client_push_update before requesting it")).await?;
                }
                Ok(Request::ApplyManagedUpdate { sequence }) if managed_update => {
                    let response = if self.client_updates.has_sequence(sequence) {
                        match operator.as_ref().expect("negotiated operator").apply(sequence) {
                            Ok(state) => Response::ManagedUpdate { state },
                            Err(err) => error("managed_update", &err.to_string()),
                        }
                    } else {
                        error("managed_update", "The requested release is no longer available")
                    };
                    send(&mut output, response).await?;
                }
                Ok(Request::ManagedUpdateStatus) if managed_update => {
                    let response = match operator.as_ref().expect("negotiated operator")
                        .request(fuzukue_server_protocol::update::operator::Request::UpdateStatus)
                    {
                        Ok(state) => Response::ManagedUpdate { state },
                        Err(err) => error("managed_update", &err.to_string()),
                    };
                    send(&mut output, response).await?;
                }
                Ok(Request::ApplyManagedUpdate { .. } | Request::ManagedUpdateStatus) => {
                    send(&mut output, error("unsupported_capability", "Negotiate managed_update before requesting it")).await?;
                }
                Ok(Request::UpdateStatus) => {
                    let response = if update_status {
                        match std::env::var_os("FUZUKUE_UPDATE_INSTALL")
                            .map(|root| toryo_core::update_channel::status(std::path::Path::new(&root)))
                            .transpose()
                        {
                            Ok(status) => Response::UpdateStatus { status },
                            Err(_) => error("update_status_unavailable", "Could not read the local update state"),
                        }
                    } else {
                        error("unsupported_capability", "Negotiate update_status before requesting it")
                    };
                    send(&mut output, response).await?;
                }
                Ok(request @ (Request::ListAttachments { .. }
                    | Request::BeginAttachment { .. }
                    | Request::AppendAttachment { .. }
                    | Request::FinishAttachment
                    | Request::ReadAttachment { .. }
                    | Request::RemoveAttachment { .. })) => {
                    send(&mut output, attachments::handle(self, request, &mut upload).await).await?;
                }
                Ok(Request::WatchEditorTabDrafts { window_id }) => {
                    return self.watch_editor_drafts(window_id, &mut input, &mut output).await;
                }
                Ok(Request::CloseEditorTabDraftSession { window_id }) => {
                    self.close_editor_draft_window(&window_id)?;
                    send(&mut output, Response::EditorTabDraftSessionClosed).await?;
                }
                Ok(Request::WatchConversationAlerts) => {
                    return self.watch_conversation_alerts(&mut input, &mut output, chat_title_updates).await;
                }
                Ok(Request::ChangeFollowup { .. }) if !work_caps.followups => {
                    send(&mut output, error("unsupported_capability", "Negotiate chat_followups first")).await?;
                }
                Ok(Request::WatchOpenWork { thread_id }) => {
                    return self
                        .stream(&mut input, &mut output, thread_id, work_caps, None, None)
                        .await;
                }
                Ok(Request::GetThreadPage { thread_id, before, pending_request }) => {
                    let response = if !thread_history_pages {
                        error("unsupported_capability", "Negotiate thread_history_pages before requesting it")
                    } else if before.is_some_and(|cursor| cursor == 0 || i64::try_from(cursor).is_err()) {
                        error("invalid_cursor", "Invalid history page boundary")
                    } else {
                        self.store.thread_page(&thread_id, before, pending_request.as_deref())?
                            .map_or_else(missing, |mut page| {
                                for event in page.thread.events.iter_mut().chain(&mut page.worker_context) {
                                    compatible_event(event, true, desk_reply_preview);
                                }
                                Response::ThreadPage { page }
                            })
                    };
                    send(&mut output, response).await?;
                }
                Ok(Request::Subscribe { thread_id, after }) => {
                    return self
                        .stream(&mut input, &mut output, thread_id, work_caps, Some(EventReplay { after, document_events: false, durable_replay, desk_reply_preview, include_work: false }), None)
                        .await;
                }
                Ok(Request::WatchEditorTabOpenWork { tab, thread_id }) => {
                    return self
                        .stream(&mut input, &mut output, thread_id, work_caps, None, Some(tab))
                        .await;
                }
                Ok(request @ (Request::SubscribeEditorTab { .. } | Request::SubscribeEditorTabWithDocumentEvents { .. })) => {
                    let document_events = negotiated_documents.unwrap_or(true)
                        && matches!(request, Request::SubscribeEditorTabWithDocumentEvents { .. });
                    let (tab, thread_id, after) = match request {
                        Request::SubscribeEditorTab { tab, thread_id, after }
                        | Request::SubscribeEditorTabWithDocumentEvents { tab, thread_id, after } => (tab, thread_id, after),
                        _ => unreachable!(),
                    };
                    return self
                        .stream(&mut input, &mut output, thread_id, work_caps, Some(EventReplay { after, document_events, durable_replay, desk_reply_preview, include_work: document_events && tab_work_events }), Some(tab))
                        .await;
                }
                Ok(Request::WatchFile { document_id, revision }) => {
                    return self.watch_file(&mut input, &mut output, document_id, revision).await;
                }
                Ok(ref request) if !writing.yumark_images
                    && request.writing_capability() == Some(negotiation::YUMARK_IMAGES) =>
                {
                    return send(&mut output, error("unsupported_capability", "Negotiate Yumark images first")).await;
                }
                Ok(Request::YumarkImageData { .. }) => {
                    return send(&mut output, error("invalid_request", "Missing image header")).await;
                }
                Ok(Request::ReadYumarkImage { document_id, locator, name }) => {
                    permit.take();
                    return self.send_yumark_image(document_id, &locator, &name, &mut output).await;
                }
                Ok(Request::ImportYumarkImage { document_id, locator, name, size }) => {
                    // Receive the bounded image before taking the document rename guard.
                    let Ok(data) = fuzukue_server_protocol::yumark_images::receive(&mut input, size).await else {
                        return send(&mut output, error("invalid_request", "Invalid image transfer")).await;
                    };
                    access.check()?;
                    let response = self.import_yumark_image(&document_id, &locator, &name, &data).await;
                    return send(&mut output, response).await;
                }
                Ok(Request::ReadFileStream { document_id }) => {
                    if !file_stream {
                        return send(&mut output, error("unsupported_capability", "Negotiate file_stream first")).await;
                    }
                    permit.take();
                    return self.send_file_stream(document_id, &mut output).await;
                }
                Ok(Request::GetResult {
                    thread_id,
                    result_id,
                }) => {
                    let link = self.store.result_link(&thread_id, &result_id)?;
                    let response = match link {
                        None => missing(),
                        Some((host, job)) => {
                            let result = match self.settings.host(&host) {
                                Some(route) => route
                                    .agent(
                                        serde_json::json!({"op":"result", "job":job}),
                                        "agent_result",
                                    )
                                    .await
                                    .ok(),
                                None => None,
                            };
                            match result {
                                Some(mut result) => {
                                    if result["job"]["changed"] == true {
                                        if let Some(route) = self.settings.host(&host) {
                                            if let Ok(git) = route.agent(
                                                serde_json::json!({"op":"git_result", "job":job}),
                                                "git_result",
                                            ).await {
                                                result["git_result"] = git;
                                            }
                                        }
                                    }
                                    Response::Result { result }
                                }
                                None => error("toryo_unavailable", "Toryo result is unavailable"),
                            }
                        }
                    };
                    send(&mut output, response).await?;
                }
                Ok(Request::AddDevelopmentEnvironment { environment }) => {
                    let response = match self.settings.environment_route(&self.home, &environment) {
                        Ok(route) => match route.agent(serde_json::json!({
                            "op":"list_files", "workspace":route.project_workspace, "relative_path":"",
                        }), "file_entries").await {
                            Ok(_) => match self.settings.add_environment(&self.home, environment, route) {
                                Ok(()) => {
                                    self.settings.workspace_slots_changed.notify_one();
                                    Response::DevelopmentEnvironmentAdded
                                }
                                Err(err) => error("environment", &err.to_string()),
                            },
                            Err(_) => error("environment", "Could not open the selected development environment"),
                        },
                        Err(err) => error("environment", &err.to_string()),
                    };
                    send(&mut output, response).await?;
                }
                Ok(Request::AddReferenceFolder { folder }) => {
                    let request = if fuzukue_server_protocol::is_environment_path(&folder.path) {
                        Request::ListEnvironmentFiles { toryo_id: folder.toryo_id.clone(), path: folder.path.clone() }
                    } else {
                        Request::ListFiles { toryo_id: folder.toryo_id.clone(), relative_path: folder.path.clone() }
                    };
                    let response = match self.document_request(request).await {
                        Response::FileEntries { .. } => match self.store.add_reference_folder(&folder)
                            .and_then(|_| self.store.reference_folders()) {
                            Ok(folders) => Response::ReferenceFolders { folders },
                            Err(_) => error("storage", "Could not save the folder"),
                        },
                        response => response,
                    };
                    send(&mut output, response).await?;
                }
                Ok(Request::CompactContext { thread_id, revision }) => {
                    self.compact_context(&thread_id, &revision, &mut output).await?;
                }
                Ok(Request::ReconnectBackend { thread_id, backend }) => {
                    let response = match self.store.last_cursor(&thread_id)? {
                        None => missing(),
                        Some(_) if self.store.active_turn(&thread_id)?.is_some() => error("busy", "The desk is busy"),
                        Some(cursor) => match self.desk.reconnect(&self.home, backend).await {
                            Ok(()) => Response::Accepted { thread_id, cursor },
                            Err(_) => error("backend_unavailable", "Could not reconnect the desk backend"),
                        },
                    };
                    send(&mut output, response).await?;
                }
                Ok(Request::GetRateLimits) => {
                    let providers = self.desk.rate_limits.current().await;
                    send(&mut output, Response::RateLimits { providers }).await?;
                }
                Ok(Request::ListGitHistory { skip, head }) => {
                    let response = match self.settings.workspace(None) {
                        Ok(route) => match route.agent(serde_json::json!({
                            "op":"git_history", "workspace":route.project_workspace, "skip":skip, "head":head,
                        }), "git_history").await {
                            Ok(value) => serde_json::from_value(serde_json::json!({
                                "type":"git_history",
                                "commits":value["commits"],
                                "github_url":value["github_url"],
                            })).unwrap_or_else(|_| error("git_history", "Invalid Git history response")),
                            Err(_) => error("git_history", "Git history is unavailable"),
                        },
                        Err(_) => error("git_history", "No default development environment"),
                    };
                    send(&mut output, response).await?;
                }
                Ok(request @ (Request::GitHubStatus | Request::CreateGitHubReport { .. }
                    | Request::ListGitHubIssues { .. } | Request::LinkGitHubIssue { .. } | Request::UnlinkGitHubIssue { .. }
                    | Request::GetGitHubIssue { .. } | Request::ReplyToGitHubIssue { .. }
                    | Request::SetGitHubIntake { .. } | Request::ForwardGitHubIssue { .. } | Request::ListGitHubInbox { .. } | Request::ForwardGitHubComment { .. })) => {
                    let response = crate::github::request(self, request).await.unwrap_or_else(|_| {
                        error("github_error", "The GitHub operation failed")
                    });
                    send(&mut output, response).await?;
                }
                Ok(Request::ReadPdfBatch { .. }) if !pdf_batch => {
                    send(&mut output, error("unsupported_capability", "Negotiate PDF batches first")).await?;
                }
                Ok(request @ Request::CreateFile { .. }) => {
                    if !create_file {
                        return send(&mut output, error("unsupported_capability", "Negotiate file creation first")).await;
                    }
                    send(&mut output, self.document_request(request).await).await?;
                }
                Ok(request @ (Request::ListDocumentRoots | Request::ListEnvironments | Request::ListEnvironmentFiles { .. } | Request::ResolveEnvironmentPath { .. } | Request::ListFiles { .. } | Request::MigrateDocument { .. } | Request::ReadFileChunk { .. } | Request::ReadDocument { .. } | Request::ReadPdfBatch { .. } | Request::ReadDocumentRange { .. } | Request::PreviewDocumentEdit { .. }
                    | Request::WriteDocument { .. } | Request::RenameDocument { .. })) => {
                    let response = match self.document_request(request).await {
                        Response::DocumentRead { ref snapshot, .. } if snapshot.text.len() > writing.document_limit() =>
                            document_edits::file_too_large(),
                        Response::DocumentEditPreview { ref preview, .. } if preview.text.len() > writing.document_limit() =>
                            document_edits::file_too_large(),
                        Response::DocumentWrite { document_id, operation_id, outcome } =>
                            Response::DocumentWrite { document_id, operation_id, outcome: outcome.for_peer(writing) },
                        response => response,
                    };
                    send(&mut output, response).await?;
                }
                Ok(request @ (Request::LocatePdf { .. } | Request::LocateSourceInPdf { .. }
                    | Request::SearchCitations { .. } | Request::CheckCitations { .. }
                    | Request::ListCitationLocations { .. } | Request::ListCitationLiterature { .. })) => {
                    let capability = request.writing_capability().expect("writing request");
                    let response = if writing.supports(capability) {
                        let mut response = self.document_request(request).await;
                        if !writing.citation_locations {
                            if let Response::CitationMatches { matches } = &mut response {
                                for hit in matches { hit.usage = None; }
                            }
                        }
                        response
                    } else if negotiation::WritingCapabilities::IMPLEMENTED.supports(capability) {
                        error("unsupported_capability", &format!("Negotiate {capability} before requesting it"))
                    } else {
                        error("unsupported_capability", &format!("{capability} is not implemented"))
                    };
                    send(&mut output, response).await?;
                }
                Ok(Request::StreamRoleModelSettings { thread_id }) if role_model_stream => {
                    self.stream_role_models(thread_id.as_deref(), &mut output).await?;
                }
                Ok(request) => {
                    let request = match request {
                        Request::GetThreadWithDocumentEvents { thread_id }
                            if negotiated_documents == Some(false) => Request::GetThread { thread_id },
                        request => request,
                    };
                    let result = match request {
                        Request::GetRoleModelSettings { thread_id, discover } => {
                            let catalog = if discover { Some(self.desk.catalog(self, true).await) } else { None };
                            self.role_model_settings(thread_id.as_deref(), catalog)
                        }
                        Request::SetRoleModel { thread_id, role, selection } => {
                            self.set_role_model(thread_id.as_deref(), role, selection, role_model_fast).await
                        }
                        Request::GetConversationModelSettings { thread_id, discover } => {
                            let catalog = if discover && self.store.conversation_model_setting(&thread_id)?.is_some() {
                                Some(self.desk.catalog(self, false).await)
                            } else {
                                None
                            };
                            self.conversation_model_settings(&thread_id, catalog)
                        }
                        Request::SetConversationModelSettings { thread_id, selection } => {
                            self.set_conversation_model_settings(&thread_id, selection, role_model_fast).await
                        }
                        request => self.dispatch(request),
                    };
                    let response = match result {
                        Ok(Response::DocumentEditProposal { ref edit, ref proposal, .. })
                            if edit.base.text.len().max(proposal.text.len()) > writing.document_limit() =>
                            document_edits::file_too_large(),
                        Ok(Response::ResearchQuestion { thread_id, question, mut events, has_more }) => {
                            for link in &mut events {
                                compatible_event(&mut link.event, negotiated_documents == Some(true), false);
                            }
                            Response::ResearchQuestion { thread_id, question, events, has_more }
                        }
                        Ok(Response::Thread { mut thread }) => {
                            for event in &mut thread.events {
                                compatible_event(event, true, desk_reply_preview);
                            }
                            Response::Thread { thread }
                        }
                        Ok(response) => response,
                        Err(error) => {
                            eprintln!("fuzukue-server conversation database: {error:#}");
                            self::error("storage", "Conversation storage is unavailable")
                        }
                    };
                    send(&mut output, response).await?;
                }
                Err(_) => {
                    send(
                        &mut output,
                        error("invalid_request", "Invalid protocol request"),
                    )
                    .await?
                }
            }
        }
    }

    fn admit_post(
        &self, thread_id: String, request: &str, text: &str, attachments: &[String],
        question: Option<(&str, u64)>,
    ) -> Result<(Response, bool)> {
        if !valid_request_id(request) {
            return Ok((error("invalid_request", "A client-generated request ID is required"), false));
        }
        if attachments.len() > fuzukue_server_protocol::MAX_MESSAGE_ATTACHMENTS
            || attachments.iter().collect::<HashSet<_>>().len() != attachments.len()
        {
            return Ok((error("invalid_request", "Specify at most eight distinct attachments"), false));
        }
        let admission = self.store.admit_post(&thread_id, request, text, attachments, question)?;
        let new = matches!(admission, Admission::New(_));
        let response = match admission {
            Admission::New(cursor) | Admission::Replay(cursor) => Response::Accepted { thread_id, cursor },
            Admission::Busy => error("busy", "The thread already has an active turn"),
            Admission::Conflict if question.is_some() => error("conflict", "The question changed, is archived, or the request ID is in use"),
            Admission::Missing if question.is_some() => error("not_found", "Unknown research question or thread"),
            Admission::Conflict => error("conflict", "The request ID was already used for a different message"),
            Admission::Missing => missing(),
            Admission::AttachmentMissing => error("not_found", "Unknown inbox attachment"),
        };
        Ok((response, new))
    }

    fn post_document_instruction(
        &self,
        document_id: &str,
        client_request_id: &str,
        route: &DocumentRoute,
        text: &str,
        edit: Option<&DocumentEditContext>,
    ) -> Result<Response> {
        if !valid_request_id(client_request_id) || text.trim().is_empty() {
            return Ok(error("invalid_request", "A client request ID and instruction are required"));
        }
        if edit.is_some_and(|context| !context.is_valid()) {
            return Ok(error("invalid_document_edit", "Invalid base revision, text, or selection"));
        }
        Ok(document_response(
            self.store.post_document_instruction(
                document_id, client_request_id, route, text, edit,
                self.settings.chat_defaults().default_permission_mode,
            )?,
            |(thread_id, cursor)| Response::Accepted { thread_id, cursor },
        ))
    }

    async fn stream_role_models(
        &self, thread: Option<&str>, output: &mut (impl AsyncWrite + Unpin),
    ) -> Result<()> {
        use fuzukue_server_protocol::ConversationBackend::{Claude, Codex};
        let settings = self.role_model_settings(thread, self.desk.ready_catalog())?;
        let cold = matches!(settings, Response::RoleModelSettings { catalog: None, .. });
        send(output, settings).await?;
        if cold {
            let load = |backend| async move {
                let models = self.desk.models(self, backend, true).await.unwrap_or_default();
                Response::RoleModelCatalog { backend, models }
            };
            let codex = load(Codex);
            let claude = load(Claude);
            tokio::pin!(codex, claude);
            tokio::select! {
                page = &mut codex => {
                    send(output, page).await?;
                    send(output, claude.await).await?;
                }
                page = &mut claude => {
                    send(output, page).await?;
                    send(output, codex.await).await?;
                }
            }
        }
        Ok(())
    }

    fn role_model_settings(
        &self, thread: Option<&str>, catalog: Option<Vec<fuzukue_server_protocol::ConversationModelOption>>,
    ) -> Result<Response> {
        if let Some(thread) = thread {
            if self.store.conversation_model_setting(thread)?.is_none() {
                return Ok(missing());
            }
        }
        let mut defaults = std::collections::BTreeMap::new();
        let mut overrides = std::collections::BTreeMap::new();
        for role in ModelRole::ALL {
            let default = self.default_role_model(role)?;
            if let Some(thread) = thread {
                if let Some(choice) = self.role_override(thread, role)? {
                    overrides.insert(role, choice);
                }
            }
            defaults.insert(role, default);
        }
        Ok(Response::RoleModelSettings { defaults, overrides, catalog })
    }

    async fn validate_model_selection(
        &self, choice: &mut ConversationModelSelection, current: &ConversationModelSelection,
        fast_capable: bool, cached: bool,
    ) -> Result<(), Response> {
        let Some(backend) = choice.backend else {
            return Err(error("conversation_model", "Choose a backend for the model"));
        };
        let same_model = choice.backend == current.backend && choice.model == current.model;
        if !fast_capable && choice.fast == FastMode::Off && !choice.automatic && same_model {
            // Legacy clients have no tier controls. An effort edit must not reset them.
            choice.fast = current.fast;
            choice.automatic = current.automatic;
        }
        if choice.fast == FastMode::Auto && !choice.automatic {
            return Err(error("conversation_model", "Automatic Fast requires automatic model selection"));
        }
        if (choice.automatic || choice.fast != FastMode::Off)
            && backend != fuzukue_server_protocol::ConversationBackend::Codex
        {
            return Err(error("conversation_model", "Fast and automatic selection require Codex"));
        }
        // Existing role settings can be restored even when discovery is offline.
        // An explicit priority request always needs a compatible catalog entry.
        let configured = cached && same_model && (choice.effort.is_none() || choice.effort == current.effort);
        if !configured || choice.fast == FastMode::On {
            let models = self.desk.models(self, backend, cached).await.unwrap_or_default();
            if !configured && !choice.candidates(&models).any(|model| model.model == choice.model) {
                return Err(error("conversation_model", "The selected model or effort is unavailable"));
            }
            if choice.fast == FastMode::On && !choice.supports_fast(&models) {
                return Err(error("fast_unavailable", "Fast is unavailable for this model and effort"));
            }
        }
        Ok(())
    }

    async fn set_role_model(
        &self, thread: Option<&str>, role: ModelRole, mut selection: Option<ConversationModelSelection>,
        fast_capable: bool,
    ) -> Result<Response> {
        if let Some(choice) = &mut selection {
            let current = match thread {
                Some(thread) => self.resolve_role_model(thread, role)?,
                None => self.default_role_model(role)?,
            };
            if let Err(response) = self.validate_model_selection(choice, &current, fast_capable, true).await {
                return Ok(response);
            }
        }
        match self.store.set_role_model(thread, role, selection.as_ref()) {
            Ok(()) => self.role_model_settings(thread, None),
            Err(err) => Ok(error("conversation_model", &err.to_string())),
        }
    }

    fn conversation_model_settings(
        &self,
        thread: &str,
        catalog: Option<Vec<fuzukue_server_protocol::ConversationModelOption>>,
    ) -> Result<Response> {
        if self.store.conversation_model_setting(thread)?.is_none() {
            return Ok(missing());
        }
        let selection = self.store.conversation_selection(thread)?;
        Ok(Response::ConversationModelSettings {
            next: self.resolve_role_model(thread, ModelRole::Front)?,
            selection,
            default: self.default_role_model(ModelRole::Front)?,
            last_used: self.store.last_conversation_model(thread)?,
            catalog,
        })
    }

    async fn set_conversation_model_settings(
        &self, thread: &str, mut selection: Option<ConversationModelSelection>, fast_capable: bool,
    ) -> Result<Response> {
        if let Some(choice) = &mut selection {
            let current = self.resolve_role_model(thread, ModelRole::Front)?;
            if let Err(response) = self.validate_model_selection(choice, &current, fast_capable, false).await {
                return Ok(response);
            }
        }
        match self.store.set_conversation_selection(thread, selection.as_ref()) {
            Ok(()) => self.conversation_model_settings(thread, None),
            Err(err) => Ok(error("conversation_model", &err.to_string())),
        }
    }

    fn dispatch(&self, request: Request) -> Result<Response> {
        if let Some(response) = editor_request(&self.store, &request)? {
            if matches!(
                response,
                Response::EditorTabChanged { .. }
                    | Response::CreatedDocumentTab { tab: Some(_), .. }
                    | Response::EditorTabDraftsSynced { reopened: true }
            ) {
                self.announce_changes();
            }
            return Ok(response);
        }
        let action_response = |thread_id, action| match action {
            Action::Accepted(cursor) => Response::Accepted { thread_id, cursor },
            Action::Missing => missing(),
            Action::Conflict => error("conflict", "The thread has no matching pending action"),
        };
        let response = match request {

            Request::ListThreads => Response::Threads {
                threads: self.store.list()?,
            },
            Request::GetChatDefaults => Response::ChatDefaults {
                settings: self.settings.chat_defaults(),
            },
            Request::SetChatDefaults { default_permission_mode, max_active_jobs_per_thread, toryo_slots_per_workspace } => {
                if max_active_jobs_per_thread.is_some_and(|limit| {
                    !fuzukue_server_protocol::ACTIVE_JOB_LIMIT_RANGE.contains(&limit)
                }) {
                    return Ok(error("invalid_request", "The active job limit must be between 1 and 16"));
                }
                if toryo_slots_per_workspace.is_some_and(|slots| {
                    !fuzukue_server_protocol::TORYO_SLOTS_PER_WORKSPACE_RANGE.contains(&slots)
                }) {
                    return Ok(error("invalid_request", "The workspace slot count must be between 1 and 8"));
                }
                Response::ChatDefaults {
                    settings: self.settings.save_chat_defaults(
                        &self.home, default_permission_mode, max_active_jobs_per_thread, toryo_slots_per_workspace,
                    )?,
                }
            }
            Request::CreateThread { title } => Response::Thread {
                thread: self.store.create_with_permission(
                    &title, self.settings.chat_defaults().default_permission_mode,
                )?,
            },
            Request::GetThread { thread_id } => {
                self.store.get(&thread_id)?.map_or_else(missing, |mut thread| {
                    for event in &mut thread.events {
                        compatible_event(event, false, true);
                    }
                    Response::Thread { thread }
                })
            }
            Request::GetThreadWithDocumentEvents { thread_id } => self
                .store
                .get(&thread_id)?
                .map_or_else(missing, |thread| Response::Thread { thread }),
            Request::RenameThread { thread_id, title } => {
                let title = title.trim();
                if title.is_empty() || title.contains(['\n', '\r', '\0']) {
                    return Ok(error("invalid_request", "A single-line title is required"));
                }
                if self.store.rename(&thread_id, title)? {
                    Response::ThreadRenamed { thread_id, title: title.to_owned() }
                } else {
                    missing()
                }
            }
            Request::SetPermissionMode { thread_id, mode } => {
                let action = self.store.set_permission_mode(&thread_id, mode)?;
                match action {
                    Action::Conflict => error("busy", "Change permissions between desk turns"),
                    action => action_response(thread_id, action),
                }
            }
            Request::GetConversationModelChoices { thread_id } => {
                let adapter = self.settings.desk.adapter;
                if let Some((model, runtime_model)) = self.store.conversation_models(
                    &thread_id, crate::desk::Desk::runtime(adapter),
                )? {
                    let default = self.settings.models.front.clone();
                    // Both values are configured for the desk adapter; worker routes use a different adapter.
                    let mut models = vec![default.clone()];
                    if let Some(consult) = self.settings.models.consult.as_deref().filter(|v| !v.trim().is_empty()) {
                        if !models.iter().any(|model| model == consult) {
                            models.push(consult.to_owned());
                        }
                    }
                    Response::ConversationModelChoices {
                        models,
                        model,
                        current: runtime_model,
                        default,
                        claude_image_limit: (adapter == Some(toryo_core::AgentAdapter::Claude))
                            .then_some(fuzukue_server_protocol::CLAUDE_IMAGE_LIMIT),
                    }
                } else {
                    missing()
                }
            }
            Request::GetConversationModel { thread_id } => Response::ConversationModel {
                model: self.store.conversation_model(&thread_id)?,
                default: self.settings.models.front.clone(),
            },
            Request::SetConversationModel { thread_id, model } => match self.store.set_conversation_model(&thread_id, model.as_deref()) {
                Ok(()) => Response::ConversationModel { model, default: self.settings.models.front.clone() },
                Err(err) => error("conversation_model", &err.to_string()),
            },
            Request::ListReferenceFolders => Response::ReferenceFolders { folders: self.store.reference_folders()? },
            Request::GetChatModels => Response::ChatModels {
                front: self.settings.models.front.clone(),
                workers: self.settings.workspaces().iter().map(|route| fuzukue_server_protocol::WorkerModel {
                    workspace: route.name().to_owned(),
                    model: route.project_model.clone(),
                }).collect(),
            },
            Request::RegenerateReply { thread_id, expected_cursor } => {
                match self.store.regenerate_reply(&thread_id, expected_cursor)? {
                    Action::Accepted(cursor) => Response::Accepted { thread_id, cursor },
                    Action::Missing => missing(),
                    Action::Conflict => error("conflict", "The latest reply cannot be regenerated. Check the current conversation."),
                }
            }
            Request::ChangeFollowup { thread_id, turn_cursor, id, change } => {
                use fuzukue_server_protocol::FollowupChange;
                let valid = match &change {
                    FollowupChange::Queue { text, attachment_ids } => {
                        (!text.trim().is_empty() || !attachment_ids.is_empty())
                            && attachment_ids.len() <= fuzukue_server_protocol::MAX_MESSAGE_ATTACHMENTS
                    }
                    FollowupChange::Edit { text, .. } => !text.trim().is_empty(),
                    FollowupChange::Cancel { .. } => true,
                };
                if !valid || !valid_request_id(&id) {
                    return Ok(error("invalid_request", "A request ID and a nonempty follow-up are required"));
                }
                match self.store.change_followup(&thread_id, turn_cursor, &id, change)? {
                    Action::Conflict => error("conflict", "The turn or pending message changed, or the combined message exceeds the limit"),
                    action => action_response(thread_id, action),
                }
            }
            Request::ResearchOverview { after, through } => self.store.research_overview(after, through)?,
            Request::ResearchDesk { thread_id, action } => self.research_desk(thread_id, action)?,
            Request::PostMessage { thread_id, client_request_id, text, attachment_ids } =>
                self.admit_post(thread_id, &client_request_id, &text, &attachment_ids, None)?.0,
            Request::PostFromEditorTab { .. } => unreachable!("dedicated post connection"),
            Request::PostDocumentInstruction { document_id, client_request_id, route, text } => {
                self.post_document_instruction(&document_id, &client_request_id, &route, &text, None)?
            }
            Request::PostDocumentEdit { document_id, client_request_id, route, text, edit } => {
                self.post_document_instruction(&document_id, &client_request_id, &route, &text, Some(&edit))?
            }
            Request::GetDocumentEditProposal { document_id, client_request_id } => {
                self.store.document_edit_proposal(&document_id, &client_request_id)?.map_or_else(
                    || error("not_found", "No completed document edit proposal for this request"),
                    |(edit, proposal)| Response::DocumentEditProposal { document_id, edit, proposal },
                )
            }
            Request::ReconnectDocument { document_id, client_request_id, expected_parent, thread_id } => {
                if !valid_request_id(&client_request_id) {
                    return Ok(error("invalid_request", "A client-generated request ID is required"));
                }
                document_response(
                    self.store.change_document_parent(
                        &document_id, &client_request_id, &expected_parent, Some(&thread_id),
                        self.settings.chat_defaults().default_permission_mode,
                    )?,
                    |thread_id| Response::DocumentParentChanged { document_id, thread_id },
                )
            }
            Request::NewDocumentConversation { document_id, client_request_id, expected_parent } => {
                if !valid_request_id(&client_request_id) {
                    return Ok(error("invalid_request", "A client-generated request ID is required"));
                }
                document_response(
                    self.store.change_document_parent(
                        &document_id, &client_request_id, &expected_parent, None,
                        self.settings.chat_defaults().default_permission_mode,
                    )?,
                    |thread_id| Response::DocumentParentChanged { document_id, thread_id },
                )
            }
            Request::SetThreadArchived { thread_id, archived } => {
                #[cfg(unix)]
                let action = {
                    let mut grants = self.grants.lock().map_err(|_| anyhow::anyhow!("Folder grants unavailable"))?;
                    if archived {
                        grants.end_thread(&thread_id, false)?;
                    }
                    self.store.set_thread_archived(&thread_id, archived)?
                };
                #[cfg(not(unix))]
                let action = self.store.set_thread_archived(&thread_id, archived)?;
                action_response(thread_id, action)
            }
            Request::ExternalEvent { thread_id, idempotency_key, text } => {
                if idempotency_key.trim().is_empty() || idempotency_key.contains('\0') || text.trim().is_empty()
                    || crate::github::reserved_key(&idempotency_key) {
                    return Ok(error("invalid_request", "An idempotency key and event text are required"));
                }
                match self.store.enqueue_external_event(&thread_id, &idempotency_key, &text)? {
                    ExternalEventAdmission::Accepted => {
                        self.notify_jobs();
                        Response::ExternalEventAccepted { thread_id }
                    }
                    ExternalEventAdmission::Conflict => {
                        error("conflict", "The idempotency key was already used for different text")
                    }
                    ExternalEventAdmission::Missing => missing(),
                }
            }
            Request::Answer {
                thread_id,
                prompt_id,
                text,
            } => {
                if text.trim().is_empty() {
                    return Ok(error("invalid_request", "An answer is required"));
                }
                let action = self.store.answer(&thread_id, &prompt_id, &text)?;
                action_response(thread_id, action)
            }
            Request::RetryIntegration { thread_id, job_id, stopped_at } => {
                let action = self.store.queue_integration_retry(&thread_id, &job_id, Some(stopped_at))?;
                if matches!(action, Action::Conflict) {
                    if let Some(cursor) = self.store.integrated_job_cursor(&thread_id, &job_id)? {
                        return Ok(Response::Accepted { thread_id, cursor });
                    }
                }
                self.announce_changes();
                action_response(thread_id, action)
            }
            Request::Cancel { thread_id } => {
                let action = self.store.cancel(&thread_id)?;
                action_response(thread_id, action)
            }
            Request::Approve { thread_id, prompt_id, approved } => {
                let action = self.store.approve(&thread_id, &prompt_id, approved)?;
                action_response(thread_id, action)
            }
            Request::ListEditorTabs | Request::ListRecentDocuments | Request::OpenEditorTab { .. } | Request::CloseEditorTab { .. }
            | Request::RestoreEditorTab { .. } | Request::OpenCreatedDocument { .. }
            | Request::RecordDocumentPreview { .. } | Request::RecordEditorTabUse { .. } | Request::SetEditorTabPinned { .. }
            | Request::SyncEditorTabDrafts { .. }
            | Request::RegisterDocument { .. } | Request::GetDocument { .. }
            | Request::ListDocuments
            | Request::ListLegacyTabDocuments { .. } | Request::ListSidebarItems
            | Request::CreateMemo { .. } | Request::GetMemo { .. } | Request::SaveMemo { .. } => {
                unreachable!("handled by editor_request")
            }
            Request::AddDevelopmentEnvironment { .. } | Request::AddReferenceFolder { .. }
            | Request::ListGitHistory { .. } | Request::Hello { .. } | Request::UpdateStatus | Request::WatchOpenWork { .. } | Request::Subscribe { .. } | Request::GetResult { .. }
            | Request::CreateFile { .. } | Request::ListDocumentRoots | Request::ListEnvironments | Request::ListEnvironmentFiles { .. } | Request::ResolveEnvironmentPath { .. } | Request::ListFiles { .. } | Request::MigrateDocument { .. }
            | Request::ReadYumarkImage { .. } | Request::ImportYumarkImage { .. } | Request::YumarkImageData { .. }
            | Request::ReadFileChunk { .. } | Request::ReadFileStream { .. } | Request::WatchFile { .. }
            | Request::ReadPdfBatch { .. } | Request::ReadDocumentRange { .. }
            | Request::ReadDocument { .. } | Request::PreviewDocumentEdit { .. } | Request::WriteDocument { .. }
            | Request::LocatePdf { .. } | Request::LocateSourceInPdf { .. }
            | Request::SearchCitations { .. } | Request::CheckCitations { .. }
            | Request::ListCitationLocations { .. } | Request::ListCitationLiterature { .. }
            | Request::RenameDocument { .. }
            | Request::WatchEditorTabOpenWork { .. } | Request::SubscribeEditorTab { .. }
            | Request::SubscribeEditorTabWithDocumentEvents { .. } | Request::GetThreadPage { .. }
            | Request::WatchConversationAlerts | Request::GetRateLimits | Request::CompactContext { .. }
            | Request::ReconnectBackend { .. }
            | Request::RunningWorkChallenge | Request::RunningWorkStatus { .. }
            | Request::GetRoleModelSettings { .. } | Request::StreamRoleModelSettings { .. }
            | Request::SetRoleModel { .. }
            | Request::GetConversationModelSettings { .. } | Request::SetConversationModelSettings { .. }
            | Request::WatchClientUpdates { .. } | Request::FetchClientUpdate { .. }
            | Request::ApplyManagedUpdate { .. } | Request::ManagedUpdateStatus
            | Request::WatchEditorTabDrafts { .. } | Request::EditorTabDraftCheck { .. }
            | Request::CloseEditorTabDraftSession { .. }
            | Request::ListAttachments { .. } | Request::BeginAttachment { .. }
            | Request::AppendAttachment { .. } | Request::FinishAttachment
            | Request::ReadAttachment { .. } | Request::RemoveAttachment { .. } => {
                unreachable!("handled by client")
            }
            Request::GitHubStatus | Request::CreateGitHubReport { .. } | Request::ListGitHubIssues { .. }
            | Request::LinkGitHubIssue { .. } | Request::UnlinkGitHubIssue { .. } | Request::GetGitHubIssue { .. }
            | Request::ReplyToGitHubIssue { .. } | Request::SetGitHubIntake { .. } | Request::ForwardGitHubIssue { .. } | Request::ListGitHubInbox { .. } | Request::ForwardGitHubComment { .. } => {
                unreachable!("handled by the GitHub request handler")
            }
        };
        if matches!(
            response,
            Response::Accepted { .. } | Response::DocumentParentChanged { .. } | Response::ThreadRenamed { .. }
        ) {
            self.announce_changes();
        }
        Ok(response)
    }

    async fn watch_file(
        &self,
        reader: &mut BufReader<impl AsyncRead + Unpin>,
        writer: &mut (impl AsyncWrite + Unpin),
        document_id: String,
        revision: String,
    ) -> Result<()> {
        let mut previous = Some(revision);
        let mut watch = document_edits::RevisionWatch::default();
        let mut clock = interval(Duration::from_secs(1));
        clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = reader.read_u8() => return Ok(()),
                result = async {
                    clock.tick().await;
                    self.file_revision(&document_id, &mut watch).await
                } => {
                    let current = match result {
                        Ok(revision) => Some(revision),
                        Err(response) if document_renames::is_rename_pending(&response) => continue,
                        Err(_) => None,
                    };
                    if current != previous {
                        send(writer, Response::FileChanged { document_id: document_id.clone(), revision: current.clone() }).await?;
                        previous = current;
                    }
                }
            }
        }
    }

    async fn stream(
        &self,
        reader: &mut BufReader<impl AsyncRead + Unpin>,
        writer: &mut (impl AsyncWrite + Unpin),
        id: String,
        work_caps: WorkCapabilities,
        replay: Option<EventReplay>,
        tab: Option<EditorTab>,
    ) -> Result<()> {
        let mut changed = self.changed.subscribe();
        if let Some(tab) = &tab {
            if !self.store.editor_tab_has_thread(tab, &id)? {
                return send(
                    writer,
                    error("tab_closed", "The editor view is no longer available"),
                )
                .await;
            }
        }
        tokio::select! {
            biased;
            result = self.wait_for_view_end(tab.as_ref(), &id) => result,
            result = async {
                let Some(last) = self.store.last_cursor(&id)? else {
                    return send(writer, missing()).await;
                };
                match replay {
                    Some(replay) if replay.after > last => {
                        send(writer, error("invalid_cursor", "The cursor is ahead of history")).await
                    }
                    replay => self.subscribe(reader, writer, &id, work_caps, replay, &mut changed).await,
                }
            } => result,
        }
    }

    async fn wait_for_view_end(&self, tab: Option<&EditorTab>, thread: &str) -> Result<()> {
        let Some(tab) = tab else {
            return std::future::pending().await;
        };
        let mut changed = self.changed.subscribe();
        loop {
            changed.borrow_and_update();
            if !self.store.editor_tab_has_thread(tab, thread)? {
                return Ok(());
            }
            changed.changed().await?;
        }
    }

    async fn watch_conversation_alerts(
        &self,
        input: &mut BufReader<impl AsyncRead + Unpin>,
        output: &mut (impl AsyncWrite + Unpin),
        chat_title_updates: bool,
    ) -> Result<()> {
        let mut changed = self.subscribe_changes();
        let mut titles = None;
        let mut previous = self.store.conversation_event_tail()?;
        send(output, Response::ConversationAlertsReady).await?;
        loop {
            changed.borrow_and_update();
            let current = self.store.conversation_event_tail()?;
            if current > previous && self.store.has_conversation_alert(previous, current)? {
                send(output, Response::ConversationAlert).await?;
            }
            previous = current;
            if chat_title_updates {
                let current = self.store.thread_titles()?;
                if titles.as_ref() != Some(&current) {
                    send(output, Response::ThreadTitles { titles: current.clone() }).await?;
                    titles = Some(current);
                }
            }
            tokio::select! {
                result = changed.changed() => result?,
                _ = input.fill_buf() => return Ok(()),
            }
        }
    }

    async fn subscribe(
        &self,
        reader: &mut BufReader<impl AsyncRead + Unpin>,
        writer: &mut (impl AsyncWrite + Unpin),
        id: &str,
        work_caps: WorkCapabilities,
        replay: Option<EventReplay>,
        changed: &mut watch::Receiver<()>,
    ) -> Result<()> {
        // The receiver was installed before the first query, so a racing commit either
        // appears in the rows or wakes the next query.
        let mut after = replay.as_ref().map_or(0, |r| r.after);
        let mut previous = None;
        let mut refresh = interval(Duration::from_secs(30));
        refresh.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            changed.borrow_and_update();
            if let Some(replay) = &replay {
                let events = self.store.events_after(id, after)?;
                if !events.is_empty() {
                    // Preserve newline framing and cursor order while sharing
                    // writes across the events already fetched by one query.
                    let mut buffer = Vec::new();
                    for mut event in events {
                        if replay.durable_replay && event.cursor.checked_sub(1) != Some(after) {
                            let Some(mut thread) = self.store.get(id)? else {
                                return send(writer, missing()).await;
                            };
                            for event in &mut thread.events {
                                compatible_event(event, replay.document_events, replay.desk_reply_preview);
                            }
                            let cursor = thread.events.last().map_or(0, |event| event.cursor);
                            writer.write_all(&buffer).await?;
                            buffer.clear();
                            send(writer, Response::CursorExpired {
                                code: "cursor_expired".into(), thread, cursor,
                            }).await?;
                            after = cursor;
                            break;
                        }
                        after = event.cursor;
                        compatible_event(&mut event, replay.document_events, replay.desk_reply_preview);
                        serde_json::to_writer(&mut buffer, &Response::Event {
                            thread_id: id.to_owned(), event,
                        })?;
                        buffer.push(b'\n');
                        if buffer.len() >= 64 * 1024 {
                            writer.write_all(&buffer).await?;
                            buffer.clear();
                        }
                    }
                    writer.write_all(&buffer).await?;
                    // Drain the backlog before computing a current work snapshot.
                    continue;
                }
                if !replay.include_work {
                    tokio::select! {
                        result = changed.changed() => result?,
                        _ = reader.fill_buf() => return Ok(()),
                    }
                    continue;
                }
            }
            let mut work = self.store.open_work(id)?;
            if let Some(desk) = work["desk"].as_object_mut() {
                if !work_caps.followups {
                    desk.remove("followups");
                }
                if work_caps.activity {
                    if let Some(activity) = self.desk.activity.current(id, desk["cursor"].as_i64()) {
                        desk.insert("activity".into(), serde_json::to_value(activity)?);
                    }
                }
            }
            if previous.as_ref() != Some(&work) {
                let mut snapshot = work.clone();
                work_caps.project_jobs(&mut snapshot);
                snapshot["server_now_ms"] = crate::jobs::overview::now_ms().into();
                send(writer, Response::OpenWork { thread_id: id.to_owned(), work: snapshot }).await?;
                previous = Some(work);
            }
            let work = previous.as_ref().unwrap();
            tokio::select! {
                result = changed.changed() => result?,
                _ = reader.fill_buf() => return Ok(()),
                result = async {
                    refresh.tick().await;
                    crate::jobs::refresh_stopped_integrations(self, id, work).await
                }, if work["jobs"].as_array().is_some_and(|jobs| {
                    jobs.iter().any(|job| matches!(job["integration"]["status"].as_str(), Some("stopped" | "needs_rebase")))
                }) => {
                    if let Err(error) = result {
                        eprintln!("fuzukue-server integration status: {error:#}");
                    }
                },
            }
        }
    }
}

async fn send(output: &mut (impl AsyncWrite + Unpin), response: Response) -> Result<()> {
    let mut frame = serde_json::to_vec(&response)?;
    frame.push(b'\n');
    if frame.len() > fuzukue_server_protocol::DOCUMENT_FRAME_BYTES
        && matches!(response, Response::DocumentRead { .. } | Response::DocumentRangeRead { .. }
            | Response::DocumentEditProposal { .. } | Response::DocumentEditPreview { .. }
            | Response::DocumentWrite { .. })
    {
        frame = serde_json::to_vec(&error("document_frame_too_large", "Document reply exceeds 1 MiB"))?;
        frame.push(b'\n');
    }
    output.write_all(&frame).await?;
    Ok(())
}

fn editor_request(store: &Store, request: &Request) -> Result<Option<Response>> {
    let response = match request {
        Request::RecordDocumentPreview { document_id } => {
            if store.record_document_preview(document_id)? {
                Response::DocumentPreviewRecorded
            } else {
                missing_document()
            }
        }
        Request::ListRecentDocuments => Response::Documents { documents: store.recent_documents()? },
        Request::ListEditorTabs => {
            let (tabs, pinned) = store.editor_tab_snapshot()?;
            Response::EditorTabs { tabs, pinned }
        }
        Request::SyncEditorTabDrafts { window_id, revision, protected } => {
            let reopened = store.sync_editor_tab_drafts(window_id, *revision, protected)?;
            Response::EditorTabDraftsSynced { reopened }
        }
        Request::RecordEditorTabUse { tab } => {
            if store.record_editor_tab_use(tab)? {
                Response::EditorTabUseRecorded
            } else {
                error("tab_closed", "The editor tab opening has expired")
            }
        }
        Request::SetEditorTabPinned { tab, pinned, client_request_id } => {
            change_tab(store, client_request_id, TabChange::SetPinned(tab.clone(), *pinned))?
        }
        Request::ListSidebarItems => Response::SidebarItems {
            documents: store.list_documents()?,
            memos: store.list_memos()?,
        },
        Request::CreateMemo { client_request_id } => {
            change_tab(store, client_request_id, TabChange::CreateMemo)?
        }
        Request::GetMemo { memo_id } => store.memo(memo_id)?.map_or_else(
            || error("not_found", "Memo not found"),
            |memo| Response::Memo { memo },
        ),
        Request::SaveMemo { tab, expected_revision, text } => {
            match store.save_memo(tab, *expected_revision, text)? {
                MemoSave::Saved(memo) => Response::Memo { memo },
                MemoSave::Conflict => error("conflict", "The memo changed"),
                MemoSave::Closed => error("tab_closed", "The memo tab opening has expired"),
            }
        }
        Request::OpenEditorTab {
            target,
            client_request_id,
        } => {
            change_tab(store, client_request_id, TabChange::Open(target.clone()))?
        }
        Request::OpenCreatedDocument { source, thread_id, cursor } => {
            let opened = store.open_created_document(source, thread_id, *cursor)?;
            let (tab, focus) = opened.map_or((None, false), |(tab, focus)| (Some(tab), focus));
            Response::CreatedDocumentTab { tab, focus }
        }
        Request::CloseEditorTab {
            tab,
            client_request_id,
        } => {
            change_tab(store, client_request_id, TabChange::Close(tab.clone()))?
        }
        Request::RestoreEditorTab { client_request_id } => {
            change_tab(store, client_request_id, TabChange::Restore)?
        }
        Request::RegisterDocument { locator, display_name, origin_thread_id } => {
            if !valid_locator(locator) || display_name.trim().is_empty() || display_name.contains('\0') {
                return Ok(Some(error("invalid_request", "A canonical file locator and display name are required")));
            }
            document_response(
                store.register_document(locator, display_name, origin_thread_id.as_deref())?,
                |document| Response::Document { document },
            )
        }
        Request::ListDocuments => Response::Documents { documents: store.list_documents()? },
        Request::GetDocument { document_id } => {
            store.document(document_id)?.map_or_else(
                missing_document,
                |document| Response::Document { document },
            )
        }
        Request::ListLegacyTabDocuments { toryo_id } if legacy_document_owner(toryo_id) => {
            Response::LegacyTabDocuments { documents: store.legacy_tab_documents(toryo_id)? }
        }
        Request::ListLegacyTabDocuments { .. } => error("invalid_request", "Invalid legacy document owner"),
        _ => return Ok(None),
    };
    Ok(Some(response))
}

fn change_tab(store: &Store, request_id: &str, change: TabChange) -> Result<Response> {
    if !valid_request_id(request_id) {
        return Ok(error(
            "invalid_request",
            "A client-generated request ID is required",
        ));
    }
    let response = match store.change_editor_tab(request_id, change)? {
        TabOutcome::Applied(tab) => Response::EditorTabChanged { tab },
        TabOutcome::Missing => error("not_found", "Unknown editor tab target"),
        TabOutcome::Deferred => unreachable!("only inactivity closes can be deferred"),
        TabOutcome::Stale => error("tab_closed", "The editor tab opening has expired"),
        TabOutcome::RequestConflict => error(
            "conflict",
            "The request ID was already used for a different editor tab action",
        ),
    };
    Ok(response)
}

// The positional headless fixture supplies deterministic conversation events.
// Use the regular editor handlers and SQLite storage for its tab lifecycle.
#[doc(hidden)]
pub struct FixtureEditorTabs {
    store: Store,
    files: Option<FixtureDocumentRoot>,
}

struct FixtureDocumentRoot {
    root: PathBuf,
    core: toryo_core::ToryoCore,
    actor: toryo_core::ActorId,
    workspace: toryo_core::WorkspaceId,
}

impl FixtureDocumentRoot {
    fn relative_path(&self, path: &str) -> Option<String> {
        if path.is_empty() { return Some(String::new()); }
        let relative = Path::new(path).strip_prefix(&self.root).ok()?.to_str()?;
        let relative = if cfg!(windows) { relative.replace('\\', "/") } else { relative.into() };
        (relative.is_empty() || valid_relative_path(&relative)).then_some(relative)
    }
}

impl FixtureEditorTabs {
    pub fn open(path: &std::path::Path) -> Result<Self> {
        Ok(Self { store: Store::open(&path.with_extension("tabs.sqlite3"))?, files: None })
    }

    pub fn with_files(mut self, management: &std::path::Path, root: &std::path::Path) -> Result<Self> {
        use toryo_core::{ActorId, CopyBackend, ProcessRunner, RequestId, RunSettings, ToryoCore};

        let core = ToryoCore::with_components(
            management, Arc::new(CopyBackend), Arc::new(ProcessRunner), Default::default(),
        )?;
        let actor = ActorId("fixture".into());
        let workspace = core.register_workspace(
            &actor, &RequestId("fixture-files".into()), root, RunSettings::default(),
        )?.accepted.id;
        self.files = Some(FixtureDocumentRoot { root: root.canonicalize()?, core, actor, workspace });
        Ok(self)
    }

    pub fn sync_thread(&self, thread: &fuzukue_server_protocol::Thread) -> Result<()> {
        self.store.write(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO threads (id, title, permission_mode) VALUES (?1, ?2, ?3)",
                rusqlite::params![thread.id, thread.title, serde_json::to_string(&thread.permission_mode)?],
            )?;
            for event in &thread.events {
                tx.execute(
                    "INSERT OR IGNORE INTO events (thread_id, cursor, body) VALUES (?1, ?2, ?3)",
                    rusqlite::params![thread.id, i64::try_from(event.cursor)?, serde_json::to_string(&event.body)?],
                )?;
            }
            Ok(())
        })
    }

    pub fn post_edit(
        &self,
        request: &Request,
        default_permission: PermissionMode,
    ) -> Result<(Response, Option<fuzukue_server_protocol::Thread>)> {
        use fuzukue_server_protocol::{valid_document_text, DocumentEditProposal, DocumentEditReference};

        let Request::PostDocumentEdit { document_id, client_request_id, route, text, edit } = request else {
            unreachable!("fixture document edit request")
        };
        let proposed_text = format!("{}\nFixture edit: {}\n", edit.base.text, text.trim());
        if !valid_request_id(client_request_id) || text.trim().is_empty() || !edit.is_valid()
            || !valid_document_text(&proposed_text)
        {
            return Ok((error("invalid_document_edit", "Invalid fixture document edit"), None));
        }
        let result = self.store.post_document_instruction(
            document_id, client_request_id, route, text, Some(edit), default_permission,
        )?;
        let DocumentOutcome::Accepted((thread_id, cursor)) = result else {
            return Ok((document_response(result, |_| unreachable!()), None));
        };
        if let Some(turn) = self.store.active_turn(&thread_id)?.filter(|turn| u64::try_from(turn.cursor) == Ok(cursor)) {
            let proposal = DocumentEditProposal { base_revision: edit.base.revision.clone(), text: proposed_text };
            let reference = DocumentEditReference {
                document_id: document_id.clone(), client_request_id: client_request_id.clone(),
            };
            self.store.checkpoint(&turn, Some(&serde_json::json!({"document_edit_proposal": proposal})), None, &[
                EventBody::ReplyDelta { text: "Fixture document edit".into(), document_edit: Some(reference) },
                EventBody::TurnFinished { outcome: "completed".into() },
            ])?;
        }
        let thread = self.store.get(&thread_id)?;
        Ok((Response::Accepted { thread_id, cursor }, thread))
    }

    pub fn dispatch(&self, request: &Request) -> Result<Option<Response>> {
        use document_edits::{migrate_listed_document, parent_folder, registered_entries, valid_migration};
        const TORYO: &str = "fixture-toryo";
        const ROOT: &str = "documents";

        let list = |path| {
            self.files.as_ref().and_then(|files| {
                files.core.list_files(&files.actor, &files.workspace, path).ok()
            })
        };
        let unavailable = || error("toryo_unavailable", "Fixture Toryo folder is unavailable");
        let response = match request {
            Request::ListEnvironments
                if std::env::var_os("FUZUKUE_SERVER_FIXTURE_LEGACY_ROOTS").as_deref()
                    == Some(std::ffi::OsStr::new("true")) =>
            {
                error("unsupported", "This fixture exposes legacy document roots")
            }
            Request::ListDocumentRoots | Request::ListEnvironments => Response::DocumentRoots {
                roots: self.files.iter().map(|_| fuzukue_server_protocol::DocumentRoot {
                    toryo_id: TORYO.into(),
                    root_id: if matches!(request, Request::ListEnvironments) {
                        fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT.into()
                    } else { ROOT.into() },
                    name: "Research environment".into(),
                }).collect(),
            },
            Request::ListEnvironmentFiles { toryo_id, path } if toryo_id == TORYO => {
                let Some(files) = &self.files else { return Ok(Some(unavailable())); };
                let Some(relative) = files.relative_path(path) else { return Ok(Some(unavailable())); };
                // Native environment listings also accept a single file path.
                let entries = list(&relative).or_else(|| {
                    list(parent_folder(&relative))?.into_iter()
                        .find(|entry| !entry.is_directory && entry.relative_path == relative)
                        .map(|entry| vec![entry])
                });
                match entries {
                    Some(mut entries) => {
                        for entry in &mut entries {
                            entry.relative_path = files.root.join(&entry.relative_path).to_string_lossy().into_owned();
                        }
                        registered_entries(&self.store, toryo_id.clone(), fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT, path.clone(), entries)
                    }
                    None => unavailable(),
                }
            }
            Request::ResolveEnvironmentPath { .. } => Response::EnvironmentPath { local_path: None },
            Request::ListFiles { toryo_id, relative_path } if toryo_id == TORYO => {
                match list(relative_path.as_str()) {
                    Some(entries) => registered_entries(&self.store, toryo_id.clone(), ROOT, relative_path.clone(), entries),
                    None => unavailable(),
                }
            }
            Request::ListFiles { .. } => unavailable(),
            Request::MigrateDocument { document_id, previous_locator, locator }
                if locator.toryo_id == TORYO && locator.root_id == ROOT && valid_migration(previous_locator, locator) =>
            {
                match list(parent_folder(&locator.relative_path)) {
                    Some(entries) => migrate_listed_document(&self.store, document_id, previous_locator, locator, &entries),
                    None => unavailable(),
                }
            }
            Request::MigrateDocument { .. } => unavailable(),
            Request::ReadDocument { document_id } => match self.document_file(document_id)? {
                Some((files, path)) => match files.core.read_document(&files.actor, &files.workspace, &path) {
                    Ok(snapshot) => Response::DocumentRead { document_id: document_id.clone(), snapshot },
                    Err(toryo_core::Error::DocumentTooLarge) => document_edits::file_too_large(),
                    Err(_) => unavailable(),
                },
                None => missing_document(),
            },
            Request::GetDocumentEditProposal { document_id, client_request_id } => self.store
                .document_edit_proposal(document_id, client_request_id)?
                .map_or_else(|| error("not_found", "No completed document edit proposal for this request"),
                    |(edit, proposal)| Response::DocumentEditProposal { document_id: document_id.clone(), edit, proposal }),
            Request::PreviewDocumentEdit { document_id, base, proposal } => match self.document_file(document_id)? {
                Some((files, path)) => files.core.read_document(&files.actor, &files.workspace, &path)
                    .map_or_else(|_| unavailable(), |current| {
                        fuzukue_server_protocol::preview_document_edit(base, proposal, &current).map_or_else(
                            || error("invalid_document_edit", "Invalid fixture document edit"),
                            |preview| Response::DocumentEditPreview { document_id: document_id.clone(), preview },
                        )
                    }),
                None => missing_document(),
            },
            Request::ReadDocumentRange { document_id, offset, length, revision } => match self.document_file(document_id)? {
                Some((files, path)) => match files.core.read_document_range(
                    &files.actor, &files.workspace, &path, *offset, *length, revision.as_deref(),
                ) {
                    Ok(chunk) => Response::DocumentRangeRead { document_id: document_id.clone(), chunk },
                    Err(toryo_core::Error::DocumentTooLarge) => document_edits::file_too_large(),
                    Err(_) => unavailable(),
                },
                None => missing_document(),
            },
            Request::ReadPdfBatch { document_id, revision, first, last } => match self.document_file(document_id)? {
                Some((files, path)) => {
                    let session = toryo_core::CommandSession::new(files.core.clone(), files.actor.clone());
                    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
                    match runtime.block_on(session.read_pdf_batch(
                        files.workspace.clone(), path, revision.clone(), *first, *last,
                    )) {
                        Ok(pages) => Response::PdfBatch {
                            document_id: document_id.clone(), revision: revision.clone(), first: *first, pages,
                        },
                        Err(toryo_core::Error::DocumentRevisionChanged) => error("revision_changed", "PDF changed"),
                        Err(toryo_core::Error::InvalidInput) => error("invalid_request", "Invalid PDF or page"),
                        Err(toryo_core::Error::DocumentTooLarge) => document_edits::file_too_large(),
                        Err(_) => unavailable(),
                    }
                }
                None => missing_document(),
            },
            Request::ReadFileChunk { document_id, offset } => match self.document_file(document_id)? {
                Some((files, path)) => match files.core.read_file_chunk(&files.actor, &files.workspace, &path, *offset) {
                    Ok(chunk) => Response::FileChunk { document_id: document_id.clone(), chunk },
                    Err(_) => unavailable(),
                },
                None => missing_document(),
            },
            #[cfg(any(target_os = "linux", windows))]
            Request::WriteDocument { document_id, operation_id, expected_revision, text } =>
                match self.document_file(document_id)? {
                    Some((files, path)) => match files.core.write_document(
                        &files.actor, &files.workspace, &path, expected_revision, text.clone(),
                    ) {
                        Ok(outcome) => Response::DocumentWrite {
                            document_id: document_id.clone(), operation_id: operation_id.clone(),
                            outcome: outcome.for_peer(Default::default()),
                        },
                        Err(_) => unavailable(),
                    },
                    None => missing_document(),
                },
            Request::SearchCitations { document, query, limit } => match self.document_file(document)? {
                Some((files, path)) => files.core.search_citations(&files.actor, &files.workspace, &path, query, *limit)
                    .map_or_else(|_| unavailable(), |matches| Response::CitationMatches { matches }),
                None => missing_document(),
            },
            Request::CheckCitations { document } => match self.document_file(document)? {
                Some((files, path)) => files.core.check_citations(&files.actor, &files.workspace, &path)
                    .map_or_else(|_| unavailable(), Response::CitationDiagnostics),
                None => missing_document(),
            },
            Request::ListCitationLiterature { document, key, bib_file, offset } => match self.document_file(document)? {
                Some((files, path)) => files.core.citation_literature(&files.actor, &files.workspace, &path, key, bib_file, *offset)
                    .map_or_else(|_| unavailable(), Response::CitationLiterature),
                None => missing_document(),
            },
            Request::ListCitationLocations { document, key, bib_file, offset } => match self.document_file(document)? {
                Some((files, path)) => files.core.citation_locations(&files.actor, &files.workspace, &path, key, bib_file.as_deref(), *offset)
                    .map_or_else(|_| unavailable(), Response::CitationLocations),
                None => missing_document(),
            },
            _ => return editor_request(&self.store, request),
        };
        Ok(Some(response))
    }

    fn document_file(&self, id: &str) -> Result<Option<(&FixtureDocumentRoot, String)>> {
        let Some(files) = &self.files else { return Ok(None) };
        Ok(self.store.document(id)?.and_then(|document| {
            let locator = document.locator;
            if locator.toryo_id != "fixture-toryo" { return None; }
            match locator.root_id.as_str() {
                "documents" => Some((files, locator.relative_path)),
                fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT => {
                    files.relative_path(&locator.relative_path).map(|path| (files, path))
                }
                _ => None,
            }
        }))
    }

    pub fn file_revision(&self, id: &str) -> Result<Option<String>> {
        let Some((files, path)) = self.document_file(id)? else { return Ok(None) };
        Ok(files.core.file_revision(&files.actor, &files.workspace, &path).ok())
    }

    pub fn expire_for_capture(&self, tab: EditorTab) -> Result<Response> {
        let now = tab_inactivity::unix_seconds()? + crate::store::tabs::INACTIVITY_SECONDS;
        let request = format!("fixture-expire:{:032x}", rand::random::<u128>());
        match self.store.change_editor_tab(&request, TabChange::Expire(tab, now))? {
            TabOutcome::Applied(tab) => Ok(Response::EditorTabChanged { tab }),
            _ => Ok(error("not_eligible", "The fixture tab cannot expire")),
        }
    }

    pub fn register_draft_window(&self, id: &str) -> Result<()> {
        self.store.register_editor_draft_window(id)
    }

    pub fn close_draft_window(&self, id: &str) -> Result<()> {
        self.store.close_editor_draft_window(id)
    }

    pub fn has_thread(&self, tab: &EditorTab, thread_id: &str) -> Result<bool> {
        self.store.editor_tab_has_thread(tab, thread_id)
    }
}

fn valid_request_id(id: &str) -> bool {
    !id.is_empty() && ![fuzukue_server_protocol::research_desk::BREAK_PREFIX, "worker:", "external:", "scheduled:", "regenerate:", "followups:"].iter().any(|prefix| id.starts_with(prefix))
}

fn valid_locator(locator: &DocumentLocator) -> bool {
    !locator.toryo_id.trim().is_empty()
        && !locator.toryo_id.contains('\0')
        && !locator.root_id.trim().is_empty()
        && !locator.root_id.contains('\0')
        && if locator.root_id == fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT {
            fuzukue_server_protocol::is_environment_path(&locator.relative_path)
        } else {
            valid_relative_path(&locator.relative_path)
        }
}

fn valid_relative_path(path: &str) -> bool {
    !path.contains(['\\', '\0'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

fn legacy_document_owner(owner: &str) -> bool {
    owner.strip_prefix("local-client-").is_some_and(|suffix| {
        suffix.len() == 32 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn document_response<T>(outcome: DocumentOutcome<T>, accepted: impl FnOnce(T) -> Response) -> Response {
    match outcome {
        DocumentOutcome::Accepted(value) => accepted(value),
        DocumentOutcome::MissingDocument => missing_document(),
        DocumentOutcome::MissingThread => missing(),
        DocumentOutcome::ParentChanged => error("parent_changed", "Reload the document's conversation"),
        DocumentOutcome::RequestConflict => error("conflict", "The request ID was already used for a different document action"),
        DocumentOutcome::RenamePending => document_renames::rename_pending(),
        DocumentOutcome::Busy => error("busy", "The thread already has an active turn"),
    }
}

fn missing_document() -> Response {
    error("not_found", "Unknown document")
}

pub(crate) fn error(code: &str, text: &str) -> Response {
    Response::Error {
        code: code.into(),
        message: text.into(),
    }
}

pub(crate) fn missing() -> Response {
    error("not_found", "Unknown thread")
}
