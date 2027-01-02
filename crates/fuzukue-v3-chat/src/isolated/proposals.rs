//! Keep each worker snapshot until promotion. Reviews and reruns see a new
//! checkout of a private commit, never the working directory of another role.
use super::{git, run, snapshot, Workspace};
use anyhow::{bail, ensure, Context, Result};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

impl Workspace {
    fn capture_copy(&self, copy: &TempDir, base: &str) -> Result<String> {
        ensure!(
            copy.path().symlink_metadata()?.is_dir(),
            "担当の作業先が変わりました"
        );
        let work = copy.path().canonicalize()?;
        // Do not trust worker Git config, refs, index, staged edits or hooks.
        run(self.scratch(&work)?.args(["read-tree", base]))?;
        run(self.scratch(&work)?.args(["add", "--all", "--", "."]))?;
        let tree = run(self.scratch(&work)?.arg("write-tree"))?;
        self.commit(&tree)
    }

    pub(crate) fn capture(&mut self, index: usize) -> Result<()> {
        let copy = self
            .workers
            .get_mut()
            .unwrap()
            .remove(&index)
            .context("担当の作業先がありません")?;
        let id = self.capture_copy(&copy, self.baseline())?;
        if !self.stat(&id)?.is_empty() {
            self.proposals.insert(index, id);
        }
        Ok(())
    }

    pub(crate) fn integrate(&mut self, index: usize) -> Result<()> {
        ensure!(!self.failed, "統合を中止しました");
        let Some(candidate) = self.proposals.get(&index) else {
            return Ok(());
        };
        self.failed = true;
        self.merged = Some(if let Some(previous) = &self.merged {
            // Merge-tree also returns a tree for a conflicting merge. Its text
            // conflicts contain Git's markers. A repair must resolve every one.
            let out = git(self.scratch.path())
                .args([
                    "merge-tree",
                    "--write-tree",
                    "--name-only",
                    "--no-messages",
                    "-z",
                    previous,
                    candidate,
                ])
                .output()?;
            ensure!(
                out.status.success() || out.status.code() == Some(1),
                "Git 2.38 以降の merge-tree が必要です"
            );
            let result = String::from_utf8(out.stdout)?;
            let mut fields = result.split_terminator('\0');
            let tree = fields.next().context("Git の統合結果がありません")?;
            ensure!(
                tree.len() == self.baseline().len() && tree.bytes().all(|b| b.is_ascii_hexdigit()),
                "Git の統合結果が不正です"
            );
            let commit = self.commit(tree)?;
            if !out.status.success() {
                let paths: BTreeSet<_> = fields
                    .take_while(|n| !n.is_empty())
                    .map(String::from)
                    .collect();
                let names = paths.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
                if !paths.is_empty() {
                    self.conflict = Some((commit, paths));
                }
                bail!("担当間で変更が競合しました。作業先は変更していません。{names}");
            }
            commit
        } else {
            candidate.clone()
        });
        self.failed = false;
        Ok(())
    }

    fn latest(&self) -> &str {
        self.conflict
            .as_ref()
            .map(|(id, _)| id.as_str())
            .or(self.merged.as_deref())
            .unwrap_or(self.baseline())
    }

    pub(crate) fn conflicts(&self) -> Option<Vec<String>> {
        self.conflict
            .as_ref()
            .map(|(_, names)| names.iter().cloned().collect())
    }

    pub(crate) fn original_checkout(&self) -> Result<TempDir> {
        let id = self.baseline();
        let copy = snapshot(self.scratch.path(), id)?;
        run(git(copy.path()).args(["checkout", "-q", "--detach", id]))?;
        Ok(copy)
    }
    pub(crate) fn checkout(&self) -> Result<TempDir> {
        let id = self.latest();
        let copy = snapshot(self.scratch.path(), id)?;
        run(git(copy.path()).args(["checkout", "-q", "--detach", id]))?;
        // Do not auto-resolve binary, rename/delete or symlink conflicts.
        if let Some((_, paths)) = &self.conflict {
            for name in paths {
                let root = copy.path().canonicalize()?;
                super::check_path(&root, name, false)?;
                let file = root.join(name);
                ensure!(
                    file.metadata()?.len() <= 512 * 1024,
                    "競合ファイルが大きすぎます"
                );
                let data = fs::read_to_string(file)?;
                ensure!(
                    data.lines().any(|s| s.starts_with("<<<<<<< "))
                        && data.lines().any(|s| s.starts_with(">>>>>>> ")),
                    "テキスト以外の競合は自動修復できません"
                );
            }
        }
        Ok(copy)
    }

    pub(crate) fn revise(&mut self, copy: TempDir) -> Result<()> {
        let id = self.capture_copy(&copy, self.latest())?;
        let paths = run(git(self.scratch.path()).args([
            "diff",
            "--no-renames",
            "--name-only",
            "-z",
            self.latest(),
            &id,
            "--",
        ]))?;
        ensure!(!paths.is_empty(), "修正担当から変更がありませんでした");
        if let Some((_, names)) = &self.conflict {
            let touched: BTreeSet<_> = paths.split_terminator('\0').map(String::from).collect();
            ensure!(&touched == names, "競合ファイルだけを修正してください");
            for name in names {
                let root = copy.path().canonicalize()?;
                super::check_path(&root, name, false)?;
                let file = root.join(name);
                ensure!(
                    file.metadata()?.len() <= 512 * 1024,
                    "競合ファイルが大きすぎます"
                );
                let data = fs::read_to_string(file)?;
                ensure!(
                    !data.trim().is_empty()
                        && !data.lines().any(|s| ["<<<<<<<", "=======", ">>>>>>>"]
                            .iter()
                            .any(|m| s.starts_with(m))),
                    "競合の印が残っています"
                );
            }
        }
        self.conflict = None;
        self.failed = false;
        self.merged = Some(id);
        Ok(())
    }

    pub(crate) fn diff_check(&self) -> Result<()> {
        run(git(self.scratch.path()).args([
            "diff",
            "--check",
            "--no-ext-diff",
            "--no-textconv",
            self.baseline(),
            self.latest(),
            "--",
        ]))
        .context("Git の差分検査で問題が見つかりました")?;
        Ok(())
    }

    pub(crate) fn review_diff(&self) -> Result<String> {
        const LIMIT: u64 = 192 * 1024;
        let patch = tempfile::NamedTempFile::new_in(self.scratch.path())?;
        run(git(self.scratch.path())
            .args([
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                self.baseline(),
                self.latest(),
                "--",
            ])
            .stdout(patch.reopen()?))?;
        ensure!(
            patch.as_file().metadata()?.len() <= LIMIT,
            "レビューできる差分は 192 KiB までです"
        );
        let diff = fs::read_to_string(patch.path())?;
        ensure!(
            !diff.lines().any(|line| line.starts_with("Binary files ")),
            "バイナリ差分の自動レビューはできません"
        );
        Ok(diff)
    }

    // Determine the test harness from the original revision, before workers
    // could add new entrypoints. The verifier never accepts a shell command.
    pub(crate) fn original_files(&self) -> Result<Vec<String>> {
        let paths = run(git(self.scratch.path()).args([
            "ls-tree",
            "-r",
            "--name-only",
            "-z",
            self.baseline(),
            "--",
        ]))?;
        Ok(paths.split_terminator('\0').map(String::from).collect())
    }

    pub(crate) fn preserve(&mut self, dir: &Path) -> Result<Option<PathBuf>> {
        let pending: Vec<_> = self.workers.get_mut().unwrap().keys().copied().collect();
        for i in pending {
            // Salvage other workers even if a crashed one lost its checkout.
            let _ = self.capture(i);
        }
        if self.proposals.is_empty() && self.merged.is_none() {
            return Ok(None);
        }
        fs::create_dir_all(dir)?;
        let mut builder = tempfile::Builder::new();
        builder.prefix("pending-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let saved = builder.tempdir_in(dir)?;
        fs::write(
            saved.path().join("base.txt"),
            format!("{}\n", self.baseline()),
        )?;
        let export = |name: String, id: &str| -> Result<()> {
            let patch = fs::File::create_new(saved.path().join(name))?;
            run(git(self.scratch.path())
                .args([
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    "--binary",
                    "--full-index",
                    self.baseline(),
                    id,
                    "--",
                ])
                .stdout(patch))?;
            Ok(())
        };
        for (i, id) in &self.proposals {
            export(format!("worker-{}.patch", i + 1), id)?;
        }
        if !self.failed {
            if let Some(id) = &self.merged {
                export("integrated.patch".into(), id)?;
            }
        }
        Ok(Some(saved.keep()))
    }
}
