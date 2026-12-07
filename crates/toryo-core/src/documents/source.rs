//! Bounded source queries on the registered repository, without creating a job or snapshot.

use super::{document_path, native_path, read_error, relative_document_path};
use crate::{git, ActorId, Error, ToryoCore, WorkspaceId};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::Path,
    process::{Command, Stdio},
};

const OUTPUT_BYTES: usize = 48 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum SourceQuery {
    Read {
        path: String,
        start_line: u32,
        end_line: u32,
    },
    Search {
        query: String,
        path: String,
    },
    Status {
        path: String,
    },
    Diff {
        path: String,
    },
    StagedDiff {
        path: String,
    },
    LsFiles {
        path: String,
    },
    Show {
        path: String,
        revision: Option<String>,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SourceInspection {
    text: String,
    truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_line: Option<u32>,
}

impl ToryoCore {
    /// Inspect the current source and Git state of the actor's registered workspace.
    pub fn inspect_source(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        query: SourceQuery,
    ) -> Result<SourceInspection, Error> {
        self.inspect_source_at(actor, Some(workspace), None, query)
    }

    pub(crate) fn inspect_source_at(
        &self, actor: &ActorId, workspace: Option<&WorkspaceId>, directory: Option<&str>, query: SourceQuery,
    ) -> Result<SourceInspection, Error> {
        if let SourceQuery::Read { path, start_line, end_line } = &query {
            if Path::new(path).is_absolute() && workspace.is_none() {
                return read_source(native_path(path)?, *start_line, *end_line);
            }
            let root = self.source_root(actor, workspace, directory)?;
            let path = if directory.is_some() {
                native_path(root.join(path).to_str().ok_or(Error::InvalidInput)?)?
            } else {
                document_path(&root, path)?
            };
            return read_source(path, *start_line, *end_line);
        }
        let root = self.source_root(actor, workspace, directory)?;
        let mut command = git::read_command(&root);
        let (path, allow_no_matches) = match &query {
            SourceQuery::Read { .. } => unreachable!("read handled above"),
            SourceQuery::Search { query, path } => {
                if query.is_empty() || query.contains(['\0', '\r', '\n']) {
                    return Err(Error::InvalidInput);
                }
                command.args(["-c", "core.quotePath=false", "grep", "--line-number", "--fixed-strings", "--no-textconv"]);
                let in_worktree = directory.is_none() || git::read_command(&root)
                    .args(["rev-parse", "--is-inside-work-tree"]).output()
                    .is_ok_and(|result| result.status.success() && result.stdout.starts_with(b"true"));
                command.args([if in_worktree { "--untracked" } else { "--no-index" }, "-I", "-e", query]);
                (path, true)
            }
            SourceQuery::Status { path } => {
                disable_filters(&root, &mut command)?;
                command.args([
                    "status",
                    "--porcelain=v1",
                    "--branch",
                    "--ignore-submodules=dirty",
                ]);
                (path, false)
            }
            SourceQuery::Diff { path } | SourceQuery::StagedDiff { path } => {
                let staged = matches!(query, SourceQuery::StagedDiff { .. });
                if !staged {
                    disable_filters(&root, &mut command)?;
                }
                command.args([
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                    "--ignore-submodules=dirty",
                    "--submodule=short",
                ]);
                if staged {
                    command.arg("--cached");
                }
                (path, false)
            }
            SourceQuery::LsFiles { path } => {
                command.args([
                    "-c",
                    "core.quotePath=false",
                    "ls-files",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                ]);
                (path, false)
            }
            SourceQuery::Show { path, revision } => {
                let revision = revision.as_deref().unwrap_or("HEAD");
                if !revision
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                    || !revision
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/_.-^~".contains(&b))
                    || revision.contains("..")
                {
                    return Err(Error::InvalidInput);
                }
                command.args([
                    "show",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                    "--ignore-submodules=all",
                    "--end-of-options",
                    revision,
                ]);
                (path, false)
            }
        };
        command.arg("--");
        if !path.is_empty() {
            command.arg(relative_document_path(path)?);
        }
        let (mut bytes, truncated, exit) = output(&mut command)?;
        if !truncated && exit != Some(0) && !(allow_no_matches && exit == Some(1)) {
            return Err(Error::Unavailable);
        }
        bytes.truncate(OUTPUT_BYTES);
        Ok(SourceInspection {
            text: String::from_utf8_lossy(&bytes).into_owned(),
            truncated,
            start_line: None,
            next_line: None,
        })
    }
}

fn read_source(
    path: std::path::PathBuf,
    start_line: u32,
    end_line: u32,
) -> Result<SourceInspection, Error> {
    if start_line == 0 || end_line < start_line {
        return Err(Error::InvalidInput);
    }
    if !fs::symlink_metadata(&path).map_err(read_error)?.is_file() {
        return Err(Error::InvalidInput);
    }
    let mut reader = BufReader::new(File::open(path).map_err(read_error)?);
    for _ in 1..start_line {
        if reader.skip_until(b'\n').map_err(read_error)? == 0 {
            break;
        }
    }
    let mut bytes = Vec::new();
    let mut next_line = start_line;
    let mut cut_line = false;
    while next_line <= end_line {
        let remaining = OUTPUT_BYTES + 1 - bytes.len();
        let previous_len = bytes.len();
        let read = (&mut reader)
            .take(remaining as u64)
            .read_until(b'\n', &mut bytes)
            .map_err(read_error)?;
        if read == 0 {
            break;
        }
        if bytes.len() > OUTPUT_BYTES {
            cut_line = true;
            if previous_len > 0 {
                bytes.truncate(previous_len);
            }
            break;
        }
        let Some(next) = next_line.checked_add(1) else {
            break;
        };
        next_line = next;
    }
    let truncated = cut_line || !reader.fill_buf().map_err(read_error)?.is_empty();
    let resume = (truncated && bytes.len() <= OUTPUT_BYTES).then_some(next_line);
    bytes.truncate(OUTPUT_BYTES);
    if bytes.contains(&0) {
        return Err(Error::InvalidInput);
    }
    Ok(SourceInspection {
        text: String::from_utf8_lossy(&bytes).into_owned(),
        truncated,
        start_line: Some(start_line),
        next_line: resume,
    })
}

// Git can invoke a configured clean or process filter while comparing worktree files.
fn disable_filters(root: &Path, command: &mut Command) -> Result<(), Error> {
    let (keys, truncated, exit) = output(git::read_command(root).args([
        "config",
        "--null",
        "--name-only",
        "--get-regexp",
        r"^filter\..*\.(clean|smudge|process|required)$",
    ]))?;
    if truncated || !matches!(exit, Some(0 | 1)) {
        return Err(Error::Unavailable);
    }
    let keys = std::str::from_utf8(&keys).map_err(|_| Error::InvalidInput)?;
    let mut count = 0;
    for key in keys.split_terminator('\0') {
        command.env(format!("GIT_CONFIG_KEY_{count}"), key).env(
            format!("GIT_CONFIG_VALUE_{count}"),
            if key.ends_with(".required") {
                "false"
            } else {
                ""
            },
        );
        count += 1;
    }
    command.env("GIT_CONFIG_COUNT", count.to_string());
    Ok(())
}

fn output(command: &mut Command) -> Result<(Vec<u8>, bool, Option<i32>), Error> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .ok_or(Error::Unavailable)?
        .take((OUTPUT_BYTES + 1) as u64)
        .read_to_end(&mut bytes);
    let truncated = bytes.len() > OUTPUT_BYTES;
    if truncated || read.is_err() {
        let _ = child.kill();
    }
    let exit = child.wait()?.code();
    read?;
    Ok((bytes, truncated, exit))
}
