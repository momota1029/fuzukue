//! Non-force push accepted only from the authenticated server owner command.
use crate::git_result::checked;
use crate::queue::tip;
use crate::*;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PushCommand {
    pub request_id: RequestId,
    pub workspace: WorkspaceId,
    pub remote: String,
    pub branch: String,
    pub commit: CommitId,
    pub force: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_local_tip: bool,
}

impl PushCommand {
    pub fn valid(&self) -> bool {
        !self.request_id.0.is_empty()
            && self.request_id.0.len() <= 256
            && !self.force
            && self
                .remote
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && self
                .remote
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
            && matches!(self.commit.0.len(), 40 | 64)
            && self.commit.0.bytes().all(|byte| byte.is_ascii_hexdigit())
            && !self.branch.is_empty()
            && self.branch.len() <= 255
            && self
                .branch
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_./".contains(&byte))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PushOutcome {
    pub request_id: RequestId,
    pub status: String,
    pub remote_ref: String,
    pub commit: CommitId,
    pub before: Option<CommitId>,
    pub after: Option<CommitId>,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct PushRecord {
    command: PushCommand,
    outcome: Option<PushOutcome>,
}

impl ToryoCore {
    pub(crate) fn approved_push(
        &self,
        actor: &ActorId,
        command: PushCommand,
    ) -> Result<PushOutcome, Error> {
        if !command.valid() {
            return Err(Error::InvalidInput);
        }
        let key = (actor.clone(), command.request_id.clone());
        let ws = {
            let mut rt = self.inner.lock()?;
            let ws = rt.state.workspace(actor, &command.workspace)?.clone();
            if let Some(record) = rt
                .state
                .pushes
                .get(actor)
                .and_then(|records| records.get(&command.request_id))
            {
                if record.command != command {
                    return Err(Error::RequestConflict);
                }
                if rt.active_pushes.contains(&key) {
                    return Err(Error::Pending);
                }
                return Ok(record.outcome.clone().unwrap_or_else(|| {
                    outcome(
                        &command,
                        "failed",
                        Some("Push was interrupted. Its result is unavailable."),
                    )
                }));
            }
            if rt.shutting_down {
                return Err(Error::Unavailable);
            }
            // open_directory also accepts plain folders. Never let Git discover
            // a parent checkout that was not selected for this push.
            if ws.identity.plain_directory {
                return Err(Error::InvalidRoot);
            }
            // Claim before crossing the external boundary. An interrupted push cannot
            // be replayed, because Git may have accepted it before we lost the reply.
            let mut state = rt.state.clone();
            state.pushes.entry(actor.clone()).or_default().insert(
                command.request_id.clone(),
                PushRecord {
                    command: command.clone(),
                    outcome: None,
                },
            );
            self.inner.commit(&mut rt, state)?;
            rt.active_pushes.insert(key.clone());
            ws
        };
        let root = &ws.workspace.root;
        let result = git::verify(root, &ws.identity)
            .and_then(|_| execute(root, &command))
            .unwrap_or_else(|_| {
                outcome(&command, "failed", Some("Could not complete the Git push."))
            });
        let mut rt = self.inner.lock()?;
        rt.active_pushes.remove(&key);
        let mut state = rt.state.clone();
        state
            .pushes
            .get_mut(actor)
            .and_then(|records| records.get_mut(&command.request_id))
            .ok_or(Error::Unavailable)?
            .outcome = Some(result.clone());
        self.inner.commit(&mut rt, state)?;
        Ok(result)
    }
}

fn outcome(command: &PushCommand, status: &str, reason: Option<&str>) -> PushOutcome {
    PushOutcome {
        request_id: command.request_id.clone(),
        status: status.into(),
        remote_ref: format!("refs/heads/{}", command.branch),
        commit: command.commit.clone(),
        before: None,
        after: None,
        reason: reason.map(str::to_owned),
    }
}

fn execute(root: &Path, command: &PushCommand) -> Result<PushOutcome, Error> {
    let mut result = outcome(command, "rejected", None);
    let reference = &result.remote_ref;
    if command.require_local_tip && !is_local_tip(&command.commit, tip(root, reference).ok().as_ref()) {
        result.reason = Some("Requested commit must equal the current local branch tip.".into());
        return Ok(result);
    }
    if checked(git::command(root).args(["check-ref-format", reference])).is_err()
        || tip(root, reference)
            .and_then(|head| {
                checked(git::command(root).args([
                    "merge-base",
                    "--is-ancestor",
                    &command.commit.0,
                    &head.0,
                ]))
            })
            .is_err()
    {
        result.reason = Some("Requested commit is not on the local branch.".into());
        return Ok(result);
    }
    let urls = checked(git::command(root).args([
        "remote",
        "get-url",
        "--push",
        "--all",
        &command.remote,
    ]))?;
    let urls = std::str::from_utf8(&urls.stdout).map_err(|_| Error::InvalidInput)?;
    let mut urls = urls.lines();
    let url = urls
        .next()
        .filter(|url| !url.is_empty())
        .ok_or(Error::InvalidInput)?;
    if urls.next().is_some() {
        result.reason = Some("Approved pushes require a single push destination.".into());
        return Ok(result);
    }
    result.before = remote_tip(root, url, reference)?;
    let refspec = format!("{}:{reference}", command.commit.0);
    let output = git::command(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "push.followTags=false",
            "-c",
            "push.gpgSign=false",
            "-c",
            "push.useForceIfIncludes=false",
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--",
            url,
            &refspec,
        ])
        .output()?;
    result.after = remote_tip(root, url, reference).ok().flatten();
    if output.status.success() {
        result.status = "pushed".into();
    } else if String::from_utf8_lossy(&output.stdout).contains("[rejected]") {
        result.reason =
            Some("The remote rejected the update, which requires a fast-forward.".into());
    } else {
        result.status = "failed".into();
        result.reason = Some("Git did not confirm the push.".into());
    }
    Ok(result)
}

fn is_local_tip(commit: &CommitId, tip: Option<&CommitId>) -> bool {
    tip.is_some_and(|tip| tip.0.eq_ignore_ascii_case(&commit.0))
}

fn remote_tip(root: &Path, url: &str, reference: &str) -> Result<Option<CommitId>, Error> {
    let output = checked(git::command(root).env("GIT_TERMINAL_PROMPT", "0").args([
        "ls-remote",
        "--refs",
        "--",
        url,
        reference,
    ]))?;
    let lines = std::str::from_utf8(&output.stdout).map_err(|_| Error::InvalidInput)?;
    Ok(lines
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .find_map(|(commit, name)| (name == reference).then(|| CommitId(commit.into()))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_tip_guard_requires_an_exact_existing_tip() {
        let commit = CommitId("a".repeat(40));
        assert!(is_local_tip(&commit, Some(&CommitId("A".repeat(40)))));
        assert!(!is_local_tip(&commit, Some(&CommitId("b".repeat(40)))));
        assert!(!is_local_tip(&commit, None));
    }

    fn init_repo(root: &Path) {
        std::fs::create_dir(root).unwrap();
        checked(git::command(root).args(["init", "--template=", "-b", "main"])).unwrap();
        commit(root, "Initial");
    }

    fn commit(root: &Path, message: &str) {
        checked(git::command(root).args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "--no-gpg-sign",
            "--allow-empty",
            "-m",
            message,
        ]))
        .unwrap();
    }

    #[test]
    fn approved_push_requires_the_selected_directory_to_be_the_git_root() {
        struct FixtureRunner;
        impl Runner for FixtureRunner {
            fn name(&self) -> &'static str {
                "push-test"
            }
            fn isolation(&self) -> IsolationCapabilities {
                IsolationCapabilities {
                    filesystem_isolation: true,
                    read_only_enforcement: true,
                    credential_isolation: true,
                    network_isolation: true,
                    process_tree_isolation: true,
                    ..Default::default()
                }
            }
            fn run(&self, _: RunContext<'_>) -> RunOutcome {
                panic!("Push does not run a worker")
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("checkout");
        let remote = temp.path().join("remote.git");
        init_repo(&root);
        let before = tip(&root, "refs/heads/main").unwrap();
        checked(
            git::command(temp.path())
                .args(["clone", "--bare", "--local", "--template="])
                .arg(&root)
                .arg(&remote),
        )
        .unwrap();
        checked(
            git::command(&root)
                .args(["remote", "add", "origin"])
                .arg(&remote),
        )
        .unwrap();
        commit(&root, "Local change");
        let core = ToryoCore::with_components(
            temp.path().join("management"),
            Arc::new(CopyBackend),
            Arc::new(FixtureRunner),
            Retention::default(),
        )
        .unwrap();
        let actor = ActorId::from("developer");
        let mut command = PushCommand {
            request_id: "approved".into(),
            workspace: WorkspaceId(String::new()),
            remote: "origin".into(),
            branch: "main".into(),
            commit: tip(&root, "refs/heads/main").unwrap(),
            force: false,
            require_local_tip: false,
        };
        assert_eq!(
            core.approved_push(&actor, command.clone()),
            Err(Error::NotFound)
        );
        let subdir = root.join("subdir");
        std::fs::create_dir(&subdir).unwrap();
        command.workspace = core
            .open_directory(&actor, &subdir, false, None)
            .unwrap()
            .id;
        assert_eq!(
            core.approved_push(&actor, command.clone()),
            Err(Error::InvalidRoot)
        );
        command.workspace = core.open_directory(&actor, &root, false, None).unwrap().id;
        let receipt = core.approved_push(&actor, command.clone()).unwrap();
        assert_eq!(receipt.status, "pushed");
        assert_eq!(receipt.before, Some(before));
        assert_eq!(receipt.after.as_ref(), Some(&command.commit));
        assert_eq!(tip(&remote, "refs/heads/main").unwrap(), command.commit);
        assert_eq!(core.approved_push(&actor, command).unwrap(), receipt);
    }

    #[test]
    fn approved_push_rejects_an_unreachable_commit_and_replays_after_restart() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        init_repo(&root);
        let management = temp.path().join("management");
        let core = ToryoCore::open(&management).unwrap();
        let actor = ActorId::from("owner");
        let ws = core
            .register_workspace(&actor, &"register".into(), &root, RunSettings::default())
            .unwrap()
            .accepted;
        let command = PushCommand {
            request_id: "approved".into(),
            workspace: ws.id,
            remote: "origin".into(),
            branch: "main".into(),
            commit: CommitId("abc1".repeat(10)),
            force: false,
            require_local_tip: false,
        };
        let outcome = core.approved_push(&actor, command.clone()).unwrap();
        assert_eq!(outcome.status, "rejected");
        assert!(outcome.reason.as_deref().unwrap().contains("local branch"));
        core.shutdown().unwrap();
        drop(core);
        let core = ToryoCore::open(&management).unwrap();
        assert_eq!(
            core.approved_push(&actor, command.clone()).unwrap(),
            outcome
        );
        assert_eq!(
            core.approved_push(
                &actor,
                PushCommand {
                    branch: "other".into(),
                    ..command.clone()
                }
            ),
            Err(Error::RequestConflict)
        );
        assert_eq!(
            core.approved_push(
                &actor,
                PushCommand {
                    force: true,
                    ..command
                }
            ),
            Err(Error::InvalidInput)
        );
    }
}
