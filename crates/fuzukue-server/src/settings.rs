use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use fuzukue_server_protocol::{DevelopmentEnvironment, EnvironmentConnection};
use std::{
    collections::{BTreeMap, HashSet},
    env, fs, io,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    #[serde(default = "default_port")]
    pub port: u16,
    pub(crate) client_update: Option<crate::service::client_updates::Feed>,
    #[serde(default = "default_listen_address", deserialize_with = "deserialize_listen_address")]
    pub listen_address: std::net::Ipv4Addr,
    pub models: Models,
    #[serde(default)]
    pub desk: DeskSettings,
    toryo: ToryoRoutes,
    default_workspace: Option<String>,
    #[serde(skip)]
    added: std::sync::RwLock<Vec<(DevelopmentEnvironment, Toryo)>>,
    #[serde(default)]
    pub recurring: Vec<Recurring>,
    #[serde(default = "default_active_jobs")]
    pub max_active_jobs_per_thread: u32,
}

fn default_active_jobs() -> u32 {
    4
}

fn default_port() -> u16 {
    7878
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
    #[serde(rename = "command")]
    _legacy_command: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ToryoRoutes {
    Multiple(Vec<Toryo>),
    Legacy(Box<Toryo>),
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
    #[serde(skip)]
    pub connection: Option<EnvironmentConnection>,
    pub owner_key_file: PathBuf,
    #[serde(skip)]
    pub stdin_owner_key: Option<String>,
    // Accepted for existing homes created before the server ran its own desk.
    #[serde(rename = "desk_workspace")]
    _desk_workspace: Option<String>,
    #[serde(rename = "desk_snapshot")]
    _desk_snapshot: Option<String>,
    pub project_workspace: String,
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
    #[serde(default)]
    pub protected_paths: Vec<PathBuf>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectTest {
    pub argv: Vec<String>,
    pub timeout: u64,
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
        let path = home.join("config.toml");
        let mut settings: Self = toml::from_str(
            &fs::read_to_string(&path).with_context(|| format!("Read {}", path.display()))?,
        )
        .context("Invalid fuzukue-server configuration")?;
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
        settings.workspace(None)?;
        for route in settings.toryo.as_mut_slice() {
            route
                .validate(home)
                .with_context(|| format!("Toryo workspace {}", route.name()))?;
        }
        let added_file = home.join("development-environments.json");
        let added: Vec<DevelopmentEnvironment> = match fs::read(&added_file) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        for environment in added {
            let route = settings.environment_route(home, &environment)?;
            ensure!(hosts.insert(environment.name.clone()) && workspaces.insert(environment.name.clone()),
                "Duplicate development environment");
            settings.added.get_mut().unwrap().push((environment, route));
        }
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

    pub fn consult_model(&self) -> &str {
        self.models.consult.as_deref().filter(|name| !name.trim().is_empty()).unwrap_or(
            if self.desk.adapter == Some(toryo_core::AgentAdapter::Claude) { "opus" } else { "gpt-6.2-astra" }
        )
    }

    pub fn workspaces(&self) -> Vec<Toryo> {
        self.toryo.as_slice().iter().cloned()
            .chain(self.added.read().unwrap().iter().map(|(_, route)| route.clone()))
            .collect()
    }

    pub fn workspace(&self, name: Option<&str>) -> Result<Toryo> {
        let mut routes = self.workspaces();
        if let Some(name) = name.or(self.default_workspace.as_deref()) {
            routes.into_iter().find(|route| route.name() == name)
                .with_context(|| format!("Unknown Toryo workspace {name}"))
        } else if routes.len() == 1 {
            Ok(routes.remove(0))
        } else {
            bail!("Configure Toryo workspaces and name one as default_workspace")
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
            project_model: environment.model.clone(), project_adapter: None, project_effort: None,
            project_skills: None, allow_network: false, writable: true, test: None,
            integration_branch: None, integration_checkout_branch: None, protected_paths: Vec::new(),
        })
    }

    pub(crate) fn add_environment(&self, home: &Path, environment: DevelopmentEnvironment, route: Toryo) -> Result<()> {
        let mut added = self.added.write().unwrap();
        ensure!(!self.toryo.as_slice().iter().any(|r| r.host == route.host || r.name() == route.name())
            && !added.iter().any(|(_, r)| r.host == route.host), "Development environment already exists");
        let file = tempfile::NamedTempFile::new_in(home)?;
        let environments: Vec<_> = added.iter().map(|(environment, _)| environment)
            .chain(std::iter::once(&environment)).collect();
        serde_json::to_writer(file.as_file(), &environments)?;
        file.as_file().sync_all()?;
        file.persist(home.join("development-environments.json"))?;
        added.push((environment, route));
        Ok(())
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
                &route.project_workspace,
                &route.project_model
            ]
            .into_iter()
            .all(|value| !value.trim().is_empty()),
            "Toryo route and model fields must be nonempty"
        );
        if let Some(directory) = &mut route.management_directory {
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
            let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            let user_home =
                PathBuf::from(env::var_os(variable).context("Cannot locate the home directory")?);
            default_home(&user_home)
        }
        (Some(flag), Some(path), None) if flag == "--home" => Ok(PathBuf::from(path)),
        _ => bail!("usage: fuzukue-server serve [--home <directory>]"),
    }
}

fn default_home(user_home: &Path) -> Result<PathBuf> {
    let home = user_home.join(".fuzukue-server");
    match fs::symlink_metadata(&home) {
        Ok(_) => return Ok(home),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| format!("Inspect {}", home.display())),
    }

    let legacy_home = user_home.join(".tebunko");
    match fs::metadata(&legacy_home) {
        Ok(metadata) if metadata.is_dir() => Ok(legacy_home),
        Ok(_) => Ok(home),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(home),
        Err(error) => Err(error).with_context(|| format!("Inspect {}", legacy_home.display())),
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
