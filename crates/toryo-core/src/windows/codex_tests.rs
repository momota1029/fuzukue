use super::{executable, launch, sandbox_unavailable, system_path};
use crate::{RunContext, RunOutcome, WindowsTestCapabilities, WindowsTestRunner};
use std::env;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

const SETUP_HELP: &str = "Put codex.exe on Toryo's PATH and complete Windows sandbox setup for the selected mode in Codex, then restart Toryo. To use AppContainer, restart with --windows-test-runner appcontainer.";

pub(crate) struct WindowsTests {
    mode: WindowsTestRunner,
    codex: Option<PathBuf>,
}

impl WindowsTests {
    pub(crate) fn new(mode: WindowsTestRunner) -> Self {
        let codex = (mode != WindowsTestRunner::AppContainer)
            .then(|| launch::resolve_executable(OsStr::new("codex.exe")).ok())
            .flatten();
        Self { mode, codex }
    }

    pub(crate) fn uses_codex(&self) -> bool {
        self.mode != WindowsTestRunner::AppContainer
    }

    pub(crate) fn capabilities(&self, allow_network: bool) -> WindowsTestCapabilities {
        WindowsTestCapabilities {
            runner: self.mode,
            allow_network: self.uses_codex() || allow_network,
            allow_local_connections: self.uses_codex(),
        }
    }

    pub(crate) fn run(&self, context: RunContext<'_>, target: &Path) -> RunOutcome {
        if context.stop.reason().is_some() {
            return RunOutcome::Stopped { started: false };
        }
        let Some(codex) = self.codex.as_deref() else {
            diagnostic(
                &context,
                &format!("Toryo could not find codex.exe on its PATH. {SETUP_HELP}"),
            );
            return RunOutcome::SandboxUnavailable { os_error: None };
        };

        if self.mode == WindowsTestRunner::Elevated && !elevated_setup_marker_exists() {
            diagnostic(
                &context,
                &format!("The elevated Codex sandbox setup marker is missing. {SETUP_HELP}"),
            );
            return RunOutcome::SandboxUnavailable { os_error: None };
        }

        let result = (|| {
            let system = system_path(GetSystemDirectoryW)?;
            let argv = &context.command.argv;
            let requested = Path::new(&argv[0]);
            // A bare executable name comes only from the owner's PATH. An explicit
            // relative path may select an executable in the disposable test tree.
            let program = if requested.file_name() == Some(requested.as_os_str()) {
                launch::resolve_executable(requested.as_os_str()).ok()
            } else {
                executable(&argv[0], context.working_tree, context.cwd, &system)
            }
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "test executable not found"))?;
            let program = super::native_path(&program);
            let program = program.to_str().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "test executable path is not Unicode",
                )
            })?;
            let mode = match self.mode {
                WindowsTestRunner::Elevated => "windows.sandbox=elevated",
                WindowsTestRunner::Unelevated => "windows.sandbox=unelevated",
                WindowsTestRunner::AppContainer => unreachable!("Codex test runner is disabled"),
            };
            let target = super::native_path(target);
            let writable_root = format!("permissions.toryo-build.filesystem.{}=\"write\"",
                serde_json::json!(target));
            let mut args = vec![
                "-c",
                mode,
                "-c",
                "features.prefer_mxc=false",
                "-c",
                "permissions.toryo-build.extends=\":workspace\"",
                "-c",
                &writable_root,
                "sandbox",
                "-P",
                "toryo-build",
                "--",
                program,
            ];
            args.extend(argv[1..].iter().map(String::as_str));

            // Codex needs the native Windows profile. Pass build-tool settings without
            // forwarding service environment variables or API keys.
            let mut environment: Vec<_> = [
                "APPDATA",
                "LOCALAPPDATA",
                "USERPROFILE",
                "HOME",
                "CODEX_HOME",
                "PATH",
                "SystemRoot",
                "ComSpec",
                "ProgramFiles",
                "ProgramFiles(x86)",
                "ProgramData",
                "CARGO_HOME",
                "RUSTUP_HOME",
                "RUSTUP_TOOLCHAIN",
                "RUSTC",
                "INCLUDE",
                "LIB",
                "LIBPATH",
                "VSINSTALLDIR",
                "VCToolsInstallDir",
                "WindowsSdkDir",
                "WindowsSDKVersion",
            ]
            .into_iter()
            .filter_map(|name| env::var_os(name).map(|value| (name, value)))
            .collect();
            let latex = context.cwd.join(crate::build_copies::LATEX);
            fs::create_dir(&latex)?;
            environment.extend(crate::build_copies::build_env(&target, &super::native_path(&latex)));
            let temp = super::native_path(context.working_tree).into_os_string();
            environment.extend([("TEMP", temp.clone()), ("TMP", temp)]);
            launch::run_codex(
                &context,
                codex,
                &args,
                &launch::environment_block(&environment),
            )
        })();
        match result {
            Ok(outcome) => {
                if matches!(outcome, RunOutcome::Exit(1)) && codex_failed_to_start(&context) {
                    diagnostic(&context, SETUP_HELP);
                }
                outcome
            }
            Err(error) => {
                diagnostic(
                    &context,
                    &format!(
                        "Toryo could not launch the configured Codex sandbox test: {error}. {SETUP_HELP}"
                    ),
                );
                sandbox_unavailable(error)
            }
        }
    }
}

fn elevated_setup_marker_exists() -> bool {
    let codex_home = env::var_os("CODEX_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|home| home.join(".codex")));
    // Codex owns setup validation. Check only for the marker's presence.
    codex_home.is_some_and(|home| home.join(".sandbox").join("setup_marker.json").is_file())
}

fn diagnostic(context: &RunContext<'_>, message: &str) {
    if let Ok(mut stderr) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(context.stderr)
    {
        let _ = writeln!(stderr, "{message}");
    }
}

fn codex_failed_to_start(context: &RunContext<'_>) -> bool {
    File::open(context.stderr).is_ok_and(|file| {
        // The CLI reports Windows sandbox setup and launch errors on stderr with this prefix.
        let mut stderr = BufReader::new(io::Read::take(file, 4096));
        let mut line = Vec::new();
        while stderr
            .read_until(b'\n', &mut line)
            .is_ok_and(|bytes| bytes > 0)
        {
            if line.starts_with(b"windows sandbox failed:") {
                return true;
            }
            line.clear();
        }
        false
    })
}
