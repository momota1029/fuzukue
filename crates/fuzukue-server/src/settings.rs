use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use fuzukue_server_protocol::{
    server_home::{default_home, DEFAULT_PORT, USER_HOME_VAR},
    ChatDefaults, DEFAULT_MAX_ACTIVE_JOBS_PER_THREAD, DevelopmentEnvironment, DocumentRoot,
    EnvironmentConnection, PermissionMode, RunningWorkLanguage,
    TORYO_SLOTS_PER_WORKSPACE_RANGE, default_toryo_slots_per_workspace,
};
use std::{
    collections::{BTreeMap, HashSet},
    env, fs, io,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::{timeout_at, Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub running_work_language: RunningWorkLanguage,
    pub(crate) client_update: Option<crate::service::client_updates::Feed>,
    #[serde(default = "default_listen_address", deserialize_with = "deserialize_listen_address")]
    pub listen_address: std::net::Ipv4Addr,
    pub models: Models,
    #[serde(default)]
    pub desk: DeskSettings,
    #[serde(default)]
    pub(crate) github: crate::github::Settings,
    #[serde(default)]
    toryo: ToryoRoutes,
    default_workspace: Option<String>,
    #[serde(skip)]
    added: std::sync::RwLock<Vec<(DevelopmentEnvironment, Toryo)>>,
    #[serde(skip)]
    environment_registry: Option<PathBuf>,
    #[serde(skip)]
    desk_environments: std::sync::Mutex<Option<EnvironmentProbes>>,
    #[serde(default)]
    pub recurring: Vec<Recurring>,
    #[serde(default = "default_active_jobs")]
    max_active_jobs_per_thread: u32,
    #[serde(default = "default_toryo_slots_per_workspace")]
    toryo_slots_per_workspace: u32,
    #[serde(skip)]
    pub(crate) workspace_slots_changed: tokio::sync::Notify,
    #[serde(default)]
    default_permission_mode: PermissionMode,
    #[serde(skip)]
    chat_defaults_override: std::sync::RwLock<Option<ChatDefaults>>,
}

const CHAT_DEFAULTS_FILE: &str = "chat-defaults.toml";

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedChatDefaults {
    default_permission_mode: Option<PermissionMode>,
    max_active_jobs_per_thread: Option<u32>,
    toryo_slots_per_workspace: Option<u32>,
}

fn read_chat_defaults(home: &Path) -> Result<toml_edit::DocumentMut> {
    let path = home.join(CHAT_DEFAULTS_FILE);
    match fs::read_to_string(&path) {
        Ok(text) => text.parse().with_context(|| format!("Parse {}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Default::default()),
        Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
    }
}

fn default_active_jobs() -> u32 {
    DEFAULT_MAX_ACTIVE_JOBS_PER_THREAD
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

fn default_listen_address() -> std::net::Ipv4Addr {
    std::net::Ipv4Addr::LOCALHOST
}

fn deserialize_listen_address<'de, D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<std::net::Ipv4Addr, D::Error> {
    let value = String::deserialize(deserializer)?;
    let address: std::net::Ipv4Addr = value.parse().map_err(serde::de::Error::custom)?;
    let octets = address.octets();
    if address == std::net::Ipv4Addr::LOCALHOST || (octets[0] == 100 && (64..=127).contains(&octets[1])) {
        Ok(address)
    } else {
        Err(serde::de::Error::custom("listen_address must be 127.0.0.1 or in 100.64.0.0/10"))
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeskSettings {
    pub adapter: Option<toryo_core::AgentAdapter>,
    #[serde(default)]
    pub mcp_servers: BTreeMap<String, toml::Table>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Models {
    pub front: String,
    pub front_effort: Option<String>,
    pub consult: Option<String>,
    pub chat_title: Option<String>,
    #[serde(rename = "command")]
    _legacy_command: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ToryoRoutes {
    Multiple(Vec<Toryo>),
    Legacy(Box<Toryo>),
}

impl Default for ToryoRoutes {
    fn default() -> Self { Self::Multiple(Vec::new()) }
}

#[derive(Deserialize)]
struct EnvironmentRoutes {
    toryo: ToryoRoutes,
    default_workspace: Option<String>,
}

impl ToryoRoutes {
    fn as_slice(&self) -> &[Toryo] {
        match self {
            Self::Multiple(routes) => routes,
            Self::Legacy(route) => std::slice::from_ref(route),
        }
    }

    fn as_mut_slice(&mut self) -> &mut [Toryo] {
        match self {
            Self::Multiple(routes) => routes,
            Self::Legacy(route) => std::slice::from_mut(route),
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Toryo {
    name: Option<String>,
    pub host: String,
    pub management_directory: Option<PathBuf>,
    #[serde(default)]
    pub distro: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub bridge: String,
    #[serde(default)]
    pub socket: String,
    pub connection: Option<EnvironmentConnection>,
    pub owner_key_file: PathBuf,
    #[serde(skip)]
    pub stdin_owner_key: Option<String>,
    // Accepted for existing homes created before the server ran its own desk.
    #[serde(rename = "desk_workspace")]
    _desk_workspace: Option<String>,
    #[serde(rename = "desk_snapshot")]
    _desk_snapshot: Option<String>,
    #[serde(default)]
    pub project_workspace: String,
    #[serde(default)]
    pub environment_policy_from_project: bool,
    pub project_model: String,
    pub project_adapter: Option<toryo_core::AgentAdapter>,
    pub project_effort: Option<String>,
    pub project_skills: Option<PathBuf>,
    #[serde(default)]
    pub allow_network: bool,
    #[serde(default)]
    pub writable: bool,
    pub test: Option<ProjectTest>,
    pub integration_branch: Option<String>,
    pub integration_checkout_branch: Option<String>,
    #[serde(default = "auto_resolve_conflicts_default")]
    pub auto_resolve_conflicts: bool,
    #[serde(default)]
    pub protected_paths: Vec<PathBuf>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectTest {
    pub argv: Vec<String>,
    /// The desk advertises the unit. Saved jobs and Toryo use `timeout` in milliseconds.
    #[serde(alias = "timeout_ms")]
    pub timeout: u64,
}

fn auto_resolve_conflicts_default() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recurring {
    pub name: String,
    pub text: String,
    pub interval_seconds: i64,
}

impl Settings {
    pub fn load(home: &Path) -> Result<Self> {
        let endpoints = env::var_os("FUZUKUE_ENVIRONMENT_ROUTES").map(PathBuf::from);
        Self::load_with_routes(home, endpoints.as_deref())
    }

    pub(crate) fn load_with_routes(home: &Path, endpoints: Option<&Path>) -> Result<Self> {
        let path = home.join("config.toml");
        let mut settings: Self = toml::from_str(
            &fs::read_to_string(&path).with_context(|| format!("Read {}", path.display()))?,
        )
        .context("Invalid fuzukue-server configuration")?;
        settings.github.validate()?;
        ensure!(
            TORYO_SLOTS_PER_WORKSPACE_RANGE.contains(&settings.toryo_slots_per_workspace),
            "toryo_slots_per_workspace must be between 1 and 8"
        );
        let saved: SavedChatDefaults = toml::from_str(&read_chat_defaults(home)?.to_string())
            .context("Invalid saved chat defaults")?;
        let mut defaults = settings.configured_chat_defaults();
        if let Some(mode) = saved.default_permission_mode {
            defaults.default_permission_mode = mode;
        }
        if let Some(limit) = saved.max_active_jobs_per_thread {
            ensure!(fuzukue_server_protocol::ACTIVE_JOB_LIMIT_RANGE.contains(&limit),
                "The active job limit must be between 1 and 16");
            defaults.max_active_jobs_per_thread = limit;
        }
        if let Some(slots) = saved.toryo_slots_per_workspace {
            ensure!(TORYO_SLOTS_PER_WORKSPACE_RANGE.contains(&slots),
                "toryo_slots_per_workspace must be between 1 and 8");
            defaults.toryo_slots_per_workspace = slots;
        }
        *settings.chat_defaults_override.get_mut().unwrap() = Some(defaults);
        let route_home = if let Some(path) = endpoints {
            let routes: EnvironmentRoutes = toml::from_str(&fs::read_to_string(path)
                .with_context(|| format!("Read Toryo endpoints from {}", path.display()))?)?;
            settings.toryo = routes.toryo;
            settings.default_workspace = routes.default_workspace.or(settings.default_workspace);
            path.parent().unwrap_or(home)
        } else { home };
        ensure!(!settings.models.front.trim().is_empty(), "The front desk model must be nonempty");
        let mut hosts = HashSet::new();
        let mut workspaces = HashSet::new();
        for route in settings.toryo.as_slice() {
            ensure!(
                hosts.insert(route.host.clone()) && workspaces.insert(route.name().to_owned()),
                "Toryo hosts and workspace names must be distinct"
            );
        }
        if settings.default_workspace.is_none() {
            if let [route] = settings.toryo.as_slice() {
                settings.default_workspace = Some(route.name().to_owned());
            }
        }
        for route in settings.toryo.as_mut_slice() {
            route
                .validate(route_home)
                .with_context(|| format!("Toryo workspace {}", route.name()))?;
        }
        let added_file = home.join("development-environments.json");
        let registry = route_home.join("development-environments.json");
        let mut added = read_environment_registry(&registry)?;
        if registry != added_file {
            let before = added.len();
            for mut environment in read_environment_registry(&added_file)? {
                if added.iter().any(|existing| existing.name == environment.name) { continue; }
                environment.owner_key_file = std::path::absolute(home)?.join(&environment.owner_key_file)
                    .to_str().context("Toryo owner key path must be UTF-8")?.to_owned();
                added.push(environment);
            }
            if added.len() != before {
                write_environment_registry(&registry, &added.iter().collect::<Vec<_>>())?;
            }
        }
        settings.environment_registry = Some(registry);
        for environment in added {
            let route = settings.environment_route(route_home, &environment)?;
            if hosts.insert(route.host.clone()) {
                settings.added.get_mut().unwrap().push((environment, route));
            }
        }
        settings.workspace(None)?;
        let mut names = HashSet::new();
        for job in &settings.recurring {
            ensure!(
                !job.name.trim().is_empty()
                    && !job.text.trim().is_empty()
                    && (1..=i64::from(u32::MAX)).contains(&job.interval_seconds)
                    && names.insert(&job.name),
                "Recurring jobs need distinct names, text, and a positive interval"
            );
        }
        Ok(settings)
    }

    fn configured_chat_defaults(&self) -> ChatDefaults {
        ChatDefaults {
            default_permission_mode: self.default_permission_mode,
            max_active_jobs_per_thread: self.max_active_jobs_per_thread,
            toryo_slots_per_workspace: self.toryo_slots_per_workspace,
        }
    }

    pub(crate) fn chat_defaults(&self) -> ChatDefaults {
        self.chat_defaults_override
            .read()
            .unwrap()
            .unwrap_or_else(|| self.configured_chat_defaults())
    }

    pub(crate) fn save_chat_defaults(
        &self,
        home: &Path,
        permission: Option<PermissionMode>,
        job_limit: Option<u32>,
        workspace_slots: Option<u32>,
    ) -> Result<ChatDefaults> {
        use io::Write as _;
        use toml_edit::value;

        let mut current = self.chat_defaults_override.write().unwrap();
        let mut next = current.unwrap_or_else(|| self.configured_chat_defaults());
        if permission.is_none() && job_limit.is_none() && workspace_slots.is_none() {
            return Ok(next);
        }
        let mut document = read_chat_defaults(home)?;
        if let Some(mode) = permission {
            let serialized = toml::Value::try_from(mode)?;
            let name = serialized
                .as_str()
                .context("Permission mode must serialize as a string")?;
            document["default_permission_mode"] = value(name);
            next.default_permission_mode = mode;
        }
        if let Some(limit) = job_limit {
            ensure!(
                fuzukue_server_protocol::ACTIVE_JOB_LIMIT_RANGE.contains(&limit),
                "The active job limit must be between 1 and 16"
            );
            document["max_active_jobs_per_thread"] = value(i64::from(limit));
            next.max_active_jobs_per_thread = limit;
        }

        if let Some(slots) = workspace_slots {
            ensure!(
                TORYO_SLOTS_PER_WORKSPACE_RANGE.contains(&slots),
                "toryo_slots_per_workspace must be between 1 and 8"
            );
            document["toryo_slots_per_workspace"] = value(i64::from(slots));
            next.toryo_slots_per_workspace = slots;
        }

        let mut file = tempfile::NamedTempFile::new_in(home)?;
        file.write_all(document.to_string().as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(home.join(CHAT_DEFAULTS_FILE))?;
        *current = Some(next);
        if workspace_slots.is_some() {
            self.workspace_slots_changed.notify_one();
        }
        Ok(next)
    }

    pub fn consult_model(&self) -> &str {
        self.models.consult.as_deref().filter(|name| !name.trim().is_empty()).unwrap_or(
            if self.desk.adapter == Some(toryo_core::AgentAdapter::Claude) { "opus" } else { "gpt-6.2-astra" }
        )
    }

    pub(crate) fn chat_title_model(&self) -> fuzukue_server_protocol::ConversationModelSelection {
        use fuzukue_server_protocol::{ConversationBackend, ConversationModelSelection};

        let backend = crate::model_roles::backend(self.desk.adapter);
        let default = match backend {
            ConversationBackend::Claude => "haiku",
            ConversationBackend::Codex => "gpt-6-luna",
        };
        ConversationModelSelection {
            auto_fast: false,
            fast: false,
            automatic: false,
            backend: Some(backend),
            model: self.models.chat_title.as_deref().map(str::trim)
                .filter(|name| !name.is_empty()).unwrap_or(default).to_owned(),
            effort: None,
        }
    }

    #[cfg(windows)]
    pub(crate) fn native_worker_hosts(&self) -> Result<(String, String)> {
        let routes = self.toryo.as_slice();
        ensure!(routes.len() == 2, "native service requires one Windows and one WSL Toryo route");
        let windows = routes.iter().find(|route| route.management_directory.is_some())
            .context("missing Windows Toryo route")?;
        let wsl = routes.iter().find(|route| route.management_directory.is_none() && route.connection.is_none())
            .context("missing WSL Toryo route")?;
        ensure!(windows.connection.is_none(), "Windows route must use its management directory");
        Ok((windows.host.clone(), wsl.host.clone()))
    }

    #[cfg(windows)]
    pub(crate) fn set_native_worker_routes(
        &mut self,
        runtime: &toryo_core::update_channel::handoff::NativeRuntime,
        workers: &toryo_core::update_channel::handoff::NativeWorkers,
    ) -> Result<()> {
        for route in self.toryo.as_mut_slice() {
            route.stdin_owner_key = None;
            if route.management_directory.is_some() {
                let configured = route.management_directory.as_deref().context("missing Windows management directory")?;
                ensure!(fs::canonicalize(configured)? == fs::canonicalize(&workers.management)?,
                    "Windows Toryo route points outside the enrolled management directory");
                route.owner_key_file = workers.windows_owner_key.clone();
            } else {
                ensure!(
                    route.distro == runtime.wsl_identity().distribution && route.user == workers.wsl_user,
                    "WSL Toryo route disagrees with the enrolled distro or user"
                );
                route.bridge.clone_from(&workers.wsl_bridge);
                route.socket.clone_from(&workers.wsl_socket);
                route.owner_key_file = workers.wsl_owner_key.clone();
            }
        }
        Ok(())
    }

    pub fn workspaces(&self) -> Vec<Toryo> {
        self.toryo.as_slice().iter().cloned()
            .chain(self.added.read().unwrap().iter().map(|(_, route)| route.clone()))
            .collect()
    }

    pub(crate) async fn available_environments(&self) -> Vec<DocumentRoot> {
        // Explicit document selection always runs fresh, complete probes.
        let mut probes = EnvironmentProbes::start(self.workspaces());
        while probes.pending.join_next().await.is_some() {}
        let roots = probes.confirmed.borrow();
        unique_roots(&roots).cloned().collect()
    }

    pub(crate) async fn desk_environment_names(&self) -> Vec<String> {
        // The prompt is a hint only. Concurrent turns share one short wait, then
        // read only confirmed results, including any late replies on later turns.
        let (deadline, mut confirmed) = {
            let mut cache = self.desk_environments.lock().unwrap();
            let count = self.toryo.as_slice().len() + self.added.read().unwrap().len();
            if cache.as_ref().is_some_and(|p| p.route_count != count || p.started.elapsed() >= DESK_ENVIRONMENT_TTL) {
                *cache = None;
            }
            let probes = cache.get_or_insert_with(|| EnvironmentProbes::start(self.workspaces()));
            (probes.started + DESK_ENVIRONMENT_WAIT, probes.confirmed.clone())
        };
        if Instant::now() < deadline {
            // Each probe owns a sender until it finishes, including on failure.
            let _ = timeout_at(deadline, async {
                while confirmed.changed().await.is_ok() {}
            }).await;
        }
        let roots = confirmed.borrow();
        unique_roots(&roots).map(|root| root.name.clone()).collect()
    }

    pub fn workspace(&self, name: Option<&str>) -> Result<Toryo> {
        let mut routes = self.workspaces();
        if let Some(name) = name.or(self.default_workspace.as_deref()) {
            routes.into_iter().find(|route| route.name() == name)
                .with_context(|| format!("Unknown Toryo workspace {name}"))
        } else if routes.len() == 1 {
            Ok(routes.remove(0))
        } else {
            bail!("Configure Toryo environments and name one as default_workspace")
        }
    }

    pub fn host(&self, host: &str) -> Option<Toryo> {
        self.workspaces().into_iter().find(|route| route.host == host)
    }

    pub(crate) fn environment_route(&self, home: &Path, environment: &DevelopmentEnvironment) -> Result<Toryo> {
        let path = |value: &str| !value.is_empty() && value.len() <= 4096 && !value.contains(['\0', '\r', '\n']);
        let identifier = |value: &str| !value.is_empty() && value.len() <= 128 && value.bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
        ensure!(identifier(&environment.name) && path(&environment.owner_key_file) && environment.owner_key_file != "-"
            && path(&environment.project) && path(&environment.model), "Invalid development environment fields");
        match &environment.connection {
            EnvironmentConnection::ThisPc { endpoint } =>
                ensure!(Path::new(endpoint).is_absolute() && path(endpoint), "Use an absolute local endpoint"),
            EnvironmentConnection::Wsl { distro, user, socket } =>
                ensure!(identifier(distro) && identifier(user) && socket.starts_with('/') && path(socket), "Invalid WSL connection"),
            EnvironmentConnection::Address { address, socket } =>
                ensure!(!address.starts_with('-') && address.bytes().all(|byte| byte.is_ascii_alphanumeric()
                    || matches!(byte, b'.' | b'-' | b'_' | b'@')) && !address.is_empty()
                    && socket.starts_with('/') && path(socket), "Use an SSH host or user@host and an absolute socket path"),
        }
        let bridge = match &environment.connection {
            EnvironmentConnection::Wsl { distro, .. } => self.toryo.as_slice().iter()
                .find(|route| route.distro == *distro && !route.bridge.is_empty())
                .map_or_else(|| "toryo-server".to_owned(), |route| route.bridge.clone()),
            _ => String::new(),
        };
        Ok(Toryo {
            name: Some(environment.name.clone()), host: environment.name.clone(),
            management_directory: None, distro: String::new(), user: String::new(),
            bridge, socket: String::new(), connection: Some(environment.connection.clone()),
            owner_key_file: home.join(&environment.owner_key_file), stdin_owner_key: None,
            _desk_workspace: None, _desk_snapshot: None, project_workspace: environment.project.clone(),
            environment_policy_from_project: false,
            project_model: environment.model.clone(), project_adapter: None, project_effort: None,
            project_skills: None, allow_network: false, writable: true, test: None,
            integration_branch: None, integration_checkout_branch: None, protected_paths: Vec::new(),
            auto_resolve_conflicts: auto_resolve_conflicts_default(),
        })
    }

    pub(crate) fn add_environment(&self, home: &Path, mut environment: DevelopmentEnvironment, route: Toryo) -> Result<()> {
        let mut added = self.added.write().unwrap();
        ensure!(!self.toryo.as_slice().iter().any(|r| r.host == route.host || r.name() == route.name())
            && !added.iter().any(|(_, r)| r.host == route.host), "Development environment already exists");
        let local = home.join("development-environments.json");
        let registry = self.environment_registry.as_deref().unwrap_or(&local);
        if registry != local {
            environment.owner_key_file = route.owner_key_file.to_str()
                .context("Toryo owner key path must be UTF-8")?.to_owned();
        }
        let environments: Vec<_> = added.iter().map(|(environment, _)| environment)
            .chain(std::iter::once(&environment)).collect();
        write_environment_registry(registry, &environments)?;
        added.push((environment, route));
        Ok(())
    }
}

fn read_environment_registry(path: &Path) -> Result<Vec<DevelopmentEnvironment>> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

fn write_environment_registry(path: &Path, environments: &[&DevelopmentEnvironment]) -> Result<()> {
    let parent = path.parent().context("Toryo registry needs a parent directory")?;
    let file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(file.as_file(), environments)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

const DESK_ENVIRONMENT_WAIT: Duration = Duration::from_millis(100);
const DESK_ENVIRONMENT_TTL: Duration = Duration::from_secs(15);

type EnvironmentRoots = BTreeMap<usize, (DocumentRoot, Option<String>)>;

fn unique_roots(roots: &EnvironmentRoots) -> impl Iterator<Item = &DocumentRoot> {
    let mut seen = HashSet::new();
    roots.values().filter_map(move |(root, identity)| {
        identity.as_ref().is_none_or(|id| seen.insert(id)).then_some(root)
    })
}

struct EnvironmentProbes {
    started: Instant,
    route_count: usize,
    pending: tokio::task::JoinSet<()>,
    confirmed: tokio::sync::watch::Receiver<EnvironmentRoots>,
}

impl EnvironmentProbes {
    fn start(routes: Vec<Toryo>) -> Self {
        let started = Instant::now();
        let route_count = routes.len();
        let (sender, confirmed) = tokio::sync::watch::channel(EnvironmentRoots::new());
        let mut pending = tokio::task::JoinSet::new();
        for (index, route) in routes.into_iter().enumerate() {
            let sender = sender.clone();
            pending.spawn(async move {
                if let Ok(Some(root)) = tokio::time::timeout(Duration::from_secs(5), Self::probe(route)).await {
                    sender.send_modify(|roots| { roots.insert(index, root); });
                }
            });
        }
        Self { started, route_count, pending, confirmed }
    }

    async fn probe(route: Toryo) -> Option<(DocumentRoot, Option<String>)> {
        use fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT;
        use serde_json::json;
        let (root_id, identity) = match route.agent(json!({"op":"environment_info"}), "environment_ready").await {
            Ok(identity) => (ENVIRONMENT_DOCUMENT_ROOT.into(), identity.as_str().map(str::to_owned)),
            Err(_) if !route.project_workspace.is_empty() => {
                route.agent(json!({"op":"list_files", "workspace":route.project_workspace, "relative_path":""}), "file_entries").await.ok()?;
                (route.project_workspace.clone(), None)
            }
            Err(_) => return None,
        };
        Some((DocumentRoot { toryo_id: route.host.clone(), root_id, name: route.name().into() }, identity))
    }
}

impl Toryo {
    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.host)
    }

    fn validate(&mut self, home: &Path) -> Result<()> {
        let route = self;
        ensure!(
            [
                route.name(),
                &route.host,
                &route.project_model
            ]
            .into_iter()
            .all(|value| !value.trim().is_empty()),
            "Toryo route and model fields must be nonempty"
        );
        if let Some(connection) = &route.connection {
            ensure!(route.management_directory.is_none(), "Use one Toryo connection per route");
            match connection {
                EnvironmentConnection::ThisPc { endpoint } => ensure!(Path::new(endpoint).is_absolute(), "Use an absolute Toryo endpoint"),
                EnvironmentConnection::Wsl { distro, user, socket } => {
                    ensure!(!distro.is_empty() && !user.is_empty() && socket.starts_with('/'), "Invalid WSL Toryo endpoint");
                    if route.bridge.is_empty() { route.bridge = "toryo-server".into(); }
                }
                EnvironmentConnection::Address { address, socket } => ensure!(
                    !address.is_empty() && !address.starts_with('-') && socket.starts_with('/'), "Invalid SSH Toryo endpoint"
                ),
            }
        } else if let Some(directory) = &mut route.management_directory {
            ensure!(cfg!(windows), "Native Toryo requires Windows");
            ensure!(
                !directory.as_os_str().is_empty()
                    && [&route.distro, &route.user, &route.bridge, &route.socket]
                        .iter()
                        .all(|field| field.is_empty()),
                "Specify the native Toryo management directory without WSL fields"
            );
            *directory = home.join(&*directory);
        } else {
            ensure!(
                !route.distro.trim().is_empty()
                    && !route.user.trim().is_empty()
                    && route.bridge.starts_with('/')
                    && route.socket.starts_with('/'),
                "Specify a WSL distro, user and absolute bridge and socket paths"
            );
        }
        ensure!(!route.allow_network || route.writable, "A networked project route must be writable");
        if let Some(test) = &route.test {
            ensure!(
                route.writable,
                "Project tests require a writable Toryo workspace"
            );
            ensure!(
                test.argv.first().is_some_and(|arg| !arg.trim().is_empty())
                    && test.argv.iter().all(|arg| !arg.contains('\0'))
                    && test.timeout > 0,
                "Project tests need a nonempty argv and a positive timeout in milliseconds"
            );
        }
        if route.owner_key_file == Path::new("-") {
            let mut line = String::new();
            io::stdin()
                .read_line(&mut line)
                .context("Read Toryo owner key from stdin")?;
            let key = line.trim_start_matches('\u{feff}').trim();
            ensure!(!key.is_empty(), "Empty Toryo owner key on stdin");
            route.stdin_owner_key = Some(key.to_owned());
        } else {
            route.owner_key_file = home.join(&route.owner_key_file);
        }
        if let Some(path) = &mut route.project_skills {
            *path = home.join(&*path);
        }
        Ok(())
    }
}

pub fn home_from_args() -> Result<PathBuf> {
    let mut args = env::args_os().skip(2);
    match (args.next(), args.next(), args.next()) {
        (None, None, None) => {
            let user_home = PathBuf::from(
                env::var_os(USER_HOME_VAR).context("Cannot locate the home directory")?,
            );
            default_home(&user_home)
                .with_context(|| format!("Locate fuzukue-server home under {}", user_home.display()))
        }
        (Some(flag), Some(path), None) if flag == "--home" => Ok(PathBuf::from(path)),
        _ => bail!("usage: fuzukue-server serve [--home <directory>]"),
    }
}

fn read_optional(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
    }
}

pub fn role_instructions(home: &Path, role: &str, default: &str) -> Result<String> {
    Ok([
        default.to_owned(),
        read_optional(&home.join("AGENTS.md"))?,
        read_optional(&home.join(role).join("AGENTS.md"))?,
    ]
    .into_iter()
    .filter(|text| !text.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n"))
}

pub fn skills(home: &Path, project: Option<&Path>) -> Result<BTreeMap<String, PathBuf>> {
    let mut found = BTreeMap::new();
    for directory in [Some(home.join("skills")), project.map(Path::to_owned)]
        .into_iter()
        .flatten()
    {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("List {}", directory.display()))
            }
        };
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_dir() && entry.path().join("SKILL.md").is_file() {
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Non-Unicode skill name"))?;
                found.insert(name, entry.path());
            }
        }
    }
    Ok(found)
}

#[derive(Serialize)]
pub struct Skill {
    name: String,
    target_os: String,
    files: BTreeMap<String, SkillFile>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum SkillFile {
    Text(String),
    Base64(String),
}

impl Skill {
    pub fn read(name: &str, directory: &Path) -> Result<Self> {
        let mut files = BTreeMap::new();
        let mut total = 0;
        snapshot_files(directory, "", &mut files, &mut total)?;
        let Some(SkillFile::Text(main)) = files.get("SKILL.md") else {
            bail!("Skill {name} has no UTF-8 SKILL.md");
        };
        let target_os = main
            .strip_prefix("---")
            .and_then(|body| {
                body.lines()
                    .take_while(|line| line.trim() != "---")
                    .find_map(|line| line.strip_prefix("target_os:"))
            })
            .map(|value| value.trim().trim_matches(['\'', '"']))
            .filter(|value| !value.is_empty())
            .unwrap_or("any")
            .to_owned();
        Ok(Self {
            name: name.to_owned(),
            target_os,
            files,
        })
    }
}

fn snapshot_files(
    directory: &Path,
    prefix: &str,
    files: &mut BTreeMap<String, SkillFile>,
    total: &mut usize,
) -> Result<()> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    const MAX_SKILL_BYTES: usize = 512 * 1024;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Non-Unicode skill file name"))?;
        let path = format!("{prefix}{name}");
        let kind = entry.file_type()?;
        if kind.is_dir() {
            snapshot_files(&entry.path(), &format!("{path}/"), files, total)?;
        } else if kind.is_file() {
            let left = MAX_SKILL_BYTES - *total;
            use io::{Read, Take};
            let input = fs::File::open(entry.path())?;
            let mut limited: Take<fs::File> = input.take((left + 1) as u64);
            let mut bytes = Vec::new();
            limited.read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() <= left,
                "Skill snapshot exceeds {MAX_SKILL_BYTES} bytes"
            );
            *total += bytes.len();
            let content = match String::from_utf8(bytes) {
                Ok(text) => SkillFile::Text(text),
                Err(error) => SkillFile::Base64(STANDARD.encode(error.into_bytes())),
            };
            files.insert(path, content);
        } else {
            bail!("Unsupported skill entry {path}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn desk_environment_wait_is_bounded_and_only_confirmed_names_are_cached() -> Result<()> {
        use serde_json::json;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::UnixListener;

        let home = tempfile::tempdir()?;
        let key = home.path().join("key");
        fs::write(&key, "test-key")?;
        let route = |host: &str| json!({
            "host": host, "owner_key_file": key, "project_model": "worker",
            "connection": { "kind": "this_pc", "endpoint": home.path().join(host) },
        });
        let settings: Settings = serde_json::from_value(json!({
            "models": { "front": "desk" },
            "toryo": [route("slow"), route("fast"), route("alias"), route("offline")],
        }))?;
        let delay = Duration::from_millis(500);
        let mut peers = tokio::task::JoinSet::new();
        for (host, identity) in [("slow", "one"), ("fast", "two"), ("alias", "two")] {
            let listener = UnixListener::bind(home.path().join(host))?;
            peers.spawn(async move {
                // One round for desk hints, another for explicit document selection.
                for _ in 0..2 {
                    let (mut stream, _) = listener.accept().await?;
                    stream.write_all(b"{\"type\":\"authenticated\"}\n").await?;
                    let mut frame = String::new();
                    BufReader::new(&mut stream).read_line(&mut frame).await?;
                    let request: serde_json::Value = serde_json::from_str(&frame)?;
                    assert_eq!(request["call"]["op"], "environment_info");
                    if host == "slow" {
                        tokio::time::sleep(delay).await;
                    }
                    let reply = json!({"type":"environment_ready", "value":identity});
                    stream.write_all(format!("{reply}\n").as_bytes()).await?;
                }
                Ok::<_, anyhow::Error>(())
            });
        }

        let started = Instant::now();
        let live = settings.available_environments().await;
        let full = started.elapsed();
        assert_eq!(live.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["slow", "fast"]);
        assert!(full >= delay);
        let started = Instant::now();
        let (a, b) = tokio::join!(settings.desk_environment_names(), settings.desk_environment_names());
        assert_eq!(a, ["fast"]);
        assert_eq!(b, a);
        let first = started.elapsed();
        assert!(first < delay);
        assert_eq!(settings.desk_environment_names().await, ["fast"]);
        let mut confirmed = settings.desk_environments.lock().unwrap().as_ref().unwrap().confirmed.clone();
        tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(peer) = peers.join_next().await {
                peer??;
            }
            while confirmed.changed().await.is_ok() {}
            Ok::<_, anyhow::Error>(())
        }).await??;
        let started = Instant::now();
        let names = settings.desk_environment_names().await;
        let warm = started.elapsed();
        assert_eq!(names, ["slow", "fast"]);
        eprintln!("environment hints: full={full:?} first={first:?} cached={warm:?}");

        // Disconnected peers must not be returned by explicit reads or after expiry.
        assert!(settings.available_environments().await.is_empty());
        settings.desk_environments.lock().unwrap().as_mut().unwrap().started -= DESK_ENVIRONMENT_TTL;
        assert!(settings.desk_environment_names().await.is_empty());
        Ok(())
    }

    #[test]
    fn listen_address_validation() {
        #[derive(Deserialize)]
        struct Config {
            #[serde(default = "default_listen_address", deserialize_with = "deserialize_listen_address")]
            listen_address: std::net::Ipv4Addr,
        }
        let default: Config = toml::from_str("").unwrap();
        assert_eq!(default.listen_address, std::net::Ipv4Addr::LOCALHOST);
        for address in ["127.0.0.1", "100.64.0.0", "100.94.101.24", "100.127.255.255"] {
            let config: Config = toml::from_str(&format!("listen_address = '{address}'")).unwrap();
            assert_eq!(config.listen_address.to_string(), address);
        }
        for address in ["", "0.0.0.0", "::", "127.0.0.2", "100.63.255.255", "100.128.0.0", "192.168.1.1", "localhost"] {
            assert!(toml::from_str::<Config>(&format!("listen_address = '{address}'")).is_err(), "{address}");
        }
    }

    #[test]
    fn workspace_selection_is_explicit_with_two_hosts_and_keeps_legacy_routes() -> Result<()> {
        let home = tempfile::tempdir()?;
        let path = home.path().join("config.toml");
        let desk = "[models]\nfront = 'desk'\ncommand = 'desk'\n";
        let route = |name, host, id| {
            format!(
                "name = '{name}'\nhost = '{host}'\nproject_workspace = '{id}'\n\
                 project_model = 'worker'\ndistro = 'Ubuntu'\nuser = 'worker'\n\
                 bridge = '/toryo-server'\nsocket = '/toryo.sock'\nowner_key_file = 'owner-key'\n"
            )
        };
        let wsl = route("wsl", "dogfood-wsl", "registered-wsl");
        let other = route("other", "dogfood-other", "registered-other");
        let legacy = wsl.replace("name = 'wsl'\n", "");
        fs::write(&path, format!("{desk}[toryo]\n{legacy}"))?;
        let legacy = Settings::load(home.path())?;
        assert_eq!(legacy.workspace(None)?.name(), "dogfood-wsl");

        let routes = format!("{desk}[[toryo]]\n{wsl}[[toryo]]\n{other}");
        fs::write(&path, &routes)?;
        assert!(Settings::load(home.path()).is_err());
        fs::write(&path, format!("default_workspace = 'other'\n{routes}"))?;
        let settings = Settings::load(home.path())?;
        assert_eq!(
            settings.workspace(None)?.project_workspace,
            "registered-other"
        );
        assert_eq!(
            settings.workspace(Some("wsl"))?.project_workspace,
            "registered-wsl"
        );
        assert_eq!(settings.host("dogfood-wsl").unwrap().name(), "wsl");
        assert!(settings.workspace(Some("missing")).is_err());
        Ok(())
    }

    #[test]
    fn dogfood_added_environment_keeps_the_default_and_survives_reopen() -> Result<()> {
        let home = tempfile::tempdir()?;
        fs::write(home.path().join("config.toml"), r#"
[models]
front = "desk"
[toryo]
host = "original"
project_workspace = "project"
project_model = "worker"
distro = "Ubuntu"
user = "worker"
bridge = "/toryo-server"
socket = "/toryo.sock"
owner_key_file = "owner-key"
"#)?;
        let settings = Settings::load(home.path())?;
        let environment = DevelopmentEnvironment {
            name: "added".into(), project: "another-project".into(), model: "worker".into(),
            owner_key_file: "owner-key".into(),
            connection: EnvironmentConnection::Address { address: "dev@example.invalid".into(), socket: "/var/run/toryo.sock".into() },
        };
        let route = settings.environment_route(home.path(), &environment)?;
        settings.add_environment(home.path(), environment, route)?;
        assert_eq!(settings.workspace(None)?.name(), "original");
        assert_eq!(settings.workspace(Some("added"))?.project_workspace, "another-project");
        let reopened = Settings::load(home.path())?;
        assert_eq!(reopened.workspace(None)?.name(), "original");
        assert_eq!(reopened.workspace(Some("added"))?.project_workspace, "another-project");
        Ok(())
    }

    #[test]
    fn default_home_reuses_existing_legacy_directory_in_place() -> Result<()> {
        let user = tempfile::tempdir()?;
        let legacy = user.path().join(".tebunko");
        let renamed = user.path().join(".fuzukue-server");
        fs::create_dir(&legacy)?;
        fs::write(legacy.join("config.toml"), "port = 7878\n")?;

        assert_eq!(default_home(user.path())?, legacy);
        assert_eq!(
            fs::read_to_string(legacy.join("config.toml"))?,
            "port = 7878\n"
        );
        assert!(!renamed.exists());
        Ok(())
    }

    #[test]
    fn default_home_prefers_renamed_directory() -> Result<()> {
        let user = tempfile::tempdir()?;
        let renamed = user.path().join(".fuzukue-server");

        assert_eq!(default_home(user.path())?, renamed);
        assert!(!renamed.exists());

        fs::create_dir(&renamed)?;
        fs::create_dir(user.path().join(".tebunko"))?;
        assert_eq!(default_home(user.path())?, renamed);
        Ok(())
    }
}
