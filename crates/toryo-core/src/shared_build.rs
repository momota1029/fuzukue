use crate::store::JobEntry;
use crate::*;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Read};
use std::path::Path;

/// Owner-selected command, run from the repository root. Timeout is in milliseconds.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TestSpec {
    pub argv: Vec<String>,
    pub timeout: u64,
}

impl TestSpec {
    pub(crate) fn validate(&self) -> Result<(), Error> {
        if self.argv.first().is_none_or(String::is_empty)
            || self.argv.iter().any(|arg| arg.contains('\0'))
            || self.timeout == 0
        {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
}

/// Owner-selected Windows runner for configured shared tests.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowsTestRunner {
    #[default]
    Elevated,
    Unelevated,
    #[serde(rename = "appcontainer")]
    AppContainer,
}

/// The Windows shared-test runner and the network access Toryo permits.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WindowsTestCapabilities {
    pub runner: WindowsTestRunner,
    pub allow_network: bool,
    pub allow_local_connections: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BuildReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows_test_runner: Option<WindowsTestCapabilities>,
    pub outcome: String,
    pub passed: bool,
    pub started: Time,
    pub finished: Time,
    /// Full stdout and stderr are retained here. The response includes bounded previews.
    pub log_directory: std::path::PathBuf,
    pub stdout: String,
    pub stderr: String,
}

impl Inner {
    pub(crate) fn windows_test_capabilities(
        &self,
        appcontainer_allow_network: bool,
    ) -> Option<WindowsTestCapabilities> {
        #[cfg(windows)]
        if let Some(tests) = &self.windows_tests {
            return Some(tests.capabilities(appcontainer_allow_network));
        }
        let _ = appcontainer_allow_network;
        None
    }

    pub(crate) fn run_shared(
        &self,
        workspace: &WorkspaceId,
        context: RunContext<'_>,
    ) -> RunOutcome {
        let Some(directory) = context.stderr.parent() else {
            return RunOutcome::StartFailed;
        };
        let mut copy = match self
            .build_copies
            .acquire(context.stop, &directory.join("build-wait.log"))
        {
            Ok(Some(copy)) => copy,
            Ok(None) => return RunOutcome::Stopped { started: false },
            Err(_) => return RunOutcome::StartFailed,
        };
        let output = copy.path.join("output");
        if fs::create_dir(&output).is_err() {
            return RunOutcome::StartFailed;
        }
        let result = self.run_with_cache(workspace, context, &output, false);
        if matches!(result, RunOutcome::Unknown { .. }) {
            copy.keep();
        }
        result
    }

    pub(crate) fn worker_cache(&self, workspace: &WorkspaceId) -> Result<std::path::PathBuf, Error> {
        let runtime = self.lock()?;
        let root = &runtime.state.workspaces.get(workspace)
            .ok_or(Error::OutsideWorkspace)?.workspace.root;
        Ok(build_cache::worker_root(&self.store.root, root))
    }

    pub(crate) fn run_worker(&self, workspace: &WorkspaceId, context: RunContext<'_>) -> RunOutcome {
        let Ok(cache) = self.worker_cache(workspace) else {
            return RunOutcome::StartFailed;
        };
        let target = cache.join("target");
        match build_cache::Use::open(&target, false) {
            Ok(_lease) => self.runner.run_worker(context, &target),
            Err(error) => {
                let _ = fs::write(context.stderr, format!("Could not open Cargo target: {error}\n"));
                RunOutcome::StartFailed
            }
        }
    }

    fn run_with_cache(
        &self,
        workspace: &WorkspaceId,
        context: RunContext<'_>,
        output: &Path,
        configured_test: bool,
    ) -> RunOutcome {
        let Ok(worker) = self.worker_cache(workspace) else {
            return RunOutcome::StartFailed;
        };
        if context.command.mode == Mode::ReadOnly {
            return self.runner.run_shared(context, output);
        }
        let release = context.command.placement == Placement::ReleaseBuild;
        let target = if release {
            build_cache::release_target(&self.store.root)
        } else {
            worker.join("target")
        };
        let _lease = match build_cache::Use::open(&target, release) {
            Ok(lease) => lease,
            Err(error) => {
                let _ = fs::write(context.stderr, format!("Could not open Cargo target: {error}\n"));
                return RunOutcome::StartFailed;
            }
        };
        #[cfg(windows)]
        {
            let configured_build = release || context.command.placement == Placement::ConfiguredBuild;
            if let Some(tests) = self.windows_tests.as_ref().filter(|tests| {
                if configured_build {
                    tests.capabilities(false).runner == WindowsTestRunner::Unelevated
                } else {
                    configured_test && tests.uses_codex()
                }
            }) {
                return tests.run(context, &target);
            }
            if configured_build {
                return RunOutcome::StartFailed;
            }
        }
        #[cfg(target_os = "linux")]
        if !release {
            let cargo = worker.join("cargo");
            if fs::create_dir_all(&cargo)
                .and_then(|_| std::os::unix::fs::symlink(cargo, output.join("cargo-home")))
                .is_err()
            {
                return RunOutcome::StartFailed;
            }
        }
        if configured_test {
            self.runner.run_configured_test(context, output, &target)
        } else {
            self.runner.run_cached(context, output, &target)
        }
    }

    pub(crate) fn test_tree(
        &self,
        entry: &JobEntry,
        source: &Path,
        logs: &Path,
        test: &TestSpec,
        stop: &StopToken,
        allow_network: bool,
    ) -> Result<(BuildReport, build_copies::BuildCopy<'_>), Error> {
        test.validate()?;
        let runtime = self.lock()?;
        let workspace = runtime.state.workspace(&entry.job.actor, &entry.job.ws)?;
        let execution = self.workspace_execution(workspace, Mode::Writable);
        if runtime.shutting_down
            || workspace.workspace.state != WorkspaceState::Open
            || !execution.allows()
            || stop.reason().is_some()
        {
            return Err(Error::WorkspaceClosed);
        }
        drop(runtime);
        let started = now();
        fs::create_dir_all(logs)?;
        let directory = tempfile::Builder::new()
            .prefix("test-")
            .tempdir_in(logs)?
            .keep();
        let mut copy = self
            .build_copies
            .acquire(stop, &directory.join("build-wait.log"))?
            .ok_or(Error::WorkspaceClosed)?;
        let work = copy.path.join("work");
        copy_sources(source, Path::new(""), &work)?;
        copy.record_source(&work)?;
        let cmd = Command {
            argv: build_copies::latex_argv(&test.argv),
            cwd: ".".into(),
            timeout: test.timeout,
            mode: Mode::Writable,
            placement: Placement::SharedBuild,
        };
        let stdout = directory.join("stdout");
        let stderr = directory.join("stderr");
        let allow_network = allow_network && execution.policy.allow_network;
        let output = copy.path.join("output");
        fs::create_dir(&output)?;
        let outcome = self.run_with_cache(
            &entry.job.ws,
            RunContext {
                job: &entry.job.id,
                input: &entry.job.input,
                command: &cmd,
                skills: &SkillSnapshot::default(),
                mcp: &McpSnapshot::default(),
                allow_network,
                allow_local_connections: false,
                working_tree: &work,
                cwd: &work,
                scratch: &copy.path.join("scratch"),
                interruption: None,
                stdout: &stdout,
                stderr: &stderr,
                stop,
            },
            &output,
            true,
        );
        let windows_test_runner = self.windows_test_capabilities(allow_network);
        if matches!(outcome, RunOutcome::Unknown { .. }) {
            copy.keep();
        }
        let report = BuildReport {
            windows_test_runner,
            passed: outcome == RunOutcome::Exit(0),
            outcome: format!("{outcome:?}"),
            started,
            finished: now(),
            stdout: preview(&stdout)?,
            stderr: preview(&stderr)?,
            log_directory: directory.clone(),
        };
        store::write_json(&directory.join("result.json"), &report)?;
        Ok((report, copy))
    }
}

fn copy_sources(root: &Path, relative: &Path, into: &Path) -> Result<(), Error> {
    fs::create_dir(into)?;
    for item in fs::read_dir(root.join(relative))? {
        let item = item?;
        let path = relative.join(item.file_name());
        if !paths::relative(&path) || build_copies::generated(&path) {
            continue;
        }
        let dst = into.join(item.file_name());
        let kind = item.file_type()?;
        if kind.is_dir() {
            copy_sources(root, &path, &dst)?;
        } else if kind.is_file() {
            let mut input = git::open_regular(root, &path)?.ok_or(Error::StaleVersion)?;
            io::copy(&mut input, &mut fs::File::create_new(&dst)?)?;
            fs::set_permissions(dst, input.metadata()?.permissions())?;
        } else {
            #[cfg(unix)]
            if kind.is_symlink() {
                std::os::unix::fs::symlink(fs::read_link(item.path())?, dst)?;
                continue;
            }
            return Err(Error::OutsideWorkspace);
        }
    }
    Ok(())
}

fn preview(path: &Path) -> Result<String, Error> {
    let mut bytes = Vec::new();
    match fs::File::open(path) {
        Ok(file) => {
            file.take(16384).read_to_end(&mut bytes)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
