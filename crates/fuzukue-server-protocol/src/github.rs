use serde::{Deserialize, Serialize};

pub const GITHUB_COMMENT_REQUEST_PREFIX: &str = "external:github:";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubAccount {
    pub login: String,
    pub id: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GitHubIssueLink {
    pub repo: String,
    pub number: i64,
}

impl GitHubIssueLink {
    pub fn url(&self) -> String {
        format!("https://github.com/{}/issues/{}", self.repo, self.number)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubIssue {
    pub link: GitHubIssueLink,
    pub title: String,
    pub body: String,
    pub author: String,
    pub closed: bool,
    pub labels: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubComment {
    pub id: u64,
    pub author: String,
    pub body: String,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubInboxItem {
    pub issue: GitHubIssueLink,
    /// Present for an opening post. The post shares the comment author/body fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_title: Option<String>,
    pub comment: GitHubComment,
}
