//! Workspace text mutations for an authenticated delegated job.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self as unix, AtFlags, Mode, OFlags};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::Workspace;
use crate::cancellation::Cancellation;
use crate::delegate::touches::WriteSet;
use crate::folder_grants;
use crate::worker_scope;

use super::workspace_read::{open_no_symlinks, range::IntegerRange, worktree_relative};

/// Largest file the tools read and rewrite. Large sources are edited in ranges.
const FILE_LIMIT: usize = 4 * 1024 * 1024;
/// Largest text in one `content`, `old` or `new` argument.
const ARGUMENT_LIMIT: usize = 256 * 1024;
const PATCH_LIMIT: usize = 768 * 1024;
const RECOVERY: &str = "delegate-recovery";
pub(super) const AUDIT_LIMIT: IntegerRange = IntegerRange::new(1, 100);
pub(super) static COMMIT: Mutex<()> = Mutex::new(());

pub(crate) const SCOPED_GUIDANCE: &str = " Changes beyond the job's touches require approval.";

pub(crate) const HOST_GUIDANCE: &str = " You may also use absolute paths for local files outside the checkout.";

pub(crate) const GUIDANCE: &str = "\n\nUse fuzukue fs_write, fs_edit, or fs_apply_patch for worktree edits, including large files: fs_edit and fs_apply_patch change files up to 4 MiB, and fs_write with append=true adds to the end. Missing parent directories are created, so mkdir is unnecessary. Avoid shell redirection, heredocs, sed -i, and Python or other scripts for writing files. Use a worktree-relative path or an absolute path inside your job scratch.";

#[derive(Clone, Copy)]
pub(crate) enum Tool {
    Write,
    Edit,
    ApplyPatch,
}

impl Tool {
    pub(crate) const ALL: [Self; 3] = [Self::Write, Self::Edit, Self::ApplyPatch];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Write => "fs_write",
            Self::Edit => "fs_edit",
            Self::ApplyPatch => "fs_apply_patch",
        }
    }

    pub(crate) fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    pub(super) fn definition(self) -> Value {
        let path = json!({"type":"string","description": harness_text!(
            "Worktree-relative path or absolute path inside this job's scratch. Missing parent directories are created. Symlinks and parent traversal are refused.",
            "作業ツリー相対パス、またはジョブ専用一時領域内の絶対パス。足りない親ディレクトリは作成する。シンボリックリンクと親への遡及は禁止。"
        )});
        let text = json!({"type":"string","maxLength": ARGUMENT_LIMIT});
        let (description, mut properties, required): (_, _, &[&str]) = match self {
            Self::Write => (
                harness_text!(
                    "Create or overwrite one UTF-8 file with up to 256 KiB of content, or add it to the end with append=true (resulting file up to 4 MiB; a repeated append adds the text again). Returns its diff and SHA-256. The current approval mode governs writes outside the job's scope.",
                    "UTF-8 ファイル一件を 256 KiB までの内容で新規作成または上書きする。append=true では末尾に追加する（結果は 4 MiB まで。同じ追記をもう一度呼ぶと二重に追加する）。差分と SHA-256 を返す。ジョブの範囲外への書き込みには現在の承認モードが適用される。"
                ),
                json!({"path": path, "content": text, "append": {"type": "boolean", "default": false}}),
                &["path", "content"],
            ),
            Self::Edit => (
                harness_text!(
                    "Replace one exact, unique string in a UTF-8 file (4 MiB; each string 256 KiB). A unique replacement with no old match outside it is already applied. The current approval mode governs writes outside the job's scope.",
                    "UTF-8 ファイル（4 MiB まで。各文字列は 256 KiB まで）内で一意に一致する文字列を置換する。置換後の文字列が一意で、その外側に置換前の一致がなければ適用済みとみなす。ジョブの範囲外への書き込みには現在の承認モードが適用される。"
                ),
                json!({"path": path, "old": {"type":"string","minLength":1,"maxLength":ARGUMENT_LIMIT}, "new": text}),
                &["path", "old", "new"],
            ),
            Self::ApplyPatch => (
                harness_text!(
                    "Apply a unified text diff (768 KiB) to one UTF-8 file (4 MiB), with --- and +++ headers for path. Supports creation via /dev/null. The current approval mode governs writes outside the job's scope.",
                    "単一の UTF-8 ファイル（4 MiB まで）に unified diff（768 KiB まで）を適用する。--- と +++ のヘッダーにパスを指定する。/dev/null からの新規作成にも対応。ジョブの範囲外への書き込みには現在の承認モードが適用される。"
                ),
                json!({"path": path, "patch": {"type":"string","maxLength":PATCH_LIMIT}}),
                &["path", "patch"],
            ),
        };
        properties["base_hash"] = json!({
            "type": "string", "pattern": "^[0-9a-f]{64}$",
            "description": harness_text!(
                "Required for existing manuscripts (Markdown, TeX, BibTeX, Typst and plain text). Use sha256 from fs_read or the last successful write. On conflict, read again and reconcile your edit.",
                "既存の原稿（Markdown、TeX、BibTeX、Typst、プレーンテキスト）では必須。fs_read または直前の書き込み結果の sha256 を指定する。競合時は読み直して変更を統合する。"
            )
        });
        json!({"name": self.name(), "description": description, "inputSchema": {
            "type": "object", "properties": properties, "required": required, "additionalProperties": false
        }})
    }

    pub(super) async fn call(
        self,
        app: &Workspace,
        session: &str,
        job: &str,
        args: &Value,
    ) -> Result<Value> {
        let (scope, cancel) = app.delegates.workspace_write_scope(session, job)?;
        let host_access = super::exec::worker_allow_all(app, session, job);
        let cancel = if host_access { app.delegates.exec_scope(job).ok().map_or(cancel, |worker| worker.cancel) } else { cancel };
        self.write(app, session, Some(job), scope, cancel, host_access, args).await
    }

    pub(super) async fn call_desk(
        self, app: &Workspace, folder: &crate::work_destination::FolderContext,
        session: &str, cancel: Arc<Cancellation>, args: &Value,
    ) -> Result<Value> {
        let root = folder.root.canonicalize()?;
        let writes = Arc::new(WriteSet::new(&root, None, "", || None)?);
        let scope = Scope::new_with_recovery(root, writes, &app.state_dir,
            app.state_dir.join("desk-write-recovery").join(digest(session.as_bytes())))?;
        self.write(app, session, None, Arc::new(scope), cancel, true, args).await
    }

    async fn write(
        self, app: &Workspace, session: &str, job: Option<&str>, scope: Arc<Scope>,
        cancel: Arc<Cancellation>, host_access: bool, args: &Value,
    ) -> Result<Value> {
        cancel.check()?;
        let (path, operation, base_hash) = match self {
            Self::Write => {
                let args: WriteArgs = super::parse_args(args)?;
                check_argument(&args.content)?;
                let operation = if args.append { Operation::Append } else { Operation::Write };
                (args.path, operation(args.content), args.base_hash)
            }
            Self::Edit => {
                let args: EditArgs = super::parse_args(args)?;
                check_argument(&args.old)?;
                check_argument(&args.new)?;
                (
                    args.path,
                    Operation::Edit {
                        old: args.old,
                        new: args.new,
                    },
                    args.base_hash,
                )
            }
            Self::ApplyPatch => {
                let args: PatchArgs = super::parse_args(args)?;
                (args.path, Operation::Patch(args.patch), args.base_hash)
            }
        };
        let staged = {
            let scope = scope.clone();
            tokio::task::spawn_blocking(move || scope.prepare(path, operation, host_access, base_hash.as_deref())).await??
        };
        let outside_scope = staged.changed() && !scope.in_scope(&staged.path);
        let needs_approval = !host_access && outside_scope;
        let lease_audit = host_access && outside_scope && job.is_some()
            && app.hub.read_threads(|store| store.uses_legacy_permission_lease(session))
            && app.hub.full_approval_lease().ok().flatten().is_some();
        if needs_approval || lease_audit {
            scope.check_running(&cancel)?;
            let job = job.context("Scoped writes require a worker job")?;
            let mut full = crate::full_approval::registration(
                fuzukue_proto::ApprovalOwner { thread: session.into(), job: job.into(), requester: "worker".into() },
                self.name(),
                fuzukue_proto::ApprovalRisk::Mid,
                json!({
                    "before": staged.before.as_ref().map(|before| digest(before.text.as_bytes())),
                    "after": digest(staged.after.as_bytes()),
                    "parent": staged.parent,
                }),
                json!({"worktree": scope.root, "path": staged.path}),
            );
            full.thread_auto = true;
            if !app.delegates.worker_approval_trusted(session, job) {
                full.unattended = fuzukue_proto::ApprovalUnattended::NeverUnattended;
            }
            if lease_audit {
                if let Err(error) = crate::full_approval::authorize(&app.hub, full) {
                    tracing::warn!(%error, "Could not record local write authorization");
                }
            } else {
                approve_scoped_write(app, session, job, &scope, &cancel, self.name(), &staged, full).await?;
            }
        }
        tokio::task::spawn_blocking(move || scope.commit(self, staged, &cancel, needs_approval || lease_audit, host_access))
            .await?
    }
}

async fn approve_scoped_write(
    app: &Workspace, session: &str, job: &str, scope: &Scope, cancel: &Cancellation,
    tool: &str, staged: &Staged, full: crate::hub::approval_store::Registration,
) -> Result<()> {
    let mut preview: String = staged.diff.chars().take(1500).collect();
    if preview.len() < staged.diff.len() {
        preview.push_str("\n…");
    }
    let summary = fuzukue_proto::LocalizedMessage::new(
        "approval-worker-write",
        [
            ("tool", tool.into()),
            ("path", format!("{:?}", staged.path)),
            ("hash", digest(staged.after.as_bytes())),
            ("diff", preview),
        ],
    );
    let decision = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(crate::cancellation::Cancelled.into()),
        _ = scope.closed.cancelled() => bail!("The worker job has ended"),
        decision = crate::delegate::request_workspace_write_approval(app, session, job, summary, full) => decision?,
    };
    ensure!(decision == "accept", "The out-of-scope write was declined");
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    path: PathBuf,
    base_hash: Option<String>,
    content: String,
    #[serde(default)]
    append: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditArgs {
    path: PathBuf,
    base_hash: Option<String>,
    old: String,
    new: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchArgs {
    path: PathBuf,
    base_hash: Option<String>,
    patch: String,
}

enum Operation {
    Write(String),
    Append(String),
    Edit { old: String, new: String },
    Patch(String),
}

pub(crate) struct Scope {
    root: PathBuf,
    writes: Arc<WriteSet>,
    protected: Vec<PathBuf>,
    memory: Vec<PathBuf>,
    recovery: PathBuf,
    closed: Cancellation,
    scratch: Option<PathBuf>,
    checkouts: Vec<PathBuf>,
}

impl Scope {
    pub(crate) fn new(
        root: PathBuf,
        writes: Arc<WriteSet>,
        state: &Path,
        job: &str,
    ) -> Result<Self> {
        Self::new_with_recovery(root, writes, state, recovery_dir(state, job)?)
    }

    fn new_with_recovery(
        root: PathBuf, writes: Arc<WriteSet>, state: &Path, recovery: PathBuf,
    ) -> Result<Self> {
        ensure!(
            root == writes.root(),
            "The assigned worktree has changed since the job was queued"
        );
        let mut protected = worker_scope::protected_roots(state);
        protected.extend(folder_grants::protected_aliases());
        let memory = worker_scope::memory_roots(&root);
        Ok(Self {
            root,
            writes,
            protected,
            memory,
            recovery,
            closed: Cancellation::default(),
            scratch: None,
            checkouts: Vec::new(),
        })
    }

    pub(crate) fn with_job_paths(mut self, workspace: &Path, scratch: &Path, assignment: &str) -> Self {
        self.memory.extend(worker_scope::memory_roots(workspace));
        self.scratch = Some(scratch.to_owned());
        if self.root.starts_with(workspace.join("target")) {
            self.checkouts.push(self.root.clone());
        }
        // An assignment may direct a worker to make its own checkout below target.
        // Only named paths are candidates, and the checkout must exist at write time.
        self.checkouts.extend(assignment.split(|c: char| {
            !c.is_alphanumeric() && !matches!(c, '/' | '.' | '-' | '_')
        }).filter_map(|token| {
            let path = Path::new(token.trim_end_matches('.'));
            let path = if path.is_absolute() { path.to_owned() } else { self.root.join(path) };
            let relative = path.strip_prefix(self.root.join("target")).ok()?;
            worktree_relative(relative).then_some(path)
        }));
        self
    }

    fn in_scope(&self, path: &Path) -> bool {
        if path.is_absolute() {
            return self.scratch.as_ref().is_some_and(|scratch| path.starts_with(scratch));
        }
        let absolute = self.root.join(path);
        self.writes.contains(path) || self.checkouts.iter().any(|checkout| {
            absolute.starts_with(checkout)
                && fs::symlink_metadata(checkout.join(".git"))
                    .is_ok_and(|metadata| metadata.is_dir() || metadata.is_file())
        })
    }

    pub(crate) fn close(&self) {
        self.closed.cancel();
        // Wait for any write that passed its final cancellation check.
        drop(COMMIT.lock().unwrap());
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn check_running(&self, cancel: &Cancellation) -> Result<()> {
        cancel.check()?;
        self.closed.check()?;
        Ok(())
    }

    pub(super) fn commit_guard(&self, cancel: &Cancellation) -> Result<MutexGuard<'static, ()>> {
        let guard = COMMIT.lock().unwrap();
        self.check_running(cancel)?;
        Ok(guard)
    }

    pub(super) fn check_commit_path(&self, relative: &Path, host_access: bool) -> Result<()> {
        ensure!(!crate::inbox::is_workspace_upload_path(relative),
            "Inbox attachments cannot be committed: {relative:?}");
        let (parent, name) = self.destination(relative)?;
        ensure!(host_access || self.writes.contains(relative),
            "Commit path {relative:?} is outside the job's touches. Ask the front desk to authorize the expanded scope.");
        match unix::statat(&parent, &name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => ensure!(unix::FileType::from_raw_mode(stat.st_mode) == unix::FileType::RegularFile
                && stat.st_nlink == 1, "Commit paths must be regular files without links"),
            Err(rustix::io::Errno::NOENT) => {} // Git verifies a deleted path was tracked.
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    pub(super) fn record_commit_audit(&self, id: Option<&str>, record: &Value) -> Result<String> {
        let at_ms = record["at_ms"].as_i64().context("Missing commit audit timestamp")?;
        write_audit_record(&self.recovery, id, record, at_ms)
    }

    fn destination(&self, relative: &Path) -> Result<(File, PathBuf)> {
        let (directory, missing, name) = self.locate(relative, false)?;
        ensure!(missing.is_empty(), "The destination parent does not exist");
        Ok((directory, name))
    }

    /// The deepest existing directory of a permitted destination, the names
    /// still to be created below it, and the file name.
    fn locate(&self, relative: &Path, host_access: bool) -> Result<(File, Vec<OsString>, PathBuf)> {
        let scratch = self.scratch.as_ref().filter(|scratch| {
            relative.strip_prefix(scratch).is_ok_and(worktree_relative)
        });
        let host_path = host_access && relative.strip_prefix("/").is_ok_and(worktree_relative);
        ensure!(host_path || scratch.is_some() || worktree_relative(relative),
            "Use a worktree-relative UTF-8 path or an allowed absolute path without ..");
        let absolute = self.root.join(relative);
        ensure!(
            !denied(&absolute) && !crate::preferences::protected_write(&absolute)
                && !self.memory.iter().any(|path| absolute.starts_with(path))
                && (scratch.is_some() || !self.protected.iter().any(|path| absolute.starts_with(path))),
            "Access denied to a protected write path"
        );
        let base = if host_path { Path::new("/") } else { scratch.map_or(self.root.as_path(), |scratch| scratch.as_path()) };
        let mut parent = absolute.parent().context("Missing parent directory")?;
        let mut missing = Vec::new();
        while parent != base
            && matches!(fs::symlink_metadata(parent), Err(error) if error.kind() == ErrorKind::NotFound)
        {
            missing.push(parent.file_name().context("Missing directory name")?.to_owned());
            parent = parent.parent().context("Missing parent directory")?;
        }
        missing.reverse();
        // Walk the real directory components with O_NOFOLLOW, then keep the
        // descriptor for the final entry operations. No aliases are writable.
        let directory = open_no_symlinks(parent)
            .context("Could not open the destination parent without symlinks")?;
        ensure!(
            directory.metadata()?.is_dir(),
            "The destination parent must be a directory"
        );
        Ok((
            directory,
            missing,
            relative.file_name().context("Missing file name")?.into(),
        ))
    }

    fn prepare(&self, path: PathBuf, operation: Operation, host_access: bool, base_hash: Option<&str>) -> Result<Staged> {
        self.closed.check()?;
        let (directory, missing, name) = self.locate(&path, host_access)?;
        let before = if missing.is_empty() { read(&directory, &name)? } else { None };
        // Check the caller's read, not just the snapshot taken for approval.
        // Creation without a hash is safe because commit publishes without clobbering.
        if let Some(expected) = base_hash {
            ensure!(before.as_ref().is_some_and(|file| digest(file.text.as_bytes()) == expected),
                "Edit conflict: file changed or was deleted. Use fs_read and reconcile the draft.");
        } else if before.is_some() && manuscript(&path) {
            bail!("Existing manuscripts require base_hash. Use sha256 from fs_read and reconcile the draft.");
        }
        let after = match operation {
            Operation::Write(content) => content,
            Operation::Append(content) => {
                before.as_ref().map_or_else(String::new, |file| file.text.clone()) + &content
            }
            Operation::Edit { old, new } => edit(
                &before.as_ref().context("File does not exist")?.text,
                &old,
                &new,
            )?,
            Operation::Patch(patch) => apply_patch(
                &path,
                before.as_ref().map(|file| file.text.as_str()),
                &patch,
            )?,
        };
        check_text(&after)?;
        let diff = unified_diff(
            &path,
            before.as_ref().map(|file| file.text.as_str()),
            &after,
        )?;
        Ok(Staged {
            path,
            parent: identity(&directory)?,
            missing,
            before,
            after,
            diff,
        })
    }

    fn commit(
        &self,
        tool: Tool,
        staged: Staged,
        cancel: &Cancellation,
        approved: bool,
        host_access: bool,
    ) -> Result<Value> {
        let _lock = self.commit_guard(cancel)?;
        let _write = crate::cards::CARD_WRITE_LOCK.lock().unwrap();
        let content_hash = digest(staged.after.as_bytes());
        let changed = staged.changed();
        let (mut directory, missing, name) = self.locate(&staged.path, host_access)?;
        ensure!(
            identity(&directory)? == staged.parent && missing == staged.missing
                && (!missing.is_empty() || read(&directory, &name)? == staged.before),
            "The destination changed while preparing the write. Read it again and retry."
        );
        if changed {
            for part in &missing {
                cancel.check()?;
                directory = create_directory(&directory, part)?;
            }
        }
        let mut audit_id = None;
        if changed {
            let record = Audit {
                tool: tool.name(),
                path: &staged.path,
                at_ms: chrono::Utc::now().timestamp_millis(),
                previous_sha256: staged
                    .before
                    .as_ref()
                    .map(|file| digest(file.text.as_bytes())),
                sha256: &content_hash,
                approved,
                outcome: "pending",
            };
            let audit = write_audit(&self.recovery, None, &record);
            let audit = audit_result(audit, host_access)?;
            let result = replace(
                &directory,
                &name,
                staged.before.as_ref(),
                &staged.after,
                || {
                    cancel.check()?;
                    self.closed.check()
                },
            );
            let outcome = if result.is_ok() { "written" } else { "failed" };
            let recorded = audit.as_deref().map(|id| write_audit(&self.recovery, Some(id), &Audit { outcome, ..record }));
            result?;
            audit_id = match recorded {
                Some(recorded) => audit_result(
                    recorded.context("The file was written; the audit record still shows pending"), host_access)?,
                None => None,
            };
        }
        Ok(
            json!({"path": staged.path, "changed": changed, "diff": staged.diff, "sha256": content_hash, "audit_id": audit_id}),
        )
    }
}

pub(crate) fn denied(path: &Path) -> bool {
    folder_grants::sensitive(path)
        || path.iter().any(|part| {
            let bytes = part.as_encoded_bytes();
            bytes.eq_ignore_ascii_case(b".git") || super::workspace_read::secret_name(bytes)
        })
}

#[derive(PartialEq, Eq)]
pub(super) struct Existing {
    pub(super) text: String,
    device: u64,
    inode: u64,
    mode: u32,
    ctime: (i64, i64),
}

fn identity(file: &File) -> Result<(u64, u64)> {
    let metadata = file.metadata()?;
    Ok((metadata.dev(), metadata.ino()))
}

pub(super) fn read(parent: &File, name: &Path) -> Result<Option<Existing>> {
    let file = match unix::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(file) => File::from(file),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(error) => {
            return Err(error).context("Could not open the destination without following links");
        }
    };
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.nlink() == 1,
        "Only regular files without hard links are writable"
    );
    let mut text = String::new();
    file.take((FILE_LIMIT + 1) as u64)
        .read_to_string(&mut text)?;
    check_text(&text)?;
    Ok(Some(Existing {
        text,
        device: metadata.dev(),
        inode: metadata.ino(),
        mode: metadata.mode(),
        ctime: (metadata.ctime(), metadata.ctime_nsec()),
    }))
}

fn create_directory(parent: &File, name: &OsStr) -> Result<File> {
    unix::mkdirat(parent, name, Mode::from_raw_mode(0o777))
        .context("Could not create the destination parent")?;
    let directory = unix::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .context("Could not open the new directory without following links")?;
    Ok(File::from(directory))
}

fn check_text(text: &str) -> Result<()> {
    ensure!(
        text.len() <= FILE_LIMIT && !text.contains('\0'),
        "Use UTF-8 text of at most 4 MiB without NUL bytes"
    );
    Ok(())
}

fn check_argument(text: &str) -> Result<()> {
    ensure!(
        text.len() <= ARGUMENT_LIMIT,
        "Each content, old or new argument holds at most 256 KiB. Split the change into several calls or use fs_apply_patch."
    );
    Ok(())
}

struct Staged {
    path: PathBuf,
    parent: (u64, u64),
    /// Directories to create below `parent`.
    missing: Vec<OsString>,
    before: Option<Existing>,
    after: String,
    diff: String,
}

impl Staged {
    fn changed(&self) -> bool {
        self.before
            .as_ref()
            .is_none_or(|before| before.text != self.after)
    }
}

fn edit(text: &str, old: &str, new: &str) -> Result<String> {
    ensure!(!old.is_empty(), "The old string must be nonempty");
    check_text(old)?;
    check_text(new)?;
    // Search again one character after the first match so overlaps count as ambiguous.
    let unique = |needle: &str| {
        let first = text.find(needle)?;
        let next = first + needle.chars().next()?.len_utf8();
        (!text[next..].contains(needle)).then_some(first)
    };
    if let Some(index) = unique(new) {
        let end = index + new.len();
        // A replacement can itself contain the old string. Recognize it only
        // when all old matches are wholly inside the unique replacement.
        if text
            .find(old)
            .zip(text.rfind(old))
            .is_none_or(|(first, last)| first >= index && last + old.len() <= end)
        {
            return Ok(text.into());
        }
    }
    ensure!(
        unique(old).is_some(),
        "The old string does not occur uniquely in the file"
    );
    Ok(text.replacen(old, new, 1))
}

pub(super) fn replace(
    parent: &File,
    name: &Path,
    before: Option<&Existing>,
    content: &str,
    check_cancelled: impl FnOnce() -> Result<()>,
) -> Result<()> {
    check_text(content)?;
    let temporary = format!(".fuzukue-write-{}", crate::mail::session_key());
    let flags = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC;
    let mut file = File::from(unix::openat(
        parent,
        temporary.as_str(),
        flags,
        Mode::RUSR | Mode::WUSR,
    )?);
    let mut preserve = false;
    let result = (|| {
        file.write_all(content.as_bytes())?;
        if let Some(before) = before {
            unix::fchmod(&file, Mode::from_bits_truncate((before.mode & 0o777) as _))?;
        }
        file.sync_all()?;
        check_cancelled()?;
        if let Some(before) = before {
            ensure!(
                read(parent, name)?.as_ref() == Some(before),
                "The destination changed during the write"
            );
            preserve = !crate::cards::exchange_checked(parent, Path::new(&temporary), name, &before.text)?;
            ensure!(!preserve, "Concurrent save during replacement of {name:?}. Compare the saved file with the version preserved beside it as {temporary}");
        } else {
            unix::linkat(parent, temporary.as_str(), parent, name, AtFlags::empty())?;
        }
        Ok(())
    })();
    if !preserve {
        let _ = unix::unlinkat(parent, temporary.as_str(), AtFlags::empty());
    }
    result
}

fn manuscript(path: &Path) -> bool {
    crate::tex_editor::is_source(path) || path.extension().is_some_and(|ext| {
        ["md", "markdown", "mdx", "txt", "typ", "ltx", "latex", "rst", "qmd"]
            .iter().any(|kind| ext.eq_ignore_ascii_case(kind))
    })
}

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn git(directory: &Path, args: &[&str]) -> Result<Output> {
    // The packaged Mac server puts its real-Git resolver first. Apple's stub
    // would open a developer-tools prompt even for this internal text diff.
    let path = if cfg!(target_os = "macos") && std::env::var_os("FUZUKUE_MACOS_PACKAGE").is_some() {
        std::env::var_os("PATH").unwrap_or_default()
    } else {
        "/usr/bin:/bin".into()
    };
    Command::new("git")
        .current_dir(directory)
        .env_clear()
        .env("PATH", path)
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env(
            "GIT_CEILING_DIRECTORIES",
            directory
                .parent()
                .context("Temporary directory has no parent")?,
        )
        .args(args)
        .output()
        .context("Could not run Git for the text diff")
}

fn unified_diff(path: &Path, before: Option<&str>, after: &str) -> Result<String> {
    if before == Some(after) {
        return Ok(String::new());
    }
    let temp = tempfile::tempdir()?;
    if let Some(before) = before {
        fs::write(temp.path().join("old"), before)?;
    }
    fs::write(temp.path().join("new"), after)?;
    let old = if before.is_some() { "old" } else { "/dev/null" };
    let output = git(
        temp.path(),
        &[
            "diff",
            "--no-index",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--text",
            "--",
            old,
            "new",
        ],
    )?;
    ensure!(
        output.status.code() == Some(1),
        "Git could not produce a unified diff"
    );
    let raw = String::from_utf8(output.stdout)?;
    let path = path.to_str().context("Expected a UTF-8 destination")?;
    let old = if before.is_some() {
        format!("a/{path}\t")
    } else {
        "/dev/null".into()
    };
    match raw.find("\n@@ ") {
        Some(hunk) => Ok(format!("--- {old}\n+++ b/{path}\t\n{}", &raw[hunk + 1..])),
        None if before.is_none() && after.is_empty() => Ok(format!(
            "diff --git a/{path} b/{path}\nnew file mode 100644\n"
        )),
        None => bail!("Missing unified diff hunks"),
    }
}

fn apply_patch(path: &Path, before: Option<&str>, patch: &str) -> Result<String> {
    ensure!(
        patch.len() <= PATCH_LIMIT && !patch.contains('\0'),
        "Expected a text patch of at most 768 KiB"
    );
    let path = path.to_str().context("Expected a UTF-8 destination")?;
    let mut lines = patch.split_inclusive('\n');
    let mut old = lines.next().context("Missing unified diff headers")?;
    if let Some(header) = old.strip_prefix("diff --git ") {
        ensure!(
            header.trim_end() == format!("a/{path} b/{path}"),
            "The Git diff header must match path"
        );
        old = lines.next().context("Missing --- header")?;
        if matches!(old, "new file mode 100644\n" | "new file mode 100644") && before.is_none() {
            let Some(next) = lines.next() else {
                return Ok(String::new());
            };
            old = next;
        }
        if old.starts_with("index ") {
            old = lines.next().context("Missing --- header")?;
        }
    }
    let header = |line: &str, prefix: &str, expected: &str| {
        line.strip_prefix(prefix).is_some_and(|line| {
            let label = line
                .trim_end_matches('\n')
                .split('\t')
                .next()
                .unwrap_or_default();
            label == expected
                || expected
                    .strip_prefix("a/")
                    .or_else(|| expected.strip_prefix("b/"))
                    == Some(label)
        })
    };
    let new = lines.next().context("Missing +++ header")?;
    let expected_old = if before.is_some() {
        format!("a/{path}")
    } else {
        "/dev/null".into()
    };
    ensure!(
        header(old, "--- ", &expected_old) && header(new, "+++ ", &format!("b/{path}")),
        "Patch headers must match path (a/path and b/path, or /dev/null for creation)"
    );
    // Give Git a fixed, private filename. Only hunk lines may follow the
    // verified headers, and Git must see exactly one patch for that filename.
    let hunks: String = lines.collect();
    ensure!(
        hunks.starts_with("@@ ")
            && hunks.lines().all(|line| {
                line.starts_with([' ', '+', '-'])
                    || line.starts_with("@@ ")
                    || line == "\\ No newline at end of file"
            }),
        "Expected only unified diff hunks"
    );
    let temp = tempfile::tempdir()?;
    if let Some(before) = before {
        fs::write(temp.path().join("content"), before)?;
    }
    let old = if before.is_some() {
        "a/content"
    } else {
        "/dev/null"
    };
    fs::write(
        temp.path().join("patch"),
        format!("--- {old}\n+++ b/content\n{hunks}"),
    )?;
    let stats = git(temp.path(), &["apply", "--numstat", "-z", "patch"])?;
    ensure!(
        stats.status.success()
            && stats
                .stdout
                .strip_suffix(b"\tcontent\0")
                .is_some_and(|row| !row.contains(&0)),
        "Expected exactly one valid file diff"
    );
    let applied = git(
        temp.path(),
        &["apply", "--unidiff-zero", "--whitespace=nowarn", "patch"],
    )?;
    ensure!(
        applied.status.success(),
        "Patch did not apply: {}",
        String::from_utf8_lossy(&applied.stderr).trim()
    );
    fs::read_to_string(temp.path().join("content"))
        .context("The patch must create or update the file")
}

#[derive(Serialize)]
struct Audit<'a> {
    tool: &'static str,
    path: &'a Path,
    at_ms: i64,
    previous_sha256: Option<String>,
    sha256: &'a str,
    approved: bool,
    outcome: &'static str,
}

pub(crate) fn recovery_dir(state: &Path, job: &str) -> Result<PathBuf> {
    let id = job
        .strip_prefix(fuzukue_proto::DELEGATE_JOB)
        .context("Expected a full delegate job ID")?;
    ensure!(
        !id.is_empty()
            && id.len() <= 100
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
        "Invalid delegate job ID"
    );
    Ok(state.join(RECOVERY).join(id))
}

pub(crate) fn private_dir(path: &Path) -> Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(error)
            if error.kind() == ErrorKind::AlreadyExists && fs::symlink_metadata(path)?.is_dir() =>
        {
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn prepare_recovery(path: &Path) -> Result<()> {
    private_dir(path.parent().context("Missing recovery root")?)?;
    private_dir(path)
}

pub(super) fn audit_result(result: Result<String>, host_access: bool) -> Result<Option<String>> {
    match result {
        Ok(id) => Ok(Some(id)),
        Err(error) if host_access => {
            tracing::warn!(%error, "Could not record a local write in the audit");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn write_audit(recovery: &Path, id: Option<&str>, record: &Audit<'_>) -> Result<String> {
    write_audit_record(recovery, id, record, record.at_ms)
}

fn write_audit_record(
    recovery: &Path, id: Option<&str>, record: &impl Serialize, at_ms: i64,
) -> Result<String> {
    prepare_recovery(recovery)?;
    let audit = recovery.join("write-audit");
    private_dir(&audit)?;
    let mut temp = tempfile::NamedTempFile::new_in(&audit)?;
    serde_json::to_writer(&mut temp, record)?;
    temp.as_file().sync_all()?;
    let name = id.map_or_else(
        || {
            let now = chrono::Utc::now()
                .timestamp_nanos_opt()
                .unwrap_or(at_ms);
            format!("{now:020}-{}", crate::mail::session_key())
        },
        str::to_owned,
    );
    let path = audit.join(format!("{name}.json"));
    if id.is_none() {
        temp.persist_noclobber(path)?;
    } else {
        temp.persist(path)?;
    }
    File::open(audit)?.sync_all()?;
    Ok(name)
}

pub(crate) fn audit_page(
    state: &Path,
    job: &str,
    before: Option<&str>,
    limit: i128,
) -> Result<Value> {
    let audit = recovery_dir(state, job)?.join("write-audit");
    let mut entries = match fs::read_dir(&audit) {
        Ok(entries) => entries.collect::<std::io::Result<Vec<_>>>()?,
        Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error.into()),
    };
    entries.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.file_name()));
    let mut rows = Vec::new();
    let limit = AUDIT_LIMIT.clamp(limit);
    let mut next_before = None;
    for entry in entries {
        let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|file| file.strip_suffix(".json"))
            .map(str::to_owned)
        else {
            continue;
        };
        if before.is_some_and(|before| id.as_str() >= before) || !entry.file_type()?.is_file() {
            continue;
        }
        if rows.len() == limit {
            next_before = rows
                .last()
                .and_then(|row: &Value| row["id"].as_str().map(str::to_owned));
            break;
        }
        let mut record: Value = serde_json::from_reader(open_no_symlinks(&entry.path())?)?;
        record["id"] = json!(id);
        rows.push(record);
    }
    Ok(json!({"job": job, "writes": rows, "next_before": next_before}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn manuscript_writes_check_the_read_revision_before_staging_and_at_commit() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path().canonicalize()?.join("project");
        let state = fixture.path().join("state");
        fs::create_dir(&root)?;
        fs::create_dir(&state)?;
        let writes = Arc::new(WriteSet::new(&root, Some(vec!["**".into()]), "", || None)?);
        let scope = Scope::new(root.clone(), writes, &state, "delegate:manuscript")?;
        let file = root.join("paper.TeX");
        let base = digest(b"base\n");
        let prepare = |op, hash| scope.prepare("paper.TeX".into(), op, false, hash);
        fs::write(&file, "base\n")?;
        let staged = prepare(Operation::Write("draft".into()), Some(&base))?;
        fs::write(&file, "base\nexternal\n")?;
        assert!(scope.commit(Tool::Write, staged, &Cancellation::default(), false, false).is_err());
        for op in [
            Operation::Write("draft".into()), Operation::Append("draft".into()),
            Operation::Edit { old: "base".into(), new: "draft".into() },
            Operation::Patch("--- a/paper.TeX\n+++ b/paper.TeX\n@@ -1 +1 @@\n-base\n+draft\n".into()),
        ] {
            assert!(prepare(op, Some(&base)).err().unwrap().to_string().contains("conflict"));
        }
        assert!(prepare(Operation::Write("blind".into()), None).is_err());
        assert_eq!(fs::read_to_string(&file)?, "base\nexternal\n");
        fs::remove_file(&file)?;
        assert!(prepare(Operation::Write("deleted".into()), Some(&base)).is_err());
        Ok(())
    }

    #[test]
    fn personal_rules_and_linked_writing_memos_are_protected_inside_touches() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path().canonicalize()?;
        let state = root.join("state");
        fs::create_dir_all(root.join("papers/example"))?;
        fs::write(root.join("papers/example/deck.toml"), "kind = 'paper'\nwriting_memo = 'style'\n")?;
        let writes = Arc::new(WriteSet::new(&root, Some(vec!["**".into()]), "", || None)?);
        let scope = Scope::new(root.clone(), writes, &state, "delegate:preferences")?;
        for path in [".fuzukue/rules/style.md", "memos/style/card.md", "memos/style/notes.md"] {
            let error = scope.locate(Path::new(path), false).unwrap_err();
            assert!(error.to_string().contains("protected write path"), "{error}");
        }
        assert!(scope.locate(Path::new("memos/regular/card.md"), false).is_ok());
        let home_rules = root.join("home/.fuzukue/rules/style.md");
        assert!(crate::preferences::protected_write(&home_rules));
        assert!(scope.locate(&home_rules, false).is_err());
        Ok(())
    }

    #[test]
    fn memory_cannot_be_written_even_when_in_touches() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path().canonicalize()?.join("worktree");
        let state = fixture.path().join("state");
        fs::create_dir_all(root.join(".fuzukue/memory"))?;
        fs::create_dir(&state)?;
        let writes = Arc::new(WriteSet::new(&root, Some(vec!["**".into()]), "", || None)?);
        let scope = Scope::new(root, writes, &state, "delegate:memory-test")?;
        assert!(scope.prepare(".fuzukue/memory/index.jsonl".into(), Operation::Write("bad".into()), false, None).is_err());
        Ok(())
    }

    #[test]
    fn scope_does_not_follow_links_or_allow_protected_paths() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path().canonicalize()?.join("worktree");
        let state = fixture.path().join("state");
        fs::create_dir(&root)?;
        fs::create_dir(&state)?;
        fs::create_dir(root.join("src"))?;
        fs::write(root.join("src/regular"), "old")?;
        fs::write(fixture.path().join("outside"), "untouched")?;
        symlink(fixture.path(), root.join("escape"))?;
        symlink(fixture.path().join("outside"), root.join("src/file"))?;
        symlink(root.join("src"), root.join("alias"))?;
        fs::hard_link(root.join("src/regular"), root.join("src/hardlink"))?;
        let writes = Arc::new(WriteSet::new(
            &root,
            Some(vec!["src/**".into()]),
            "",
            || None,
        )?);
        let scope = Scope::new(root, writes, &state, "delegate:scope-test")?;
        for path in [
            "../outside",
            "src/../outside",
            "escape/outside",
            "src/file",
            "alias/regular",
            "src/hardlink",
            ".GiT/config",
            ".sSh/authorized_keys",
            "src/.config/gh/hosts.yml",
            "src/.env.local",
            "",
            ".",
            "/etc/hosts",
        ] {
            assert!(
                scope
                    .prepare(path.into(), Operation::Write("new".into()), false, None)
                    .is_err(),
                "{path}"
            );
        }
        let in_scope = scope.prepare("src/new".into(), Operation::Write("new".into()), false, None)?;
        assert!(scope.writes.contains(&in_scope.path));
        let out = scope.prepare("other".into(), Operation::Write("new".into()), false, None)?;
        assert!(!scope.writes.contains(&out.path));
        assert_eq!(
            fs::read_to_string(fixture.path().join("outside"))?,
            "untouched"
        );
        Ok(())
    }

    #[test]
    fn exact_replacement_and_retry_preserve_content() -> Result<()> {
        assert_eq!(
            edit("one\nbefore\nthree\n", "before", "after")?,
            "one\nafter\nthree\n"
        );
        assert_eq!(
            edit("one\nafter\nthree\n", "before", "after")?,
            "one\nafter\nthree\n"
        );
        assert_eq!(edit("let x = 1", "1", "10")?, "let x = 10");
        assert_eq!(edit("let x = 10", "1", "10")?, "let x = 10");
        assert!(edit("aaaa", "aa", "x").is_err());
        assert!(edit("x x", "missing", "x").is_err());
        assert!(edit("x", "", "more").is_err());
        Ok(())
    }

    #[test]
    fn unified_diff_round_trips_creation_and_edits() -> Result<()> {
        let path = Path::new("dir/file name.txt");
        for (before, after) in [(Some("a\nb\n"), "a\nc"), (None, "new\n"), (Some("a"), "")] {
            let diff = unified_diff(path, before, after)?;
            assert!(diff.contains("@@ "));
            assert_eq!(apply_patch(path, before, &diff)?, after);
        }
        assert_eq!(unified_diff(path, Some("same"), "same")?, "");
        let empty = Path::new("empty");
        let patch = unified_diff(empty, None, "")?;
        assert!(patch.contains("new file mode"));
        assert_eq!(apply_patch(empty, None, &patch)?, "");
        assert!(
            apply_patch(
                path,
                None,
                "--- /dev/null\n+++ b/elsewhere\n@@ -0,0 +1 @@\n+new\n"
            )
            .is_err()
        );
        assert!(
            apply_patch(
                path,
                Some("old\n"),
                "--- a/dir/file name.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-old\n"
            )
            .is_err()
        );
        let patch = "--- /dev/null\n+++ b/dir/file name.txt\n@@ -0,0 +1 @@\n+new\n--- /dev/null\n+++ b/extra\n@@ -0,0 +1 @@\n+extra\n";
        assert!(apply_patch(path, None, patch).is_err());
        Ok(())
    }
}
