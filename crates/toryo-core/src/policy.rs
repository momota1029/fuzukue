use crate::runner::WINDOWS_APPCONTAINER_RUNNER;
use crate::store::WorkspaceEntry;
use crate::*;

const PROCESS_TREE_CONTAINMENT: &str = "process tree containment";
const PROCESS_TREE_TERMINATION: &str = "process tree termination";

impl Inner {
    pub(crate) fn sandbox_unavailable(&self) -> Error {
        self.runner.unavailable().map_or(
            Error::SandboxUnavailable,
            Error::SandboxUnavailableWithReason,
        )
    }

    pub(crate) fn agent_execution(
        &self,
        workspace: &WorkspaceEntry,
        adapter: AgentAdapter,
        mode: Mode,
        directory: Option<&DirectoryJobPolicy>,
    ) -> Result<(), Error> {
        if let Some(directory) = directory {
            return self.validate_directory_job(workspace, mode, directory);
        }
        // The command runner's policy does not establish a sandbox for Claude Code.
        // An open directory for a scoped job cannot confer rights on another agent.
        let scoped_directory = cfg!(target_os = "macos") && workspace.per_request
            && workspace.approvals.is_empty() && self.runner.name() == "macos-seatbelt";
        if (adapter == AgentAdapter::Codex || scoped_directory)
            && !self.workspace_execution(workspace, mode).allows() {
            return Err(self.sandbox_unavailable());
        }
        Ok(())
    }

    pub(crate) fn validate_directory_job(
        &self, entry: &WorkspaceEntry, mode: Mode, directory: &DirectoryJobPolicy,
    ) -> Result<(), Error> {
        let current = self.workspace_execution(entry, mode);
        if !entry.per_request || !current.approval_required
            || !current.policy.supports_directory_job() || current.policy != directory.policy
        {
            return Err(self.sandbox_unavailable());
        }
        if entry.review_required || entry.approvals.iter().any(|p| p.mode == mode && p != &current.policy) {
            return Err(Error::WorkspaceApprovalRequired(entry.workspace.id.clone()));
        }
        // Resolve the original spelling too. A symlink can change without
        // changing the identity of the previously resolved root.
        let (root, identity) = git::identify_directory(std::path::Path::new(&directory.path))?;
        if root != entry.workspace.root || root != std::path::Path::new(&directory.root)
            || identity != entry.identity
        {
            return Err(Error::InvalidRoot);
        }
        Ok(())
    }

    pub(crate) fn workspace_execution(
        &self,
        entry: &WorkspaceEntry,
        mode: Mode,
    ) -> WorkspaceExecution {
        let settings = &entry.workspace.settings;
        let mut capabilities = self.isolation();
        // Bubblewrap already includes private loopback in its isolated network policy.
        let network_requested = settings.allow_network
            || (settings.allow_local_connections && !cfg!(target_os = "linux"));
        let network_controls = if settings.allow_local_connections {
            self.runner
                .controls_with_local_connections(mode, settings.allow_network)
        } else if settings.allow_network {
            self.runner.controls_with_network(mode)
        } else {
            Some(self.runner.controls(mode))
        };
        // Evaluate the other isolation requirements before marking network isolation relaxed.
        let isolation_incomplete = !capabilities.supports_isolated_execution()
            || network_controls.iter().flatten().any(|report| {
                matches!(
                    report.status,
                    ControlStatus::Missing | ControlStatus::Unverified
                )
            });
        capabilities.network_isolation &= !network_requested;
        let mut controls = vec![
            control(
                "separate working tree",
                capabilities.separate_working_tree,
                "The command uses a working tree separate from the registered repository.",
                "The command has no separate working tree.",
            ),
            control(
                "filesystem isolation",
                capabilities.filesystem_isolation,
                "Access is restricted to the granted filesystem paths.",
                "Filesystem access beyond the intended working area has not been ruled out.",
            ),
            control(
                "credential isolation",
                capabilities.credential_isolation,
                "The runner restricts access to host credentials.",
                "The runner does not establish isolation from all host credentials.",
            ),
            control(
                "network isolation",
                capabilities.network_isolation,
                "The runner restricts network access.",
                if settings.allow_network && cfg!(target_os = "linux") {
                    "Shares the host network namespace, including the host loopback, private networks and abstract Unix sockets. Commands can send data they can read."
                } else if settings.allow_network {
                    "This workspace opted in to IP networking. Commands can send readable data over the network."
                } else if settings.allow_local_connections {
                    "This workspace opted in to IP loopback connections."
                } else {
                    "The runner does not establish a full network boundary."
                },
            ),
            control(
                PROCESS_TREE_CONTAINMENT,
                capabilities.process_tree_isolation,
                "The runner contains the job's process tree and confirms termination.",
                "The runner cannot confirm termination of all descendants.",
            ),
        ];
        if mode == Mode::ReadOnly {
            controls.push(control("read-only enforcement", capabilities.read_only_enforcement, "The runner protects workspace inputs against writes in this mode.", "The runner does not establish read-only access to every file the command can reach."));
        }
        if capabilities.process_group_termination {
            controls.push(control(
                "process group termination",
                true,
                "The runner can signal the initial process group.",
                "",
            ));
        }
        let network_unavailable = network_controls.is_none();
        controls.extend(network_controls.into_iter().flatten());
        for report in &mut controls {
            if report.status == ControlStatus::Applied {
                report.status = ControlStatus::Planned;
            }
        }
        let approval_required = network_requested || isolation_incomplete;
        let host = host_identity();
        let unavailable = self.runner.unavailable().or_else(|| {
            if network_unavailable {
                let reason = if settings.allow_local_connections {
                    "This runner cannot grant local connections for the workspace."
                } else {
                    "This runner cannot grant network access for the workspace."
                };
                Some(reason.into())
            } else if cfg!(windows) && !capabilities.process_tree_isolation {
                Some("Windows execution requires confirmed Job Object process containment.".into())
            } else if !capabilities.separate_working_tree {
                Some("Execution requires a separate working tree.".into())
            } else if isolation_incomplete && !weak_approval_allowed() {
                Some("This platform requires full execution isolation.".into())
            } else if approval_required && host.is_none() {
                Some("The approval scope requires an identifiable host and user.".into())
            } else {
                None
            }
        });
        let policy = ExecutionPolicy {
            workspace: entry.workspace.id.clone(),
            host: format!(
                "{}-{}:{}",
                std::env::consts::OS,
                std::env::consts::ARCH,
                host.unwrap_or_default()
            ),
            backend: self.backend.name().into(),
            runner: self.runner.name().into(),
            revision: 1,
            mode,
            allow_network: settings.allow_network,
            allow_local_connections: settings.allow_local_connections,
            capabilities,
            controls,
            unavailable,
        };
        let approved = entry.approvals.contains(&policy);
        WorkspaceExecution {
            windows_test_runner: self.windows_test_capabilities(policy.allow_network),
            policy,
            approval_required,
            approved,
        }
    }
}

impl ExecutionPolicy {
    /// The local Mac copy runner is the only reviewed offline exception.
    pub fn supports_directory_job(&self) -> bool {
        cfg!(target_os = "macos")
            && self.runner == "macos-seatbelt" && self.backend == "copy" && self.revision == 1
            && self.mode == Mode::Writable && !self.allow_network && !self.allow_local_connections
            && self.capabilities.separate_working_tree && self.capabilities.network_isolation
            && self.unavailable.is_none()
    }

    pub(crate) fn record_process_tree_result(&mut self, end: JobEnd) {
        if self
            .controls
            .iter()
            .any(|report| report.control == PROCESS_TREE_TERMINATION)
        {
            return;
        }
        let containment = self.controls.iter_mut().find(|report| {
            report.control == PROCESS_TREE_CONTAINMENT && report.status == ControlStatus::Applied
        });
        let contained_at_launch = containment.is_some();
        if let Some(report) = containment {
            report.reason = if self.runner == WINDOWS_APPCONTAINER_RUNNER {
                "The supervisor verified the child's Job Object membership before resuming it."
            } else {
                "The command started inside the runner's process containment boundary."
            }
            .into();
        }
        let (status, reason) = if end == JobEnd::Unknown {
            (
                ControlStatus::Unverified,
                "Termination of the job's process tree was unverified when the result was recorded.",
            )
        } else if contained_at_launch {
            (
                ControlStatus::Applied,
                "The supervisor confirmed that the contained processes stopped.",
            )
        } else {
            (
                ControlStatus::Unverified,
                "The runner provides no confirmation for the entire process tree.",
            )
        };
        self.controls.push(ControlReport {
            control: PROCESS_TREE_TERMINATION.into(),
            status,
            reason: reason.into(),
        });
    }
}

impl WorkspaceExecution {
    pub(crate) fn allows(&self) -> bool {
        self.policy.unavailable.is_none() && (!self.approval_required || self.approved)
    }
}

fn weak_approval_allowed() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

fn control(name: &str, applied: bool, description: &str, limitation: &str) -> ControlReport {
    let (status, reason) = if applied {
        (ControlStatus::Applied, description)
    } else {
        (ControlStatus::Missing, limitation)
    };
    ControlReport {
        control: name.into(),
        status,
        reason: reason.into(),
    }
}

#[cfg(windows)]
pub(crate) fn host_identity() -> Option<String> {
    crate::windows::host_identity().ok()
}

#[cfg(unix)]
pub(crate) fn host_identity() -> Option<String> {
    let mut name = [0u8; 256];
    // The buffer is large enough for the platform hostname and is valid for this call.
    if unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len()) } != 0 {
        return None;
    }
    let end = name.iter().position(|byte| *byte == 0)?;
    // The effective UID is scoped to this local hostname.
    Some(format!(
        "{}:{}",
        std::str::from_utf8(&name[..end]).ok()?,
        unsafe { libc::geteuid() }
    ))
}
