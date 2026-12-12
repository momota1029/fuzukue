use std::{process::Stdio, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use fuzukue_server_protocol::{
    GitHubAccount, GitHubComment, GitHubInboxItem, GitHubIssue, GitHubIssueLink, Request, Response,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt as _, process::Command};

use crate::{service::Server, store::ExternalEventAdmission};

const DEFAULT_REPO: &str = "momota1029/fuzukue";
pub(crate) const COMMENT_EVENT_KEY: &str = "github-comment:";

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    report_repo: Option<String>,
    #[serde(default)]
    issue_repos: Vec<String>,
}

impl Settings {
    pub(crate) fn validate(&self) -> Result<()> {
        for repo in self.report_repo.iter().chain(&self.issue_repos) {
            ensure!(
                valid_repo(repo),
                "Invalid GitHub repository in server settings: {repo}"
            );
        }
        Ok(())
    }

    fn report_repo(&self) -> &str {
        self.report_repo.as_deref().unwrap_or(DEFAULT_REPO)
    }

    fn allows(&self, repo: &str) -> bool {
        valid_repo(repo)
            && (repo.eq_ignore_ascii_case(self.report_repo())
                || self
                    .issue_repos
                    .iter()
                    .any(|allowed| repo.eq_ignore_ascii_case(allowed)))
    }
}

fn valid_repo(repo: &str) -> bool {
    let valid_part = |part: &str| {
        !part.is_empty()
            && part.len() <= 100
            && !matches!(part, "." | "..")
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    repo.split_once('/')
        .is_some_and(|(owner, name)| valid_part(owner) && valid_part(name))
}

fn issue_reference(default_repo: &str, reference: &str) -> Result<GitHubIssueLink> {
    let reference = reference.trim();
    let (repo, number) = if let Some(path) = reference.strip_prefix("https://github.com/") {
        let path = path
            .split(['?', '#'])
            .next()
            .unwrap_or(path)
            .trim_end_matches('/');
        path.split_once("/issues/")
            .context("Expected a GitHub issue URL")?
    } else {
        (
            default_repo,
            reference.strip_prefix('#').unwrap_or(reference),
        )
    };
    let number = number
        .parse::<i64>()
        .ok()
        .filter(|number| *number > 0)
        .context("Invalid issue number")?;
    ensure!(valid_repo(repo), "Invalid GitHub repository");
    Ok(GitHubIssueLink {
        repo: repo.to_ascii_lowercase(),
        number,
    })
}

struct GitHub {
    token: String,
    account: GitHubAccount,
}

#[derive(Deserialize)]
struct ApiComment {
    id: u64,
    user: Option<GitHubAccount>,
    body: String,
    created_at: String,
}

impl From<ApiComment> for GitHubComment {
    fn from(comment: ApiComment) -> Self {
        Self {
            id: comment.id,
            author: comment.user.map_or_else(String::new, |user| user.login),
            body: comment.body,
            created_at: comment.created_at,
        }
    }
}

impl GitHub {
    async fn connect() -> Result<Self> {
        let token = match ["GH_TOKEN", "GITHUB_TOKEN"]
            .into_iter()
            .find_map(|var| std::env::var(var).ok().filter(|value| !value.is_empty()))
        {
            Some(token) => token,
            None => {
                let output =
                    run_gh(&["auth", "token", "--hostname", "github.com"], None, None).await?;
                String::from_utf8(output)?.trim().to_owned()
            }
        };
        ensure!(!token.is_empty(), "GitHub CLI is signed out");
        let account: GitHubAccount =
            serde_json::from_value(api(&token, "user", None, false).await?)?;
        ensure!(
            account.id > 0 && !account.login.is_empty(),
            "Invalid GitHub account"
        );
        Ok(Self { token, account })
    }

    async fn issue(&self, link: &GitHubIssueLink) -> Result<GitHubIssue> {
        let endpoint = format!("repos/{}/issues/{}", link.repo, link.number);
        let value = api(&self.token, &endpoint, None, false).await?;
        ensure!(
            value.get("pull_request").is_none() && value["number"].as_i64() == Some(link.number),
            "Expected a GitHub issue"
        );
        Ok(GitHubIssue {
            link: link.clone(),
            title: value["title"]
                .as_str()
                .context("Missing issue title")?
                .into(),
            body: value["body"].as_str().unwrap_or_default().into(),
            author: value["user"]["login"].as_str().unwrap_or_default().into(),
            closed: value["state"] == "closed",
            labels: value["labels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|label| label["name"].as_str().map(str::to_owned))
                .collect(),
        })
    }

    async fn comments(
        &self,
        link: &GitHubIssueLink,
        since: Option<&str>,
    ) -> Result<Vec<GitHubComment>> {
        let mut path = format!(
            "repos/{}/issues/{}/comments?per_page=100",
            link.repo, link.number
        );
        if let Some(since) = since {
            path.push_str("&since=");
            path.push_str(since);
        }
        let pages: Vec<Vec<ApiComment>> =
            serde_json::from_value(api(&self.token, &path, None, true).await?)?;
        Ok(pages
            .into_iter()
            .flatten()
            .map(GitHubComment::from)
            .collect())
    }

    async fn create_report(&self, repo: &str, title: &str, body: &str) -> Result<GitHubIssueLink> {
        create_report(repo, title, body, |path, payload| async move {
            api(&self.token, &path, Some(payload), false).await
        })
        .await
    }
}

async fn create_report<F, Fut>(
    repo: &str,
    title: &str,
    body: &str,
    send: F,
) -> Result<GitHubIssueLink>
where
    F: FnOnce(String, Value) -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    ensure!(
        valid_repo(repo) && !title.trim().is_empty() && !body.trim().is_empty(),
        "Invalid issue draft"
    );
    let result = send(
        format!("repos/{repo}/issues"),
        json!({"title": title, "body": body}),
    )
    .await?;
    let number = result["number"]
        .as_i64()
        .filter(|number| *number > 0)
        .context("Invalid GitHub issue number")?;
    Ok(GitHubIssueLink {
        repo: repo.to_ascii_lowercase(),
        number,
    })
}

async fn api(token: &str, path: &str, payload: Option<Value>, paginate: bool) -> Result<Value> {
    let mut args = vec!["api", "--hostname", "github.com"];
    if payload.is_some() {
        args.extend(["--method", "POST", "--input", "-"]);
    }
    if paginate {
        args.extend(["--paginate", "--slurp"]);
    }
    args.push(path);
    let input = payload
        .map(|value| serde_json::to_vec(&value))
        .transpose()?;
    Ok(serde_json::from_slice(
        &run_gh(&args, Some(token), input).await?,
    )?)
}

async fn run_gh(args: &[&str], token: Option<&str>, input: Option<Vec<u8>>) -> Result<Vec<u8>> {
    tokio::time::timeout(Duration::from_secs(15), async {
        let mut command = Command::new("gh");
        command
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .env_remove("GH_DEBUG")
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(token) = token {
            command.env("GH_TOKEN", token);
        }
        let mut child = command.spawn().context("Start GitHub CLI")?;
        if let Some(input) = input {
            child
                .stdin
                .take()
                .context("Open GitHub CLI stdin")?
                .write_all(&input)
                .await?;
        }
        let output = child.wait_with_output().await?;
        ensure!(output.status.success(), "GitHub CLI request failed");
        Ok(output.stdout)
    })
    .await
    .context("GitHub CLI timed out")?
}

fn error(code: &str) -> Response {
    Response::Error {
        code: code.into(),
        message: String::new(),
    }
}

pub(crate) async fn request(server: &Server, request: Request) -> Result<Response> {
    let settings = &server.settings.github;
    let store = &server.store;
    let response = match request {
        Request::GitHubStatus => Response::GitHubStatus {
            account: GitHub::connect().await.ok().map(|gh| gh.account),
            report_repo: settings.report_repo().into(),
        },
        Request::CreateGitHubReport {
            account_id,
            repo,
            title,
            body,
        } => {
            if !repo.eq_ignore_ascii_case(settings.report_repo()) {
                return Ok(error("github_repo_denied"));
            }
            if title.trim().is_empty() || body.trim().is_empty() {
                return Ok(error("github_empty"));
            }
            let Some(gh) = connected(account_id).await else {
                return Ok(error("github_account_changed"));
            };
            let issue = gh
                .create_report(settings.report_repo(), &title, &body)
                .await?;
            Response::GitHubReportCreated { issue }
        }
        Request::ListGitHubIssues { thread_id } => Response::GitHubIssues {
            links: store.github_links(&thread_id)?,
        },
        Request::LinkGitHubIssue {
            thread_id,
            reference,
        } => {
            let Ok(link) = issue_reference(settings.report_repo(), &reference) else {
                return Ok(error("github_reference"));
            };
            if !settings.allows(&link.repo) {
                return Ok(error("github_repo_denied"));
            }
            let Ok(gh) = GitHub::connect().await else {
                return Ok(error("github_disconnected"));
            };
            gh.issue(&link).await?;
            if !store.link_github_issue(&thread_id, &link)? {
                return Ok(error("not_found"));
            }
            Response::GitHubIssues {
                links: store.github_links(&thread_id)?,
            }
        }
        Request::UnlinkGitHubIssue { thread_id, link } => {
            store.unlink_github_issue(&thread_id, &link)?;
            Response::GitHubIssues {
                links: store.github_links(&thread_id)?,
            }
        }
        Request::GetGitHubIssue { thread_id, link } => {
            if !settings.allows(&link.repo) || !store.github_links(&thread_id)?.contains(&link) {
                return Ok(error("github_repo_denied"));
            }
            let Ok(gh) = GitHub::connect().await else {
                return Ok(error("github_disconnected"));
            };
            let issue = gh.issue(&link).await?;
            let comments = gh.comments(&link, None).await?;
            receive(server, &link, &comments)?;
            Response::GitHubIssue {
                issue,
                comments,
                account: gh.account,
            }
        }
        Request::ReplyToGitHubIssue {
            thread_id,
            link,
            account_id,
            body,
        } => {
            if !settings.allows(&link.repo) || !store.github_links(&thread_id)?.contains(&link) {
                return Ok(error("github_repo_denied"));
            }
            if body.trim().is_empty() {
                return Ok(error("github_empty"));
            }
            let Some(gh) = connected(account_id).await else {
                return Ok(error("github_account_changed"));
            };
            let path = format!("repos/{}/issues/{}/comments", link.repo, link.number);
            let comment: ApiComment = serde_json::from_value(
                api(&gh.token, &path, Some(json!({"body": body})), false).await?,
            )?;
            store.record_github_reply(comment.id)?;
            Response::GitHubReplyPosted {
                comment: comment.into(),
            }
        }
        Request::ListGitHubInbox { thread_id } => Response::GitHubInbox {
            items: store.github_inbox(&thread_id)?,
        },
        Request::ForwardGitHubComment {
            thread_id,
            comment_id,
        } => match store.forward_github_comment(&thread_id, comment_id)? {
            ExternalEventAdmission::Accepted => {
                server.notify_jobs();
                Response::ExternalEventAccepted { thread_id }
            }
            ExternalEventAdmission::Missing => error("not_found"),
            ExternalEventAdmission::Conflict => error("github_error"),
        },
        _ => bail!("Expected a GitHub request"),
    };
    Ok(response)
}

async fn connected(account_id: u64) -> Option<GitHub> {
    GitHub::connect()
        .await
        .ok()
        .filter(|gh| gh.account.id == account_id)
}

fn receive(server: &Server, link: &GitHubIssueLink, comments: &[GitHubComment]) -> Result<()> {
    let items = comments
        .iter()
        .map(|comment| GitHubInboxItem {
            issue: link.clone(),
            comment: comment.clone(),
        })
        .collect::<Vec<_>>();
    server.store.receive_github_comments(link, &items)
}

pub(crate) async fn poll(server: &Server) -> Result<()> {
    let links = server.store.github_poll_links()?;
    if links.is_empty() {
        return Ok(());
    }
    let Ok(gh) = GitHub::connect().await else {
        return Ok(());
    };
    for (link, since) in links
        .into_iter()
        .filter(|(link, _)| server.settings.github.allows(&link.repo))
    {
        if let Ok(comments) = gh.comments(&link, Some(&since)).await {
            receive(server, &link, &comments)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn report_sends_exactly_the_reviewed_title_and_body() -> Result<()> {
        let title = "Bug: an edited title — 日本語";
        let body = "## Steps\n\n1. Open \"Report\"\n\n- Revision: abc123\n";
        let issue = create_report(
            "owner/project",
            title,
            body,
            |endpoint, payload| async move {
                assert_eq!(endpoint, "repos/owner/project/issues");
                assert_eq!(payload, json!({"title": title, "body": body}));
                Ok(json!({"number": 72, "html_url": "https://untrusted.example/"}))
            },
        )
        .await?;
        assert_eq!(issue.url(), "https://github.com/owner/project/issues/72");
        assert!(
            create_report("owner/project", " ", body, |_, _| async {
                panic!("an empty title must not reach the API")
            })
            .await
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn references_only_accept_github_issue_paths_or_numbers() -> Result<()> {
        let repo = "owner/project";
        assert_eq!(
            issue_reference(repo, "#72")?,
            issue_reference(
                repo,
                "https://github.com/OWNER/Project/issues/72#issuecomment-9"
            )?
        );
        for invalid in [
            "0",
            "https://github.com.evil/owner/project/issues/72",
            "https://github.com/../project/issues/72",
            "https://github.com/owner/project/pull/72",
        ] {
            assert!(
                issue_reference(repo, invalid).is_err(),
                "accepted {invalid}"
            );
        }
        Ok(())
    }
}
