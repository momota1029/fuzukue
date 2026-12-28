//! Export a confirmed revision to the selected device or published folder.
use super::*;
use anyhow::ensure;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::path::Path;

fn save(
    servers: &file_dialog::Servers,
    destination: file_dialog::Choice,
    format: &str,
    bytes: &[u8],
) -> Result<()> {
    let name = destination.name()?;
    let path = Path::new(&name);
    ensure!(
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(format)),
        tr!("v3-export-format", format = format)
    );
    match format {
        "tex" => {
            std::str::from_utf8(bytes).context(tr!("v3-tex-encoding"))?;
        }
        "pdf" => ensure!(bytes.starts_with(b"%PDF-"), tr!("v3-pdf-missing")),
        "zip" => ensure!(
            bytes.starts_with(b"PK\x03\x04") && bytes.len() <= fuzukue_v3::TEX_ZIP_BYTES,
            tr!("v3-zip-missing")
        ),
        _ => bail!(tr!("v3-format-unknown")),
    }
    destination.save(servers, bytes)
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
            self.status = tr!("v3-export-wait").into();
            return;
        }
        let file = self.file.clone();
        let suggested = Path::new(&file).with_extension(format);
        let servers = self.servers.clone();
        let prompt = file_dialog::save_as(
            servers.clone(),
            format,
            &suggested.to_string_lossy(),
            window,
            cx,
        );
        self.exporting = true;
        self.status.clear();
        let base = self.known.source.clone();
        let inputs = self.known.inputs.clone();
        let mut remote = self.config.endpoint.book_connection();
        cx.spawn_in(window, async move |desk, cx| {
            let result = async {
                let Ok(path) = prompt.await else {
                    return Ok::<_, anyhow::Error>(None);
                };
                let request = Request::Export {
                    file: file.clone(),
                    base: base.clone(),
                    inputs: inputs.clone(),
                    format: format.into(),
                };
                let data = smol::unblock(move || -> Result<Vec<u8>> {
                    match remote.call(request)? {
                        Reply::Export { bytes } => Ok(STANDARD.decode(bytes)?),
                        Reply::ExportPdf { bytes } if format == "pdf" => Ok(bytes.into_bytes()),
                        Reply::ExportTexZip { bytes } if format == "zip" => Ok(bytes.into_bytes()),
                        _ => bail!(tr!("v3-export-error")),
                    }
                })
                .await?;
                let current = desk.update_in(cx, |s, w, cx| {
                    s.servers.current == servers.current
                        && s.file == file
                        && s.known.source == base
                        && s.known.inputs == inputs
                        && !s.dirty(cx)
                        && s.conflicts.is_empty()
                        && !w.has_marked_text(cx)
                })?;
                ensure!(current, tr!("v3-export-changed"));
                let place = match &path {
                    file_dialog::Choice::Server { server, .. } => servers.name(*server).to_owned(),
                    file_dialog::Choice::Local(_) => tr!("v3-device").to_owned(),
                };
                let name = path.name()?;
                smol::unblock(move || save(&servers, path, format, &data)).await?;
                Ok(Some((name, place)))
            }
            .await;
            let _ = desk.update(cx, |s, cx| {
                s.exporting = false;
                s.status = match result {
                    Ok(None) => String::new(),
                    Ok(Some((name, place))) => tr!("v3-exported", name = name, place = place),
                    Err(e) => tr!("v3-export-stopped", e = format!("{e:#}")),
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
    fn save(path: PathBuf, format: &str, bytes: &[u8]) -> Result<()> {
        let choice = file_dialog::new_destination(path, format)?;
        let offline = file_dialog::Servers {
            current: 0,
            items: vec![],
        };
        super::save(&offline, choice, format, bytes)
    }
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
        let archive = name.with_extension("zip");
        assert!(save(name.clone(), "zip", b"wrong").is_err());
        assert!(!archive.exists());
        save(name.clone(), "zip", b"PK\x03\x04bytes")?;
        assert_eq!(fs::read(archive)?, b"PK\x03\x04bytes");
        Ok(())
    }
}
