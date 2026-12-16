//! Export only the open manuscript or an explicitly chosen PDF passage.
//! A document locator belongs to Toryo, never to the client's filesystem.
use std::{io::Write, path::Path};

use anyhow::{ensure, Context as _, Result};
use fuzukue_i18n::Locale;
use gpui_kit::{
    base::Disableable as _, div, prelude::*, Context, PromptButton, PromptLevel, Window,
};
use gpui_pdf::PdfEvent;
use serde_json::json;

use super::Viewer;
use crate::sizes::touch_button;

struct PdfLesson {
    name: String,
    page: u32,
    selection: Option<String>,
}

impl PdfLesson {
    fn new(locator: &str, page: usize, selection: Option<String>) -> Option<Self> {
        // Protocol paths use / even when the host and client have different OSes.
        let name = locator.rsplit('/').next()?;
        if !name.to_ascii_lowercase().ends_with(".pdf") || name.contains(['\\', ':']) {
            return None;
        }
        Some(Self {
            name: name.to_owned(),
            page: u32::try_from(page).ok()?.checked_add(1)?,
            selection,
        })
    }

    fn manuscript(&self, include_quote: bool, locale: Locale) -> String {
        let location = format!("p. {}", self.page);
        let mut source = json!({
            "title": self.name, "location": location, "pdf": self.name, "page": self.page,
            "rights": locale.text("editor-study-pdf-rights"),
        });
        if let Some(text) = self.selection.as_ref().filter(|_| include_quote) {
            source["quote"] = json!(text);
            source["original"] = json!(text);
        }
        let book = json!({
            "version": 1, "id": format!("pdf-{:032x}", rand::random::<u128>()),
            "title": self.name,
            "sections": [{
                "id": "section-1", "chapter": location, "title": self.name,
                "lecture": locale.text("editor-study-pdf-draft"), "source": source,
            }],
        });
        format!("```fuzukue-study\n{book}\n```\n")
    }
}

fn private_editor(source: &str) -> Result<String> {
    // As for a moved CLI export, the local directory cannot be assumed to
    // contain the host's siblings. Keep the paths in the editable data.
    let html = fuzukue_reading::study::render(source)?;
    Ok(html.replacen("data-siblings=\"yes\"", "data-siblings=\"no\"", 1))
}

fn save_new(path: &Path, html: &str) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("html")),
        "Expected a local .html file"
    );
    ensure!(
        path.file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| !s.contains([':', '\\']) && !s.contains(char::is_control)),
        "Invalid file name"
    );
    #[cfg(windows)]
    ensure!(
        matches!(path.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))),
        "Expected a local drive"
    );
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("Missing directory")?)?;
    temp.write_all(html.as_bytes())?;
    temp.flush()?;
    temp.persist_noclobber(path)?;
    Ok(())
}

impl Viewer {
    pub(super) fn track_study_selection(&mut self, event: &PdfEvent) {
        let Some(remote) = &mut self.remote else {
            return;
        };
        match event {
            PdfEvent::PageTextSelected { page, text, .. } if !text.trim().is_empty() => {
                remote.study_selection = Some((*page, text.clone()));
            }
            PdfEvent::SelectionCleared | PdfEvent::LoadFailed => remote.study_selection = None,
            _ => {}
        }
    }

    fn pdf_lesson(&self, cx: &Context<Self>) -> Option<PdfLesson> {
        let remote = self.remote.as_ref()?;
        let pdf = remote.pdf.as_ref()?.read(cx);
        let (page, selection) = match &remote.study_selection {
            Some((page, text)) if pdf.selected_text().is_some() => (*page, Some(text.clone())),
            _ => (pdf.reading_position()?.page, None),
        };
        PdfLesson::new(&remote.file.locator.relative_path, page, selection)
    }

    pub(super) fn pdf_study_action(&self, cx: &Context<Self>) -> impl IntoElement {
        let locale = self.locale();
        div()
            .flex()
            .flex_none()
            .items_center()
            .px_2()
            .gap_2()
            .text_sm()
            .child(
                touch_button("pdf-create-study")
                    .label(locale.text("editor-study-pdf-create"))
                    .outline()
                    .disabled(self.rename_pending)
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(lesson) = this.pdf_lesson(cx) {
                            this.choose_study_copy(CopySource::Pdf(lesson), window, cx);
                        } else {
                            this.notice =
                                Some(this.locale().text("editor-study-pdf-not-ready").into());
                            cx.notify();
                        }
                    })),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(locale.text("editor-study-pdf-hint")),
            )
    }

    pub(super) fn export_study(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.study.is_some() {
            self.choose_study_copy(CopySource::Study(self.document.source.clone()), window, cx);
        }
    }

    fn choose_study_copy(&self, source: CopySource, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.locale();
        let mut choices = Vec::new();
        let detail = match &source {
            CopySource::Study(_) => {
                choices.push(PromptButton::new(locale.text("editor-study-save-html")));
                locale.text("editor-study-private-info").to_owned()
            }
            CopySource::Pdf(lesson) => {
                choices.push(PromptButton::new(locale.text("editor-study-link-only")));
                let mut detail = format!(
                    "{} · p. {}\n{}",
                    lesson.name,
                    lesson.page,
                    locale.text("editor-study-pdf-info")
                );
                if let Some(text) = &lesson.selection {
                    choices.push(PromptButton::new(locale.text("editor-study-with-quote")));
                    detail.push_str(&format!(
                        "\n\n{} 「{}」",
                        locale.text("editor-study-quote-info"),
                        text.chars().take(120).collect::<String>()
                    ));
                }
                detail
            }
        };
        let cancel = choices.len();
        choices.push(PromptButton::cancel(locale.text("fuzukue-client-cancel")));
        let answer = window.prompt(
            PromptLevel::Info,
            locale.text("editor-study-private"),
            Some(&detail),
            &choices,
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            let Ok(choice) = answer.await else { return };
            if choice >= cancel {
                return;
            }
            let source = match source {
                CopySource::Study(text) => text,
                CopySource::Pdf(lesson) => lesson.manuscript(choice == 1, locale),
            };
            let result: Result<_> = async {
                let html = cx
                    .background_executor()
                    .spawn(async move { private_editor(&source) })
                    .await?;
                let directory = dirs::document_dir()
                    .or_else(dirs::home_dir)
                    .context("No local user directory")?;
                let picker = cx.update(|_, cx| {
                    cx.prompt_for_new_path(&directory, Some("private.study.html"))
                })?;
                let Some(path) = picker.await?? else {
                    return Ok(None);
                };
                cx.background_executor()
                    .spawn(async move {
                        save_new(&path, &html)?;
                        Ok(Some(path))
                    })
                    .await
            }
            .await;
            match result {
                Ok(None) => {}
                Ok(Some(path)) => {
                    let detail = format!(
                        "{}\n\n{}",
                        path.display(),
                        locale.text("editor-study-reopen")
                    );
                    let answer = cx.prompt(
                        PromptLevel::Info,
                        locale.text("editor-study-saved"),
                        Some(&detail),
                        &[
                            PromptButton::cancel(locale.text("editor-study-done")),
                            PromptButton::new(locale.text("editor-study-open-html")),
                        ],
                    );
                    if matches!(answer.await, Ok(1)) {
                        let _ = cx.update(|_, cx| cx.open_with_system(&path));
                    }
                }
                Err(error) => {
                    let _ = view.update(cx, |this, cx| {
                        this.notice = Some(format!(
                            "{} {error}",
                            locale.text("editor-study-export-error")
                        ));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }
}

enum CopySource {
    Study(String),
    Pdf(PdfLesson),
}

#[cfg(test)]
mod tests;
