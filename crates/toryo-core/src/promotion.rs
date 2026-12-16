//! Promote a tested, fast-forwardable candidate without stranding a checked-out
//! branch's index. The branch(es) and recovery marker share one ref transaction.
use crate::{CommitId, git, paths, queue::tip};
use anyhow::{Context, Result, bail, ensure};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tempfile::{TempDir, TempPath};

const BUSY: &str =
    "A Git operation or index lock is active in the worktree. Finish it before retrying.";
const DIRTY: &str = "The worktree has uncommitted tracked changes. Commit or stash them before retrying, or integrate manually.";

#[derive(Debug, thiserror::Error)]
#[error("Checkout would overwrite local or untracked files in {}: {}. Move them before retrying.", root.display(), paths.join(", "))]
pub(crate) struct CheckoutCollision {
    root: PathBuf,
    pub(crate) paths: Vec<String>,
}

#[derive(PartialEq, Eq)]
struct Checkout {
    root: PathBuf,
    directory: PathBuf,
    common: PathBuf,
}

// Promotion failures are shown in the integration receipt. Identify the check
// without forwarding arbitrary Git stderr or collapsing it to Error::Unavailable.
fn read_git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = git::read_command(root)
        .args(args)
        .output()
        .with_context(|| {
            format!(
                "Could not run git {} in {}. Check Git and directory access before retrying.",
                args[0],
                root.display()
            )
        })?;
    ensure!(
        out.status.success(),
        "`git {}` failed in {} ({}). Run that command there and resolve the error before retrying.",
        args.join(" "),
        root.display(),
        out.status
    );
    Ok(out.stdout)
}

fn git_directory(root: &Path) -> Result<PathBuf> {
    let out = read_git(root, &["rev-parse", "--absolute-git-dir"])?;
    let bytes = out.strip_suffix(b"\n").context("Missing Git directory")?;
    Ok(paths::git_path(bytes.to_vec())?.canonicalize()?)
}

// A rebase or bisect can temporarily detach HEAD. The original branch still
// belongs to that worktree and must not be advanced behind the operation.
fn check_branch_reservation(directory: &Path, target: &str) -> Result<()> {
    for name in [
        "rebase-apply/head-name",
        "rebase-merge/head-name",
        "BISECT_START",
    ] {
        match fs::read(directory.join(name)) {
            Ok(bytes) => {
                let branch = bytes.trim_ascii_end();
                if branch == target.as_bytes()
                    || branch == target.trim_start_matches("refs/heads/").as_bytes()
                {
                    bail!(
                        "Git operation for {target} recorded in {}. Finish the rebase or bisect before retrying.",
                        directory.display()
                    );
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(err).with_context(|| {
                    format!(
                        "Cannot check {}. Restore read access before retrying.",
                        directory.join(name).display()
                    )
                });
            }
        }
    }
    Ok(())
}

// A locked, half-created detached worktree may have no .git file. Running
// Git there can fail or discover an unrelated parent repository. The operation
// markers live in the common repository even when the checkout is inaccessible.
fn check_detached_operations(common: &Path, target: &str) -> Result<()> {
    check_branch_reservation(common, target)?;
    let worktrees = common.join("worktrees");
    let access = || {
        format!(
            "Cannot inspect {}. Check directory access before retrying.",
            worktrees.display()
        )
    };
    let entries = match fs::read_dir(&worktrees) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err).with_context(access),
    };
    for entry in entries {
        let entry = entry.with_context(access)?;
        if entry.file_type().with_context(access)?.is_dir() {
            check_branch_reservation(&entry.path(), target)?;
        }
    }
    Ok(())
}

fn find(root: &Path, target: &str, require_root: bool) -> Result<Option<Checkout>> {
    let list = read_git(root, &["worktree", "list", "--porcelain", "-z"])?;
    let common = git::identify(root)?.1.common;
    check_detached_operations(&common, target)?;
    let mut found = None;
    let mut current = None;
    for field in list.split(|b| *b == 0) {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            current = Some(path);
        } else if field.strip_prefix(b"branch ") == Some(target.as_bytes()) {
            ensure!(
                found.is_none(),
                "The promotion branch is also checked out in another worktree. Keep a single checkout before retrying."
            );
            let path = paths::git_path(current.context("Invalid worktree record")?.to_vec())?;
            let (path, identity) = git::identify(&path).with_context(|| format!(
                "Cannot verify the target checkout at {}. Inspect `git worktree list` and repair the checkout before retrying.",
                path.display()
            ))?;
            let directory = git_directory(&path)?;
            ensure!(
                common == identity.common
                    && (directory == common
                        || directory.parent() == Some(common.join("worktrees").as_path())),
                "The target worktree at {} does not match the repository. Check `git worktree list` and repair it before retrying.",
                path.display()
            );
            found = Some(Checkout {
                root: path,
                directory,
                common: identity.common,
            });
        }
    }
    if require_root {
        let root = root.canonicalize()?;
        ensure!(
            found.as_ref().is_some_and(|tree| tree.root == root),
            "The configured promotion branch is not checked out at the workspace root."
        );
    }
    Ok(found)
}

impl Checkout {
    fn check_operation(&self, target: &str, locked: bool) -> Result<()> {
        let head = read_git(&self.root, &["symbolic-ref", "--quiet", "HEAD"])?;
        ensure!(
            head.trim_ascii_end() == target.as_bytes(),
            "The worktree changed branches. Check the current branch before retrying."
        );
        for marker in [
            "MERGE_HEAD",
            "REBASE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-apply",
            "rebase-merge",
            "sequencer",
            "BISECT_LOG",
            "BISECT_START",
            "BISECT_HEAD",
            "BISECT_NAMES",
            "index.lock",
        ] {
            if !(locked && marker == "index.lock") && self.directory.join(marker).try_exists()? {
                bail!("{} ({marker}): {BUSY}", self.root.display());
            }
        }
        Ok(())
    }

    fn check(&self, target: &str, locked: bool) -> Result<()> {
        self.check_operation(target, locked)?;
        // status can hide edits to assume-unchanged or skip-worktree entries.
        let files = read_git(&self.root, &["ls-files", "-v", "-z"])?;
        ensure!(
            !files.split(|b| *b == 0).any(|entry| entry
                .first()
                .is_some_and(|tag| tag.is_ascii_lowercase() || *tag == b'S')),
            "Cannot verify assume-unchanged or skip-worktree files. Integrate manually."
        );
        let status = read_git(
            &self.root,
            &[
                "status",
                "--porcelain",
                "--untracked-files=no",
                "--ignore-submodules=untracked",
            ],
        )?;
        ensure!(status.is_empty(), "{}: {DIRTY}", self.root.display());
        Ok(())
    }
}

pub(crate) fn preflight(root: &Path, target: &str, require_root: bool) -> Result<()> {
    if let Some(tree) = find(root, target, require_root)? {
        tree.check(target, false)?;
    }
    Ok(())
}

struct LockedCheckout<'a> {
    tree: Checkout,
    target: &'a str,
    base: &'a CommitId,
    index: TempPath,
    private: TempDir,
}

impl<'a> LockedCheckout<'a> {
    fn lock(tree: Checkout, target: &'a str, base: &'a CommitId) -> Result<Self> {
        let path = tree.directory.join("index.lock");
        fs::File::create_new(&path).with_context(|| {
            format!("Cannot create {}. Check for another Git operation and verify write access before retrying.", path.display())
        })?;
        let index = TempPath::try_from_path(path)?;
        fs::copy(tree.directory.join("index"), &index)?;
        let private = tempfile::tempdir_in(&tree.directory)?;
        fs::write(private.path().join("HEAD"), format!("{}\n", base.0))?;
        let config = tree.directory.join("config.worktree");
        if config.try_exists()? {
            fs::copy(config, private.path().join("config.worktree"))?;
        }
        Ok(Self {
            tree,
            target,
            base,
            index,
            private,
        })
    }

    // Only the private HEAD moves during checkout. Git operates on the actual
    // working files using its locked index copy and checks for overwrites in
    // the updating command itself, including ignored files. Never force/reset.
    fn checkout(&self, commit: &CommitId) -> Result<()> {
        let out = git::command_with_index(&self.tree.root, self.private.path(), &self.index)
            .env("GIT_COMMON_DIR", git::command_path(&self.tree.common))
            .env("LC_ALL", "C")
            .args([
                "-c",
                "core.quotePath=false",
                "checkout",
                "--quiet",
                "--detach",
                "--no-recurse-submodules",
                "--no-overwrite-ignore",
                &commit.0,
                "--",
            ])
            .output()?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let paths = stderr
                .lines()
                .filter_map(|line| line.strip_prefix('\t'))
                .map(str::to_owned)
                .collect::<Vec<_>>();
            if !paths.is_empty() {
                return Err(CheckoutCollision {
                    root: self.tree.root.clone(),
                    paths,
                }
                .into());
            }
            bail!(
                "Git refused the safe checkout in {}. Inspect the worktree and integrate manually.",
                self.tree.root.display()
            );
        }
        Ok(())
    }

    // Git can carry non-overlapping edits through a checkout. A late edit,
    // failed write or a newly started operation must also stop promotion.
    fn verify_candidate(&self, candidate: &CommitId) -> Result<()> {
        self.tree.check_operation(self.target, true)?;
        let clean = git::read_command(&self.tree.root)
            .env("GIT_INDEX_FILE", git::command_path(&self.index))
            .args([
                "diff",
                "--quiet",
                "--no-ext-diff",
                "--ignore-submodules=untracked",
                &candidate.0,
                "--",
            ])
            .status()?;
        ensure!(
            clean.success(),
            "The worktree at {} changed during promotion. Inspect it and retry.",
            self.tree.root.display()
        );
        Ok(())
    }

    fn publish_index(&self) -> Result<()> {
        // Keep index.lock until the ref transaction has finished.
        let next = self.private.path().join("next-index");
        fs::copy(&self.index, &next)?;
        fs::rename(next, self.tree.directory.join("index"))?;
        Ok(())
    }
}

pub(crate) fn promote(
    root: &Path,
    refs: &[(&str, &CommitId)],
    candidate: &CommitId,
    marker: Option<&str>,
    require_root: bool,
) -> Result<()> {
    for (reference, old) in refs {
        read_git(root, &["merge-base", "--is-ancestor", &old.0, &candidate.0])
            .with_context(|| format!("Cannot verify a fast-forward for {reference}"))?;
        preflight(root, reference, require_root).with_context(|| reference.to_string())?;
    }

    // Prepare acquires Git's ref locks and verifies every old OID before any
    // checkout. Closing stdin without commit aborts the transaction.
    let mut child = git::command(root)
        .args(["update-ref", "--no-deref", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut trees = Vec::new();
    let mut advanced = 0;
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let result = (|| -> Result<()> {
        writeln!(input, "start")?;
        for (reference, old) in refs {
            writeln!(input, "update {reference} {} {}", candidate.0, old.0)?;
        }
        if let Some(marker) = marker {
            writeln!(input, "create {marker} {}", candidate.0)?;
        }
        writeln!(input, "prepare")?;
        let mut response = String::new();
        for expected in ["start: ok", "prepare: ok"] {
            response.clear();
            output.read_line(&mut response)?;
            ensure!(
                response.trim_end() == expected,
                "Could not lock the tested branch tips. Inspect the target and retry."
            );
        }

        for &(reference, old) in refs {
            if let Some(tree) = find(root, reference, require_root)? {
                trees.push(LockedCheckout::lock(tree, reference, old)?);
            }
        }
        for locked in &trees {
            locked
                .tree
                .check(locked.target, true)
                .with_context(|| locked.target.to_owned())?;
            locked.checkout(candidate)?;
            advanced += 1;
        }
        for &(reference, _) in refs {
            let original = trees
                .iter()
                .find(|t| t.target == reference)
                .map(|t| &t.tree);
            ensure!(
                find(root, reference, require_root)?.as_ref() == original,
                "The worktrees for {reference} changed. Inspect the target and retry."
            );
        }
        for locked in &trees {
            locked.verify_candidate(candidate)?;
            locked.publish_index()?;
        }
        writeln!(input, "commit")?;
        response.clear();
        output.read_line(&mut response)?;
        ensure!(
            response.trim_end() == "commit: ok",
            "Git could not commit the promotion."
        );
        Ok(())
    })();
    // A second checkout can fail, e.g. staging has a local file that main
    // does not. Keep the locks while reversing our successful checkouts.
    let mut recovery = Vec::new();
    if result.is_err() {
        for locked in trees[..advanced].iter().rev() {
            match tip(root, locked.target) {
                Ok(head) if head == *candidate => continue,
                Ok(head)
                    if head == *locked.base
                        && locked
                            .checkout(locked.base)
                            .and_then(|_| locked.publish_index())
                            .is_ok() => {}
                _ => recovery.push(locked.tree.root.display().to_string()),
            }
        }
    }
    drop(input);
    let status = child.wait()?;
    if !recovery.is_empty() {
        return result.with_context(|| {
            format!(
                "Could not safely restore the following worktrees. Inspect them manually: {}",
                recovery.join(", ")
            )
        });
    }
    result?;
    ensure!(status.success(), "Git could not confirm the promotion.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_result::checked;

    fn repository() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = |args: &[&str]| checked(git::command(root).args(args)).unwrap();
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.name", "Fixture"]);
        run(&["config", "user.email", "fixture@example.test"]);
        fs::write(root.join("tracked"), "original").unwrap();
        run(&["add", "tracked"]);
        run(&["commit", "-qm", "base"]);
        dir
    }

    #[test]
    fn safe_checkout_refuses_an_edit_after_the_last_cleanliness_check() {
        let dir = repository();
        let root = dir.path();
        let run = |args: &[&str]| checked(git::command(root).args(args)).unwrap();
        run(&["switch", "-qc", "result"]);
        fs::write(root.join("tracked"), "candidate").unwrap();
        run(&["commit", "-qam", "result"]);
        run(&["switch", "-q", "main"]);
        let target = "refs/heads/main";
        let base = tip(root, target).unwrap();
        let candidate = tip(root, "refs/heads/result").unwrap();
        let tree = find(root, target, false).unwrap().unwrap();
        let locked = LockedCheckout::lock(tree, target, &base).unwrap();
        locked.tree.check(target, true).unwrap();
        fs::write(root.join("tracked"), "late local edit").unwrap();
        assert!(locked.checkout(&candidate).is_err());
        assert_eq!(
            fs::read_to_string(root.join("tracked")).unwrap(),
            "late local edit"
        );
        assert_eq!(tip(root, target).unwrap(), base);
        assert_eq!(run(&["show", ":tracked"]).stdout, b"original");
    }

    #[test]
    fn incomplete_detached_worktree_still_reserves_a_branch_during_rebase_or_bisect() {
        let dir = repository();
        let root = dir.path();
        let target = "refs/heads/main";
        checked(git::command(root).args([
            "worktree",
            "add",
            "-q",
            "--detach",
            "--lock",
            "incomplete",
        ]))
        .unwrap();
        let linked = root.join("incomplete");
        let admin = git_directory(&linked).unwrap();
        fs::remove_file(linked.join(".git")).unwrap();
        preflight(root, target, true).unwrap();
        for (marker, branch) in [
            ("rebase-merge/head-name", "refs/heads/main\n"),
            ("BISECT_START", "main\n"),
        ] {
            let path = admin.join(marker);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, branch).unwrap();
            let reason = preflight(root, target, true).unwrap_err();
            assert!(format!("{reason:#}").contains("Git operation"));
            preflight(root, "refs/heads/other", false).unwrap();
            fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn broken_target_checkout_reports_the_path_and_keeps_the_branch_unchanged() {
        let dir = repository();
        let root = dir.path();
        let target = "refs/heads/main";
        let base = tip(root, target).unwrap();
        let run = |args: &[&str]| checked(git::command(root).args(args)).unwrap();
        run(&["switch", "-qc", "result"]);
        run(&["commit", "--allow-empty", "-qm", "candidate"]);
        let candidate = tip(root, "refs/heads/result").unwrap();
        run(&["worktree", "add", "-q", "--lock", "broken", "main"]);
        fs::remove_file(root.join("broken/.git")).unwrap();
        let err = promote(root, &[(target, &base)], &candidate, None, false).unwrap_err();
        let reason = format!("{err:#}");
        assert!(
            reason.contains(target) && reason.contains("broken") && reason.contains("repair"),
            "{reason}"
        );
        assert_eq!(tip(root, target).unwrap(), base);
    }

    #[test]
    fn unreadable_index_identifies_the_failed_git_check() {
        let dir = repository();
        let root = dir.path();
        fs::write(root.join(".git/index"), "corrupt index").unwrap();
        let err = preflight(root, "refs/heads/main", true).unwrap_err();
        let reason = format!("{err:#}");
        assert!(
            reason.contains("git ls-files") && reason.contains("retry"),
            "{reason}"
        );
        assert!(!reason.contains("core or storage unavailable"));
    }

    #[test]
    fn operation_markers_also_protect_temporarily_detached_branches() {
        let dir = repository();
        let root = dir.path();
        let target = "refs/heads/main";
        for marker in [
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "BISECT_LOG",
            "REBASE_HEAD",
        ] {
            let path = root.join(".git").join(marker);
            fs::write(&path, "").unwrap();
            assert!(
                preflight(root, target, false)
                    .unwrap_err()
                    .to_string()
                    .contains("Git operation")
            );
            fs::remove_file(path).unwrap();
        }
        checked(git::command(root).args(["switch", "--detach"])).unwrap();
        preflight(root, target, false).unwrap();
        for (marker, branch) in [
            ("BISECT_START", "main\n"),
            ("rebase-merge/head-name", "refs/heads/main\n"),
            ("rebase-apply/head-name", "refs/heads/main\n"),
        ] {
            let path = root.join(".git").join(marker);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, branch).unwrap();
            assert!(
                preflight(root, target, false)
                    .unwrap_err()
                    .to_string()
                    .contains("Git operation")
            );
            preflight(root, "refs/heads/other", false).unwrap();
            fs::remove_file(path).unwrap();
        }
    }
}
