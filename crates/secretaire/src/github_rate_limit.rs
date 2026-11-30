use std::collections::HashMap;
#[cfg(not(test))]
use std::sync::{LazyLock, Mutex};

use anyhow::Result;
#[cfg(not(test))]
use anyhow::bail;
#[cfg(not(test))]
use chrono::Utc;

const USER_RESERVE: i64 = 100;

#[derive(Default)]
struct Tracker {
    budgets: HashMap<String, Budget>,
    counts: HashMap<(String, String, u16), u64>,
}

#[derive(Clone, Copy)]
struct Budget {
    remaining: i64,
    reset_at: i64,
}

impl Tracker {
    fn observe(
        &mut self,
        repo: &str,
        api: &str,
        status: u16,
        resource: &str,
        remaining: Option<i64>,
        reset_at: Option<i64>,
    ) -> u64 {
        if let (Some(remaining), Some(reset_at)) = (remaining, reset_at) {
            if remaining >= 0 && reset_at > 0 {
                let budget = self.budgets.entry(resource.to_owned()).or_insert(Budget {
                    remaining,
                    reset_at,
                });
                if reset_at > budget.reset_at {
                    *budget = Budget {
                        remaining,
                        reset_at,
                    };
                } else if reset_at == budget.reset_at {
                    budget.remaining = budget.remaining.min(remaining);
                }
            }
        } else if let Some(budget) = self.budgets.get_mut(resource) {
            budget.remaining = budget.remaining.saturating_sub(1);
        }
        let key = (repo.to_owned(), api.to_owned(), status);
        let count = self.counts.entry(key).or_default();
        *count = count.saturating_add(1);
        *count
    }

    #[cfg(not(test))]
    fn pause_until(&mut self, resource: &str, reset_at: i64) {
        let budget = self.budgets.entry(resource.to_owned()).or_insert(Budget {
            remaining: 0,
            reset_at,
        });
        budget.remaining = 0;
        budget.reset_at = budget.reset_at.max(reset_at);
    }

    fn paused(&self, resource: &str, now: i64) -> Option<Budget> {
        self.budgets.get(resource).copied().filter(|budget| {
            budget.reset_at > now && budget.remaining <= USER_RESERVE
        })
    }
}

#[cfg(not(test))]
static TRACKER: LazyLock<Mutex<Tracker>> = LazyLock::new(|| Mutex::new(Tracker::default()));

#[cfg(not(test))]
pub(crate) fn ensure_available(repo: &str, api: &str) -> Result<()> {
    let resource = resource_for(api);
    let now = Utc::now().timestamp();
    if let Some(budget) = TRACKER.lock().unwrap().paused(resource, now) {
        bail!(
            "GitHub {resource} API paused for {repo} before the user reserve is exhausted; retry after {}.",
            budget.reset_at
        );
    }
    Ok(())
}

// Parallel fixtures feed synthetic headers; pure Tracker tests cover the shared budget.
#[cfg(test)]
pub(crate) fn ensure_available(_repo: &str, _api: &str) -> Result<()> {
    Ok(())
}

#[cfg(not(test))]
pub(crate) fn observe_response(
    repo: &str,
    api: &str,
    status: u16,
    resource: Option<&str>,
    remaining: Option<i64>,
    reset_at: Option<i64>,
) {
    let resource = resource
        .filter(|resource| !resource.is_empty())
        .unwrap_or_else(|| resource_for(api));
    let count = TRACKER.lock().unwrap().observe(
        repo,
        api,
        status,
        resource,
        remaining,
        reset_at,
    );
    tracing::info!(
        target: "github_rate_limit",
        repo,
        api,
        status,
        count,
        resource,
        remaining,
        reset_at,
        "GitHub API request budget"
    );
}

#[cfg(test)]
pub(crate) fn observe_response(
    _repo: &str,
    _api: &str,
    _status: u16,
    _resource: Option<&str>,
    _remaining: Option<i64>,
    _reset_at: Option<i64>,
) {
}

#[cfg(not(test))]
pub(crate) fn pause_until(api: &str, reset_at: i64) {
    TRACKER
        .lock()
        .unwrap()
        .pause_until(resource_for(api), reset_at);
}

#[cfg(test)]
pub(crate) fn pause_until(_api: &str, _reset_at: i64) {
}

pub(crate) fn observe_headers<I, N, V>(
    repo: &str,
    api: &str,
    status: u16,
    headers: I,
)
where
    I: IntoIterator<Item = (N, V)>,
    N: AsRef<str>,
    V: AsRef<str>,
{
    let (resource, remaining, reset_at) = parse_rate_headers(headers);
    observe_response(
        repo,
        api,
        status,
        resource.as_deref(),
        remaining,
        reset_at,
    );
}

fn parse_rate_headers<I, N, V>(headers: I) -> (Option<String>, Option<i64>, Option<i64>)
where
    I: IntoIterator<Item = (N, V)>,
    N: AsRef<str>,
    V: AsRef<str>,
{
    let mut resource = None;
    let mut remaining = None;
    let mut reset_at = None;
    for (name, value) in headers {
        let value = value.as_ref();
        match name.as_ref().to_ascii_lowercase().as_str() {
            "x-ratelimit-resource" => resource = Some(value.to_owned()),
            "x-ratelimit-remaining" => remaining = value.parse::<i64>().ok(),
            "x-ratelimit-reset" => reset_at = value.parse::<i64>().ok(),
            _ => {}
        }
    }
    (resource, remaining, reset_at)
}

fn resource_for(api: &str) -> &'static str {
    let api = api.to_ascii_lowercase();
    if api.contains("/search/") || api.starts_with("search ") || api.contains(" search ") {
        "search"
    } else if api.contains("graphql") {
        "graphql"
    } else {
        "core"
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_rate_headers, resource_for, Tracker, USER_RESERVE};

    #[test]
    fn low_budget_response_pauses_until_the_reset_response() {
        let mut tracker = Tracker::default();
        let reset = 2_000_000_100;
        let low = parse_rate_headers([
            ("X-RateLimit-Resource", "core"),
            ("X-RateLimit-Remaining", "100"),
            ("X-RateLimit-Reset", "2000000100"),
        ]);
        let count = tracker.observe(
            "org/repo",
            "GET /repos/{owner}/{repo}/issues",
            200,
            low.0.as_deref().unwrap(),
            low.1,
            low.2,
        );

        assert_eq!(count, 1);
        assert_eq!(
            tracker.paused("core", reset - 30).unwrap().remaining,
            USER_RESERVE
        );

        let refreshed = parse_rate_headers([
            ("X-RateLimit-Resource", "core"),
            ("X-RateLimit-Remaining", "4900"),
            ("X-RateLimit-Reset", "2000003700"),
        ]);
        tracker.observe(
            "org/repo",
            "GET /rate_limit",
            200,
            refreshed.0.as_deref().unwrap(),
            refreshed.1,
            refreshed.2,
        );
        assert!(tracker.paused("core", reset - 30).is_none());
    }

    #[test]
    fn a_cli_result_without_headers_spends_one_known_request() {
        let mut tracker = Tracker::default();
        let reset = 2_000_000_100;
        tracker.observe(
            "org/repo",
            "GET /rate_limit",
            200,
            "core",
            Some(USER_RESERVE + 1),
            Some(reset),
        );
        tracker.observe(
            "org/repo",
            "gh issue list",
            0,
            "core",
            None,
            None,
        );

        assert_eq!(
            tracker.paused("core", reset - 30).unwrap().remaining,
            USER_RESERVE
        );
    }

    #[test]
    fn stale_response_cannot_increase_the_current_budget() {
        let mut tracker = Tracker::default();
        tracker.observe(
            "org/repo",
            "GET /issues",
            200,
            "core",
            Some(40),
            Some(2_000_000_100),
        );
        tracker.observe(
            "org/repo",
            "GET /pulls",
            200,
            "core",
            Some(200),
            Some(2_000_000_100),
        );

        assert_eq!(tracker.paused("core", 2_000_000_000).unwrap().remaining, 40);
    }

    #[test]
    fn counters_are_per_repository_api_and_status() {
        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.observe("org/repo", "GET /issues", 200, "core", None, None),
            1
        );
        assert_eq!(
            tracker.observe("org/repo", "GET /issues", 200, "core", None, None),
            2
        );
        assert_eq!(
            tracker.observe("org/repo", "GET /issues", 304, "core", None, None),
            1
        );
        assert_eq!(
            tracker.observe("other/repo", "GET /issues", 200, "core", None, None),
            1
        );
    }

    #[test]
    fn endpoint_maps_to_github_rate_limit_resources() {
        assert_eq!(resource_for("GET /search/issues"), "search");
        assert_eq!(resource_for("POST /graphql"), "graphql");
        assert_eq!(resource_for("GET /repos/{owner}/{repo}/issues"), "core");
    }
}
