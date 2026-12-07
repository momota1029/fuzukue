//! Per-user, native file channel for promoted releases.

mod feed;
mod install;
mod release;
mod serve_feed;

use anyhow::{bail, ensure, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

const SCHEMA: u32 = 1;
const MAX_METADATA: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    Toryo,
    Server,
    Client,
}

const ORDER: [Role; 3] = [Role::Toryo, Role::Server, Role::Client];

impl Role {
    fn name(self) -> &'static str {
        match self {
            Self::Toryo => "toryo",
            Self::Server => "server",
            Self::Client => "client",
        }
    }

    fn parse(name: &str) -> Result<Self> {
        ORDER
            .into_iter()
            .find(|role| role.name() == name)
            .with_context(|| format!("unknown component {name}"))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct Platform {
    os: Os,
    arch: Arch,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum Os {
    Windows,
    Linux,
    Macos,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum Arch {
    X64,
    Arm64,
}

const LINUX_X64: Platform = Platform {
    os: Os::Linux,
    arch: Arch::X64,
};
const WINDOWS_X64: Platform = Platform {
    os: Os::Windows,
    arch: Arch::X64,
};

impl Platform {
    fn native() -> Result<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("windows", "x86_64") => Ok(WINDOWS_X64),
            ("linux", "x86_64") => Ok(LINUX_X64),
            ("macos", "aarch64") => Ok(Self {
                os: Os::Macos,
                arch: Arch::Arm64,
            }),
            (os, arch) => bail!("unsupported update target {os}/{arch}"),
        }
    }

    fn name(self) -> String {
        let os = match self.os {
            Os::Windows => "windows",
            Os::Linux => "linux",
            Os::Macos => "macos",
        };
        let arch = match self.arch {
            Arch::X64 => "x64",
            Arch::Arm64 => "arm64",
        };
        format!("{os}-{arch}")
    }

    fn files(self, role: Role) -> Vec<String> {
        let names: &[&str] = match role {
            Role::Toryo => &["toryo", "toryo-server"],
            Role::Server => &["fuzukue-server", "fuzukue-git-watch"],
            Role::Client => &["fuzukue-client"],
        };
        let suffix = if self.os == Os::Windows { ".exe" } else { "" };
        names.iter().map(|name| format!("{name}{suffix}")).collect()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Protocol {
    current: u32,
    min: u32,
    max: u32,
}

impl Protocol {
    fn valid(self) -> bool {
        self.min > 0 && (self.min..=self.max).contains(&self.current)
    }

    fn compatible(self, peer: Self) -> bool {
        self.current.abs_diff(peer.current) <= 1 && self.max.min(peer.max) >= self.min.max(peer.min)
    }

    fn parse(value: &str) -> Result<Self> {
        let fields: Vec<_> = value
            .split(':')
            .map(str::parse::<u32>)
            .collect::<std::result::Result<_, _>>()?;
        let [current, min, max] = fields.as_slice() else {
            bail!("expected a peer protocol in current:min:max form");
        };
        let protocol = Self {
            current: *current,
            min: *min,
            max: *max,
        };
        if !protocol.valid() {
            bail!("invalid peer protocol window");
        }
        Ok(protocol)
    }
}

fn revision(value: &str) -> Result<()> {
    if ![40, 64].contains(&value.len())
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        bail!("expected a full lowercase Git commit ID");
    }
    Ok(())
}

fn read_bytes(path: &Path) -> Result<Vec<u8>> {
    let file = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    read_metadata(file).with_context(|| format!("read {}", path.display()))
}

fn read_metadata(input: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(MAX_METADATA + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_METADATA {
        bail!("update metadata exceeds the size limit");
    }
    Ok(bytes)
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&read_bytes(path)?)
        .with_context(|| format!("invalid metadata at {}", path.display()))
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("metadata path has no parent")?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    sync_directory(parent)
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    atomic_write(path, &serde_json::to_vec(value)?)
}

/// Run the native Toryo update subcommand.
pub fn run(args: &[std::ffi::OsString]) -> Result<()> {
    let Some((op, args)) = args.split_first() else {
        bail!("{USAGE}")
    };
    let path = |index: usize| Path::new(&args[index]);
    let string = |index: usize| args[index].to_str().context("argument must be UTF-8");
    let peer = |index: usize| -> Result<Option<(Role, Protocol)>> {
        if args.len() == index {
            return Ok(None);
        }
        Ok(Some((
            Role::parse(string(index)?)?,
            Protocol::parse(string(index + 1)?)?,
        )))
    };
    let toryos = |start| -> Result<Vec<Protocol>> {
        (start..args.len()).map(|index| Protocol::parse(string(index)?)).collect()
    };
    match (op.to_str(), args.len()) {
        (Some("keygen"), 2) => release::keygen(path(0), path(1)),
        (Some("package"), 4) => release::package(path(0), string(1)?, path(2), path(3)),
        (Some("publish"), 7) => release::publish(
            path(0),
            path(1),
            path(2),
            path(3),
            string(4)?,
            string(5)?.parse()?,
            path(6),
        ),
        (Some("init"), 4) => install::init(path(0), path(1), path(2), string(3)?),
        (Some("check"), 3) => {
            let available = install::check(path(0), path(1), string(2)?)?;
            println!("{}", if available { "available" } else { "current" });
            Ok(())
        }
        #[cfg(windows)]
        (Some("start-windows"), 2..) => install::start_windows(path(0), path(1), &args[2..]),
        (Some("apply"), 3 | 5) => install::apply(path(0), path(1), string(2)?, peer(3)?),
        (Some("apply-apps"), 4..) => install::apply_apps(path(0), path(1), string(2)?, &toryos(3)?),
        (Some("apply-client"), 4) => install::apply_client(path(0), path(1), string(2)?, Protocol::parse(string(3)?)?),
        (Some("revert"), 1 | 3) => install::revert(path(0), peer(1)?),
        (Some("revert-apps"), 2..) => install::revert_apps(path(0), &toryos(1)?),
        (Some("revert-client"), 2) => install::revert_client(path(0), Protocol::parse(string(1)?)?),
        (Some("protocol"), 2) => {
            let value = install::protocol(path(0), Role::parse(string(1)?)?)?;
            println!("{}:{}:{}", value.current, value.min, value.max);
            Ok(())
        }
        (Some("idle"), 1) => {
            let _lease = install::exclusive(path(0))?;
            Ok(())
        }
        (Some("status"), 1) => {
            println!("{}", serde_json::to_string(&status(path(0))?)?);
            Ok(())
        }
        (Some("run"), n) if n >= 2 => install::run(path(0), &args[1..]),
        (Some("launch-client"), n) if n >= 1 => install::launch_client(path(0), &args[1..]),
        (Some("follow-client"), 5..) => install::follow_client(path(0), path(1), string(2)?, Protocol::parse(string(3)?)?, &args[4..]),
        (Some("server-path"), 1) => {
            println!("{}", install::server_path(path(0))?.display());
            Ok(())
        }
        _ => bail!("{USAGE}"),
    }
}

/// Serve published update files over a dedicated loopback or Tailscale listener.
pub async fn serve_feed(args: &[std::ffi::OsString]) -> Result<()> {
    let [root, address] = args else { bail!("{USAGE}") };
    let address = address.to_str().context("invalid feed address")?.parse()?;
    serve_feed::serve(Path::new(root), address).await
}

/// Read the last committed local update state for protocol reporting.
pub fn status(root: &Path) -> Result<fuzukue_server_protocol::update::Status> {
    install::status(root)
}

const USAGE: &str = "usage: toryo update <command>
  keygen PRIVATE PUBLIC
  package SOURCE REVISION BIN OUTPUT
  publish REPOSITORY FEED LINUX_PACKAGE WINDOWS_PACKAGE CHANNEL SEQUENCE PRIVATE
  serve-feed FEED LISTEN_ADDRESS
  init INSTALL FEED PUBLIC CHANNEL
  check INSTALL FEED CHANNEL
  start-windows INSTALL FALLBACK [SUPERVISOR_ARGUMENT ...] (Windows)
  apply INSTALL FEED CHANNEL [COMPONENT PEER_CURRENT:PEER_MIN:PEER_MAX]
  apply-apps INSTALL FEED CHANNEL TORYO_CURRENT:TORYO_MIN:TORYO_MAX [...]
  apply-client INSTALL FEED CHANNEL SERVER_CURRENT:SERVER_MIN:SERVER_MAX
  revert INSTALL [COMPONENT PEER_CURRENT:PEER_MIN:PEER_MAX]
  revert-apps INSTALL TORYO_CURRENT:TORYO_MIN:TORYO_MAX [...]
  revert-client INSTALL SERVER_CURRENT:SERVER_MIN:SERVER_MAX
  protocol INSTALL COMPONENT
  idle INSTALL
  status INSTALL
  run INSTALL COMMAND [ARGS...]
  launch-client INSTALL [ARGS...]
  follow-client INSTALL FEED CHANNEL SERVER_CURRENT:SERVER_MIN:SERVER_MAX ADDRESS [ARGS...]
  server-path INSTALL";
