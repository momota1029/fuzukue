//! Local conflict recovery is available even when the workspace is offline.

use std::{
    io::Write,
    path::{Path, PathBuf},
};

use fuzukue_i18n::{FluentArgs, Locale};
use gpui_kit::{App, Task};

pub(crate) fn keep(name: &str, draft: String, locale: Locale, cx: &App) -> Task<String> {
    let name = name.to_owned();
    cx.background_executor().spawn(async move {
        let saved = dirs::download_dir()
            .filter(|dir| dir.is_dir())
            .or_else(dirs::home_dir)
            .ok_or(std::io::ErrorKind::NotFound.into())
            .and_then(|dir| write_copy(&dir, &name, &draft));
        let mut args = FluentArgs::new();
        match saved {
            Ok(path) => {
                args.set("path", path.display().to_string());
                locale.format("editor-copy-saved", &args)
            }
            Err(error) => {
                args.set("error", error.to_string());
                locale.format("editor-copy-failed", &args)
            }
        }
    })
}

fn write_copy(dir: &Path, name: &str, draft: &str) -> std::io::Result<PathBuf> {
    // Only suggest text extensions. The name can come from a remote workspace.
    let path = Path::new(name);
    let stem: String = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
        .take(36)
        .collect();
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let suffix = match extension.as_str() {
        "md" | "markdown" | "tex" | "bib" | "typ" => format!(".{extension}"),
        _ => ".txt".to_owned(),
    };
    let mut copy = tempfile::Builder::new()
        .prefix(&format!("draft-{stem}-"))
        .suffix(&suffix)
        .tempfile_in(dir)?;
    copy.write_all(draft.as_bytes())?;
    copy.as_file().sync_all()?;
    Ok(copy.keep()?.1)
}

#[test]
fn copies_are_unique_and_preserve_the_exact_draft() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let first = write_copy(dir.path(), "../résumé.tex", "Δ draft\r\n")?;
    let second = write_copy(dir.path(), "../résumé.tex", "second")?;
    assert_ne!(first, second);
    assert_eq!(first.parent(), Some(dir.path()));
    assert_eq!(first.extension().unwrap(), "tex");
    assert_eq!(std::fs::read_to_string(first)?, "Δ draft\r\n");
    assert_eq!(std::fs::read_to_string(second)?, "second");
    Ok(())
}

#[test]
fn recovery_copy_keeps_even_the_bytes_above_the_save_limit() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let line = "推敲中\r\n";
    let draft = line.repeat(fuzukue_server_protocol::MAX_DOCUMENT_BYTES / line.len() + 1);
    assert!(!fuzukue_server_protocol::valid_document_text(&draft));
    let saved = write_copy(dir.path(), "原稿.tex", &draft)?;
    assert!(std::fs::read(saved)? == draft.as_bytes());
    Ok(())
}
