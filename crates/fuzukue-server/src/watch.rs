//! Watch numbered files and a heartbeat on a remote Git branch.

use crate::{service::Server, store::Store};
use anyhow::{Context, Result, ensure};
use chrono::DateTime;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::AsyncReadExt,
    process::Command,
    time::{MissedTickBehavior, interval, timeout},
};

const TREE_LIMIT: usize = 16 * 1024 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub name: String,
    pub thread: String,
    repo: PathBuf,
    #[serde(default = "origin")]
    remote: String,
    branch: String,
    #[serde(default = "poll_interval")]
    interval_seconds: u32,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    files: Vec<FilePattern>,
    heartbeat: Option<HeartbeatConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePattern {
    glob: Option<String>,
    regex: Option<String>,
    last_seen: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HeartbeatConfig {
    file: String,
    #[serde(default = "heartbeat_threshold")]
    stale_minutes: u32,
}

fn origin() -> String {
    "origin".into()
}

fn poll_interval() -> u32 {
    60
}

fn heartbeat_threshold() -> u32 {
    25
}

impl FilePattern {
    fn matcher(&self) -> Result<Regex> {
        let expression = match (&self.glob, &self.regex) {
            (Some(glob), None) if glob.matches('*').count() == 1 => {
                let (before, after) = glob.split_once('*').expect("one wildcard");
                format!("{}([0-9]+){}", regex::escape(before), regex::escape(after))
            }
            (None, Some(regex)) => regex.clone(),
            _ => anyhow::bail!("Set one glob with one '*' or a regex with one capture"),
        };
        let matcher = Regex::new(&format!(r"\A(?:{expression})\z"))
            .map_err(|_| anyhow::anyhow!("Invalid watch file pattern"))?;
        ensure!(
            matcher.captures_len() == 2,
            "Watch patterns need one number capture"
        );
        Ok(matcher)
    }
}

impl Config {
    pub(crate) fn validate_all(watches: &[Self]) -> Result<()> {
        let mut names = HashSet::new();
        for watch in watches {
            ensure!(
                !watch.name.is_empty()
                    && watch.name.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte)
                    })
                    && names.insert(&watch.name),
                "Watches need distinct names using a-z, 0-9, '-' or '_'"
            );
            ensure!(
                watch.repo.is_absolute()
                    && !watch.thread.trim().is_empty()
                    && !watch.remote.trim().is_empty()
                    && !watch.branch.trim().is_empty()
                    && !watch.branch.starts_with('-')
                    && watch.interval_seconds >= 15
                    && (!watch.files.is_empty() || watch.heartbeat.is_some()),
                "Watch {} needs an absolute repository path, a thread, a remote and branch, \
                 an interval of at least 15 seconds, and a source",
                watch.name
            );
            for pattern in &watch.files {
                pattern
                    .matcher()
                    .with_context(|| format!("Watch {}", watch.name))?;
            }
            if let Some(heartbeat) = &watch.heartbeat {
                ensure!(
                    !heartbeat.file.is_empty() && heartbeat.stale_minutes > 0,
                    "Watch {} needs a heartbeat path and a positive threshold",
                    watch.name
                );
            }
        }
        Ok(())
    }

    // A name identifies one source and destination even when paused or restarted.
    // The interval, threshold, and original seed do not change that identity.
    pub(crate) fn identity(&self) -> Result<String> {
        Ok(serde_json::to_string(&(
            &self.thread,
            &self.repo,
            &self.remote,
            &self.branch,
            self.files
                .iter()
                .map(|file| (&file.glob, &file.regex))
                .collect::<Vec<_>>(),
            self.heartbeat.as_ref().map(|heartbeat| &heartbeat.file),
        ))?)
    }

    pub(crate) fn initial_state(&self) -> State {
        State {
            tip: None,
            files: self
                .files
                .iter()
                .map(|file| Cursor {
                    last_seen: file.last_seen,
                    at_last_seen: None,
                })
                .collect(),
            heartbeat: None,
        }
    }

    fn reference(&self) -> String {
        format!("refs/fuzukue/server-watch/{}/head", self.name)
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct State {
    tip: Option<String>,
    files: Vec<Cursor>,
    heartbeat: Option<Heartbeat>,
}

#[derive(Deserialize, Serialize)]
struct Cursor {
    last_seen: Option<u64>,
    // A seed suppresses all paths for its number. Observed files track paths
    // so that a second question for the same cycle can still wake the thread.
    at_last_seen: Option<BTreeSet<String>>,
}

impl Cursor {
    fn see(&mut self, number: u64, path: &str) -> bool {
        match self.last_seen {
            Some(last) if number < last => false,
            Some(last) if number == last => self
                .at_last_seen
                .as_mut()
                .is_some_and(|paths| paths.insert(path.into())),
            _ => {
                self.last_seen = Some(number);
                self.at_last_seen = Some(BTreeSet::from([path.into()]));
                true
            }
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Heartbeat {
    updated: Option<i64>,
    completed: bool,
    stale: bool,
}

impl Heartbeat {
    // Keep the v1 heartbeat format, including its alternate timestamp field.
    fn parse(text: &str) -> Result<Self> {
        let fields: BTreeMap<_, _> = text
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                let (key, value) = line.strip_prefix("- ").unwrap_or(line).split_once(':')?;
                Some((key.trim().to_ascii_lowercase(), value.trim()))
            })
            .collect();
        let completed = fields
            .get("status")
            .is_some_and(|status| status.eq_ignore_ascii_case("completed"));
        let updated = ["updated", "heartbeat_utc"]
            .iter()
            .filter_map(|key| fields.get(*key))
            .find_map(|value| DateTime::parse_from_rfc3339(value).ok())
            .map(|time| time.timestamp());
        ensure!(
            completed || updated.is_some(),
            "Expected an RFC 3339 heartbeat timestamp"
        );
        Ok(Self {
            updated,
            completed,
            stale: false,
        })
    }
}

pub(crate) async fn run(server: &Server, watch: &Config) -> Result<()> {
    let patterns = watch
        .files
        .iter()
        .map(FilePattern::matcher)
        .collect::<Result<Vec<_>>>()?;
    let mut clock = interval(Duration::from_secs(watch.interval_seconds.into()));
    clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        clock.tick().await;
        let result = async {
            let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;
            if check(&server.store, watch, &patterns, now).await? {
                server.notify_jobs();
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(error) = result {
            eprintln!("fuzukue-server watch {}: {error:#}", watch.name);
        }
    }
}

async fn check(store: &Store, watch: &Config, patterns: &[Regex], now: i64) -> Result<bool> {
    let saved = store.watch_state(&watch.name)?;
    let mut state: State = serde_json::from_str(&saved)?;
    let mut items = Vec::new();
    let tip = fetch(watch).await?;
    let was_stale = state
        .heartbeat
        .as_ref()
        .is_some_and(|heartbeat| heartbeat.stale);

    if state.tip.as_ref() != Some(&tip) {
        let tree = git_output(
            &watch.repo,
            "list branch files",
            &["ls-tree", "-rz", "--name-only", &tip],
            TREE_LIMIT,
        )
        .await?;
        let mut paths: BTreeMap<String, String> = git_paths(&tree)
            .filter(|path| patterns.iter().any(|pattern| pattern.is_match(path)))
            .map(|path| (path.into(), tip.clone()))
            .collect();
        if let Some(previous) = &state.tip {
            added_files(watch, previous, &tip, patterns, &mut paths, &mut items).await?;
        }
        let mut reports = BTreeSet::new();
        for (pattern, cursor) in patterns.iter().zip(&mut state.files) {
            let baseline = state.tip.is_none() && cursor.last_seen.is_none();
            let numbered: BTreeSet<_> = paths
                .iter()
                .filter_map(|(path, commit)| {
                    let number = pattern.captures(path)?.get(1)?.as_str();
                    if !number.bytes().all(|byte| byte.is_ascii_digit()) {
                        return None;
                    }
                    Some((number.parse::<u64>().ok()?, path, commit))
                })
                .collect();
            for (number, path, commit) in numbered {
                if cursor.see(number, path) && !baseline {
                    reports.insert((number, path, commit));
                }
            }
        }
        items.extend(
            reports.into_iter().map(|(number, path, commit)| {
                format!("- New file #{number}: {path:?} at {commit}")
            }),
        );

        if let Some(config) = &watch.heartbeat {
            if git_paths(&tree).any(|path| path == config.file) {
                let object = format!("{tip}:{}", config.file);
                match read_heartbeat(&watch.repo, &object).await {
                    Ok(heartbeat) => state.heartbeat = Some(heartbeat),
                    Err(error) => {
                        eprintln!("fuzukue-server watch {} heartbeat: {error:#}", watch.name)
                    }
                }
            }
        }
        state.tip = Some(tip.clone());
    }
    if let (Some(config), Some(heartbeat)) = (&watch.heartbeat, &mut state.heartbeat) {
        heartbeat.stale = !heartbeat.completed
            && heartbeat.updated.is_some_and(|updated| {
                now.saturating_sub(updated) > i64::from(config.stale_minutes) * 60
            });
        if heartbeat.stale != was_stale {
            let status = if heartbeat.stale {
                "stale"
            } else {
                "recovered"
            };
            items.push(format!("- Heartbeat {status}: {:?}", config.file));
        }
    }

    let text = (!items.is_empty()).then(|| {
        format!(
            "Git watch {} on {:?} ({} at {tip})\nRepository: {:?}\n{}",
            watch.name,
            watch.branch,
            watch.reference(),
            watch.repo,
            items.join("\n"),
        )
    });
    let next = serde_json::to_string(&state)?;
    if saved == next {
        return Ok(false);
    }
    store.save_watch(&watch.name, &saved, &next, text.as_deref())
}

async fn fetch(watch: &Config) -> Result<String> {
    let repo = &watch.repo;
    // Use a configured name so that a typo cannot be treated as a URL or path.
    let remotes = git_output(repo, "list remotes", &["remote"], 64 * 1024).await?;
    ensure!(
        String::from_utf8(remotes)?
            .lines()
            .any(|name| name == watch.remote),
        "Configured Git remote was not found"
    );
    let branch = format!("refs/heads/{}", watch.branch);
    git_output(repo, "validate branch", &["check-ref-format", &branch], 128).await?;
    let reference = watch.reference();
    let refspec = format!("+{branch}:{reference}");
    let hooks_path = if cfg!(windows) {
        "core.hooksPath=NUL"
    } else {
        "core.hooksPath=/dev/null"
    };
    git_output(
        repo,
        "fetch branch",
        &[
            "-c",
            "fetch.writeCommitGraph=false",
            "-c",
            hooks_path,
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-prune",
            "--no-prune-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--no-auto-maintenance",
            "--refmap=",
            "--",
            &watch.remote,
            &refspec,
        ],
        128,
    )
    .await?;
    let tip = git_output(
        repo,
        "resolve fetched branch",
        &["rev-parse", "--verify", &reference],
        128,
    )
    .await?;
    let tip = String::from_utf8(tip)?.trim().to_owned();
    ensure!(is_oid(&tip), "Invalid Git commit ID");
    Ok(tip)
}

fn is_oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn git_paths(output: &[u8]) -> impl Iterator<Item = &str> {
    output
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .filter_map(|path| std::str::from_utf8(path).ok())
}

async fn added_files(
    watch: &Config,
    previous: &str,
    tip: &str,
    patterns: &[Regex],
    paths: &mut BTreeMap<String, String>,
    items: &mut Vec<String>,
) -> Result<()> {
    if patterns.is_empty() {
        return Ok(());
    }
    ensure!(is_oid(previous), "Invalid Git watch checkpoint");
    let repo = &watch.repo;
    let old_object = format!("{previous}^{{commit}}");
    let exists = git_check(
        repo,
        "find previous commit",
        &["rev-parse", "--verify", "--quiet", &old_object],
    )
    .await?;
    let connected = exists
        && git_check(
            repo,
            "check branch ancestry",
            &["merge-base", "--is-ancestor", previous, tip],
        )
        .await?;
    if !connected {
        items.push(format!("- Git history changed: {previous} → {tip}"));
    }
    let exclude = format!("^{previous}");
    let mut args = vec!["rev-list", "--reverse", "--topo-order", tip];
    if exists {
        args.push(&exclude);
    }
    args.push("--");
    let commits = git_output(repo, "list new commits", &args, TREE_LIMIT).await?;
    // A report still at the tip uses that version. A deleted report can
    // point to the first commit that added it during this interval.
    for commit in String::from_utf8(commits)?
        .lines()
        .filter(|commit| *commit != tip)
    {
        ensure!(is_oid(commit), "Invalid Git commit ID");
        let added = git_output(
            repo,
            "list added files",
            &[
                "diff-tree",
                "--root",
                "-m",
                "--no-commit-id",
                "-r",
                "-z",
                "--name-only",
                "--diff-filter=A",
                "--no-renames",
                commit,
                "--",
            ],
            TREE_LIMIT,
        )
        .await?;
        for path in
            git_paths(&added).filter(|path| patterns.iter().any(|pattern| pattern.is_match(path)))
        {
            paths.entry(path.into()).or_insert_with(|| commit.into());
        }
    }
    Ok(())
}

async fn read_heartbeat(repo: &Path, object: &str) -> Result<Heartbeat> {
    let bytes = git_output(
        repo,
        "read heartbeat",
        &["cat-file", "blob", object],
        64 * 1024,
    )
    .await?;
    Heartbeat::parse(&String::from_utf8(bytes)?)
}

async fn git_check(repo: &Path, operation: &str, args: &[&str]) -> Result<bool> {
    let (status, _) = git(repo, operation, args, 128).await?;
    match status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => anyhow::bail!("Git could not {operation} ({status})"),
    }
}

async fn git_output(repo: &Path, operation: &str, args: &[&str], limit: usize) -> Result<Vec<u8>> {
    let (status, bytes) = git(repo, operation, args, limit).await?;
    ensure!(status.success(), "Git could not {operation} ({status})");
    Ok(bytes)
}

async fn git(
    repo: &Path,
    operation: &str,
    args: &[&str],
    limit: usize,
) -> Result<(ExitStatus, Vec<u8>)> {
    timeout(GIT_TIMEOUT, async {
        let mut command = Command::new("git");
        #[cfg(windows)]
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        let mut child = command
            .arg("-C")
            .arg(repo)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .expect("piped Git stdout")
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .await?;
        ensure!(bytes.len() <= limit, "Git output exceeded the watch limit");
        Ok((child.wait().await?, bytes))
    })
    .await
    .with_context(|| format!("Git timed out trying to {operation}"))?
    .with_context(|| format!("Git could not {operation}"))
}

#[cfg(test)]
mod tests;
