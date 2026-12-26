//! A worker can request checks, never provide the executable or arguments.
//! Check artifacts cannot leak into the integrated patch.
use super::{Event, Sender, Suite};
use crate::providers::editor::{component, plain};
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::{fs, path::Path};

pub(super) fn detect(root: &Path) -> Result<Vec<Suite>> {
    // Capture entrypoints before the first model request.
    let mut paths = vec![];
    for sub in ["", "tests/"] {
        let dir = root.join(sub);
        if !dir.try_exists()? || !plain(&dir.symlink_metadata()?) || !dir.is_dir() {
            continue;
        }
        for item in fs::read_dir(dir)?.take(4096) {
            let item = item?;
            let Ok(name) = item.file_name().into_string() else {
                continue;
            };
            if component(&name) && item.file_type()?.is_file() {
                paths.push(format!("{sub}{name}"));
            }
        }
    }
    Suite::detect(&paths)
}

fn snapshot(root: &Path) -> Result<tempfile::TempDir> {
    let copy = tempfile::Builder::new()
        .prefix("fz-worker-check-")
        .tempdir()?;
    let mut pending = vec![(root.to_owned(), copy.path().to_owned())];
    let mut total = 0u64;
    let mut count = 0;
    while let Some((dir, dest)) = pending.pop() {
        for item in fs::read_dir(dir)? {
            count += 1;
            ensure!(
                count <= 16_384,
                "担当のテスト用コピーが 16384 件を超えています"
            );
            let item = item?;
            let Ok(name) = item.file_name().into_string() else {
                continue;
            };
            if !component(&name) {
                continue;
            }
            let path = item.path();
            let meta = path.symlink_metadata()?;
            ensure!(
                plain(&meta) && path.canonicalize()?.starts_with(root),
                "担当のテスト用コピーにはリンクを含められません"
            );
            let target = dest.join(&name);
            if meta.is_dir() {
                fs::create_dir(&target)?;
                pending.push((path, target));
            } else {
                total = total.saturating_add(meta.len());
                ensure!(
                    total <= 128 * 1024 * 1024,
                    "担当のテスト用コピーが 128 MiB を超えています"
                );
                fs::copy(path, target)?;
            }
        }
    }
    Ok(copy)
}

pub(super) async fn run(
    root: &Path,
    cli: &Path,
    suites: &[Suite],
    tx: &Sender<Event>,
) -> Result<Vec<Value>> {
    let mut results = vec![];
    for &suite in suites {
        let (exe, args) = suite.command();
        let label = format!("{exe} {}", args.join(" "));
        let _ = tx
            .send(Event::Activity {
                detail: format!("担当の検査 · {label}"),
                failed: false,
            })
            .await;
        let source = root.canonicalize()?;
        let copy = tokio::task::spawn_blocking(move || snapshot(&source)).await??;
        let result = suite.run(cli, &copy.path().canonicalize()?).await?;
        let summary = match result {
            Ok(n) => json!({"command":label, "passed":n}),
            Err(issue) => json!({"command":label, "failed":issue}),
        };
        let _ = tx
            .send(Event::Activity {
                detail: format!(
                    "担当の検査 · {label} · {}",
                    if summary["failed"].is_null() {
                        "合格"
                    } else {
                        "失敗"
                    }
                ),
                failed: !summary["failed"].is_null(),
            })
            .await;
        results.push(summary);
    }
    Ok(results)
}

#[cfg(unix)]
#[tokio::test]
async fn suite_runs_on_sanitized_disposable_copy() -> Result<()> {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let host = tempfile::tempdir()?;
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    fs::create_dir(root.join("target"))?;
    fs::write(root.join("test_example.py"), "original")?;
    fs::write(root.join(".secret"), "private")?;
    let cli = host.path().join("codex");
    fs::write(
        &cli,
        r#"#!/bin/sh
set -eu
test "$1" = sandbox
test ! -e target
test ! -e .secret
test "$(cat test_example.py)" = original
echo changed > test_example.py
printf 'Ran 2 tests in 0.01s\n\nOK\n' >&2
"#,
    )?;
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o700))?;
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let suites = detect(&root)?;
    assert_eq!(suites, vec![Suite::Python]);
    let results = run(&root, &cli, &suites, &tx).await?;
    assert_eq!(results[0]["passed"], 2);
    assert_eq!(
        fs::read_to_string(root.join("test_example.py"))?,
        "original"
    );
    symlink(root.join(".secret"), root.join("alias"))?;
    assert!(snapshot(&root).is_err());
    Ok(())
}
