//! Reuse the same native UTF-8 and revision checks as terminal editing.
//! Never interpret a request as a CLI command or a path.
use std::collections::BTreeSet;
use std::fs;
use std::process::{Command, Output, Stdio};

use super::*;

/// A lexical, root-relative path. Refuse redirected parents even within the project,
/// special files and, on Unix, hard links. Only the caller can create missing parts.
pub(super) fn checked(root: &Path, relative: &Path) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    ensure!(!relative.as_os_str().is_empty(), "empty project path");
    for part in relative.components() {
        let Component::Normal(name) = part else {
            bail!("expected a plain relative path")
        };
        ensure!(
            !name.to_string_lossy().contains(['\\', ':']),
            "invalid path component"
        );
        path.push(name);
        let m = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        ensure!(m.is_file() || m.is_dir(), "linked or special file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(!m.is_file() || m.nlink() == 1, "hard-linked file");
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(m.file_attributes() & 0x400 == 0, "reparse point");
        }
    }
    Ok(path)
}

pub(super) fn cards(root: &Path, selected: &[&str]) -> Result<Vec<String>> {
    let config = checked(root, Path::new("harness.toml"))?;
    let table = toml::from_str::<toml::Table>(&fs::read_to_string(config)?)?;
    let dir = table
        .get("cards_dir")
        .and_then(toml::Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or("cards");
    let mut ids = BTreeSet::new();
    let valid = regex::Regex::new("^[a-z][a-z0-9-]*$")?;
    for category in fs::read_dir(checked(root, Path::new(dir))?)? {
        let path = category?.path();
        if !checked(root, path.strip_prefix(root)?)?.is_dir() {
            continue;
        }
        for entry in fs::read_dir(&path)? {
            let path = entry?.path();
            if path.extension().is_none_or(|ext| ext != "md") {
                continue;
            }
            let id = path
                .file_stem()
                .and_then(|name| name.to_str())
                .context("invalid card name")?;
            ensure!(
                valid.is_match(id)
                    && checked(root, path.strip_prefix(root)?)?.is_file()
                    && ids.insert(id.to_owned()),
                "invalid or duplicate card: {id}"
            );
        }
    }
    ensure!(!ids.is_empty(), "no writing cards");
    if selected.is_empty() {
        return Ok(ids.into_iter().collect());
    }
    let mut chosen = Vec::new();
    for &name in selected {
        ensure!(ids.remove(name), "unknown or duplicate card: {name}");
        chosen.push(name.to_owned());
    }
    Ok(chosen)
}

/// Launch only the same native executable. Neither the project nor the client
/// supplies a program, subcommand, environment or arbitrary command arguments.
pub(super) fn native(
    root: &Path,
    family: &str,
    args: &[&str],
    input: Option<&str>,
) -> Result<Output> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["research-harness", family, "--root"])
        .arg(root)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let sent = input.map(|text| child.stdin.take().unwrap().write_all(text.as_bytes()));
    let result = child.wait_with_output()?;
    if result.status.success() {
        sent.transpose()?;
    }
    Ok(result)
}

fn writing_cli(root: &Path, args: &[&str], input: Option<&str>) -> Result<Value> {
    let out = native(root, "writing", args, input)?;
    if out.status.success() {
        return Ok(serde_json::from_slice(&out.stdout)?);
    }
    if let Ok(report) = serde_json::from_slice::<Value>(&out.stdout) {
        if report["valid"] == false {
            return Ok(report);
        }
    }
    bail!("Writing: {}", String::from_utf8_lossy(&out.stderr).trim())
}

pub(super) fn writing(root: &Path, ids: &[String], action: Action) -> Result<Value> {
    let card = |id: &str| ensure_card(ids, id);
    match action {
        Action::Open => Ok(json!({"family":"writing","ids":ids})),
        Action::Inspect { id } => {
            card(&id)?;
            writing_cli(root, &["inspect", &id], None)
        }
        Action::Save {
            ref id,
            ref revision,
            ref content,
        }
        | Action::Preview {
            ref id,
            ref revision,
            ref content,
        } => {
            card(id)?;
            ensure!(
                revision.len() == 64 && revision.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid revision"
            );
            let args: &[&str] = if matches!(action, Action::Save { .. }) {
                &["save-edit", id, "--revision", revision]
            } else {
                &["preview-edit", id, "--revision", revision, "--review"]
            };
            writing_cli(root, args, Some(content))
        }
        Action::SlideNote { .. } => bail!("slide operation requires a slide session"),
        Action::Note {
            id,
            revision,
            text,
            quote,
            target,
            point,
            image,
            kind,
        } => {
            card(&id)?;
            ensure!(
                target.is_empty() && point.is_none() && image.is_none() && kind.is_empty(),
                "unexpected slide coordinates"
            );
            let inspected = writing_cli(root, &["inspect", &id], None)?;
            ensure!(
                inspected["revision"] == revision,
                "EDIT-CONFLICT: reopen {id} before commenting"
            );
            let name = format!("review-{}", random_hex::<16>()?);
            let mut note = format!("## {id}\n\nRevision: {revision}\n\n");
            if !quote.is_empty() {
                for line in quote.lines() {
                    note.push_str(&format!("> {line}\n"))
                }
                note.push('\n');
            }
            note.push_str(text.trim());
            note.push('\n');
            writing_cli(root, &["save-comments", &name], Some(&note))
        }
    }
}

fn ensure_card(ids: &[String], id: &str) -> Result<()> {
    ensure!(
        ids.iter().any(|name| name == id),
        "card not selected for this session"
    );
    Ok(())
}
