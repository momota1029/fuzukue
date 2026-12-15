//! Publish saved agent output with a private index in the job directory.
use crate::git;
use crate::store::{JobEntry, WorkspaceEntry};
use crate::{CommitId, Error, GitResult};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output};

pub(crate) fn checked(command: &mut Command) -> Result<Output, Error> {
    let output = command.output()?;
    if output.status.success() {
        Ok(output)
    } else {
        Err(Error::Unavailable)
    }
}

pub(crate) fn oid(command: &mut Command) -> Result<String, Error> {
    let bytes = checked(command)?.stdout;
    let value = std::str::from_utf8(&bytes)
        .map_err(|_| Error::InvalidRoot)?
        .trim();
    if !matches!(value.len(), 40 | 64) || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::InvalidRoot);
    }
    Ok(value.to_owned())
}

pub(crate) fn publish(
    workspace: &WorkspaceEntry,
    entry: &JobEntry,
    directory: &Path,
) -> Result<(GitResult, bool), Error> {
    let root = &workspace.workspace.root;
    git::verify(root, &workspace.identity)?;
    let input = directory.join("input");
    let output = directory.join("output");
    let private = tempfile::tempdir_in(directory)?;
    let input_index = private.path().join("input-index");
    let output_index = private.path().join("output-index");
    let parent = entry.job.input.base_commit.as_ref();
    let paths = private.path().join("paths");
    let input_tree = tree(workspace, entry, &input, &input_index, &paths)?;
    let tree = tree(workspace, entry, &output, &output_index, &paths)?;
    let git = || git::command(root);
    let changed = input_tree != tree;
    let mut commit = git();
    commit.args(["commit-tree", &tree]);
    if let Some(parent) = parent {
        commit.args(["-p", &parent.0]);
    }
    let commit = oid(commit.arg("-m").arg(job_commit_message(entry)))?;
    let reference = format!("refs/toryo/jobs/{}/{}", entry.directory, entry.job.id.0);
    checked(git().args(["update-ref", &reference, &commit, ""]))?;
    // Keep worker edits separate from changes already present in the snapshot.
    let changed_paths = if changed { diff_paths(root, &input_tree, &tree) } else { Vec::new() };
    let preexisting_paths = parent.map_or_else(Vec::new, |base| diff_paths(root, &base.0, &input_tree));
    Ok((GitResult { commit: CommitId(commit), reference, changed_paths, preexisting_paths }, changed))
}

fn diff_paths(root: &Path, from: &str, to: &str) -> Vec<String> {
    checked(git::read_command(root).args([
        "diff-tree", "-r", "--no-renames", "--name-only", "-z", from, to,
    ]))
    .map(|result| result.stdout.split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .scan(0usize, |bytes, path| {
            *bytes += path.len() + 8;
            (*bytes <= 64 * 1024).then_some(path)
        }).collect())
    .unwrap_or_default()
}

pub(crate) fn job_commit_message(entry: &JobEntry) -> String {
    let request = entry.agent.as_ref().map(|agent| &agent.request);
    commit_message(
        &entry.job.id.0,
        request.and_then(|request| request.commit_message.as_deref()),
        entry.worker_reports.commit_subject(),
        request.and_then(|request| request.todo_title.as_deref()),
        request.map_or("", |request| request.instruction.as_str()),
    )
}

fn commit_message(
    job_id: &str,
    explicit: Option<&str>,
    worker_subject: Option<&str>,
    todo_title: Option<&str>,
    instruction: &str,
) -> String {
    if let Some(message) = explicit {
        let message = message.replace('\0', "");
        if !message.trim().is_empty() {
            return format!("{}\n\nToryo-Job: {job_id}", message.trim());
        }
    }

    // The fuzukue server wraps delegated instructions with their reference context.
    let envelope = serde_json::from_str::<serde_json::Value>(instruction).ok();
    let instruction = envelope
        .as_ref()
        .and_then(|value| value.get("command"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or(instruction);

    let subject = [worker_subject, todo_title, Some(instruction)]
        .into_iter()
        .flatten()
        .filter_map(|text| text.trim_start().lines().next())
        .map(|line| {
            line.chars()
                .filter(|ch| !ch.is_control())
                .take(72)
                .collect::<String>()
        })
        .find(|line| !line.trim().is_empty() && line.trim() != job_id);
    let subject = subject.as_deref().map_or("Save project changes", str::trim);
    format!("{subject}\n\nToryo-Job: {job_id}")
}

fn tree(
    workspace: &WorkspaceEntry,
    entry: &JobEntry,
    output: &Path,
    index: &Path,
    names: &Path,
) -> Result<String, Error> {
    let git = || git::command_with_index(output, &workspace.identity.common, index);
    let parent = entry.job.input.base_commit.as_ref();
    checked(
        git()
            .arg("read-tree")
            .arg(parent.map_or("--empty", |id| &id.0)),
    )?;
    let listed = checked(git().args([
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ]))?;
    let mut paths = fs::File::create(names)?;
    for name in listed.stdout.split(|b| *b == 0).filter(|n| !n.is_empty()) {
        let path = crate::paths::git_path(name.to_vec())?;
        // ls-files reports nested repositories as directories. Never import their metadata.
        if !crate::paths::relative(&path)
            // Both indexes start at the parent. Leave omitted paths there, including
            // when a worker creates a replacement directory or overwrites an ancestor.
            || entry.job.input.excluded_inputs.iter().any(|item| git::overlaps(&item.path, &path))
            || git::excluded_input(&workspace.workspace.settings, &path)
            || crate::build_copies::generated(&path)
        {
            continue;
        }
        if !stageable(output, &path)? {
            continue;
        }
        paths.write_all(name)?;
        paths.write_all(&[0])?;
    }
    drop(paths);
    if fs::metadata(&names)?.len() != 0 {
        checked(
            git()
                .args([
                    "add",
                    "-A",
                    "-f",
                    "--pathspec-file-nul",
                    "--pathspec-from-file",
                ])
                .arg(git::command_path(names)),
        )?;
    }
    oid(git().arg("write-tree"))
}

// A cached name can still be listed after a directory has become a link.
// Do not even stat descendants through it. Missing files are real deletions
// only after the caller has filtered out excluded inputs.
fn stageable(root: &Path, path: &Path) -> Result<bool, Error> {
    let mut current = root.to_owned();
    let mut parts = path.iter().peekable();
    while let Some(part) = parts.next() {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(info) if parts.peek().is_none() => return Ok(!info.is_dir()),
            Ok(info) if info.is_dir() => {}
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::commit_message;

    #[test]
    fn prefers_worker_subject_and_puts_job_id_in_trailer() {
        assert_eq!(
            commit_message("job-123", None, Some("  Fix checkout\nExtra details"), Some("TODO title"), "Update Git"),
            "Fix checkout\n\nToryo-Job: job-123"
        );
    }

    #[test]
    fn explicit_message_keeps_its_body_and_overrides_generated_subjects() {
        assert_eq!(
            commit_message("job-123", Some("Explicit subject\n\nKeep these details"), Some("Worker subject"), Some("TODO title"), "Instruction"),
            "Explicit subject\n\nKeep these details\n\nToryo-Job: job-123"
        );
    }

    #[test]
    fn prefers_linked_todo_title_to_instruction_when_worker_subject_is_blank() {
        assert_eq!(
            commit_message("job-123", Some(" "), Some(" "), Some("結果を保存する"), "Instruction"),
            "結果を保存する\n\nToryo-Job: job-123"
        );
    }

    #[test]
    fn falls_back_to_first_line_of_delegated_instruction() {
        let instruction = serde_json::json!({
            "command": "\n  Improve result commits  \nDetails",
            "memory_reference": ["Context"]
        });
        assert_eq!(
            commit_message("job-123", None, Some("  "), None, &instruction.to_string()),
            "Improve result commits\n\nToryo-Job: job-123"
        );
    }

    #[test]
    fn limits_plain_instruction_subject_by_character_count() {
        let instruction = format!("{}\nDetails", "作".repeat(80));
        assert_eq!(
            commit_message("job-123", None, None, None, &instruction),
            format!("{}\n\nToryo-Job: job-123", "作".repeat(72))
        );
    }

    #[test]
    fn uses_generic_subject_when_only_job_id_is_available() {
        assert_eq!(
            commit_message("job-123", None, Some("job-123"), None, "job-123"),
            "Save project changes\n\nToryo-Job: job-123"
        );
    }
}
