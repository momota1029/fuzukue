//! A topic owns a branch and a separate witness ref. The witness name binds
//! the original parent branch and fork point, its value must track the branch
//! tip exactly. Git updates the pair atomically with compare-and-swap.
use super::{check_path, fetch, git, identify, run, Change, Source, Workspace};
use anyhow::{bail, ensure, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Seek, Write},
    path::{Path, PathBuf},
    process::Stdio,
};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Topic {
    id: String,
    branch: String,
    witness: String,
    pub(super) head: String,
}

fn parent(root: &Path) -> Result<(PathBuf, Source)> {
    ensure!(root.symlink_metadata()?.is_dir(), "作業先が変わりました");
    let root = root.canonicalize()?;
    let source = identify(&root)?;
    ensure!(
        source.branch.starts_with("refs/heads/")
            && !source.branch.starts_with("refs/heads/fuzukue/team-"),
        "話題の作業先には元のブランチを選んでください"
    );
    Ok((root, source))
}

fn input(text: &str) -> Result<Stdio> {
    let mut file = tempfile::tempfile()?;
    file.write_all(text.as_bytes())?;
    file.rewind()?;
    Ok(file.into())
}

fn ancestor(root: &Path, base: &str, head: &str) -> Result<()> {
    run(git(root).args(["merge-base", "--is-ancestor", base, head]))
        .context("分岐点からの履歴が変わりました。元のブランチと話題の履歴を確認してください")?;
    Ok(())
}

impl Topic {
    fn initial(source: &Source, id: &str) -> Result<Self> {
        ensure!(
            id.len() == 32 && id.bytes().all(|b| b.is_ascii_alphanumeric()),
            "話題の識別子が不正です"
        );
        Ok(Self {
            id: id.into(),
            branch: format!("refs/heads/fuzukue/team-{id}"),
            witness: format!(
                "refs/fuzukue/topics/{id}/{}/{}",
                fuzukue_v3::stamp(&source.branch),
                source.head
            ),
            head: source.head.clone(),
        })
    }

    fn read(root: &Path, source: &Source, id: &str) -> Result<Option<Self>> {
        let mut topic = Self::initial(source, id)?;
        let prefix = format!("refs/fuzukue/topics/{id}");
        let refs = run(git(root).args([
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(symref)",
            &topic.branch,
            &prefix,
        ]))?;
        let mut branch = None;
        let mut witness = None;
        for line in refs.lines() {
            let mut fields = line.split('\0');
            let name = fields.next().context("Git の参照が不正です")?;
            let oid = fields.next().context("Git の参照が不正です")?;
            ensure!(
                fields.next() == Some(""),
                "話題の参照が別のブランチを指しています"
            );
            if name == topic.branch {
                branch = Some(oid);
            } else {
                ensure!(
                    witness.replace((name, oid)).is_none(),
                    "話題の管理情報が重複しています"
                );
            }
        }
        let (tip, marker) = match (branch, witness) {
            (None, None) => return Ok(None),
            (Some(tip), Some((name, saved))) if tip == saved => (tip, name),
            _ => bail!("話題ブランチが外部で変更されたか、同名のブランチが存在します"),
        };
        let (expected, _) = topic.witness.rsplit_once('/').unwrap();
        let (actual, base) = marker
            .rsplit_once('/')
            .context("話題の管理情報が不正です")?;
        ensure!(
            actual == expected
                && base.len() == source.head.len()
                && base.bytes().all(|b| b.is_ascii_hexdigit()),
            "分岐元のブランチが異なります"
        );
        ancestor(root, base, &source.head)?;
        ancestor(root, base, tip)?;
        topic.head = tip.into();
        topic.witness = marker.into();
        Ok(Some(topic))
    }

    fn available(&self, root: &Path) -> Result<()> {
        let list = run(git(root).args(["worktree", "list", "--porcelain", "-z"]))?;
        ensure!(
            !list
                .split('\0')
                .any(|field| field.strip_prefix("branch ") == Some(&self.branch)),
            "この話題ブランチは別の作業ツリーで使用中です"
        );
        Ok(())
    }

    pub(super) fn confirm(&self, root: &Path, source: &Source) -> Result<()> {
        ensure!(
            Self::read(root, source, &self.id)?.as_ref() == Some(self),
            "話題ブランチが更新されました。最新の状態を確認してください"
        );
        self.available(root)
    }

    fn update(
        &self,
        root: &Path,
        source: &Source,
        previous: Option<&str>,
        next: &str,
    ) -> Result<()> {
        // Never follow symbolic refs to an unrelated branch. A pre-existing
        // unmanaged branch cannot be adopted, even if it points to HEAD.
        let mut transaction = format!("verify {} {}\n", source.branch, source.head);
        for name in [&self.branch, &self.witness] {
            let sym = git(root)
                .args(["symbolic-ref", "-q", name])
                .output()?
                .status;
            ensure!(sym.code() == Some(1), "話題の参照が不正です");
            transaction.push_str(&match previous {
                Some(old) => format!("update {name} {next} {old}\n"),
                None => format!("create {name} {next}\n"),
            });
        }
        self.available(root)?;
        run(git(root)
            .args(["update-ref", "--no-deref", "--stdin"])
            .stdin(input(&transaction)?))
        .context("話題ブランチを更新できません。最新の状態を確認してください")?;
        Ok(())
    }

    pub(super) fn publish(&self, workspace: &Workspace, merged: &str) -> Result<()> {
        let root = &workspace.root;
        let current = identify(root)?;
        // Normal parent commits are fine, switching branches or replacing
        // the worktree during a job is not.
        let mut expected = workspace.source.clone();
        expected.head.clone_from(&current.head);
        ensure!(current == expected, "作業先のブランチが変わりました");
        ancestor(root, &workspace.source.head, &current.head)?;
        self.confirm(root, &current)?;

        // Copy only the verified result and its new objects. No fetch into
        // the live repository, no remote, no worker index or intermediate
        // commits and no changes to FETCH_HEAD or shallow boundaries.
        let scratch = workspace.scratch.path();
        let next = run(git(scratch).args([
            "commit-tree",
            &format!("{merged}^{{tree}}"),
            "-p",
            &self.head,
            "-m",
            &format!("fuzukue: update team-{}", self.id),
        ]))?;
        let pack = tempfile::NamedTempFile::new_in(scratch)?;
        run(git(scratch)
            .args(["pack-objects", "--stdout", "--revs"])
            .stdin(input(&format!("{next}\n^{}\n", self.head))?)
            .stdout(pack.reopen()?))?;
        run(git(root)
            .args(["unpack-objects", "-q", "--strict"])
            .stdin(pack.reopen()?))?;
        ensure!(identify(root)? == current, "作業先が変わりました");
        self.update(root, &current, Some(&self.head), &next)
    }
}

impl Workspace {
    /// A topic starts from committed content only. Local uncommitted work
    /// never enters a worker checkout and cannot be overwritten on publish.
    pub(crate) fn new_topic(root: &Path, id: &str) -> Result<Self> {
        let (root, source) = parent(root)?;
        let topic = match Topic::read(&root, &source, id)? {
            Some(topic) => {
                topic.available(&root)?;
                topic
            }
            None => {
                let topic = Topic::initial(&source, id)?;
                topic.update(&root, &source, None, &source.head)?;
                topic
            }
        };
        Self::open(root, source, Some(topic))
    }

    // An earlier import may still be unstaged. No-op only when every path,
    // including additions and deletions, already matches the proposed tree.
    pub(super) fn already_imported(
        &self,
        tree: &str,
        paths: &BTreeMap<&str, Change>,
    ) -> Result<bool> {
        for (path, change) in paths {
            if check_path(&self.root, path, *change == Change::Delete).is_err() {
                return Ok(false);
            }
        }
        let changed = self.working_changes(tree)?;
        Ok(!changed
            .split_terminator('\0')
            .any(|path| paths.contains_key(path)))
    }
}

/// The exact revision the desktop must present again on explicit import.
pub fn topic_head(root: &Path, id: &str) -> Result<Option<String>> {
    let (root, source) = parent(root)?;
    Ok(Topic::read(&root, &source, id)?.map(|topic| topic.head))
}

// Unstaged imports are commonly committed as a squash. Use a later topic
// revision as a base only if *all* its changes are present in the parent's
// committed tree. Never infer acceptance from dirty files or index entries.
fn integration_base(root: &Path, parent: &str, tip: &str) -> Result<String> {
    let fork = run(git(root).args(["merge-base", parent, tip]))?;
    if fork == parent || fork == tip {
        return Ok(fork);
    }
    let paths = |a: &str, b: &str| {
        run(git(root).args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--name-only",
            "-z",
            a,
            b,
            "--",
        ]))
    };
    let commits = run(git(root).args(["rev-list", "--first-parent", tip, "--not", &fork]))?;
    for candidate in commits.lines() {
        let touched = paths(&fork, candidate)?;
        if touched.is_empty() {
            continue;
        }
        let touched: BTreeSet<_> = touched.split_terminator('\0').collect();
        if !paths(parent, candidate)?
            .split_terminator('\0')
            .any(|name| touched.contains(name))
        {
            return Ok(candidate.into());
        }
    }
    Ok(fork)
}

/// Apply only the reviewed topic revision to its original checkout, leaving
/// staging and committing entirely to the owner of the parent branch.
pub fn integrate_topic(root: &Path, id: &str, expected: &str) -> Result<String> {
    let (root, source) = parent(root)?;
    let topic = Topic::read(&root, &source, id)?.context("話題ブランチが見つかりません")?;
    ensure!(
        topic.head == expected,
        "話題の先端が変わりました。取り込み内容を確認してください"
    );
    topic.available(&root)?;
    let base = integration_base(&root, &source.head, &topic.head)?;
    if base == topic.head {
        topic.confirm(&root, &source)?;
        return Ok(String::new());
    }
    let mut workspace = Workspace::open(root, source, None)?;
    let dir = workspace.scratch.path();
    let current = &workspace.source.head;
    let tree = if base == *current {
        fetch(dir, &workspace.root, &[&topic.head])?;
        topic.head.clone()
    } else {
        fetch(dir, &workspace.root, &[&base, &topic.head])?;
        // Use two synthetic children of the selected base. This keeps the
        // three-way merge inside the disposable repo, even on Git 2.38
        // where merge-tree has no --merge-base and snapshots are shallow.
        let child = |commit: &str| {
            run(git(dir).args([
                "commit-tree",
                &format!("{commit}^{{tree}}"),
                "-p",
                &base,
                "-m",
                "import",
            ]))
        };
        let left = child(current)?;
        let right = child(&topic.head)?;
        run(git(dir).args(["merge-tree", "--write-tree", "--no-messages", &left, &right]))
            .context("分岐元の変更と競合しました。元の作業先は変更していません")?
    };
    workspace.merged = Some(tree);
    workspace.apply_checked(Some(&topic))
}

#[cfg(test)]
mod tests;
