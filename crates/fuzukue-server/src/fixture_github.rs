use fuzukue_server_protocol::{
    GitHubAccount, GitHubComment, GitHubInboxItem, GitHubIssue, GitHubIssueLink, Request, Response,
};

pub fn handle(request: &Request) -> Option<Response> {
    let account = || GitHubAccount {
        login: "fixture-maintainer".into(),
        id: 0,
    };
    let link = || GitHubIssueLink {
        repo: "example/fuzukue".into(),
        number: 72,
    };
    let comment = || {
        GitHubComment {
        id: 101,
        author: "fixture-reporter".into(),
        body: "I reproduced this after reconnecting. The draft is present as soon as I reopen the chat.".into(),
        created_at: "2026-12-12T09:15:00Z".into(),
    }
    };
    Some(match request {
        Request::GitHubStatus => Response::GitHubStatus { account: Some(account()), report_repo: link().repo },
        Request::ListGitHubIssues { .. } => Response::GitHubIssues { links: vec![link()], repositories: vec![link().repo,"example/other".into()], enabled: vec![link().repo] },
        Request::GetGitHubIssue { .. } => Response::GitHubIssue {
            issue: GitHubIssue {
                link: link(),
                title: "Restore the report draft after reconnecting".into(),
                body: "The report preview opens after reconnecting. The title is preserved, but the body shows the default template.".into(),
                author: "fixture-reporter".into(),
                closed: false,
                labels: vec!["bug".into(), "desktop".into()],
            },
            comments: vec![comment()],
            account: account(),
        },
        Request::ListGitHubInbox { .. } => Response::GitHubInbox {
            items: vec![
                GitHubInboxItem { issue: GitHubIssueLink{repo:link().repo,number:73}, issue_title: Some("Preserve the draft when switching chats".into()), comment:comment() },
                GitHubInboxItem { issue: link(), issue_title: None, comment: comment() }],
        },
        Request::CreateGitHubReport { .. } => Response::GitHubReportCreated { issue: link() },
        Request::ReplyToGitHubIssue { body, .. } => Response::GitHubReplyPosted { comment: GitHubComment {
            id: 102, author: account().login, body: body.clone(), created_at: "2026-12-12T09:20:00Z".into(),
        } },
        _ => return None,
    })
}
