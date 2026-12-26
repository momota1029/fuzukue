//! Parallel edits share only an immutable Git commit. The integration repository,
//! indices and worker checkouts are disposable. The user's branch stays put.
use anyhow::{bail, ensure, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
};
use tempfile::TempDir;
mod proposals;

pub(crate) struct Workspace {
    areas: Vec<String>,
    root: PathBuf,
    source: Source,
    scratch: TempDir,
    workers: Mutex<BTreeMap<usize, TempDir>>,
    proposals: BTreeMap<usize, String>,
    conflict: Option<(String, BTreeSet<String>)>,
    merged: Option<String>,
    failed: bool,
}

#[derive(Debug, Eq, PartialEq)]
struct Source {
    git_dir: PathBuf,
    head: String,
    branch: String,
    #[cfg(unix)]
    key: (u64, u64),
    #[cfg(windows)]
    created: std::time::SystemTime,
}

fn git(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir).stdin(Stdio::null()).env_clear();
    // In particular do not inherit credentials, GIT_DIR or GIT_INDEX_FILE.
    for name in [
        "PATH",
        "SystemRoot",
        "TEMP",
        "TMP",
        "TMPDIR",
        "LANG",
        "LC_ALL",
    ] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "")
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.longpaths=true",
            "-c",
            "core.protectNTFS=true",
            "-c",
            "core.protectHFS=true",
            "-c",
            "color.ui=false",
            "-c",
            "core.quotePath=false",
            "-c",
            "user.name=fuzukue",
            "-c",
            "user.email=worker@localhost",
        ]);
    cmd
}

fn run(cmd: &mut Command) -> Result<String> {
    let result = cmd.output().context("Git を起動できません")?;
    ensure!(
        result.status.success(),
        "Git: {}",
        String::from_utf8_lossy(&result.stderr)
            .trim()
            .chars()
            .take(512)
            .collect::<String>()
    );
    Ok(String::from_utf8(result.stdout)?
        .trim_end_matches(['\r', '\n'])
        .to_owned())
}

// Git for Windows expects plain drive paths in GIT_WORK_TREE and local URLs.
fn native(path: &Path) -> Result<&str> {
    let s = path.to_str().context("作業先のパスを読み取れません")?;
    #[cfg(windows)]
    let s = s.strip_prefix(r"\\?\").unwrap_or(s);
    Ok(s)
}

fn identify(root: &Path) -> Result<Source> {
    let id = run(git(root).args([
        "rev-parse",
        "--show-toplevel",
        "--absolute-git-dir",
        "HEAD",
        "--symbolic-full-name",
        "HEAD",
    ]))
    .context("コミットのある Git リポジトリを選んでください")?;
    let fields: Vec<_> = id.lines().collect();
    let [top, git_dir, head, branch] = fields.as_slice() else {
        bail!("作業先の Git 情報を読み取れません")
    };
    ensure!(
        Path::new(top).canonicalize()? == root
            && matches!(head.len(), 40 | 64)
            && head.bytes().all(|b| b.is_ascii_hexdigit()),
        "作業先に Git リポジトリのルートを選んでください"
    );
    let git_dir = Path::new(git_dir).canonicalize()?;
    ensure!(
        !git_dir.join("index.lock").try_exists()?,
        "Git の操作が進行中です"
    );
    Ok(Source {
        git_dir,
        head: head.to_string(),
        branch: branch.to_string(),
        #[cfg(unix)]
        key: {
            use std::os::unix::fs::MetadataExt;
            let meta = root.metadata()?;
            (meta.dev(), meta.ino())
        },
        #[cfg(windows)]
        created: root.metadata()?.created()?,
    })
}

// Fetch a single revision from a local path. No shared objects, remote URL,
// hooks, credentials or links back to the source checkout in a worker's .git.
fn snapshot(from: &Path, head: &str) -> Result<TempDir> {
    let copy = tempfile::Builder::new().prefix("fuzukue-job-").tempdir()?;
    let dir = copy.path();
    ensure!(
        !dir.canonicalize()?.starts_with(from),
        "一時フォルダが作業先に含まれています"
    );
    let format = if head.len() == 64 { "sha256" } else { "sha1" };
    run(git(dir).args([
        "init",
        "-q",
        "--template=",
        &format!("--object-format={format}"),
    ]))?;
    run(git(dir).env("GIT_ALLOW_PROTOCOL", "file").args([
        "fetch",
        "-q",
        "--no-tags",
        "--no-write-fetch-head",
        "--depth=1",
        "--no-recurse-submodules",
        "--",
        native(from)?,
        head,
    ]))?;
    run(git(dir).args(["update-ref", "HEAD", head]))?;
    Ok(copy)
}

// Check every live path, including ignored/untracked entries absent from the
// index. Reject directory/file conversions and links (including junctions)
// before writing any part of a patch.
fn check_path(root: &Path, name: &str, new: bool) -> Result<()> {
    let mut path = root.to_owned();
    let mut parts = name.split('/').peekable();
    while let Some(part) = parts.next() {
        ensure!(
            !matches!(part, "" | "." | "..")
                && !part.eq_ignore_ascii_case(".git")
                && !part.contains(['\\', ':']),
            "統合できないパスです。{name}"
        );
        path.push(part);
        match path.symlink_metadata() {
            Ok(meta) => {
                let valid = if parts.peek().is_some() {
                    meta.is_dir()
                } else {
                    !new && meta.is_file()
                };
                ensure!(
                    valid && path.canonicalize()? == path,
                    "作業中に変更されました。{name}"
                );
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && new => (),
            Err(e) => return Err(e).with_context(|| format!("作業中に変更されました。{name}")),
        }
    }
    Ok(())
}

impl Workspace {
    pub(crate) fn new(root: &Path) -> Result<Self> {
        ensure!(root.symlink_metadata()?.is_dir(), "作業先が変わりました");
        let root = root.canonicalize()?;
        let source = identify(&root)?;
        ensure!(
            run(git(&root).args([
                "status",
                "--porcelain",
                "-z",
                "--untracked-files=normal",
                "--ignore-submodules=none"
            ]))?
            .is_empty(),
            "並列開発の前に作業先の変更と未追跡ファイルを整理してください"
        );
        let scratch = snapshot(&root, &source.head)?;
        Ok(Self {
            root,
            source,
            scratch,
            areas: vec![],
            workers: Default::default(),
            proposals: Default::default(),
            conflict: None,
            merged: None,
            failed: false,
        })
    }

    pub(crate) fn fork(&self, index: usize) -> Result<PathBuf> {
        let copy = snapshot(self.scratch.path(), &self.source.head)?;
        let dir = copy.path().canonicalize()?;
        run(git(&dir).args(["checkout", "-q", "--detach", &self.source.head]))?;
        let mut workers = self.workers.lock().unwrap();
        ensure!(!workers.contains_key(&index), "担当が重複しています");
        workers.insert(index, copy);
        Ok(dir)
    }

    fn scratch(&self, work: &Path) -> Result<Command> {
        let mut cmd = git(work);
        cmd.env("GIT_DIR", self.scratch.path().join(".git"))
            .env("GIT_WORK_TREE", native(work)?);
        Ok(cmd)
    }

    fn stat(&self, tree: &str) -> Result<String> {
        run(git(self.scratch.path()).args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--stat=96,64,30",
            &self.source.head,
            tree,
            "--",
        ]))
    }

    fn commit(&self, tree: &str) -> Result<String> {
        run(git(self.scratch.path()).args([
            "commit-tree",
            tree,
            "-p",
            &self.source.head,
            "-m",
            "worker",
        ]))
    }

    #[cfg(test)]
    fn collect(&mut self, index: usize) -> Result<String> {
        self.capture(index)?;
        self.integrate(index)?;
        self.proposals
            .get(&index)
            .map_or(Ok(String::new()), |id| self.stat(id))
    }

    pub(crate) fn limit(&mut self, areas: Vec<String>) {
        self.areas = areas;
    }

    pub(crate) fn preview(&self) -> Result<String> {
        ensure!(
            !self.failed && self.workers.lock().unwrap().is_empty(),
            "全担当の変更が揃っていません"
        );
        let tree = self.merged.as_ref().unwrap_or(&self.source.head);
        if !self.areas.is_empty() {
            let changed = run(git(self.scratch.path()).args([
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--name-only",
                "-z",
                &self.source.head,
                tree,
                "--",
            ]))?;
            for path in changed.split_terminator('\0') {
                ensure!(
                    self.areas
                        .iter()
                        .any(|area| fuzukue_v3::office::covers(area, path)),
                    "掲示板で指定した担当範囲の外に変更があります。{path}"
                );
            }
        }
        self.stat(tree)
    }

    pub(crate) fn apply(&self) -> Result<String> {
        let stat = self.preview()?;
        let Some(merged) = &self.merged else {
            return Ok(stat);
        };
        let patch = tempfile::NamedTempFile::new_in(self.scratch.path())?;
        let diff = || {
            let mut cmd = git(self.scratch.path());
            cmd.args([
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                &self.source.head,
                merged,
            ]);
            cmd
        };
        run(diff()
            .args(["--binary", "--full-index", "--"])
            .stdout(patch.reopen()?))?;
        let raw = run(diff().args(["--raw", "-z", "--"]))?;
        // Serialize only promotion across concurrent conversations. Allow
        // unrelated in-flight edits while detecting even staged-only changes.
        static APPLY: Mutex<()> = Mutex::new(());
        let _guard = APPLY.lock().unwrap();
        ensure!(
            identify(&self.root)? == self.source,
            "作業先のブランチまたは HEAD が変わりました"
        );
        let mut touched = BTreeSet::new();
        let mut fields = raw.split_terminator('\0');
        while let Some(info) = fields.next() {
            let name = fields.next().context("Git の差分が不正です")?;
            ensure!(
                info.split_whitespace().take(2).all(|mode| matches!(
                    mode.trim_start_matches(':'),
                    "100644" | "100755" | "000000"
                )),
                "リンクやサブモジュールは統合できません。{name}"
            );
            check_path(&self.root, name, info.starts_with(":000000 "))?;
            touched.insert(name);
        }

        let staged = run(git(&self.root).args([
            "diff",
            "--cached",
            "--no-renames",
            "--name-only",
            "-z",
            &self.source.head,
            "--",
        ]))?;
        // Use a fresh temporary index, ignoring assume-unchanged and skip-worktree.
        // git apply --index (even --check) would restore a deleted working file.
        run(self
            .scratch(&self.root)?
            .args(["read-tree", &self.source.head]))?;
        run(self
            .scratch(&self.root)?
            .args(["update-index", "-q", "--refresh"]))?;
        let changed = run(self.scratch(&self.root)?.args([
            "diff-files",
            "--no-renames",
            "--name-only",
            "-z",
            "--",
        ]))?;
        for name in staged
            .split_terminator('\0')
            .chain(changed.split_terminator('\0'))
        {
            ensure!(!touched.contains(name), "作業中に変更されました。{name}");
        }
        let check = |args: &[&str]| -> Result<()> {
            run(self
                .scratch(&self.root)?
                .args(["apply", "--whitespace=nowarn"])
                .args(args)
                .stdin(patch.reopen()?))?;
            Ok(())
        };
        check(&["--check"])?;
        ensure!(identify(&self.root)? == self.source, "作業先が変わりました");
        check(&[])?;
        Ok(stat)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;

    const SOURCE: &str = "zero\none\ntwo\nthree\nfour\n";

    fn repo() -> Result<TempDir> {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        run(git(path).args(["init", "-q", "--template="]))?;
        fs::write(path.join("code"), SOURCE)?;
        fs::write(path.join("other"), "stay\n")?;
        fs::write(path.join(".gitignore"), "*.ignored\n")?;
        run(git(path).args(["add", "."]))?;
        run(git(path).args(["commit", "-qm", "base"]))?;
        Ok(dir)
    }

    #[cfg(unix)]
    pub(crate) fn python_fixture() -> Result<TempDir> {
        let dir = repo()?;
        let path = dir.path();
        fs::write(path.join("answer.py"), "answer = 0\n")?;
        fs::write(path.join("test_answer.py"), "import unittest\nfrom answer import answer\nclass TestAnswer(unittest.TestCase):\n    def test_answer(self): self.assertIn(answer, [3,42])\n")?;
        run(git(path).args(["add", "."]))?;
        run(git(path).args(["commit", "-qm", "test fixture"]))?;
        Ok(dir)
    }

    #[test]
    fn every_file_must_belong_to_the_claim_before_promotion() -> Result<()> {
        let dir = repo()?;
        let mut job = Workspace::new(dir.path())?;
        job.limit(vec!["code".to_owned()]);
        let fork = job.fork(0)?;
        fs::write(fork.join("code"), "permitted")?;
        fs::write(fork.join("code2"), "outside")?;
        job.collect(0)?;
        assert!(job.preview().is_err());
        assert!(job.apply().is_err());
        assert_eq!(fs::read_to_string(dir.path().join("code"))?, SOURCE);
        assert!(!dir.path().join("code2").exists());
        Ok(())
    }

    #[test]
    fn same_file_new_binary_commits_and_cleanup() -> Result<()> {
        let dir = repo()?;
        let mut job = Workspace::new(dir.path())?;
        // identify expects the canonical root used by Workspace. The
        // system temp path may be an alias or lack the Windows prefix.
        let root = &dir.path().canonicalize()?;
        let before = identify(root)?;
        let index = fs::read(root.join(".git/index"))?;
        let a = job.fork(0)?;
        let b = job.fork(1)?;
        let c = job.fork(2)?;
        assert_eq!(fs::read_to_string(a.join("code"))?, SOURCE);
        assert!(run(git(&a).arg("remote"))?.is_empty());
        assert!(a.join(".git").is_dir());
        assert!(!a.join(".git/objects/info/alternates").exists());
        fs::write(a.join("code"), SOURCE.replace("zero", "0"))?;
        run(git(&a).args(["commit", "-qam", "edit"]))?;
        fs::write(a.join("new file"), [0, 255, 1, 2])?;
        fs::write(b.join("code"), SOURCE.replace("four", "4"))?;
        fs::remove_file(b.join("other"))?;
        fs::write(c.join("generated.ignored"), "ignored")?;
        assert!(job.collect(0)?.contains("new file"));
        assert!(job.collect(1)?.contains("other"));
        assert!(job.collect(2)?.is_empty());
        assert!(!a.exists() && !b.exists() && !c.exists());
        assert_eq!(fs::read_to_string(root.join("code"))?, SOURCE);
        assert!(!root.join("new file").exists());
        assert!(job.preview()?.contains("code"));
        assert!(job.apply()?.contains("new file"));
        assert_eq!(
            fs::read_to_string(root.join("code"))?,
            "0\none\ntwo\nthree\n4\n"
        );
        assert_eq!(fs::read(root.join("new file"))?, [0, 255, 1, 2]);
        assert!(!root.join("other").exists());
        assert!(!root.join("generated.ignored").exists());
        assert_eq!(identify(root)?, before);
        assert_eq!(fs::read(root.join(".git/index"))?, index);
        Ok(())
    }

    #[test]
    fn conflict_or_unfinished_worker_cannot_publish_any_changes() -> Result<()> {
        let dir = repo()?;
        let root = dir.path();
        let mut job = Workspace::new(root)?;
        let a = job.fork(0)?;
        let b = job.fork(1)?;
        fs::write(a.join("extra"), "from a")?;
        fs::write(a.join("code"), "A\n")?;
        fs::write(b.join("code"), "B\n")?;
        job.collect(0)?;
        assert!(job.preview().is_err());
        assert!(job.collect(1).unwrap_err().to_string().contains("code"));
        assert!(job.apply().is_err());
        assert_eq!(fs::read_to_string(root.join("code"))?, SOURCE);
        assert!(!root.join("extra").exists());
        Ok(())
    }

    #[test]
    fn disjoint_conversations_can_land_without_overwriting_each_other() -> Result<()> {
        let dir = repo()?;
        let root = dir.path();
        let mut first = Workspace::new(root)?;
        let mut second = Workspace::new(root)?;
        let mut third = Workspace::new(root)?;
        for (job, name, body) in [
            (&mut first, "code", "A"),
            (&mut second, "other", "B"),
            (&mut third, "code", "C"),
        ] {
            fs::write(job.fork(0)?.join(name), body)?;
            job.collect(0)?;
        }
        first.apply()?;
        second.apply()?;
        assert!(third.apply().is_err());
        assert_eq!(fs::read_to_string(root.join("code"))?, "A");
        assert_eq!(fs::read_to_string(root.join("other"))?, "B");
        Ok(())
    }

    #[test]
    fn reject_wrong_root_dirty_start_and_live_changes() -> Result<()> {
        let dir = repo()?;
        let root = dir.path();
        fs::create_dir(root.join("inside"))?;
        assert!(Workspace::new(&root.join("inside")).is_err());
        fs::write(root.join("new"), "untracked")?;
        assert!(Workspace::new(root).is_err());
        fs::remove_file(root.join("new"))?;
        for mutation in ["stage", "delete", "add", "advance"] {
            let dir = repo()?;
            let root = dir.path();
            let mut job = Workspace::new(root)?;
            let work = job.fork(0)?;
            fs::write(work.join("code"), "proposal\n")?;
            fs::write(work.join("other"), "also proposed")?;
            fs::write(work.join("new"), "created")?;
            job.collect(0)?;
            match mutation {
                "stage" => {
                    fs::write(root.join("code"), "staged")?;
                    run(git(root).args(["add", "code"]))?;
                    fs::write(root.join("code"), SOURCE)?;
                }
                "delete" => fs::remove_file(root.join("code"))?,
                "add" => fs::write(root.join("new"), "my file")?,
                _ => {
                    run(git(root).args(["commit", "-qm", "advance", "--allow-empty"]))?;
                }
            }
            let state = run(git(root).args(["status", "--porcelain"]))?;
            assert!(job.apply().is_err(), "{mutation}");
            assert_eq!(run(git(root).args(["status", "--porcelain"]))?, state);
            assert_eq!(fs::read_to_string(root.join("other"))?, "stay\n");
            if mutation == "add" {
                assert_eq!(fs::read_to_string(root.join("new"))?, "my file");
            }
        }
        Ok(())
    }

    #[test]
    fn never_replace_an_ignored_file_or_follow_a_new_live_link() -> Result<()> {
        let dir = repo()?;
        let root = dir.path();
        let ignored = root.join("secret.ignored");
        fs::write(&ignored, "local")?;
        let mut job = Workspace::new(root)?;
        let work = job.fork(0)?;
        assert!(!work.join("secret.ignored").exists());
        fs::remove_file(work.join(".gitignore"))?;
        fs::write(work.join("secret.ignored"), "generated")?;
        job.collect(0)?;
        assert!(job.apply().is_err());
        assert_eq!(fs::read_to_string(ignored)?, "local");
        assert!(root.join(".gitignore").exists());
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir()?;
            let mut job = Workspace::new(root)?;
            let work = job.fork(0)?;
            fs::create_dir(work.join("new"))?;
            fs::write(work.join("new/file"), "generated")?;
            job.collect(0)?;
            std::os::unix::fs::symlink(outside.path(), root.join("new"))?;
            assert!(job.apply().is_err());
            assert!(!outside.path().join("file").exists());
        }
        Ok(())
    }
}
