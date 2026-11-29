//! Test discovery and runs inside a delegated job's own checkout, including
//! isolated copies below it with a private build directory.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use fuzukue_proto::{ApprovalOwner, ApprovalRisk, LocalizedMessage};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::parse_args;
use crate::{project_tests::Planned, Workspace};

pub(crate) const NAME: &str = "run_tests";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    dir: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunArgs {
    suite: Option<String>,
    filter: Option<String>,
    dir: Option<PathBuf>,
    target_dir: Option<PathBuf>,
    tmp_dir: Option<PathBuf>,
}

/// An existing or new directory inside the checkout, or inside the job's
/// temporary directory when given as an absolute path there. No links.
fn directory(checkout: &Path, scratch: &Path, path: &Path, create: bool) -> Result<PathBuf> {
    let (base, relative) = match path.strip_prefix(scratch).or_else(|_| path.strip_prefix(checkout)) {
        Ok(relative) if path.starts_with(scratch) => (scratch, relative),
        Ok(relative) => (checkout, relative),
        Err(_) => (checkout, path),
    };
    ensure!(
        relative.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
            && !relative.components().any(|part| part.as_os_str().eq_ignore_ascii_case(".git")),
        "Use a directory inside the checkout, or an absolute path inside the job's temporary directory"
    );
    let mut directory = base.to_owned();
    for part in relative.components().filter(|part| matches!(part, Component::Normal(_))) {
        directory.push(part);
        match directory.symlink_metadata() {
            Ok(metadata) => ensure!(metadata.is_dir(), "{} is not a plain directory", directory.display()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => std::fs::create_dir(&directory)?,
            Err(error) => return Err(error).with_context(|| format!("Could not open {}", directory.display())),
        }
    }
    Ok(directory)
}

fn test_directory(
    app: &Workspace, checkout: &Path, scratch: &Path, path: &Path, create: bool, allow_all: bool,
) -> Result<PathBuf> {
    if !allow_all {
        return directory(checkout, scratch, path, create);
    }
    let path = checkout.join(path);
    let protected = crate::worker_scope::protected_roots(&app.state_dir);
    ensure!(!crate::full_approval::guard::credential(&path.to_string_lossy(), &protected),
        "The test directory is reserved for server credentials or state");
    directory(Path::new("/"), scratch, &path, create)
}

fn roots(app: &Workspace, job: &str) -> Result<(PathBuf, PathBuf)> {
    let storage = app.delegates.capture_scope(job)?;
    Ok((storage.cwd, storage.scratch))
}

pub(super) async fn list(app: &Workspace, session: &str, job: &str, args: &Value) -> Result<Value> {
    let args: ListArgs = parse_args(args)?;
    let (checkout, scratch) = roots(app, job)?;
    let allow_all = super::exec::worker_allow_all(app, session, job);
    let root = test_directory(app, &checkout, &scratch, args.dir.as_deref().unwrap_or(Path::new(".")), false, allow_all)?;
    Ok(json!({"directory": root, "suites": crate::project_tests::suites_in(&root).await?}))
}

pub(super) async fn run(app: &Arc<Workspace>, session: &str, job: &str, args: &Value) -> Result<Value> {
    let args: RunArgs = parse_args(args)?;
    let (checkout, scratch) = roots(app, job)?;
    let (_, cancel) = app.delegates.workspace_write_scope(session, job)?;
    let trusted = app.delegates.worker_approval_trusted(session, job);
    let allow_all = super::exec::worker_allow_all(app, session, job);
    let resolve = |path, create| test_directory(app, &checkout, &scratch, path, create, allow_all);
    let root = resolve(args.dir.as_deref().unwrap_or(Path::new(".")), false)?;
    // Tests run the checkout's code with the server's permissions, so this
    // follows the same decision as a shell command.
    let mut registration = crate::full_approval::registration(
        ApprovalOwner { thread: session.into(), job: job.into(), requester: "worker".into() },
        "run_tests",
        ApprovalRisk::High,
        json!({"request": crate::mail::session_key()}),
        json!({"directory": root, "suite": args.suite}),
    );
    let planned = Planned::discover(&root, args.suite.as_deref()).await?;
    let guarded = planned.guarded(&root, &crate::worker_scope::protected_roots(&app.state_dir), allow_all);
    if let Some(reason) = guarded.filter(|_| allow_all) {
        let tmp = args.tmp_dir.as_deref().map(|path| resolve(path, true)).transpose()?;
        let target = args.target_dir.as_deref().map(|path| resolve(path, true)).transpose()?;
        cancel.check()?;
        return defer(app, session, &root, planned, args.filter, tmp, target, reason).await;
    }
    if !trusted || guarded.is_some() {
        crate::full_approval::require_person(&mut registration);
    }
    let summary = LocalizedMessage::new("approval-worker-tests", [
        ("directory", root.display().to_string()),
        ("commands", planned.card()),
    ]);
    let decision = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(crate::cancellation::Cancelled.into()),
        decision = crate::delegate::request_workspace_write_approval(app, session, job, summary, registration) => decision?,
    };
    ensure!(decision == "accept", "The test run was declined");
    let tmp = match &args.tmp_dir {
        Some(path) => resolve(path, true)?,
        None => scratch.clone(),
    };
    let target = args.target_dir.as_deref().map(|path| resolve(path, true)).transpose()?;
    let env = environment(&tmp, target.as_deref())?;
    let _work = app.admit_work("Worker test")?;
    let runs = crate::project_tests::run_isolated(&root, planned, args.filter.as_deref(), &env, &cancel).await?;
    Ok(report(&root, &env, runs))
}

fn environment(tmp: &Path, target: Option<&Path>) -> Result<BTreeMap<String, String>> {
    let tmp = tmp.to_str().context("The temporary directory must be UTF-8")?.to_owned();
    let mut env: BTreeMap<String, String> = ["TMPDIR", "TMP", "TEMP"].map(|name| (name.into(), tmp.clone())).into();
    if let Some(target) = target {
        env.insert("CARGO_TARGET_DIR".into(), target.to_str().context("The build directory must be UTF-8")?.into());
        for name in ["CARGO_INCREMENTAL", "CARGO_PROFILE_DEV_DEBUG", "CARGO_PROFILE_TEST_DEBUG"] {
            env.insert(name.into(), "0".into());
        }
    }
    Ok(env)
}

fn report(root: &Path, env: &BTreeMap<String, String>, runs: Vec<fuzukue_proto::TestRun>) -> Value {
    let (mut passed, mut failed, mut budget) = (0, 0, 5);
    let runs: Vec<_> = runs.into_iter().map(|run| {
        passed += run.passed;
        failed += run.failed;
        let failures: Vec<_> = run.failures.into_iter().take(budget).collect();
        budget -= failures.len();
        json!({"suite": run.suite, "state": run.state, "passed": run.passed, "failed": run.failed, "failures": failures})
    }).collect();
    json!({"directory": root, "environment": env, "passed": passed, "failed": failed, "runs": runs})
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    root: PathBuf,
    device: u64,
    inode: u64,
    planned: Planned,
    filter: Option<String>,
    tmp: Option<PathBuf>,
    target: Option<PathBuf>,
}

impl Snapshot {
    fn action(&self, payload: &Value) -> crate::hub::approval_store::Action {
        crate::hub::approval_store::Action {
            tool: NAME.into(),
            args: json!({"fingerprint": crate::full_approval::fingerprint(payload)}),
            scope: json!({"directory": self.root}),
        }
    }
}

pub(super) async fn defer(
    app: &Arc<Workspace>, session: &str, root: &Path, planned: Planned, filter: Option<String>,
    tmp: Option<PathBuf>, target: Option<PathBuf>, reason: crate::full_approval::guard::Reason,
) -> Result<Value> {
    use crate::deferred_approvals::{Registered, Request, owner, register};

    let root = root.canonicalize()?;
    let metadata = root.metadata()?;
    let card = planned.card();
    let snapshot = Snapshot {
        root, device: metadata.dev(), inode: metadata.ino(), planned, filter, tmp, target,
    };
    let payload = serde_json::to_value(&snapshot)?;
    let action = snapshot.action(&payload);
    let mut registration = crate::full_approval::registration(owner(session), NAME, ApprovalRisk::High,
        action.args, action.scope);
    crate::full_approval::require_person(&mut registration);
    registration.reason = format!("run_tests ({}):\n{card}", reason.describe());
    registration.expires_at = fuzukue_proto::APPROVAL_NO_EXPIRY;
    let request = Request { registration, payload, reviewed: &[] };
    let (id, status) = match register(app, session, request).await? {
        Registered::Pending { id, .. } => (id, "pending"),
        Registered::Decided { id, .. } => (id, "decided"),
    };
    Ok(json!({"status": status, "approval_id": id,
        "message": "Continue independent work. The approval result will arrive in this thread."}))
}

pub(crate) fn snapshot_action(payload: &Value) -> Result<crate::hub::approval_store::Action> {
    Ok(serde_json::from_value::<Snapshot>(payload.clone())?.action(payload))
}

pub(crate) async fn execute_snapshot(
    app: &Workspace, mutation: &crate::mutations::Mutation<'_>, payload: &Value,
    claim: impl FnOnce() -> Result<()>,
) -> Result<crate::deferred_approvals::Execution> {
    use crate::deferred_approvals::Execution;

    let snapshot: Snapshot = serde_json::from_value(payload.clone())?;
    let metadata = snapshot.root.metadata()?;
    ensure!(metadata.is_dir() && metadata.dev() == snapshot.device && metadata.ino() == snapshot.inode,
        "The test checkout has changed");
    let scratch = tempfile::Builder::new().prefix("worker-approved-tests-").tempdir_in(&app.state_dir)?;
    let env = environment(snapshot.tmp.as_deref().unwrap_or_else(|| scratch.path()), snapshot.target.as_deref())?;
    let runs = mutation.run_from_write_with_timeout(snapshot.planned.execution_timeout(), async {
        claim()?;
        mutation.begin_write();
        crate::project_tests::run_isolated(&snapshot.root, snapshot.planned, snapshot.filter.as_deref(),
            &env, &Default::default()).await
    }).await;
    match runs {
        Ok(runs) => Ok(Execution::Completed(report(&snapshot.root, &env, runs))),
        Err(error) if mutation.wrote() => Ok(Execution::NeedsReview(json!({"message": format!("{error:#}")}))),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn suite_commands_are_checked_shown_and_run_with_a_small_environment() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        std::fs::write(root.join("fuzukue.toml"), r#"
[tests.publish]
command = ["bash", "-c", "git push"]
env = { MODE = "x" }

[tests.env]
command = "env"
"#)?;
        let publish = Planned::discover(&root, Some("publish")).await?;
        for allow_all in [false, true] {
            assert_eq!(publish.guarded(&root, &[], allow_all), Some(crate::full_approval::guard::Reason::ExternalWrite));
        }
        assert!(publish.card().contains("git push") && publish.card().contains("MODE="), "{}", publish.card());
        let all = Planned::discover(&root, None).await?;
        assert!(all.guarded(&root, &[], false).is_some() && all.card().lines().count() == 2);

        let plain = Planned::discover(&root, Some("env")).await?;
        assert_eq!(plain.guarded(&root, &[], false), None);
        // Cargo sets this for the test process, and the child must not inherit it.
        assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
        let env = [("EXTRA".to_owned(), "kept".to_owned())].into();
        let runs = crate::project_tests::run_isolated(&root, plain, None, &env, &Default::default()).await?;
        let output = &runs[0].output;
        assert!(!output.contains("CARGO_MANIFEST_DIR") && output.contains("EXTRA=kept"), "{output}");
        Ok(())
    }

    #[test]
    fn directories_stay_inside_the_checkout_or_job_directory() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().canonicalize()?;
        let (checkout, scratch) = (base.join("checkout"), base.join("scratch"));
        std::fs::create_dir(&checkout)?;
        std::fs::create_dir(&scratch)?;
        std::os::unix::fs::symlink(&base, checkout.join("escape"))?;
        assert_eq!(directory(&checkout, &scratch, Path::new("."), false)?, checkout);
        assert_eq!(directory(&checkout, &scratch, Path::new("target/copy/build"), true)?, checkout.join("target/copy/build"));
        assert_eq!(directory(&checkout, &scratch, &scratch.join("tmp"), true)?, scratch.join("tmp"));
        assert_eq!(directory(&checkout, &scratch, &checkout.join("target"), false)?, checkout.join("target"));
        for path in [Path::new("../outside"), Path::new("escape/outside"), Path::new("/etc"), Path::new(".git/x"), &base] {
            assert!(directory(&checkout, &scratch, path, true).is_err(), "{}", path.display());
        }
        assert!(!base.join("outside").exists());
        assert!(directory(&checkout, &scratch, Path::new("missing"), false).is_err());
        Ok(())
    }
}
