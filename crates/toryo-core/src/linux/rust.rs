use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn home(variable: &str, default: &str) -> Option<PathBuf> {
    env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|home| home.join(default)))
}

pub(super) fn cargo_home() -> Option<PathBuf> {
    home("CARGO_HOME", ".cargo")
}

pub(super) struct Rustup {
    proxy: PathBuf,
    toolchains: PathBuf,
    settings: PathBuf,
}

impl Rustup {
    pub(super) fn installed() -> Option<Self> {
        let cargo = cargo_home()?;
        let rustup = home("RUSTUP_HOME", ".rustup")?;
        let proxy = cargo.join("bin/rustup");
        let toolchains = rustup.join("toolchains");
        let settings = rustup.join("settings.toml");
        (proxy.is_file() && toolchains.is_dir() && settings.is_file()).then_some(Self {
            proxy,
            toolchains,
            settings,
        })
    }

    fn mount(&self, command: &mut Command) {
        // Let rustup interpret the project's toolchain pin *inside* the sandbox.
        // No host PATH, Cargo bin directory or user-selected host executable.
        command
            .arg("--ro-bind")
            .arg(&self.proxy)
            .arg("/opt/rust/bin/rustup")
            .arg("--ro-bind")
            .arg(&self.toolchains)
            .arg("/tmp/rustup/toolchains")
            .arg("--ro-bind")
            .arg(&self.settings)
            .arg("/tmp/rustup/settings.toml")
            .args(["--setenv", "RUSTUP_HOME", "/tmp/rustup"])
            .args(["--setenv", "RUSTUP_AUTO_INSTALL", "0"]);
        for name in ["cargo", "rustc", "rustdoc"] {
            command
                .args(["--symlink", "rustup"])
                .arg(format!("/opt/rust/bin/{name}"));
        }
    }
}

pub(super) fn mount_toolchain(command: &mut Command, configured_test: bool) -> bool {
    if let Some(toolchain) = env::var_os("TORYO_RUST_TOOLCHAIN") {
        command.arg("--ro-bind").arg(toolchain).arg("/opt/rust");
        return true;
    }
    if configured_test {
        if let Some(rustup) = Rustup::installed() {
            rustup.mount(command);
            return true;
        }
    }
    false
}

// Scripts in a Cargo project can invoke Cargo indirectly. Keep unrelated
// configured commands out of the server account's dependency caches.
pub(super) fn uses_cargo(context: &crate::RunContext<'_>) -> bool {
    context
        .command
        .argv
        .first()
        .is_some_and(|program| Path::new(program).ends_with("cargo"))
        || fs::symlink_metadata(context.cwd.join("Cargo.toml")).is_ok_and(|meta| meta.is_file())
}

pub(super) const WORKSPACE_WRAPPER: &str = "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER";

// Cargo hashes the workspace wrapper path into workspace artifact filenames.
// A different copy can otherwise replace a test executable or an rlib that
// rustdoc will load via --extern after compilation. Use env as a pass-through
// so dependencies outside the workspace keep their ordinary cache keys.
pub(super) fn workspace_wrapper(output: &Path, work: &Path) -> std::io::Result<String> {
    // An identical copy with newer mtimes can still make Cargo unlink an
    // existing rlib. Include the active build slot as well as the digest.
    let key = crate::build_copies::test_source_key(output, work)?;
    // Multicall coreutils checks argv[0], so keep the program name intact.
    Ok(format!("rustc-workspace-{key}/env"))
}

fn dependency_caches() -> impl Iterator<Item = (PathBuf, &'static str)> {
    cargo_home().into_iter().flat_map(|cargo| {
        ["registry", "git/db"].into_iter().filter_map(move |name| {
            let source = cargo.join(name);
            fs::symlink_metadata(&source)
                .is_ok_and(|metadata| metadata.is_dir())
                .then_some((source, name))
        })
    })
}

pub(super) fn runtime_paths() -> impl Iterator<Item = PathBuf> {
    let rustup = Rustup::installed().filter(|_| env::var_os("TORYO_RUST_TOOLCHAIN").is_none());
    rustup
        .into_iter()
        .flat_map(|rustup| [rustup.proxy, rustup.toolchains, rustup.settings])
        .chain(dependency_caches().map(|(source, _)| source))
}

pub(super) fn mount_cargo_home(
    command: &mut Command,
    workspace: Option<&Path>,
    allow_host_cache: bool,
) {
    let dest = Path::new("/cargo-home");
    if allow_host_cache
        && workspace
            .is_none_or(|path| fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none()))
    {
        // Provide a fresh writable home for locks, metadata and Git checkouts.
        // Never mount into worker-controlled subpaths or share host config/credentials.
        command.arg("--dir").arg(dest);
        for (source, name) in dependency_caches() {
            command.arg("--ro-bind").arg(source).arg(dest.join(name));
        }
    } else if let Some(workspace) = workspace {
        command.arg("--bind").arg(workspace).arg(dest);
    } else {
        return;
    }
    command.args(["--setenv", "CARGO_HOME"]).arg(dest);
}
