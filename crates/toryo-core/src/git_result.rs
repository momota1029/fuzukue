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
    let commit = oid(commit
        .arg("-m")
        .arg(commit_message(
            &entry.job.id.0,
            entry.worker_reports.commit_subject(),
            entry
                .agent
                .as_ref()
                .map_or("", |agent| agent.request.instruction.as_str()),
        )))?;
    let reference = format!("refs/toryo/jobs/{}/{}", entry.directory, entry.job.id.0);
    checked(git().args(["update-ref", &reference, &commit, ""]))?;
    let changed_paths = if changed {
        // Compare the two workspace trees so pre-existing dirty files are not attributed to the job.
        checked(git().args(["diff-tree", "-r", "--no-renames", "--name-only", "-z", &input_tree, &tree]))
            .map(|result| result.stdout.split(|byte| *byte == 0)
                .filter(|path| !path.is_empty())
                .map(|path| String::from_utf8_lossy(path).into_owned())
                .scan(0usize, |bytes, path| {
                    *bytes += path.len() + 8;
                    (*bytes <= 64 * 1024).then_some(path)
                }).collect())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok((GitResult { commit: CommitId(commit), reference, changed_paths }, changed))
}

fn commit_message(job_id: &str, worker_subject: Option<&str>, instruction: &str) -> String {
    // The fuzukue server wraps delegated instructions with their reference context.
    let envelope = serde_json::from_str::<serde_json::Value>(instruction).ok();
    let instruction = envelope
        .as_ref()
        .and_then(|value| value.get("command"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or(instruction);

    let subject = [worker_subject.unwrap_or_default(), instruction]
        .into_iter()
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
            || git::excluded_input(&workspace.workspace.settings, &path)
            || crate::build_copies::generated(&path)
        {
            continue;
        }
        if fs::symlink_metadata(output.join(&path)).is_ok_and(|m| m.is_dir()) {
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

#[cfg(test)]
mod tests {
    use super::commit_message;

    #[test]
    fn prefers_worker_subject_and_puts_job_id_in_trailer() {
        assert_eq!(
            commit_message("job-123", Some("  Fix checkout\nExtra details"), "Update Git"),
            "Fix checkout\n\nToryo-Job: job-123"
        );
    }

    #[test]
    fn falls_back_to_first_line_of_delegated_instruction() {
        let instruction = serde_json::json!({
            "command": "\n  Improve result commits  \nDetails",
            "memory_reference": ["Context"]
        });
        assert_eq!(
            commit_message("job-123", Some("  "), &instruction.to_string()),
            "Improve result commits\n\nToryo-Job: job-123"
        );
    }

    #[test]
    fn limits_plain_instruction_subject_by_character_count() {
        let instruction = format!("{}\nDetails", "作".repeat(80));
        assert_eq!(
            commit_message("job-123", None, &instruction),
            format!("{}\n\nToryo-Job: job-123", "作".repeat(72))
        );
    }

    #[test]
    fn uses_generic_subject_when_only_job_id_is_available() {
        assert_eq!(
            commit_message("job-123", Some("job-123"), "job-123"),
            "Save project changes\n\nToryo-Job: job-123"
        );
    }
}
