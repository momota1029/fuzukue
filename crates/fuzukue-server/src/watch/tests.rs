use super::*;
use crate::store::Admission;
use fuzukue_server_protocol::EventBody;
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
        let config = toml::from_str(&format!(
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
        Config::validate_all(std::slice::from_ref(&config)).unwrap();
        config
    }
}

async fn poll(store: &Store, config: &Config, now: i64) -> Result<bool> {
    let patterns = config
        .files
        .iter()
        .map(FilePattern::matcher)
        .collect::<Result<Vec<_>>>()?;
    check(store, config, &patterns, now).await
}

fn finish(store: &Store, expected_thread: &str) -> String {
    let mut active = store.active_turns().unwrap();
    assert_eq!(active.len(), 1);
    let turn = active.pop().unwrap();
    assert_eq!(turn.thread_id, expected_thread);
    store
        .checkpoint(
            &turn,
            None,
            None,
            &[EventBody::TurnFinished {
                outcome: "completed".into(),
            }],
        )
        .unwrap();
    turn.text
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

    let db = fixture.dir.path().join("test.sqlite3");
    let store = Store::open(&db)?;
    let thread = store.create("Owning thread")?.id;
    let other = store.create("Other thread")?.id;
    let config = fixture.config(&thread, "last_seen = 7");
    store.configure_watches(std::slice::from_ref(&config))?;
    assert!(matches!(
        store.admit(&thread, "busy", "Unfinished turn")?,
        Admission::New(_)
    ));
    assert!(poll(&store, &config, 130).await?);
    assert!(!store.admit_watch_wakeups()?);
    assert_eq!(finish(&store, &thread), "Unfinished turn");
    drop(store);

    let store = Store::open(&db)?;
    // Editing the original seed after restart does not rewind the cursor.
    let config = fixture.config(&thread, "last_seen = 0");
    store.configure_watches(std::slice::from_ref(&config))?;
    assert!(!poll(&store, &config, 130).await?);
    assert!(store.admit_watch_wakeups()?);
    let wake = finish(&store, &thread);
    assert!(!wake.contains("cycle-7.md"));
    assert!(!wake.contains("c7-old.md"));
    assert!(wake.contains("cycle-008.md") && wake.contains("c8-first.md"));
    assert!(store.get(&other)?.unwrap().events.is_empty());
    assert!(!store.admit_watch_wakeups()?);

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
    assert!(poll(&store, &config, 181).await?);
    assert!(store.admit_watch_wakeups()?);
    let wake = finish(&store, &thread);
    assert!(wake.contains(&format!("cycle-9.md\" at {added}")));
    assert!(wake.find("cycle-9.md").unwrap() < wake.find("cycle-10.md").unwrap());
    assert!(wake.contains("c8-second.md") && !wake.contains("c8-first.md"));
    assert!(wake.contains("Heartbeat stale"));

    drop(store);
    let store = Store::open(&db)?;
    store.configure_watches(std::slice::from_ref(&config))?;
    assert!(!poll(&store, &config, 182).await?);
    assert!(!store.admit_watch_wakeups()?);
    fixture.write("heartbeat.md", "status: completed");
    fixture.commit();
    fixture.publish();
    assert!(poll(&store, &config, 183).await?);
    assert!(store.admit_watch_wakeups()?);
    assert!(finish(&store, &thread).contains("Heartbeat recovered"));
    assert!(
        git_fixture(&fixture.clone, &["for-each-ref", "--format=%(refname)"])
            .eq(&config.reference())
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

    let store = Store::open(&fixture.dir.path().join("test.sqlite3"))?;
    let thread = store.create("Watch")?.id;
    let mut config = fixture.config(&thread, "");
    store.configure_watches(std::slice::from_ref(&config))?;
    assert!(!poll(&store, &config, 0).await?);
    let saved = store.watch_state(&config.name)?;
    git_fixture(&fixture.remote, &["update-ref", "-d", "refs/heads/reports"]);
    assert!(poll(&store, &config, 0).await.is_err());
    assert_eq!(store.watch_state(&config.name)?, saved);

    // Publish independent replacement history containing the old number and a new one.
    git_fixture(&fixture.source, &["checkout", "--orphan", "replacement"]);
    fixture.write("reports/cycle-2.md", "New after the rewrite");
    let replacement = fixture.commit();
    git_fixture(
        &fixture.source,
        &["update-ref", "refs/heads/reports", &replacement],
    );
    fixture.publish();
    assert!(poll(&store, &config, 0).await?);

    config.paused = true;
    store.configure_watches(std::slice::from_ref(&config))?;
    assert!(!store.admit_watch_wakeups()?);
    config.paused = false;
    store.configure_watches(std::slice::from_ref(&config))?;
    assert!(store.admit_watch_wakeups()?);
    let wake = finish(&store, &thread);
    assert!(wake.contains(&format!("{baseline} → {replacement}")));
    assert!(wake.contains("cycle-2.md") && !wake.contains("cycle-1.md"));

    git_fixture(&fixture.source, &["checkout", "reports"]);
    fixture.write("reports/cycle-3.md", "Queued at deletion");
    fixture.commit();
    fixture.publish();
    assert!(poll(&store, &config, 0).await?);
    store.configure_watches(&[])?;
    assert!(store.watch_state(&config.name).is_err());
    assert!(!store.admit_watch_wakeups()?);
    store.configure_watches(std::slice::from_ref(&config))?;
    assert!(!poll(&store, &config, 0).await?);
    assert!(!store.admit_watch_wakeups()?);
    Ok(())
}
