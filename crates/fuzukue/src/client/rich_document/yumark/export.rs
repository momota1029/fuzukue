//! Save a local .tex snapshot of the latest successful, canonical build.
//! The current manuscript and any other open drafts stay in their editors.
use std::io::{self, Write};

use super::*;

#[derive(PartialEq, Eq)]
pub(super) enum State {
    Queued,
    Generating,
    Choosing,
}

impl Preview {
    pub(super) fn take_export(&mut self) -> Option<Request> {
        if self.export != Some(State::Queued) {
            return None;
        }
        self.export = Some(State::Generating);
        Some(self.requested)
    }

    fn status(&mut self, locale: Locale, result: Result<bool, String>) {
        self.export = None;
        self.message = match result {
            Ok(false) => None,
            Ok(true) => Some(locale.text("editor-yumark-exported").to_owned()),
            Err(error) => Some(format!(
                "{} {error}",
                locale.text("editor-yumark-export-error")
            )),
        }
    }
}

impl Viewer {
    pub(super) fn export_latex(
        &mut self,
        _: &gpui_kit::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_marked_text(cx) {
            return;
        }
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        let Some(input) = workspace.source_input().cloned() else {
            return;
        };
        let Some(preview) = &mut workspace.yumark else {
            return;
        };
        if !preview.ready()
            || !preview.page.as_ref().is_some_and(|page| {
                page.features.latex && input.read(cx).text() == page.source.as_ref()
            })
        {
            return;
        }
        preview.message = None;
        preview.export = Some(State::Queued);
        let _ = preview.wake.try_send(());
        cx.notify();
    }

    pub(super) fn save_latex(
        &mut self,
        request: Request,
        result: Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale = self.locale();
        let suggested = self.path.with_extension("tex");
        let Some(preview) = self.yumark_mut() else {
            return;
        };
        if preview.requested != request || preview.export != Some(State::Generating) {
            return;
        }
        let contents = match result {
            Err(error) => {
                preview.status(locale, Err(error));
                cx.notify();
                return;
            }
            Ok(text) => text,
        };
        preview.export = Some(State::Choosing);
        let owner = preview.wake.clone();
        let directory = dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(std::env::temp_dir);
        let filename = suggested
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("main.tex");
        // The headless fixture supplies its own path in an isolated test directory.
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        let chosen = preview.shot_destination.take();
        #[cfg(not(all(target_os = "linux", feature = "headless-shot")))]
        let chosen: Option<PathBuf> = None;
        let prompt = chosen
            .is_none()
            .then(|| cx.prompt_for_new_path(&directory, Some(filename)));
        cx.spawn_in(window, async move |viewer, cx| {
            let path = if let Some(prompt) = prompt {
                match prompt.await {
                    Ok(result) => result.map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                }
            } else {
                Ok(chosen)
            };
            let current = viewer.update(cx, |this, _| {
                this.yumark_mut().is_some_and(|preview| {
                    preview.requested == request
                        && preview.wake.same_channel(&owner)
                        && preview.export == Some(State::Choosing)
                })
            });
            if !matches!(current, Ok(true)) {
                return;
            }
            let result = match path {
                Ok(Some(path)) => smol::unblock(move || write_tex(path, &contents))
                    .await
                    .map(|_| true)
                    .map_err(|e| e.to_string()),
                Ok(None) => Ok(false),
                Err(error) => Err(error),
            };
            let _ = viewer.update(cx, |this, cx| {
                if let Some(preview) = this.yumark_mut() {
                    if preview.requested == request && preview.wake.same_channel(&owner) {
                        preview.status(locale, result);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }
}

fn write_tex(mut path: PathBuf, text: &str) -> io::Result<()> {
    let explicit = path.extension().is_some();
    if !explicit {
        path.set_extension("tex");
    }
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("tex"))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, ".tex"));
    }
    let mut stage = tempfile::NamedTempFile::new_in(
        path.parent().unwrap_or_else(|| std::path::Path::new(".")),
    )?;
    stage.write_all(text.as_bytes())?;
    stage.flush()?;
    if explicit {
        stage.persist(path)?;
    } else {
        // The native dialog never offered to replace a file under this name.
        stage.persist_noclobber(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn save_as_protects_manuscripts_and_unconfirmed_names() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let original = directory.path().join("原稿.yu");
        let stem = directory.path().join("原稿");
        fs::write(&original, "original")?;
        assert!(write_tex(original.clone(), "bad").is_err());
        assert_eq!(fs::read_to_string(original)?, "original");
        write_tex(stem.clone(), "1")?;
        assert!(write_tex(stem.clone(), "2").is_err());
        let output = stem.with_extension("tex");
        assert_eq!(fs::read_to_string(&output)?, "1");
        write_tex(output.clone(), "日本語")?;
        assert_eq!(fs::read_to_string(output)?, "日本語");
        Ok(())
    }
}
