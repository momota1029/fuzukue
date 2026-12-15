use crate::git;
use crate::paths::relative;
use crate::store::{Operation, WorkspaceEntry};
use crate::*;
use std::ops::Bound::{Excluded, Unbounded};
use std::path::Path;

impl ToryoCore {
    /// Register a Git worktree for its authenticated owner.
    pub fn register_workspace(
        &self,
        actor: &ActorId,
        request: &RequestId,
        root: impl AsRef<Path>,
        settings: RunSettings,
    ) -> Result<Receipt<Workspace>, Error> {
        let root = root.as_ref();
        let operation = Operation::Register(root.into(), settings.clone());
        let mut runtime = self.inner.lock()?;
        if let Some(receipt) = runtime.state.replay(actor, request, &operation, now())? {
            return Ok(receipt.workspace());
        }
        if settings
            .allowed_ignored_inputs
            .iter()
            .chain(&settings.excluded_inputs)
            .any(|path| !relative(path) || path.as_os_str().is_empty())
        {
            return Err(Error::OutsideWorkspace);
        }

        let (root, identity) = git::identify(root)?;
        if [&root, &identity.common]
            .into_iter()
            .any(|path| git::overlaps(path, &self.inner.store.root))
        {
            return Err(Error::InvalidRoot);
        }
        for entry in runtime.state.workspaces.values().filter(|entry| !entry.per_request) {
            if git::overlaps(&entry.workspace.root, &root) {
                return Err(Error::RootOverlap);
            }
            if entry.identity.shares_repository(&identity) {
                return Err(Error::RepositoryAlreadyRegistered);
            }
        }

        let mut state = runtime.state.clone();
        let workspace = Workspace {
            id: WorkspaceId(state.allocate("workspace")),
            repo: RepoId(state.allocate("repo")),
            root,
            settings,
            state: WorkspaceState::Closed,
        };
        let slots = (0..workspace.settings.slots.get())
            .map(|_| Slot {
                reference: SlotRef {
                    id: SlotId(state.allocate("slot")),
                    generation: 0,
                },
                ws: workspace.id.clone(),
                state: SlotState::Idle,
            })
            .collect();
        state.workspaces.insert(
            workspace.id.clone(),
            WorkspaceEntry {
                workspace: workspace.clone(),
                owner: actor.clone(),
                identity,
                per_request: false,
                opened_with: None,
                approvals: Vec::new(),
                review_required: false,
                pending_interruptions: Vec::new(),
                slots,
            },
        );
        let receipt = state.accept(
            actor,
            request,
            operation,
            Accepted::Register(workspace),
            RequestState::Completed,
            expires(self.inner.retention.requests),
        );
        self.inner.commit(&mut runtime, state)?;
        Ok(receipt.workspace())
    }

    /// Select a directory for job input without requiring a project registration.
    /// The internal workspace owns the pinned input, slots, and durable job state.
    /// An owner-selected approval source only applies to an identical host and runner policy.
    pub fn open_directory(
        &self, actor: &ActorId, path: &Path, allow_network: bool, approval_workspace: Option<&WorkspaceId>,
    ) -> Result<Workspace, Error> {
        self.open_directory_for_mode(actor, path, allow_network, approval_workspace, None, false)
    }

    pub(crate) fn open_directory_for_mode(
        &self, actor: &ActorId, path: &Path, allow_network: bool,
        approval_workspace: Option<&WorkspaceId>, mode: Option<Mode>, for_job: bool,
    ) -> Result<Workspace, Error> {
        let (root, identity) = git::identify_directory(path)?;
        if [&root, &identity.common].into_iter().any(|path| path.starts_with(&self.inner.store.root)) {
            return Err(Error::InvalidRoot);
        }
        let mut runtime = self.inner.lock()?;
        if runtime.shutting_down { return Err(Error::Unavailable); }
        let matching = |entry: &&WorkspaceEntry| {
            &entry.owner == actor && entry.workspace.root == root && entry.identity == identity
        };
        // Prefer an existing grant for the requested mode. Never close a
        // running workspace to request a different grant.
        let candidates = || runtime.state.workspaces.values().filter(matching)
            .filter(|entry| entry.workspace.settings.allow_network == allow_network
                && (entry.per_request || entry.workspace.state == WorkspaceState::Open));
        if let Some(entry) = candidates().find(|entry| mode.is_none_or(|mode| {
            self.inner.workspace_execution(entry, mode).allows()
        })).or_else(|| candidates().find(|entry| {
            entry.workspace.state == WorkspaceState::Closed
                || for_job && entry.per_request && !entry.review_required && entry.approvals.is_empty()
                    && entry.workspace.state == WorkspaceState::Open
                    && mode.is_some_and(|mode| self.inner.workspace_execution(entry, mode).policy.supports_directory_job())
        })) {
            self.validate_directory(entry, mode)?;
            if entry.workspace.state == WorkspaceState::Open {
                return Ok(entry.workspace.clone());
            }
            let id = entry.workspace.id.clone();
            drop(runtime);
            return self.reopen_directory(actor, &id);
        }
        let mut settings = runtime.state.workspaces.values().find(matching)
            .map(|entry| entry.workspace.settings.clone()).unwrap_or_default();
        let review_required = runtime.state.workspaces.values().filter(matching)
            .any(|entry| entry.review_required || !entry.per_request);
        settings.allow_network = allow_network;
        if let Ok(relative) = self.inner.store.root.strip_prefix(&root) {
            settings.excluded_inputs.push(relative.into());
        }
        let mut state = runtime.state.clone();
        let workspace = Workspace {
            id: WorkspaceId(state.allocate("workspace")),
            repo: RepoId(state.allocate("repo")),
            root,
            settings,
            state: WorkspaceState::Closed,
        };
        let slots = (0..workspace.settings.slots.get()).map(|_| Slot {
            reference: SlotRef { id: SlotId(state.allocate("slot")), generation: 0 },
            ws: workspace.id.clone(),
            state: SlotState::Idle,
        }).collect();
        let mut entry = WorkspaceEntry {
            workspace: workspace.clone(), owner: actor.clone(), identity, per_request: true,
            opened_with: None,
            approvals: Vec::new(), review_required,
            pending_interruptions: Vec::new(), slots,
        };
        if let Some(id) = approval_workspace {
            let approved = runtime.state.workspace(actor, id)?;
            for mode in [Mode::ReadOnly, Mode::Writable] {
                let previous = self.inner.workspace_execution(approved, mode);
                let next = self.inner.workspace_execution(&entry, mode);
                let mut comparable = previous.policy;
                comparable.workspace = workspace.id.clone();
                // Seatbelt reviews describe a particular folder. An environment
                // template must not silently extend that trust to a new folder.
                if previous.approved && comparable == next.policy
                    && next.policy.runner != "macos-seatbelt"
                {
                    entry.approvals.push(next.policy);
                }
            }
        }
        let validation = match self.validate_directory(&entry, mode) {
            result @ (Ok(()) | Err(Error::WorkspaceApprovalRequired(_))) => result,
            Err(error) => return Err(error),
        };
        // Only the owner can review this exact pinned, still-closed workspace.
        // A retry of the original request finds the same ID.
        state.workspaces.insert(workspace.id.clone(), entry);
        self.inner.commit(&mut runtime, state)?;
        validation?;
        drop(runtime);
        self.reopen_directory(actor, &workspace.id)
    }

    pub(crate) fn reopen_directory(&self, actor: &ActorId, id: &WorkspaceId) -> Result<Workspace, Error> {
        self.open_job_directory(actor, id, None)
    }

    pub(crate) fn open_job_directory(
        &self, actor: &ActorId, id: &WorkspaceId, directory: Option<&DirectoryJobPolicy>,
    ) -> Result<Workspace, Error> {
        let request = RequestId(format!("open-directory:{:032x}", rand::random::<u128>()));
        self.transition(actor, &request, id, WorkspaceState::Open, directory)?;
        let workspace = self.get_workspace(actor, id)?;
        match workspace.state {
            WorkspaceState::Open => Ok(workspace),
            WorkspaceState::RecoveryRequired => Err(Error::RecoveryRequired),
            _ => Err(Error::Unavailable),
        }
    }

    /// Look up a workspace owned by the actor.
    pub fn get_workspace(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
    ) -> Result<Workspace, Error> {
        let runtime = self.inner.lock()?;
        Ok(runtime.state.workspace(actor, workspace)?.workspace.clone())
    }

    /// List the actor's workspaces in registration order.
    pub fn list_workspaces(
        &self,
        actor: &ActorId,
        page: PageArgs,
    ) -> Result<Page<Workspace>, Error> {
        let runtime = self.inner.lock()?;
        let after = match page.after {
            Some(PageToken(token)) => {
                let (owner, key): (ActorId, WorkspaceId) =
                    serde_json::from_str(&token).map_err(|_| Error::InvalidPage)?;
                if &owner != actor || runtime.state.workspace(actor, &key).is_err() {
                    return Err(Error::InvalidPage);
                }
                Excluded(key)
            }
            None => Unbounded,
        };
        let mut entries = runtime
            .state
            .workspaces
            .range((after, Unbounded))
            .filter(|(_, entry)| &entry.owner == actor);
        let items: Vec<_> = entries
            .by_ref()
            .take(page.limit.get() as usize)
            .map(|(_, entry)| entry.workspace.clone())
            .collect();
        let next = match (items.last(), entries.next()) {
            (Some(last), Some(_)) => Some(PageToken(serde_json::to_string(&(actor, &last.id))?)),
            _ => None,
        };
        Ok(Page { items, next })
    }

    /// Set the desired concurrency of a workspace owned by the actor.
    /// Excess leased slots are retired when their jobs release them.
    pub fn set_workspace_slots(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        slots: std::num::NonZeroU32,
    ) -> Result<(), Error> {
        self.resize_workspaces(actor, Some(workspace), false, slots)
    }

    pub(crate) fn resize_workspaces(
        &self,
        actor: &ActorId,
        workspace: Option<&WorkspaceId>,
        include_directories: bool,
        slots: std::num::NonZeroU32,
    ) -> Result<(), Error> {
        let mut runtime = self.inner.lock()?;
        if let Some(id) = workspace {
            runtime.state.workspace(actor, id)?;
        }
        let changed: Vec<_> = runtime.state.workspaces.values()
            .filter(|entry| &entry.owner == actor
                && (workspace == Some(&entry.workspace.id) || (include_directories && entry.per_request))
                && entry.workspace.settings.slots != slots)
            .map(|entry| entry.workspace.id.clone())
            .collect();
        if changed.is_empty() {
            return Ok(());
        }

        let mut state = runtime.state.clone();
        for id in changed {
            let missing = (slots.get() as usize).saturating_sub(state.workspaces[&id].slots.len());
            let added: Vec<_> = (0..missing).map(|_| Slot {
                reference: SlotRef { id: SlotId(state.allocate("slot")), generation: 0 },
                ws: id.clone(),
                state: SlotState::Idle,
            }).collect();
            let entry = state.workspaces.get_mut(&id).expect("workspace exists");
            entry.workspace.settings.slots = slots;
            entry.slots.extend(added);
            entry.retire_idle_slots();
        }
        self.inner.commit(&mut runtime, state)?;
        self.inner.schedule_dispatch();
        Ok(())
    }

    /// Look up the current slot generations for a workspace.
    pub fn list_slots(&self, actor: &ActorId, workspace: &WorkspaceId) -> Result<Vec<Slot>, Error> {
        let runtime = self.inner.lock()?;
        Ok(runtime.state.workspace(actor, workspace)?.slots.clone())
    }

    /// Set the general network opt-in of a closed workspace owned by the actor.
    /// Changing it clears prior execution approvals. Full access still requires
    /// the owner to review and approve each mode's execution policy.
    pub fn set_workspace_network_access(
        &self,
        actor: &ActorId,
        request: &RequestId,
        workspace: &WorkspaceId,
        network_access: NetworkAccess,
    ) -> Result<Receipt<Workspace>, Error> {
        let mut runtime = self.inner.lock()?;
        let entry = runtime.state.workspace(actor, workspace)?;
        let operation = Operation::SetWorkspaceNetworkAccess(workspace.clone(), network_access);
        if let Some(receipt) = runtime.state.replay(actor, request, &operation, now())? {
            return Ok(receipt.workspace());
        }
        if entry.workspace.state != WorkspaceState::Closed {
            return Err(Error::WorkspaceBusy);
        }
        git::verify(&entry.workspace.root, &entry.identity)?;
        let mut state = runtime.state.clone();
        let entry = state
            .workspaces
            .get_mut(workspace)
            .expect("workspace exists");
        let allow_network = network_access == NetworkAccess::Full;
        if entry.workspace.settings.allow_network != allow_network {
            entry.workspace.settings.allow_network = allow_network;
            entry.approvals.clear();
            entry.review_required = true;
        }
        let accepted = Accepted::SetWorkspaceNetworkAccess(entry.workspace.clone());
        let receipt = state.accept(
            actor,
            request,
            operation,
            accepted,
            RequestState::Completed,
            expires(self.inner.retention.requests),
        );
        self.inner.commit(&mut runtime, state)?;
        Ok(receipt.workspace())
    }

    /// Report the proposed controls for this workspace and execution mode.
    pub fn workspace_execution(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        mode: Mode,
    ) -> Result<WorkspaceExecution, Error> {
        let runtime = self.inner.lock()?;
        let entry = runtime.state.workspace(actor, workspace)?;
        Ok(self.inner.workspace_execution(entry, mode))
    }

    /// Record the owner's acceptance of the exact policy previously shown to them.
    pub fn approve_weak_isolation(
        &self,
        actor: &ActorId,
        request: &RequestId,
        workspace: &WorkspaceId,
        reviewed: &ExecutionPolicy,
    ) -> Result<Receipt<Workspace>, Error> {
        let mut runtime = self.inner.lock()?;
        let entry = runtime.state.workspace(actor, workspace)?;
        if &reviewed.workspace != workspace {
            return Err(Error::InvalidInput);
        }
        let operation = Operation::ApproveExecutionPolicy(reviewed.clone());
        if let Some(receipt) = runtime.state.replay(actor, request, &operation, now())? {
            return Ok(receipt.workspace());
        }
        let current = self.inner.workspace_execution(entry, reviewed.mode);
        if !current.approval_required
            || current.policy.unavailable.is_some()
            || &current.policy != reviewed
        {
            return Err(Error::SandboxUnavailable);
        }
        if entry.workspace.state != WorkspaceState::Closed {
            return Err(Error::WorkspaceBusy);
        }
        git::verify(&entry.workspace.root, &entry.identity)?;
        let mut state = runtime.state.clone();
        let entry = state
            .workspaces
            .get_mut(workspace)
            .expect("workspace exists");
        entry
            .approvals
            .retain(|approval| approval.mode != reviewed.mode);
        entry.approvals.push(reviewed.clone());
        let accepted = Accepted::ApproveWeakIsolation(entry.workspace.clone());
        let receipt = state.accept(
            actor,
            request,
            operation,
            accepted,
            RequestState::Completed,
            expires(self.inner.retention.requests),
        );
        self.inner.commit(&mut runtime, state)?;
        Ok(receipt.workspace())
    }

    /// Accept an open request, verify the worktree identity, and prepare its backend.
    /// The receipt captures acceptance. The request record carries the transition outcome.
    pub fn open_workspace(
        &self,
        actor: &ActorId,
        request: &RequestId,
        workspace: &WorkspaceId,
    ) -> Result<Receipt<Workspace>, Error> {
        self.transition(actor, request, workspace, WorkspaceState::Open, None)
    }

    /// Stop active jobs and close the workspace. Queued jobs are held for a later open.
    pub fn close_workspace(
        &self,
        actor: &ActorId,
        request: &RequestId,
        workspace: &WorkspaceId,
    ) -> Result<Receipt<Workspace>, Error> {
        self.transition(actor, request, workspace, WorkspaceState::Closed, None)
    }

    fn transition(
        &self,
        actor: &ActorId,
        request: &RequestId,
        id: &WorkspaceId,
        target: WorkspaceState,
        directory: Option<&DirectoryJobPolicy>,
    ) -> Result<Receipt<Workspace>, Error> {
        let opening = target == WorkspaceState::Open;
        let operation = if opening {
            Operation::Open(id.clone())
        } else {
            Operation::Close(id.clone())
        };
        let intermediate = if opening {
            WorkspaceState::Opening
        } else {
            WorkspaceState::Closing
        };

        let mut runtime = self.inner.lock()?;
        let entry = runtime.state.workspace(actor, id)?;
        if let Some(receipt) = runtime.state.replay(actor, request, &operation, now())? {
            return Ok(receipt.workspace());
        }

        let current = entry.workspace.state;
        let acknowledge = current == WorkspaceState::RecoveryRequired
            && opening
            && self.inner.backend.preserves_interruptions()
            && !entry.pending_interruptions.is_empty()
            && !runtime
                .active
                .keys()
                .any(|job| runtime.state.jobs[job].job.ws == *id);
        let start = match current {
            WorkspaceState::RecoveryRequired if acknowledge => true,
            WorkspaceState::RecoveryRequired => return Err(Error::RecoveryRequired),
            state if state == target || state == intermediate => false,
            WorkspaceState::Open | WorkspaceState::Closed => true,
            _ => return Err(Error::WorkspaceBusy),
        };
        let validate_open = |entry: &WorkspaceEntry| match directory {
            Some(scope) => self.inner.validate_directory_job(entry, Mode::Writable, scope),
            None => self.validate_directory(entry, None),
        };
        if start && opening {
            validate_open(entry)?;
        }

        let opening_entry = opening.then(|| entry.clone());
        let mut workspace = entry.workspace.clone();
        if start {
            workspace.state = intermediate;
        }
        let mut state = runtime.state.clone();
        if acknowledge {
            self.inner.acknowledge_interruption(&mut state, id)?;
        }
        let entry = state.workspaces.get_mut(id).expect("workspace exists");
        entry.workspace = workspace.clone();
        if start && opening {
            entry.opened_with = Some(self.inner.backend.name().to_owned());
        }
        let accepted = if opening {
            Accepted::Open(workspace.clone())
        } else {
            Accepted::Close(workspace.clone())
        };
        let request_state = if workspace.state == target {
            RequestState::Completed
        } else {
            RequestState::Pending
        };
        let receipt = state.accept(
            actor,
            request,
            operation,
            accepted,
            request_state,
            expires(self.inner.retention.requests),
        );
        self.inner.commit(&mut runtime, state)?;
        if !start {
            return Ok(receipt.workspace());
        }

        if !opening {
            for (job, stop) in &runtime.active {
                if runtime.state.jobs[job].job.ws == *id {
                    stop.request(StopReason::Close);
                }
            }
            for ((workspace, _), stop) in &runtime.integrating {
                if workspace == id {
                    stop.request(StopReason::Close);
                }
            }
            while runtime.active.keys().any(|job| runtime.state.jobs[job].job.ws == *id)
                || runtime.integrating.keys().any(|(workspace, _)| workspace == id)
            {
                runtime = self
                    .inner
                    .changed
                    .wait(runtime)
                    .map_err(|_| Error::Unavailable)?;
                if runtime.storage_fault {
                    return Err(Error::Unavailable);
                }
            }
            if runtime.state.workspaces[id].workspace.state == WorkspaceState::RecoveryRequired {
                return Ok(receipt.workspace());
            }
        }
        drop(runtime);

        let backend_result = if opening {
            self.inner.backend.open(&workspace)
        } else {
            self.inner.backend.close(&workspace)
        };
        let validation = if opening && backend_result.is_ok() {
            validate_open(opening_entry.as_ref().expect("opening workspace"))
        } else {
            Ok(())
        };
        let (final_state, request_state) = match (backend_result, validation) {
            (Ok(()), Ok(())) => (target, RequestState::Completed),
            (Ok(()), Err(error)) => match self.inner.backend.close(&workspace) {
                Ok(()) | Err(BackendError::Clean) => {
                    (WorkspaceState::Closed, RequestState::Failed(error))
                }
                Err(BackendError::RecoveryRequired) => (
                    WorkspaceState::RecoveryRequired,
                    RequestState::Failed(Error::RecoveryRequired),
                ),
            },
            (Err(BackendError::Clean), _) => (
                WorkspaceState::Closed,
                RequestState::Failed(if opening {
                    Error::SandboxUnavailable
                } else {
                    Error::Unavailable
                }),
            ),
            (Err(BackendError::RecoveryRequired), _) => (
                WorkspaceState::RecoveryRequired,
                RequestState::Failed(Error::RecoveryRequired),
            ),
        };

        let mut runtime = self.inner.lock()?;
        let mut state = runtime.state.clone();
        let entry = state.workspaces.get_mut(id).expect("workspace exists");
        entry.workspace.state = final_state;
        if final_state == WorkspaceState::Closed {
            entry.opened_with = None;
        }
        state.finish_transition(id, target, request_state);
        if !self.inner.commit_or_fault(&mut runtime, state) {
            return Err(Error::Unavailable);
        }
        if opening && final_state == WorkspaceState::Open {
            self.inner.dispatch(&mut runtime);
            drop(runtime);
            let _ = self.kick_integration(actor, id);
        }
        Ok(receipt.workspace())
    }

    fn validate_directory(&self, entry: &WorkspaceEntry, requested: Option<Mode>) -> Result<(), Error> {
        let workspace = &entry.workspace;
        let identity = &entry.identity;
        git::verify(&workspace.root, identity)?;
        #[cfg(target_os = "linux")]
        if [&workspace.root, &identity.common, &self.inner.store.root]
            .into_iter()
            .any(|path| crate::linux::overlaps_runtime(path))
        {
            return Err(Error::SandboxUnavailable);
        }
        let mut pending = false;
        for mode in [Mode::ReadOnly, Mode::Writable] {
            if requested.is_some_and(|wanted| wanted != mode) {
                continue;
            }
            let execution = self.inner.workspace_execution(entry, mode);
            if execution.allows() {
                return Ok(());
            }
            pending |= execution.policy.unavailable.is_none()
                && execution.approval_required && !execution.approved;
        }
        if pending {
            Err(Error::WorkspaceApprovalRequired(workspace.id.clone()))
        } else {
            Err(self.inner.sandbox_unavailable())
        }
    }

    /// Withdraw the owner's execution grants without deleting work or results.
    /// This operation is only exposed through the offline owner CLI.
    pub fn revoke_execution_approvals(&self, actor: &ActorId, id: &WorkspaceId) -> Result<(), Error> {
        let mut runtime = self.inner.lock()?;
        let entry = runtime.state.workspace(actor, id)?;
        if entry.workspace.state != WorkspaceState::Closed {
            return Err(Error::WorkspaceBusy);
        }
        let mut state = runtime.state.clone();
        state.workspaces.get_mut(id).expect("workspace exists").approvals.clear();
        // A manual review can have a second workspace while an automatic
        // job uses the first. Neither may bypass this revocation next time.
        for other in state.workspaces.values_mut() {
            if &other.owner == actor && other.workspace.root == entry.workspace.root
                && other.identity == entry.identity
            {
                other.review_required = true;
            }
        }
        self.inner.commit(&mut runtime, state)
    }

    /// Unregister a closed workspace while retaining its directory and saved results.
    pub fn delete_workspace(
        &self,
        actor: &ActorId,
        request: &RequestId,
        workspace: &WorkspaceId,
        confirmation: DeleteConfirmation,
    ) -> Result<Receipt<DeletedWorkspace>, Error> {
        let mut runtime = self.inner.lock()?;
        let operation = Operation::Delete(workspace.clone(), confirmation);
        if let Some(receipt) = runtime.state.replay(actor, request, &operation, now())? {
            return Ok(deletion_receipt(receipt));
        }
        let entry = runtime.state.workspace(actor, workspace)?;
        if !confirmation.confirm_unregister {
            return Err(Error::InvalidInput);
        }
        match entry.workspace.state {
            WorkspaceState::Closed => {}
            WorkspaceState::RecoveryRequired => return Err(Error::RetainedData),
            _ => return Err(Error::WorkspaceBusy),
        }
        git::verify(&entry.workspace.root, &entry.identity).map_err(|_| Error::RetainedData)?;
        if git::has_unmerged(&entry.workspace.root).map_err(|_| Error::RetainedData)?
            || runtime.state.jobs.values().any(|job| {
                job.job.ws == *workspace
                    && (!job.job.state.is_terminal()
                        || !jobs::retained(job, &self.inner.store.job(job)))
            })
        {
            return Err(Error::RetainedData);
        }

        let mut state = runtime.state.clone();
        state.workspaces.remove(workspace);
        state
            .versions
            .retain(|_, observed| observed.version.ws != *workspace);
        let deleted = DeletedWorkspace {
            id: workspace.clone(),
            deleted_at: now(),
        };
        let receipt = state.accept(
            actor,
            request,
            operation,
            Accepted::Delete(deleted),
            RequestState::Completed,
            expires(self.inner.retention.requests),
        );
        self.inner.commit(&mut runtime, state)?;
        Ok(deletion_receipt(receipt))
    }
}

fn deletion_receipt(receipt: Receipt<Accepted>) -> Receipt<DeletedWorkspace> {
    receipt.map(|value| match value {
        Accepted::Delete(deleted) => deleted,
        _ => unreachable!("deletion receipt"),
    })
}
