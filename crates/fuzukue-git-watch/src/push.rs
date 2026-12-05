use crate::watch::{git_check, git_output, is_oid};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Integration {
    repo: PathBuf,
    destination: String,
    pub branch: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    integration: Option<Integration>,
}

pub(crate) fn integration(root: &Path) -> Result<Option<Integration>> {
    match std::fs::read_to_string(root.join("config.toml")) {
        Ok(text) => Ok(toml::from_str::<Settings>(&text)
            .context("Invalid Git watcher configuration")?
            .integration),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) struct Plan<'a> {
    integration: &'a Integration,
    before: Option<String>,
    commit: String,
}

impl Integration {
    fn reference(&self) -> String {
        format!("refs/heads/{}", self.branch)
    }

    async fn head(&self) -> Result<Option<String>> {
        let reference = self.reference();
        let bytes = git_output(
            &self.repo,
            "read integration branch",
            &[
                "ls-remote",
                "--refs",
                "--heads",
                "--",
                &self.destination,
                &reference,
            ],
            1024,
        )
        .await?;
        let output = std::str::from_utf8(&bytes)?.trim_end();
        if output.is_empty() {
            return Ok(None);
        }
        let (sha, name) = output
            .split_once('\t')
            .context("Unexpected integration ref")?;
        ensure!(
            name == reference && is_oid(sha),
            "Unexpected integration ref"
        );
        Ok(Some(sha.to_owned()))
    }

    pub async fn plan(&self, commit: &str) -> Result<Plan<'_>> {
        ensure!(
            self.repo.is_absolute(),
            "The integration clone path must be absolute"
        );
        ensure!(
            Path::new(&self.destination).is_absolute()
                || self.destination.contains("://")
                || self
                    .destination
                    .split_once(':')
                    .is_some_and(|(host, _)| host.contains('@')),
            "The integration destination must be a Git URL or an absolute path"
        );
        git_output(
            &self.repo,
            "validate integration branch",
            &["check-ref-format", &self.reference()],
            128,
        )
        .await?;
        ensure!(is_oid(commit), "A full commit SHA is required");
        let commit = commit.to_ascii_lowercase();
        let kind = git_output(
            &self.repo,
            "read requested SHA",
            &["cat-file", "-t", &commit],
            128,
        )
        .await?;
        ensure!(
            std::str::from_utf8(&kind)?.trim_end() == "commit",
            "The requested SHA must identify a commit"
        );
        let before = self.head().await?;
        if let Some(base) = before.as_deref() {
            ensure!(
                base != commit && git_check(
                    &self.repo, "check integration ancestry", &["merge-base", "--is-ancestor", base, &commit]
                ).await?,
                "The requested commit must advance the current branch. Fetch and integrate its current head first."
            );
        }
        Ok(Plan {
            integration: self,
            before,
            commit,
        })
    }
}

impl Plan<'_> {
    pub fn message(&self) -> String {
        let range = match &self.before {
            Some(base) => format!("{base}..{}", self.commit),
            None => format!("New branch at {}", self.commit),
        };
        format!("Push to {}\n{range}", self.integration.reference())
    }

    pub async fn push(&self) -> Result<String> {
        ensure!(
            self.integration.head().await? == self.before,
            "The integration branch moved after the request"
        );
        let reference = self.integration.reference();
        let lease = format!(
            "--force-with-lease={reference}:{}",
            self.before.as_deref().unwrap_or("")
        );
        let refspec = format!("{}:{reference}", self.commit);
        // The planned update is a fast-forward (or creates the branch). Pin
        // that base through the receive-pack exchange as well as the read above.
        let result = git_output(
            &self.integration.repo,
            "push the approved range (the branch may have moved)",
            &[
                "push",
                "--porcelain",
                "--no-follow-tags",
                "--recurse-submodules=no",
                &lease,
                "--",
                &self.integration.destination,
                &refspec,
            ],
            4096,
        )
        .await?;
        ensure!(
            !std::str::from_utf8(&result)?
                .lines()
                .any(|line| line.starts_with("=\t")),
            "The integration branch moved after the request"
        );
        Ok(format!("Pushed {} to {reference}.", self.commit))
    }
}
