//! Compose an accepted server revision and save it through the local desktop.
//! The destination and the operating system's overwrite prompt stay on the client.
use super::*;
use anyhow::ensure;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{io::Write, path::Path};

fn save(mut path: PathBuf, format: &str, bytes: &[u8]) -> Result<()> {
    let explicit = path.extension().is_some();
    if !explicit {
        path.set_extension(format);
    }
    ensure!(
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(format)),
        "保存先に .{format} を指定してください"
    );
    match format {
        "tex" => {
            std::str::from_utf8(bytes).context("TeX の文字コードが不正です")?;
        }
        "pdf" => ensure!(bytes.starts_with(b"%PDF-"), "PDF を受け取れませんでした"),
        _ => bail!("未対応の形式です"),
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap_or_else(|| Path::new(".")))?;
    tmp.write_all(bytes)?;
    tmp.flush()?;
    if explicit {
        tmp.persist(path)?;
    } else {
        // A name derived after the chooser closed has not been confirmed.
        tmp.persist_noclobber(path)?;
    }
    Ok(())
}

impl Desk {
    pub(super) fn export(&mut self, format: &'static str, window: &mut Window, cx: &mut Cx) {
        if self.exporting {
            return;
        }
        if window.has_marked_text(cx)
            || self.busy()
            || self.dirty(cx)
            || !self.online
            || self.known.source.is_empty()
            || !self.conflicts.is_empty()
        {
            self.status = "同期が完了してから書き出してください".into();
            return;
        }
        let file = self.file.clone();
        let suggested = Path::new(&file).with_extension(format);
        let directory = dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(std::env::temp_dir);
        let prompt = cx.prompt_for_new_path(&directory, suggested.to_str());
        self.exporting = true;
        self.status.clear();
        let base = self.known.source.clone();
        let inputs = self.known.inputs.clone();
        let mut remote = self.config.endpoint.connection();
        cx.spawn_in(window, async move |desk, cx| {
            let result = async {
                let Some(path) = prompt.await?? else {
                    return Ok::<_, anyhow::Error>(false);
                };
                let request = Request::Export {
                    file: file.clone(),
                    base: base.clone(),
                    inputs: inputs.clone(),
                    format: format.into(),
                };
                let data = smol::unblock(move || -> Result<Vec<u8>> {
                    let Reply::Export { bytes } = remote.call(request)? else {
                        bail!("書き出しに失敗しました")
                    };
                    Ok(STANDARD.decode(bytes)?)
                })
                .await?;
                let current = desk.update_in(cx, |s, w, cx| {
                    s.file == file
                        && s.known.source == base
                        && s.known.inputs == inputs
                        && !s.dirty(cx)
                        && s.conflicts.is_empty()
                        && !w.has_marked_text(cx)
                })?;
                ensure!(current, "原稿が変わりました。もう一度書き出してください");
                smol::unblock(move || save(path, format, &data)).await?;
                Ok(true)
            }
            .await;
            let _ = desk.update(cx, |s, cx| {
                s.exporting = false;
                s.status = match result {
                    Ok(false) => String::new(),
                    Ok(true) => format!(".{format} をこの端末に保存しました"),
                    Err(e) => format!("書き出しを中止しました　{e:#}"),
                };
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn export_keeps_manuscript_and_implicit_names_intact() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let name = dir.path().join("観察");
        let source = name.with_extension("yu");
        fs::write(&source, "原本")?;
        assert!(save(source.clone(), "tex", b"wrong").is_err());
        assert_eq!(fs::read_to_string(source)?, "原本");
        save(name.clone(), "tex", b"first")?;
        assert!(save(name.clone(), "tex", b"second").is_err());
        assert_eq!(fs::read(name.with_extension("tex"))?, b"first");
        save(name.clone(), "pdf", b"%PDF-1.7")?;
        let pdf = name.with_extension("pdf");
        assert!(save(pdf.clone(), "pdf", b"wrong").is_err());
        assert_eq!(fs::read(pdf)?, b"%PDF-1.7");
        Ok(())
    }
}
