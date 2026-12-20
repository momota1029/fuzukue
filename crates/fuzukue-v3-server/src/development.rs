use super::Server;
use anyhow::{ensure, Context, Result};
use fuzukue_v3::Reply;
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
};

impl Server {
    pub fn authorize_development(&self, key: &str) -> Result<()> {
        ensure!(
            self.desktop.as_deref() == Some(key) || self.development,
            "開発には起動元の端末か開発を有効にしたサーバーが必要です"
        );
        Ok(())
    }
    pub fn development_diff(&self, key: String, file: String, workspace: String) -> Result<Reply> {
        self.authorize_development(&key)?;
        let root = {
            let store = self.store.lock().unwrap();
            ensure!(
                store
                    .thread(&file)?
                    .development
                    .as_ref()
                    .is_some_and(|v| v.contains(&workspace)),
                "作業先が変わりました"
            );
            store.folders.development_path(&workspace)?
        };
        let mut text = git(&root, &["status", "--short", "--", "."])?;
        if !text.is_empty() {
            for mode in ["--cached", "--patch"] {
                text.push('\n');
                text.push_str(&git(
                    &root,
                    &["diff", "--no-ext-diff", "--no-textconv", mode, "--", "."],
                )?);
            }
        }
        Ok(Reply::DevelopmentDiff { text })
    }
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .current_dir(root)
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=false",
            "-c",
            "color.ui=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .context("Git unavailable")?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes);
    let status = child.wait()?;
    read?;
    ensure!(
        bytes.len() <= 2 * 1024 * 1024,
        "差分が 2 MiB を超えています"
    );
    ensure!(status.success(), "Git の作業ツリーでのみ差分を表示できます");
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
