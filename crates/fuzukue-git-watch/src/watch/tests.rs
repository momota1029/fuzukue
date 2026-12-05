use super::*;
use crate::{push, store::Store};
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

fn git_fixture(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

struct Fixture {
    dir: TempDir,
    source: PathBuf,
    remote: PathBuf,
    clone: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let remote = dir.path().join("remote.git");
        let clone = dir.path().join("watch");
        for repo in [&source, &remote, &clone] {
            fs::create_dir(repo).unwrap();
        }
        git_fixture(&source, &["init", "-b", "reports"]);
        git_fixture(&source, &["config", "user.name", "Synthetic"]);
        git_fixture(
            &source,
            &["config", "user.email", "synthetic@example.invalid"],
        );
        git_fixture(&remote, &["init", "--bare", "-b", "reports"]);
        git_fixture(&clone, &["init"]);
        git_fixture(
            &clone,
            &["remote", "add", "fixture", remote.to_str().unwrap()],
        );
        Self {
            dir,
            source,
            remote,
            clone,
        }
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.source.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn commit(&self) -> String {
        git_fixture(&self.source, &["add", "-A"]);
        git_fixture(&self.source, &["commit", "-m", "Synthetic files"]);
        git_fixture(&self.source, &["rev-parse", "HEAD"])
    }

    fn publish(&self) {
        git_fixture(
            &self.remote,
            &[
                "fetch",
                self.source.to_str().unwrap(),
                "+refs/heads/reports:refs/heads/reports",
            ],
        );
    }

    fn config(&self, thread: &str, seed: &str) -> Config {
        let config: Config = toml::from_str(&format!(
            r#"
name = "example"
thread = "{thread}"
repo = '{}'
remote = "fixture"
branch = "reports"
[[files]]
glob = "reports/cycle-*.md"
{seed}
[[files]]
regex = '^questions/\d{{4}}-\d{{2}}-\d{{2}}-c(\d+)-.*\.md$'
{seed}
[heartbeat]
file = "heartbeat.md"
stale_minutes = 1
"#,
            self.clone.display()
        ))
        .unwrap();
        config.validate().unwrap();
        config
    }
}

async fn poll(store: &mut Store, now: i64) -> Result<()> {
    let poll = store.due(now)?.pop().context("Expected a due watch")?;
    let result = check(&poll.config, poll.state.clone(), now).await;
    store.save_poll(poll, now, result)
}

fn take(store: &Store) -> Result<String> {
    let mut pending = store.pending()?;
    assert_eq!(pending.len(), 1);
    let event = pending.pop().unwrap();
    assert_eq!(event.thread, "thread-fixture");
    store.delivered(&event)?;
    Ok(event.text)
}

#[tokio::test]
async fn seeded_watch_queues_every_new_item_and_survives_restart() -> Result<()> {
    let fixture = Fixture::new();
    fixture.write("reports/cycle-7.md", "Already handled");
    fixture.write("reports/cycle-008.md", "Backlog");
    fixture.write("questions/1970-01-01-c7-old.md", "Already handled");
    fixture.write("questions/1970-01-01-c8-first.md", "Backlog");
    fixture.write("heartbeat.md", "- updated: 1970-01-01T00:02:00Z");
    fixture.commit();
    fixture.publish();

    let root = fixture.dir.path().join("state");
    let mut store = Store::open(&root)?;
    let config = fixture.config("thread-fixture", "last_seen = 7");
    store.configure(&config)?;
    poll(&mut store, 130).await?;
    let key = store.pending()?[0].key.clone();
    drop(store);

    let mut store = Store::open(&root)?;
    // Editing the seed after restart retains the cursor and the delivery key.
    let config = fixture.config("thread-fixture", "last_seen = 0");
    store.configure(&config)?;
    poll(&mut store, 130).await?;
    assert_eq!(store.pending()?[0].key, key);
    let wake = take(&store)?;
    assert!(!wake.contains("cycle-7.md"));
    assert!(!wake.contains("c7-old.md"));
    assert!(wake.contains("cycle-008.md") && wake.contains("c8-first.md"));

    fixture.write("reports/cycle-9.md", "Will be deleted before the next poll");
    fixture.write(
        "questions/1970-01-01-c8-second.md",
        "Another question this cycle",
    );
    let added = fixture.commit();
    fs::remove_file(fixture.source.join("reports/cycle-9.md"))?;
    fixture.write("reports/cycle-10.md", "Next report");
    fixture.commit();
    fixture.publish();
    poll(&mut store, 190).await?;
    let wake = take(&store)?;
    assert!(wake.contains(&format!("cycle-9.md\" at {added}")));
    assert!(wake.find("cycle-9.md").unwrap() < wake.find("cycle-10.md").unwrap());
    assert!(wake.contains("c8-second.md") && !wake.contains("c8-first.md"));
    assert!(wake.contains("Heartbeat stale"));

    drop(store);
    let mut store = Store::open(&root)?;
    poll(&mut store, 250).await?;
    assert!(store.pending()?.is_empty());
    fixture.write("heartbeat.md", "status: completed");
    fixture.commit();
    fixture.publish();
    poll(&mut store, 310).await?;
    assert!(take(&store)?.contains("Heartbeat recovered"));
    assert_eq!(
        git_fixture(&fixture.clone, &["for-each-ref", "--format=%(refname)"]),
        config.reference()
    );
    assert!(!fixture.clone.join(".git/FETCH_HEAD").exists());
    assert!(git_fixture(&fixture.clone, &["status", "--porcelain"]).is_empty());
    Ok(())
}

#[tokio::test]
async fn pause_delete_and_fetch_failure_preserve_expected_state() -> Result<()> {
    let fixture = Fixture::new();
    fixture.write("reports/cycle-1.md", "Baseline");
    let baseline = fixture.commit();
    fixture.publish();

    let mut store = Store::open(&fixture.dir.path().join("state"))?;
    let config = fixture.config("thread-fixture", "");
    store.configure(&config)?;
    poll(&mut store, 0).await?;
    assert!(store.pending()?.is_empty());
    let saved = store.status()?[0]["checkpoint"].clone();
    git_fixture(&fixture.remote, &["update-ref", "-d", "refs/heads/reports"]);
    poll(&mut store, 60).await?;
    let status = &store.status()?[0];
    assert_eq!(status["checkpoint"], saved);
    assert!(status["last_error"].is_string());

    git_fixture(&fixture.source, &["checkout", "--orphan", "replacement"]);
    fixture.write("reports/cycle-2.md", "New after the rewrite");
    let replacement = fixture.commit();
    git_fixture(
        &fixture.source,
        &["update-ref", "refs/heads/reports", &replacement],
    );
    fixture.publish();
    poll(&mut store, 120).await?;

    let delivery = store.pending()?.pop().unwrap();
    store.pause(&config.name, true)?;
    assert!(!store.sendable(&delivery)?);
    assert!(store.due(180)?.is_empty());
    assert!(store.pending()?.is_empty());
    store.pause(&config.name, false)?;
    let wake = take(&store)?;
    assert!(wake.contains(&format!("{baseline} → {replacement}")));
    assert!(wake.contains("cycle-2.md") && !wake.contains("cycle-1.md"));

    git_fixture(&fixture.source, &["checkout", "reports"]);
    fixture.write("reports/cycle-3.md", "Queued at deletion");
    fixture.commit();
    fixture.publish();
    poll(&mut store, 180).await?;
    assert_eq!(store.pending()?.len(), 1);
    store.delete(&config.name)?;
    assert!(store.status()?.is_empty());
    assert!(store.pending()?.is_empty());
    store.configure(&config)?;
    poll(&mut store, 180).await?;
    assert!(store.pending()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn push_refuses_a_moved_base_and_advances_only_the_configured_branch() -> Result<()> {
    let fixture = Fixture::new();
    fixture.write("README", "Base");
    let base = fixture.commit();
    fixture.publish();
    fixture.write("README", "Intermediate");
    let intermediate = fixture.commit();
    fixture.write("README", "Target");
    let target = fixture.commit();
    let integration: push::Integration = toml::from_str(&format!(
        "repo = '{}'\ndestination = '{}'\nbranch = 'reports'",
        fixture.source.display(),
        fixture.remote.display()
    ))?;
    let plan = integration.plan(&target).await?;
    assert!(plan.message().contains(&format!("{base}..{target}")));
    git_fixture(
        &fixture.source,
        &[
            "push",
            fixture.remote.to_str().unwrap(),
            &format!("{intermediate}:refs/heads/reports"),
        ],
    );
    assert!(plan.push().await.is_err());
    assert_eq!(
        git_fixture(&fixture.remote, &["rev-parse", "reports"]),
        intermediate
    );
    assert!(integration.plan(&base).await.is_err());
    integration.plan(&target).await?.push().await?;
    assert_eq!(
        git_fixture(&fixture.remote, &["show-ref"]),
        format!("{target} refs/heads/reports")
    );
    Ok(())
}
