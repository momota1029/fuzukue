use std::{io::Write, path::Path};

use fuzukue_i18n::Locale;
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        h_flex,
        input::{Editor, EditorState},
        v_flex, ActiveTheme as _,
    },
    div,
    prelude::*,
    Context, Entity, FocusHandle, Focusable, Window,
};

use super::*;
use crate::sizes::touch_button;

pub(crate) struct Reading {
    editor: Entity<EditorState>,
    text: String,
    locale: Locale,
    notice: Option<&'static str>,
    saving: bool,
}

impl Reading {
    pub(crate) fn new(
        text: String,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            editor: cx.new(|cx| {
                EditorState::new(window, cx)
                    .soft_wrap(true)
                    .default_value(text.clone())
            }),
            text,
            locale,
            notice: None,
            saving: false,
        }
    }

    pub(crate) fn append(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.text.len() + text.len() + 2 > MAX_DOCUMENT_VIEW_BYTES {
            return false;
        }
        self.text.push_str("\n\n");
        self.text.push_str(text);
        self.editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .soft_wrap(true)
                .default_value(self.text.clone())
        });
        self.notice = None;
        cx.notify();
        true
    }

    pub(crate) fn focus(&self, cx: &gpui_kit::App) -> FocusHandle {
        self.editor.read(cx).focus_handle(cx)
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let directory = dirs::document_dir().unwrap_or_else(std::env::temp_dir);
        let picker = cx.prompt_for_new_path(&directory, Some("literature-reading.txt"));
        let contents = self.text.clone();
        self.saving = true;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = match picker.await {
                Ok(Ok(Some(path))) => Some(
                    cx.background_executor()
                        .spawn(async move { save_new(&path, &contents) })
                        .await
                        .is_ok(),
                ),
                Ok(Ok(None)) => None,
                _ => Some(false),
            };
            let _ = view.update(cx, |this, cx| {
                this.saving = false;
                this.notice = result.map(|ok| {
                    if ok {
                        "literature-reading-saved"
                    } else {
                        "literature-reading-save-error"
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }
}

fn save_new(path: &Path, contents: &str) -> std::io::Result<()> {
    if path.extension().and_then(|extension| extension.to_str()) != Some("txt") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Expected a .txt destination",
        ));
    }
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut pending = tempfile::NamedTempFile::new_in(directory)?;
    pending.write_all(contents.as_bytes())?;
    pending
        .persist_noclobber(path)
        .map_err(|error| error.error)?;
    Ok(())
}

impl gpui_kit::Render for Reading {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("literature-reading-tab")
            .size_full()
            .min_h_0()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .p_3()
                    .child(
                        div()
                            .font_semibold()
                            .child(self.locale.text("literature-reading")),
                    )
                    .child(
                        touch_button("literature-reading-export")
                            .label(self.locale.text("literature-reading-export"))
                            .disabled(self.saving)
                            .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
                    ),
            )
            .children(
                self.notice
                    .map(|key| div().px_3().child(self.locale.text(key))),
            )
            .child(
                div().flex_1().min_h_0().p_3().child(
                    Editor::new(&self.editor)
                        .size_full()
                        .readonly(true)
                        .aria_label(self.locale.text("literature-reading")),
                ),
            )
    }
}

pub(super) fn excerpt(
    locale: Locale,
    location: &Location,
    entry: &Entry,
    detail: Detail,
    passage: Option<&str>,
) -> String {
    let mut text = format!("{} [{}]\n", entry.title, entry.id);
    if let Some(class) = entry.class {
        line(
            &mut text,
            locale.text("literature-class"),
            locale.text(class.key()),
        );
        line(
            &mut text,
            locale.text("literature-review"),
            locale.text(review_key(entry.review)),
        );
    }
    if let Some(card) = detail
        .card
        .as_deref()
        .and_then(|path| location.reference(path, Target::Claim))
    {
        line(
            &mut text,
            locale.text("literature-open-claim"),
            location.display_path(&card),
        );
    }
    line(
        &mut text,
        locale.text("literature-conditions"),
        &detail.conditions,
    );
    let body = passage.unwrap_or(&detail.body);
    if !body.is_empty() {
        text.push_str("\n");
        text.push_str(body.trim_end());
        text.push('\n');
    }
    if let Some(groups) = detail.groups {
        for (key, records) in [
            ("literature-supports", groups.supports),
            ("literature-against", groups.against),
            ("literature-null", groups.null),
            ("literature-context", groups.context),
        ] {
            text.push_str(&format!("\n{} ({})\n", locale.text(key), records.len()));
            for record in records {
                record_text(&mut text, locale, location, record);
            }
        }
    }
    if let Some(record) = detail.record {
        record_text(&mut text, locale, location, record);
    }
    if let Some(source) = detail.source_info {
        source_text(&mut text, locale, location, &source);
    }
    for search in detail.searches {
        text.push_str(&format!(
            "\n{} [{}] {}\n",
            locale.text("literature-search-log"),
            search.id,
            search.date
        ));
        line(&mut text, locale.text("literature-hits"), &search.hits);
        line(
            &mut text,
            locale.text("literature-screened"),
            &search.screened,
        );
    }
    text
}

fn line(text: &mut String, label: &str, value: &str) {
    use std::fmt::Write as _;
    if !value.is_empty() {
        let _ = writeln!(text, "{label} · {value}");
    }
}

fn source_text(text: &mut String, locale: Locale, location: &Location, source: &Source) {
    line(
        text,
        locale.text("literature-sources"),
        &format!("{} [{}]", source.title, source.id),
    );
    if let Some(card) = source
        .card
        .as_deref()
        .and_then(|path| location.reference(path, Target::Source))
    {
        line(text, locale.text("literature-sources"), location.display_path(&card));
    }
    for original in &source.originals {
        if let Some(path) = location.reference(original, Target::Original) {
            line(
                text,
                locale.text("literature-open-original"),
                location.display_path(&path),
            );
        }
    }
    line(text, locale.text("literature-depth"), &source.depth);
    line(text, locale.text("literature-license"), &source.license);
}

fn record_text(text: &mut String, locale: Locale, location: &Location, record: Record) {
    text.push_str(&format!("\n[{}] {}\n", record.id, record.about));
    if record.missing {
        text.push_str(locale.text("literature-missing-record"));
        text.push('\n');
        return;
    }
    line(text, locale.text("literature-sources"), &record.source);
    line(
        text,
        locale.text("literature-location"),
        if record.loc.is_empty() {
            locale.text("literature-missing-locator")
        } else {
            &record.loc
        },
    );
    line(
        text,
        locale.text("literature-conditions"),
        &record.conditions,
    );
    line(
        text,
        locale.text("literature-group-conditions"),
        &record.group_conditions,
    );
    line(text, locale.text("literature-direction"), &record.direction);
    if let Some(path) = record
        .file
        .as_deref()
        .and_then(|path| location.reference(path, Target::Record))
    {
        line(text, locale.text("literature-records"), location.display_path(&path));
    }
    if let Some(source) = &record.source_info {
        source_text(text, locale, location, source);
    } else {
        line(
            text,
            locale.text("literature-sources"),
            locale.text("literature-source-unavailable"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literature_reading_preserves_quote_and_evidence_provenance() {
        let locator = DocumentLocator {
            toryo_id: "synthetic".into(),
            root_id: "fixture".into(),
            relative_path: "Lantern.fuzukue-literature.json".into(),
        };
        let location = Location::new(&locator).unwrap();
        let entry = serde_json::from_str(
            r#"{"id":"reader","kind":"claim",
            "title":"Library loans","class":"gap","review":"stale"}"#,
        )
        .unwrap();
        let detail = Detail::parse(
            r#"{"id":"reader","kind":"claim",
            "card":"pool/claims/reader.md","body":"The selected sentence. Additional text.",
            "groups":{"supports":[{"id":"counter","source":"src-a","loc":"p. 7",
            "source_info":{"id":"src-a","title":"Ledger","card":"src/ledger.md",
            "originals":["originals/ledger.txt","../unsafe.txt"],"depth":"primary",
            "license":"CC0","terms_url":""}}],"against":[{"id":"opposition"}],
            "null":[{"id":"null-result"}],"context":[{"id":"unavailable","missing":true}]}}"#,
            "reader",
            Kind::Claim,
        )
        .unwrap();
        let text = excerpt(
            Locale::supported("en").unwrap(),
            &location,
            &entry,
            detail,
            Some("The selected sentence."),
        );
        for value in [
            "The selected sentence.",
            "p. 7",
            "Lantern/src/ledger.md",
            "Lantern/originals/ledger.txt",
            "Opposing",
            "[opposition]",
            "Null results",
            "[null-result]",
            "Record missing.",
            "Gaps",
            "Stale",
        ] {
            assert!(text.contains(value), "{value}");
        }
        assert!(!text.contains("unsafe.txt"));
        assert!(!text.contains("Additional text."));
    }

    #[test]
    fn literature_reading_save_creates_a_new_file_only() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("reading.txt");
        save_new(&path, "first").unwrap();
        let wrong_type = folder.path().join("reading.html");
        assert!(save_new(&wrong_type, "data").is_err());
        assert!(!wrong_type.exists());
        assert!(save_new(&path, "replacement").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        #[cfg(unix)]
        {
            let alias = folder.path().join("alias.txt");
            std::os::unix::fs::symlink(&path, &alias).unwrap();
            assert!(save_new(&alias, "replacement").is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        }
    }
}
