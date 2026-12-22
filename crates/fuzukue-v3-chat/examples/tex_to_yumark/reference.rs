//! Explicit local reference mode. Only a verified canvas report goes to
//! the Python matcher. Normal migrations use the host's built-in reader.
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{layout::Host, math, Files};
use serde_json::{json, Value};
use std::{
    io::{Seek, SeekFrom},
    path::Path,
    process::{Command, Stdio},
};

pub(super) fn measure(source: &str, files: &Files) -> Result<Value> {
    let fonts = std::env::var("YUMARK_FONTS").context("Missing YUMARK_FONTS")?;
    let mut host = Host::launch(
        "FUZUKUE_YUMARK_CANVAS",
        &["--measure-layout", "main.yu", &fonts, ""],
    )?
    .for_batch();
    let mut changes = json!({"main.yu":math::for_composer(source).text});
    for (name, value) in files {
        if name.ends_with(".bib")
            || matches!(
                name.as_str(),
                fuzukue_v3::layout::REFERENCE_INPUT | fuzukue_v3::yumark_images::MEDIA_INPUT
            )
        {
            changes[name] = json!(value);
        }
    }
    let report =
        host.request(json!({"op":"build","changes":changes,"revision":1,"english":false}))?;
    ensure!(
        report["key"].is_string() && report["lines"].is_array(),
        "この組版エンジンでは文字座標を取得できません"
    );
    Ok(report)
}

fn matcher() -> Command {
    let python = std::env::var_os("FUZUKUE_TEX_PYTHON").unwrap_or_else(|| "python3".into());
    let mut cmd = Command::new(python);
    cmd.args([
        "-B",
        "-P",
        "-c",
        include_str!("../../../../scripts/fit-tex-layout.py"),
    ]);
    cmd
}
pub(super) fn day(path: &Path) -> Result<Option<chrono::NaiveDate>> {
    ensure!(path.is_file(), "参照 PDF が見つかりません");
    let r = matcher()
        .arg("--title-date")
        .arg(std::path::absolute(path)?)
        .stdin(Stdio::null())
        .output()
        .context("PDF の照合には Python 3.11 以降と PyMuPDF が必要です")?;
    ensure!(
        r.status.success(),
        "{}",
        String::from_utf8_lossy(&r.stderr).trim()
    );
    Ok(std::str::from_utf8(&r.stdout)?.trim().parse().ok())
}
pub(super) fn fit(path: &Path, source: &str, files: &Files) -> Result<Value> {
    ensure!(path.is_file(), "参照 PDF が見つかりません");
    ensure!(
        source.contains("js-v1 class=")
            || source.contains("use std::mark::js::")
            || source.contains("use std::mark::beamer::"),
        "この文書クラスでは参照 PDF による配置を利用できません"
    );
    // Keep the report out of the user's working directory and avoid
    // inherited stdin or a pipe deadlock if the matcher exits early.
    let mut input = tempfile::tempfile()?;
    serde_json::to_writer(&mut input, &measure(source, files)?)?;
    input.seek(SeekFrom::Start(0))?;
    let result = matcher()
        .arg(std::path::absolute(path)?)
        .stdin(Stdio::from(input))
        .output()
        .context("PDF の照合には Python 3.11 以降と PyMuPDF が必要です")?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr).trim()
    );
    Ok(serde_json::from_slice(&result.stdout)?)
}
