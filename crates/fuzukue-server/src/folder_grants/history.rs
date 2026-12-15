use super::{paths, DEADLINE, MAX_BYTES};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::Path;
use std::process::Stdio;
use tokio::{io::AsyncReadExt, process::Command};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Args {
    pub rev: String,
    pub path: Option<String>,
}

pub(super) async fn show(snapshot: tempfile::TempDir, args: Args) -> Result<Value> {
    ensure!(
        !args.rev.starts_with('-')
            && !args.rev.is_empty()
            && args.rev.len() <= 256
            && args
                .rev
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_+.-@{}^~".contains(&b)),
        "Supply a commit revision such as HEAD, HEAD~1, a ref, or a commit hash"
    );
    let metadata = snapshot.path();
    let worktree = metadata;
    let revision = format!("{}^{{commit}}", args.rev);
    let id = git(
        worktree,
        metadata,
        &["rev-parse", "--verify", "--end-of-options", &revision],
        128,
    )
    .await?;
    let id = object_id(std::str::from_utf8(&id)?.trim_end())?;
    let mut bytes = if let Some(path) = &args.path {
        let entry = git(
            worktree,
            metadata,
            &["ls-tree", "--full-tree", "-z", id, "--", path],
            8192,
        )
        .await?;
        let (info, entry_path) = std::str::from_utf8(&entry)?
            .split_once('\t')
            .context("Path is absent at this revision")?;
        ensure!(
            entry_path.strip_suffix('\0') == Some(path),
            "Supply the exact repository-relative file path"
        );
        let mut fields = info.split_ascii_whitespace();
        ensure!(
            matches!(fields.next(), Some("100644" | "100755")) && fields.next() == Some("blob"),
            "Only regular files can be read from a revision"
        );
        let blob = object_id(fields.next().context("Git did not return a blob ID")?)?;
        git(worktree, metadata, &["cat-file", "blob", blob], MAX_BYTES).await?
    } else {
        git(
            worktree,
            metadata,
            &[
                "show",
                "--no-patch",
                "--no-notes",
                "--no-show-signature",
                "--format=commit %H%nAuthor: %an <%ae>%nDate: %aI%n%n%B",
                id,
                "--",
            ],
            MAX_BYTES,
        )
        .await?
    };
    let truncated = bytes.len() > MAX_BYTES;
    if truncated {
        bytes.truncate(MAX_BYTES);
        if let Err(error) = std::str::from_utf8(&bytes) {
            if error.error_len().is_none() {
                bytes.truncate(error.valid_up_to());
            }
        }
    }
    let mut text = paths::text(&bytes)?.to_owned();
    if truncated {
        text.push_str(&format!("\n[truncated] Reached the 64 KiB output limit."));
    }
    Ok(json!({"rev": id, "path": args.path, "text": text, "truncated": truncated}))
}
/// Git must never open links, configuration, or alternate object stores from an
/// external repository. Supply a bounded copy of only the refs and objects.
pub(super) fn snapshot_metadata(repository: &Path) -> Result<tempfile::TempDir> {
    let dot_git = repository.join(".git");
    ensure!(
        paths::open(&dot_git)?.metadata()?.is_dir(),
        "External Git history requires a standalone repository with a .git directory"
    );
    let snapshot = tempfile::tempdir()?;
    let mut budget = SnapshotBudget {
        files: 30_000,
        bytes: 256 * 1024 * 1024,
        deadline: std::time::Instant::now() + DEADLINE,
    };
    for name in ["HEAD", "packed-refs", "refs", "objects"] {
        let source = dot_git.join(name);
        if name == "packed-refs"
            && matches!(source.symlink_metadata(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        {
            continue;
        }
        budget.copy(&source, &snapshot.path().join(name), 0, name == "objects")?;
    }
    Ok(snapshot)
}

struct SnapshotBudget {
    files: usize,
    bytes: u64,
    deadline: std::time::Instant,
}

impl SnapshotBudget {
    fn copy(&mut self, source: &Path, dest: &Path, depth: usize, objects: bool) -> Result<()> {
        use rustix::fs::Dir;
        use std::os::unix::ffi::OsStrExt;

        ensure!(
            depth < 32 && self.files > 0 && std::time::Instant::now() < self.deadline,
            "External Git metadata exceeded the snapshot limits"
        );
        self.files -= 1;
        let file = paths::open(source)?;
        if file.metadata()?.is_dir() {
            std::fs::create_dir(dest)?;
            for item in Dir::read_from(&file)? {
                let item = item?;
                let name = item.file_name().to_bytes();
                if matches!(name, b"." | b"..") || objects && depth == 0 && name == b"info" {
                    continue;
                }
                let name = std::ffi::OsStr::from_bytes(name);
                self.copy(&source.join(name), &dest.join(name), depth + 1, objects)?;
            }
        } else {
            let metadata = paths::regular(&file)?;
            ensure!(
                metadata.len() <= self.bytes,
                "External Git metadata exceeded 256 MiB"
            );
            let mut output = std::fs::File::create(dest)?;
            let mut input = file.take(self.bytes + 1);
            let mut buffer = [0; 64 * 1024];
            loop {
                ensure!(
                    std::time::Instant::now() < self.deadline,
                    "External Git metadata snapshot timed out"
                );
                let bytes = input.read(&mut buffer)?;
                if bytes == 0 {
                    break;
                }
                ensure!(
                    bytes as u64 <= self.bytes,
                    "External Git metadata exceeded 256 MiB"
                );
                self.bytes -= bytes as u64;
                output.write_all(&buffer[..bytes])?;
            }
        }
        Ok(())
    }
}

fn object_id(id: &str) -> Result<&str> {
    ensure!(
        matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid Git object ID"
    );
    Ok(id)
}

async fn git(worktree: &Path, metadata: &Path, args: &[&str], cap: usize) -> Result<Vec<u8>> {
    let mut command = Command::new("git");
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .envs([
            ("LC_ALL", "C"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_NO_LAZY_FETCH", "1"),
            ("GIT_ALLOW_PROTOCOL", ""),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_OPTIONAL_LOCKS", "0"),
            ("GIT_NO_REPLACE_OBJECTS", "1"),
        ])
        .arg("--no-pager")
        .arg("--literal-pathspecs")
        .arg("--git-dir")
        .arg(metadata)
        .arg("--work-tree")
        .arg(worktree)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn().context("Could not start Git")?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (status, bytes, error) = tokio::time::timeout(DEADLINE, async {
        tokio::try_join!(
            child.wait(),
            collect(stdout, cap + 1),
            collect(stderr, 4096)
        )
    })
    .await
    .context("Git history read timed out")??;
    ensure!(
        status.success(),
        "Git history read failed: {}",
        String::from_utf8_lossy(&error).trim()
    );
    Ok(bytes)
}
pub(super) async fn collect(
    mut reader: impl tokio::io::AsyncRead + Unpin,
    limit: usize,
) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buffer = vec![0; 8192];
    loop {
        let count = reader.read(&mut buffer).await?;
        if count == 0 {
            return Ok(bytes);
        }
        bytes.extend_from_slice(&buffer[..count.min(limit.saturating_sub(bytes.len()))]);
    }
}
