use crate::store::JobEntry;
use crate::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read};
use std::path::Path;

fn cache_key(root: &Path) -> String {
    format!("repo-{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()))
}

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

    fn run_configured_test(&self, workspace: &WorkspaceId, context: RunContext<'_>) -> RunOutcome {
        #[cfg(windows)]
        if let Some(tests) = self.windows_tests.as_ref().filter(|tests| tests.uses_codex()) {
            return tests.run(context);
        }
        self.run_with_cache(workspace, context)
    }

    pub(crate) fn run_shared(
        &self,
        workspace: &WorkspaceId,
        context: RunContext<'_>,
    ) -> RunOutcome {
        let Ok(_lease) = self.build_lock.lock() else {
            return RunOutcome::StartFailed;
        };
        self.run_with_cache(workspace, context)
    }

    fn run_with_cache(&self, workspace: &WorkspaceId, context: RunContext<'_>) -> RunOutcome {
        let root = match self.lock() {
            Ok(runtime) => match runtime.state.workspaces.get(workspace) {
                Some(entry) => entry.workspace.root.clone(),
                None => return RunOutcome::StartFailed,
            },
            Err(_) => return RunOutcome::StartFailed,
        };
        let cache = self.store.root.join("build-cache").join(cache_key(&root));
        if fs::create_dir_all(&cache).is_err() {
            return RunOutcome::StartFailed;
        }
        self.runner.run_shared(context, &cache)
    }

    pub(crate) fn test_tree(
        &self,
        entry: &JobEntry,
        source: &Path,
        logs: &Path,
        test: &TestSpec,
        stop: &StopToken,
        allow_network: bool,
    ) -> Result<BuildReport, Error> {
        test.validate()?;
        let _lease = self.build_lock.lock().map_err(|_| Error::Unavailable)?;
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
        let stage = tempfile::tempdir_in(&directory)?;
        let work = stage.path().join("work");
        copy_sources(source, Path::new(""), &work)?;
        let cmd = Command {
            argv: test.argv.clone(),
            cwd: ".".into(),
            timeout: test.timeout,
            mode: Mode::Writable,
            placement: Placement::SharedBuild,
        };
        let stdout = directory.join("stdout");
        let stderr = directory.join("stderr");
        let allow_network = allow_network && execution.policy.allow_network;
        let outcome = self.run_configured_test(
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
                scratch: &stage.path().join("scratch"),
                interruption: None,
                stdout: &stdout,
                stderr: &stderr,
                stop,
            },
        );
        let windows_test_runner = self.windows_test_capabilities(allow_network);
        if matches!(outcome, RunOutcome::Unknown { .. })
            && windows_test_runner
                .is_some_and(|capabilities| capabilities.runner != WindowsTestRunner::AppContainer)
        {
            // Keep the copy available if the supervisor could not confirm termination.
            let _ = stage.keep();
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
        Ok(report)
    }
}

fn copy_sources(root: &Path, relative: &Path, into: &Path) -> Result<(), Error> {
    fs::create_dir(into)?;
    for item in fs::read_dir(root.join(relative))? {
        let item = item?;
        let path = relative.join(item.file_name());
        if !paths::relative(&path) {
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
