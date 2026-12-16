use std::{path::{Path, PathBuf}, process::{Command, Stdio}};

use anyhow::{ensure, Context, Result};
use serde::Deserialize;

#[derive(Clone, Deserialize)]
pub(super) struct Preview {
    pub id: String,
    pub argv: Vec<String>,
    pub cwd: String,
    pub token: String,
}

pub(super) fn consume_if_current<T>(slot: &mut Option<T>, matches: impl FnOnce(&T) -> bool) -> Option<T> {
    let value = slot.take()?;
    matches(&value).then_some(value)
}

fn binary() -> Result<PathBuf> {
    let binary = std::env::current_exe()?.with_file_name(if cfg!(windows) { "fuzukue-server.exe" } else { "fuzukue-server" });
    ensure!(binary.is_file(), "The native fuzukue-server binary was not found alongside fuzukue-client");
    Ok(binary)
}

fn command(root: &Path) -> Result<Command> {
    let mut command = Command::new(binary()?);
    command.args(["research-harness", "method", "--root"])
        .arg(root).arg("run").stdin(Stdio::null());
    Ok(command)
}

pub(super) fn preview(root: &Path, id: &str) -> Result<Preview> {
    let output = command(root)?.arg(id).arg("--preview").output()?;
    ensure!(output.status.success(), "Method preview failed: {}", String::from_utf8_lossy(&output.stderr));
    let plan: Preview = serde_json::from_slice(&output.stdout).context("Invalid native Method preview")?;
    ensure!(plan.id == id && !plan.argv.is_empty() && Path::new(&plan.cwd).is_absolute()
        && plan.token.len() == 64 && plan.token.bytes().all(|byte| byte.is_ascii_hexdigit()), "Unsafe native Method preview");
    Ok(plan)
}

pub(super) fn execute(root: &Path, plan: &Preview) -> Result<String> {
    let output = command(root)?.arg(&plan.id).args(["--approved-plan", &plan.token]).output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let summary = format!("Method run {}: {}\n{}{}", plan.id, output.status, stdout.chars().take(4000).collect::<String>(), stderr.chars().take(1000).collect::<String>());
    ensure!(output.status.success(), "{summary}");
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_selection_and_duplicate_confirmation_are_consumed() {
        let plan = Preview { id: "synthetic-run".into(), argv: vec!["/tmp/mock-executable".into()], cwd: "/tmp".into(), token: "a".repeat(64) };
        let mut slot = Some(plan);
        assert!(consume_if_current(&mut slot, |plan| plan.id == "other-run").is_none());
        assert!(slot.is_none());
        let mut slot = Some(Preview { id: "synthetic-run".into(), argv: vec!["/tmp/mock-executable".into()], cwd: "/tmp".into(), token: "a".repeat(64) });
        assert!(consume_if_current(&mut slot, |plan| plan.id == "synthetic-run").is_some());
        assert!(consume_if_current(&mut slot, |_| true).is_none());
    }
}
