use super::*;
use fuzukue_server_protocol::update::{
    operator::{self, State as UpdateResult},
    DEFAULT_CHANNEL, DEFAULT_FEED, FEED_SOURCE_FILE,
};
use std::{
    net::{SocketAddr, TcpStream},
    process::{Child, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    install: PathBuf,
    #[serde(default)]
    feed: PathBuf,
    state: PathBuf,
    #[serde(default)]
    channel: String,
    address: SocketAddr,
}

pub(in crate::update_channel) fn supervise(path: &Path) -> Result<()> {
    let mut config: Config = toml::from_str(&fs::read_to_string(path)?)?;
    if config.channel.is_empty() {
        config.channel = load(&config.install)?.channel;
    }
    if config.feed.as_os_str().is_empty() {
        config.feed = std::env::var_os("FUZUKUE_UPDATE_FEED").map(PathBuf::from)
            .or_else(|| fs::read_to_string(config.install.join(FEED_SOURCE_FILE)).ok().map(PathBuf::from))
            .unwrap_or_else(|| {
                if config.channel == DEFAULT_CHANNEL {
                    PathBuf::from(DEFAULT_FEED)
                } else {
                    config.install.with_file_name("update-feed")
                }
            });
    }
    ensure!(config.install.is_absolute() && config.state.is_absolute(),
        "managed install and state paths must be absolute");
    fs::create_dir_all(&config.state)?;
    let _supervisor = exclusive(&config.state)?;
    let request = config.state.join(operator::REQUEST_FILE);
    let startup = config.state.join(operator::STARTUP_FILE);
    let result = config.state.join(operator::RESULT_FILE);
    let mut pending = None;
    if startup.is_file() {
        let selected = read_json::<u64>(&startup)?;
        let current = status(&config.install)?;
        if current.sequence == selected {
            remove(&request)?;
            match current.phase {
                Phase::Reverted => {
                    write_json(&result, &UpdateResult::Failed)?;
                    remove(&startup)?;
                }
                Phase::Switching | Phase::Failed => {
                    let _lock = exclusive(&config.install)?;
                    let mut state = load(&config.install)?;
                    if state.transaction.is_some() {
                        revert_locked(&config.install, &[], &ORDER, &mut state)?;
                    }
                    write_json(&result, &UpdateResult::Failed)?;
                    remove(&startup)?;
                }
                _ => pending = Some(selected),
            }
        } else {
            // The previous supervisor stopped before the selected sequence was applied.
            remove(&startup)?;
        }
    }
    loop {
        let mut session = match Session::start(&config) {
            Ok(session) => session,
            Err(error) if pending.is_some() => {
                eprintln!("Managed release did not start: {error:#}");
                let current = status(&config.install)?;
                if pending == Some(current.sequence) && current.phase != Phase::Reverted {
                    revert(&config.install, None)?;
                }
                write_json(&result, &UpdateResult::Failed)?;
                remove(&startup)?;
                remove(&request)?;
                pending = None;
                continue;
            }
            Err(error) => return Err(error),
        };
        if pending.take().is_some() {
            write_json(&result, &UpdateResult::Completed)?;
            remove(&startup)?;
        }
        session.wait(&config)?;
        drop(session);
        let selected = match fs::read_to_string(&request) {
            Ok(value) => value.trim().parse::<u64>()?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let _lock = exclusive(&config.install)?;
        let mut state = load(&config.install)?;
        write_json(&startup, &selected)?;
        let applied = apply_locked(&config.install, &config.feed, &config.channel,
            &[], &ORDER, &mut state, Some(selected));
        if let Err(error) = applied {
            eprintln!("Could not apply managed release {selected}: {error:#}");
            let mut current = load(&config.install)?;
            if current.transaction.is_some() {
                revert_locked(&config.install, &[], &ORDER, &mut current)?;
            }
            write_json(&result, &UpdateResult::Failed)?;
            remove(&startup)?;
        } else {
            pending = Some(selected);
        }
        remove(&request)?;
    }
}

struct Process(Child);

impl Process {
    fn exited(&mut self) -> Result<Option<ExitStatus>> {
        Ok(self.0.try_wait()?)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

struct Session {
    server: Process,
    toryo: Process,
    client: Process,
    _lease: File,
}

impl Session {
    fn start(config: &Config) -> Result<Self> {
        let (install, lease, state) = launch_state(&config.install)?;
        let path = |name| config.state.join(name);
        for name in ["drain-server", "drain-toryo", "owner-key", "socket", "bridge", "client-ready"] {
            remove(&path(name))?;
        }
        let command = |role: Role, index: usize| -> Result<Command> {
            let exe = installed(&install, role, &state.current[&role])
                .join(&Platform::native()?.files(role)[index]);
            let mut command = Command::new(exe);
            managed_environment(&mut command, &install, &state);
            Ok(command)
        };

        let endpoint = path("toryo.endpoint");
        let mut toryo = Process(command(Role::Toryo, 1)?
            .arg(path("toryo")).args(["fuzukue", "--agent-owner", "--owner-key-file"])
            .arg(path("owner-key"))
            .env("FUZUKUE_IDLE_SHUTDOWN_FILE", path("drain-toryo"))
            .stdout(File::create(&endpoint)?).stderr(log(&path("toryo.log"))?)
            .spawn().context("start managed Toryo")?);
        let mut socket = None;
        ready(&mut toryo, "Toryo", || {
            socket = fs::read_to_string(&endpoint).ok().and_then(|value| {
                let (socket, _) = value.split_once('\n')?;
                let path = PathBuf::from(socket);
                path.exists().then_some(path)
            });
            socket.is_some()
        })?;
        std::os::unix::fs::symlink(socket.context("missing Toryo socket")?, path("socket"))?;
        std::os::unix::fs::symlink(
            installed(&install, Role::Toryo, &state.current[&Role::Toryo]).join("toryo-server"),
            path("bridge"),
        )?;

        ensure!(TcpStream::connect_timeout(&config.address, Duration::from_millis(200)).is_err(),
            "the configured fuzukue-server address is already in use");
        let mut server = Process(command(Role::Server, 0)?.arg("serve").arg("--home")
            .arg(path("server")).env("FUZUKUE_IDLE_SHUTDOWN_FILE", path("drain-server"))
            .env("FUZUKUE_DOGFOOD_OPERATOR_ROOT", &config.state)
            .env_remove("FUZUKUE_DOGFOOD_OPERATOR_ADDRESS")
            .env_remove("FUZUKUE_DOGFOOD_KEEP_TORYO")
            .env("FUZUKUE_UPDATE_FEED", &config.feed)
            .env("FUZUKUE_UPDATE_CHANNEL", &config.channel)
            .stdout(log(&path("server.log"))?).stderr(log(&path("server.log"))?)
            .spawn().context("start managed fuzukue-server")?);
        ready(&mut server, "fuzukue-server", || {
            TcpStream::connect_timeout(&config.address, Duration::from_millis(200)).is_ok()
        })?;

        let client_ready = path("client-ready");
        let mut client = Process(command(Role::Client, 0)?.arg(config.address.to_string())
            .env("FUZUKUE_MANAGED_CLIENT", "1")
            .env("FUZUKUE_CLIENT_UPDATE_READY", &client_ready)
            .stdout(log(&path("client.log"))?).stderr(log(&path("client.log"))?)
            .spawn().context("start managed fuzukue-client")?);
        let expected = &state.current[&Role::Client].revision;
        ready(&mut client, "fuzukue-client", || {
            fs::read_to_string(&client_ready).as_ref().is_ok_and(|id| id == expected)
        })?;
        ensure!(server.exited()?.is_none() && toryo.exited()?.is_none(),
            "the server or Toryo exited during startup");
        Ok(Self { server, toryo, client, _lease: lease })
    }

    fn wait(&mut self, config: &Config) -> Result<()> {
        let mut closing = false;
        loop {
            if let Some(code) = self.server.exited()? {
                ensure!(code.success(), "managed server exited with {code}");
                break;
            }
            ensure!(self.toryo.exited()?.is_none(), "managed Toryo exited unexpectedly");
            if !closing && self.client.exited()?.is_some() {
                File::create(config.state.join("drain-server"))?;
                closing = true;
            }
            thread::sleep(Duration::from_millis(100));
        }
        File::create(config.state.join("drain-toryo"))?;
        let status = self.toryo.0.wait()?;
        ensure!(status.success(), "managed Toryo exited with {status}");
        Ok(())
    }
}

fn ready(process: &mut Process, name: &str, mut test: impl FnMut() -> bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        if let Some(code) = process.exited()? {
            bail!("{name} exited before becoming ready ({code})");
        }
        if test() {
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "{name} did not become ready");
        thread::sleep(Duration::from_millis(100));
    }
}

fn log(path: &Path) -> Result<Stdio> {
    Ok(OpenOptions::new().create(true).append(true).open(path)?.into())
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}
