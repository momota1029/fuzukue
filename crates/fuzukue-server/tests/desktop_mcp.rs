//! End-to-end Linux regression suite. Requires the headless-shot toolchain.
#![cfg(target_os = "linux")]

use std::{fs::File, path::Path, process::Command};

#[test]
#[ignore = "Requires the Linux headless-shot toolchain and a private display"]
fn desktop_mcp() -> anyhow::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = std::env::current_exe()?;
    let target = target.ancestors().nth(3).unwrap();
    let binaries = tempfile::tempdir_in(target)?;
    let out = tempfile::Builder::new()
        .prefix("desktop-mcp-")
        .tempdir_in(target)?
        .keep();
    eprintln!("Desktop MCP captures in {}", out.display());
    let log = File::create(out.join("shot.log"))?;
    let mut failed = vec![];
    for name in [
        "baseline",
        "audit",
        "editor_replace",
        "editor_replace_all",
        "editor_save",
        "editor_save_all",
        "editor_save_environment",
        "editor_undo",
        "editor_redo",
    ] {
        let folder = if name == "baseline" {
            out.clone()
        } else {
            out.join(name)
        };
        let mut shot = Command::new("bash");
        shot.current_dir(&root)
            .args(["scripts/shot.sh", "--fuzukue-client-folder-actions"])
            .arg(&folder)
            .env("FUZUKUE_SHOT_MCP", "1")
            .env("FUZUKUE_SHOT_MCP_BINS", binaries.path())
            .env("FUZUKUE_HARNESS_LANG", "ja")
            .env_remove("FUZUKUE_SHOT_YUMARK_APP")
            .env_remove("FUZUKUE_SHOT_MCP_AUDIT")
            .env_remove("FUZUKUE_SHOT_MCP_PROMPT")
            .stdout(log.try_clone()?)
            .stderr(log.try_clone()?);
        let expected = match name {
            "baseline" => folder.join("ui-actions.log"),
            "audit" => {
                shot.env("FUZUKUE_SHOT_MCP_AUDIT", "1");
                folder.join("ui-actions.log")
            }
            _ => {
                shot.env("FUZUKUE_SHOT_MCP_PROMPT", name);
                folder.join(format!("mcp-{name}.png"))
            }
        };
        if !shot.status()?.success() || !expected.is_file() {
            failed.push(name);
        }
    }
    anyhow::ensure!(
        failed.is_empty(),
        "Failed {failed:?}, see {}/shot.log",
        out.display()
    );
    let mut check = Command::new("python3");
    check
        .current_dir(&root)
        .args([
            "-I",
            "-B",
            "scripts/ui-action-inventory.py",
            "--check",
            "--live-log",
        ])
        .arg(out.join("shot.log"));
    if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_none() {
        check.arg("--without-yumark");
    }
    anyhow::ensure!(check.status()?.success(), "Incorrect desktop MCP trace");
    Ok(())
}
