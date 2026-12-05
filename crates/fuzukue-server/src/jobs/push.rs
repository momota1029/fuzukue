use super::{finish, Event, Server, Turn};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::Duration,
};
use tokio::{process::Command, time::timeout};

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Integration {
    repo: PathBuf,
    destination: String,
    pub(crate) branch: String,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Plan {
    integration: Integration,
    before: Option<String>,
    commit: String,
    prompt_id: String,
}

impl Integration {
    fn reference(&self) -> String {
        format!("refs/heads/{}", self.branch)
    }

    async fn git(&self, args: &[&str]) -> Result<Output> {
        let mut git = Command::new("git");
        git.current_dir(&self.repo)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        timeout(Duration::from_secs(120), git.output())
            .await
            .context("Git did not finish in 120 seconds")?
            .context("Could not run Git in the integration clone")
    }

    async fn head(&self) -> Result<Option<String>> {
        let reference = self.reference();
        let output = self
            .git(&[
                "ls-remote",
                "--refs",
                "--heads",
                "--",
                &self.destination,
                &reference,
            ])
            .await?;
        ensure!(
            output.status.success(),
            "Git could not read the integration branch"
        );
        let output = std::str::from_utf8(&output.stdout)?;
        if output.is_empty() {
            return Ok(None);
        }
        let (sha, name) = output
            .trim_end()
            .split_once('\t')
            .context("Unexpected Git response for the integration branch")?;
        ensure!(
            name == reference && is_sha(sha),
            "Unexpected Git ref for the integration branch"
        );
        Ok(Some(sha.to_owned()))
    }

    async fn plan(&self, commit: String, prompt_id: String) -> Result<Plan> {
        ensure!(
            self.repo.is_absolute(),
            "The integration clone path must be absolute"
        );
        ensure!(
            Path::new(&self.destination).is_absolute()
                || self.destination.contains("://")
                || self.destination.split_once(':').is_some_and(|(host, _)| host.contains('@')),
            "The integration destination must be a Git URL or an absolute path"
        );
        ensure!(
            self.git(&["check-ref-format", &self.reference()])
                .await?
                .status
                .success(),
            "Invalid integration branch"
        );
        ensure!(is_sha(&commit), "A full commit SHA is required");
        let kind = self.git(&["cat-file", "-t", &commit]).await?;
        ensure!(
            kind.status.success() && kind.stdout == b"commit\n",
            "The requested SHA is unavailable in the integration clone"
        );
        let before = self.head().await?;
        if let Some(base) = before.as_deref() {
            ensure!(self.git(&["merge-base", "--is-ancestor", base, &commit]).await?.status.success(),
                "The requested commit must advance the current branch. Fetch and integrate its current head first.");
        }
        Ok(Plan {
            integration: self.clone(),
            before,
            commit,
            prompt_id,
        })
    }
}

impl Plan {
    fn card(&self) -> Event {
        let range = match &self.before {
            Some(base) => format!("{base}..{}", self.commit),
            None => format!("New branch at {}", self.commit),
        };
        Event::Approval {
            prompt_id: self.prompt_id.clone(),
            text: format!("Push to {}\n{range}", self.integration.reference()),
        }
    }

    async fn push(&self) -> Result<()> {
        let reference = self.integration.reference();
        let lease = format!(
            "--force-with-lease={reference}:{}",
            self.before.as_deref().unwrap_or("")
        );
        let refspec = format!("{}:{reference}", self.commit);
        // Preparation checked ancestry. The explicit lease makes the shown
        // base a precondition, even if the remote moves before Git connects.
        let result = self
            .integration
            .git(&[
                "push",
                "--no-follow-tags",
                "--recurse-submodules=no",
                &lease,
                "--",
                &self.integration.destination,
                &refspec,
            ])
            .await?;
        ensure!(
            result.status.success(),
            "Git rejected the approved push. The branch may have moved since approval."
        );
        Ok(())
    }
}

fn is_sha(sha: &str) -> bool {
    matches!(sha.len(), 40 | 64) && sha.bytes().all(|c| c.is_ascii_hexdigit())
}

pub(super) async fn prepare(server: &Server, turn: &Turn, commit: String) -> Result<()> {
    let outcome = async {
        let integration = server
            .settings
            .integration
            .as_ref()
            .context("No integration branch is configured")?;
        integration
            .plan(
                commit.to_ascii_lowercase(),
                format!("push-{}-{}", turn.thread_id, turn.cursor),
            )
            .await
    }
    .await;
    if server.store.cancel_requested(turn)? {
        return finish(server, turn, "cancelled", Vec::new());
    }
    let plan = match outcome {
        Ok(plan) => plan,
        Err(error) => return reply(server, turn, "failed", format!("{error:#}")),
    };
    let event = plan.card();
    let pending = plan.prompt_id.clone();
    let work = super::Work {
        phase: super::Phase::Push(plan),
        ..Default::default()
    };
    server.checkpoint(
        turn,
        Some(&serde_json::to_value(work)?),
        Some(&pending),
        &[event],
    )
}

pub(super) async fn run(server: &Server, turn: &Turn, plan: &Plan) -> Result<()> {
    let Some(Event::ApprovalDecided { approved, .. }) =
        server.store.prompt_decision(turn, &plan.prompt_id)?
    else {
        return Ok(());
    };
    if !approved {
        return reply(
            server,
            turn,
            "completed",
            "The integration push was declined.".into(),
        );
    }
    if server.settings.integration.as_ref() != Some(&plan.integration) {
        return reply(
            server,
            turn,
            "failed",
            "The integration destination changed after the request.".into(),
        );
    }
    match plan.push().await {
        Ok(()) => reply(
            server,
            turn,
            "completed",
            format!(
                "Pushed {} to {}.",
                plan.commit,
                plan.integration.reference()
            ),
        ),
        Err(error) => reply(server, turn, "failed", format!("{error:#}")),
    }
}

fn reply(server: &Server, turn: &Turn, outcome: &str, text: String) -> Result<()> {
    finish(server, turn, outcome, vec![Event::ReplyDelta { text }])
}
