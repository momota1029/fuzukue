use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Result};
use fuzukue_i18n::Locale;
use gpui_kit::component::h_flex;
use gpui_pdf::{Highlight, PdfView};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::*;

const COLORS: [Color; 3] = [Color::Yellow, Color::Green, Color::Pink];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Color {
    Yellow,
    Green,
    Pink,
}

impl Color {
    fn label(self, locale: Locale) -> &'static str {
        locale.text(match self {
            Self::Yellow => "pdf-annotation-yellow",
            Self::Green => "pdf-annotation-green",
            Self::Pink => "pdf-annotation-pink",
        })
    }

    fn fill(self) -> Hsla {
        rgb(match self {
            Self::Yellow => 0xffd329,
            Self::Green => 0x48cd71,
            Self::Pink => 0xf079b0,
        })
        .into()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Annotation {
    id: u64,
    page: usize,
    quote: String,
    occurrence: usize,
    color: Color,
    note: String,
}

impl Annotation {
    fn highlight(&self) -> Highlight {
        Highlight {
            id: self.id,
            page: self.page,
            quote: self.quote.clone(),
            occurrence: self.occurrence,
            color: self.color.fill(),
            region: None,
        }
    }
}

struct Store {
    path: PathBuf,
}

impl Store {
    fn new(directory: &Path, toryo: &str, document: &str, revision: &str) -> Self {
        let mut hash = Sha256::new();
        for key in [toryo, document, revision] {
            hash.update((key.len() as u64).to_be_bytes());
            hash.update(key.as_bytes());
        }
        Self {
            path: directory.join(format!("{:x}.json", hash.finalize())),
        }
    }

    fn load(&self) -> Result<Vec<Annotation>> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let entries: Vec<Annotation> = serde_json::from_slice(&bytes)?;
        let mut ids = HashSet::new();
        ensure!(
            entries.iter().all(|entry| {
                entry.id != 0 && !entry.quote.trim().is_empty() && ids.insert(entry.id)
            }),
            "Invalid PDF annotation records"
        );
        Ok(entries)
    }

    fn update(
        &self,
        original: Option<&Annotation>,
        entry: Annotation,
        delete: bool,
    ) -> Result<Vec<Annotation>> {
        let directory = self
            .path
            .parent()
            .context("Missing PDF annotation directory")?;
        fs::create_dir_all(directory)?;
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path.with_extension("lock"))?;
        lock.try_lock()?;

        // Merge independent edits from other windows. A stale editor cannot replace or
        // delete another window's edit, and unreadable data prevents any write.
        let mut entries = self.load()?;
        let index = entries.iter().position(|saved| saved.id == entry.id);
        ensure!(
            index.map(|index| &entries[index]) == original,
            "PDF annotation changed in another view"
        );
        match index {
            Some(index) if delete => {
                entries.remove(index);
            }
            Some(index) => entries[index] = entry,
            None => entries.push(entry),
        }
        crate::preferences::save(&self.path, &entries)?;
        Ok(entries)
    }
}

struct Draft {
    entry: Annotation,
    original: Option<Annotation>,
    input: Entity<TextareaState>,
}

pub(super) struct Annotations {
    store: Store,
    entries: Vec<Annotation>,
    draft: Option<Draft>,
    notice: Option<String>,
}

impl Annotations {
    pub(super) fn open(
        file: &crate::document_content::DocumentFile,
        revision: &str,
        locale: Locale,
    ) -> Self {
        let store = Store::new(
            &crate::client_state_dir().join("pdf-annotations-v1"),
            &file.locator.toryo_id,
            &file.id,
            revision,
        );
        match store.load() {
            Ok(entries) => Self {
                store,
                entries,
                draft: None,
                notice: None,
            },
            Err(error) => Self {
                store,
                entries: Vec::new(),
                draft: None,
                notice: Some(format!(
                    "{} {error}",
                    locale.text("pdf-annotation-read-error")
                )),
            },
        }
    }

    pub(super) fn editing(&self) -> bool {
        self.draft.is_some()
    }

    fn begin(
        &mut self,
        entry: Annotation,
        existing: bool,
        window: &mut Window,
        cx: &mut Context<Viewer>,
    ) {
        if self.editing() {
            return;
        }
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx);
            input.set_value(entry.note.clone(), window, cx);
            input
        });
        input.focus_handle(cx).focus(window, cx);
        self.draft = Some(Draft {
            original: existing.then(|| entry.clone()),
            entry,
            input,
        });
        cx.notify();
    }

    pub(super) fn highlights(&self) -> impl Iterator<Item = Highlight> + '_ {
        self.entries.iter().map(Annotation::highlight)
    }
}

pub(super) fn bind(pdf: &Entity<PdfView>, locale: Locale, cx: &mut Context<Viewer>) {
    let owner = cx.weak_entity();
    let origin = pdf.downgrade();
    pdf.update(cx, |pdf, cx| {
        pdf.set_highlight_palette(
            COLORS
                .iter()
                .map(|&color| (color.label(locale).into(), color.fill()))
                .collect(),
            cx,
        );
        let (view, source) = (owner.clone(), origin.clone());
        pdf.set_on_create_highlight(Rc::new(
            move |page, quote, occurrence, label, window, cx| {
                let Some(color) = COLORS
                    .into_iter()
                    .find(|color| color.label(locale) == label.as_ref())
                else {
                    return;
                };
                let (view, source) = (view.clone(), source.clone());
                window.defer(cx, move |window, cx| {
                    let _ = view.update(cx, |viewer, cx| {
                        if viewer.remote_pdf().map(Entity::downgrade) != Some(source) {
                            return;
                        }
                        if let Some(annotations) = viewer
                            .remote
                            .as_mut()
                            .and_then(|remote| remote.annotations.as_mut())
                        {
                            let entry = Annotation {
                                id: rand::random_range(1..=u64::MAX),
                                page,
                                quote,
                                occurrence,
                                color,
                                note: String::new(),
                            };
                            annotations.begin(entry, false, window, cx);
                        }
                    });
                });
            },
        ));
        pdf.set_on_highlight(Rc::new(move |id, window, cx| {
            let (view, source) = (owner.clone(), origin.clone());
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |viewer, cx| {
                    if viewer.remote_pdf().map(Entity::downgrade) != Some(source) {
                        return;
                    }
                    let Some(annotations) = viewer
                        .remote
                        .as_mut()
                        .and_then(|remote| remote.annotations.as_mut())
                    else {
                        return;
                    };
                    if let Some(entry) = annotations
                        .entries
                        .iter()
                        .find(|entry| entry.id == id)
                        .cloned()
                    {
                        annotations.begin(entry, true, window, cx);
                    }
                });
            });
        }));
    });
}

impl Viewer {
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_pdf_annotation(&self, note: &str) -> Option<String> {
        let annotations = self.remote.as_ref()?.annotations.as_ref()?;
        let [entry] = annotations.entries.as_slice() else {
            return None;
        };
        (entry.note == note && entry.color == Color::Green && entry.quote.contains("input"))
            .then(|| format!("pdf-hl-{}-{}-0", entry.page, entry.id))
    }

    fn finish_pdf_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote) = &mut self.remote else {
            return;
        };
        if let Some(annotations) = &mut remote.annotations {
            annotations.draft = None;
        }
        if let Some(pending) = remote.pending_pdf.take() {
            self.receive_content(Ok(pending), window, cx);
        }
        cx.notify();
    }

    fn save_pdf_annotation(&mut self, delete: bool, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_marked_text(cx) {
            return;
        }
        let Some(remote) = &mut self.remote else {
            return;
        };
        let Some(annotations) = &mut remote.annotations else {
            return;
        };
        let Some(draft) = &annotations.draft else {
            return;
        };
        let mut entry = draft.entry.clone();
        entry.note = draft.input.read(cx).value().to_string();
        if entry.note.trim().is_empty() {
            entry.note.clear();
        }
        match annotations
            .store
            .update(draft.original.as_ref(), entry, delete)
        {
            Ok(entries) => {
                annotations.entries = entries;
                annotations.notice = None;
                remote.render_pdf_highlights(cx);
                self.finish_pdf_annotation(window, cx);
            }
            Err(error) => {
                annotations.notice = Some(format!(
                    "{} {error}",
                    remote.locale.text("pdf-annotation-save-error")
                ));
                cx.notify();
            }
        }
    }

    pub(super) fn pdf_annotation_panel(&self, cx: &Context<Self>) -> Option<Div> {
        let remote = self.remote.as_ref()?;
        let annotations = remote.annotations.as_ref()?;
        let locale = remote.locale;
        let mut panel = column().flex_none().px_2().gap_1().text_sm();
        if let Some(notice) = &annotations.notice {
            panel = panel.child(
                div()
                    .id("pdf-annotation-error")
                    .text_color(cx.theme().danger)
                    .child(notice.clone()),
            );
        }
        if remote.pending_pdf.is_some() {
            panel = panel.child(locale.text("pdf-annotation-revision-changed"));
        }
        let Some(draft) = &annotations.draft else {
            return annotations.notice.as_ref().map(|_| panel);
        };
        Some(
            panel
                .py_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_ellipsis()
                        .overflow_hidden()
                        .child(draft.entry.quote.clone()),
                )
                .child(div().child(locale.text("pdf-annotation-note")))
                .child(div().id("pdf-annotation-input").h(px(68.)).child(
                    crate::fonts::prose_editor(Textarea::new(&draft.input).h_full(), 0.875, cx),
                ))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            touch_button("pdf-annotation-save")
                                .primary()
                                .label(locale.text("pdf-annotation-save"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.save_pdf_annotation(false, window, cx)
                                })),
                        )
                        .child(
                            touch_button("pdf-annotation-cancel")
                                .ghost()
                                .label(locale.text("fuzukue-client-folder-cancel"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.finish_pdf_annotation(window, cx)
                                })),
                        )
                        .when(draft.original.is_some(), |row| {
                            row.child(
                                touch_button("pdf-annotation-delete")
                                    .ghost()
                                    .label(locale.text("pdf-annotation-delete"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_pdf_annotation(true, window, cx)
                                    })),
                            )
                        }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Annotation {
        Annotation {
            id: 17,
            page: 2,
            quote: "繰り返しの語句".into(),
            occurrence: 1,
            color: Color::Pink,
            note: "図の説明を確認する。\n次のページも読む。".into(),
        }
    }

    #[test]
    fn pdf_annotation_persistence_reopen() -> Result<()> {
        use gpui_pdf::{extract_page_text, NormPoint};
        use std::sync::Arc;

        let bytes = include_bytes!(
            "../../../../../tests/fixtures/reading-companion/synthetic/note/main.pdf"
        );
        let profile = tempfile::tempdir()?;
        let source = profile.path().join("reference.pdf");
        fs::write(&source, bytes)?;
        let revision = format!("{:x}", Sha256::digest(bytes));
        let open_page = || -> Result<_> {
            let pdf = gpui_pdf::parse(Arc::new(fs::read(&source)?))
                .map_err(|error| anyhow::anyhow!("{error:?}"))?;
            extract_page_text(&pdf, 0).context("Missing PDF text layer")
        };
        let first = Store::new(profile.path(), "host", "pdf", &revision);
        let y = 100. / 792.;
        let selection = open_page()?
            .select(
                NormPoint { x: 91. / 612., y },
                NormPoint { x: 175. / 612., y },
            )
            .context("The synthetic PDF text selection did not resolve")?;
        assert!(selection.quote.contains("input"));
        let entry = Annotation {
            page: 0,
            quote: selection.quote,
            occurrence: selection.occurrence,
            ..sample()
        };
        first.update(None, entry.clone(), false)?;
        let reopened = Store::new(profile.path(), "host", "pdf", &revision).load()?;
        assert_eq!(reopened, vec![entry]);
        let highlight = reopened[0].highlight();
        assert_eq!(
            open_page()?.locate(&highlight.quote, highlight.occurrence),
            selection.rects
        );
        assert_eq!(&fs::read(&source)?, bytes);
        Ok(())
    }

    #[test]
    fn pdf_annotation_file_host_and_revision_isolation() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let open = |host, doc, rev| Store::new(profile.path(), host, doc, rev);
        let entry = sample();
        open("host", "first", "original").update(None, entry.clone(), false)?;
        assert!(open("host", "second", "original").load()?.is_empty());
        assert!(open("another-host", "first", "original").load()?.is_empty());
        assert!(open("host", "first", "revised").load()?.is_empty());
        assert_eq!(open("host", "first", "original").load()?, vec![entry]);
        Ok(())
    }

    #[test]
    fn pdf_annotation_edit_and_delete() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let open = || Store::new(profile.path(), "host", "pdf", "sha");
        let entry = sample();
        open().update(None, entry.clone(), false)?;
        let mut edited = entry.clone();
        edited.note = "修正したメモ".into();
        open().update(Some(&entry), edited.clone(), false)?;
        assert_eq!(open().load()?, vec![edited.clone()]);
        let mut cleared = edited.clone();
        cleared.note.clear();
        open().update(Some(&edited), cleared.clone(), false)?;
        assert_eq!(open().load()?, vec![cleared.clone()]);
        open().update(Some(&cleared), cleared.clone(), true)?;
        assert!(open().load()?.is_empty());
        Ok(())
    }

    #[test]
    fn pdf_annotation_save_failure_preserves_existing_data() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let store = Store::new(profile.path(), "host", "pdf", "sha");
        let entry = sample();
        store.update(None, entry.clone(), false)?;
        let before = fs::read(&store.path)?;
        let lock = fs::File::options()
            .write(true)
            .open(store.path.with_extension("lock"))?;
        lock.try_lock()?;
        assert!(store.update(Some(&entry), entry.clone(), true).is_err());
        assert_eq!(fs::read(&store.path)?, before);
        drop(lock);
        let corrupt = b"{ truncated";
        fs::write(&store.path, corrupt)?;
        assert!(store.update(None, entry, false).is_err());
        assert_eq!(fs::read(&store.path)?, corrupt);
        Ok(())
    }

    #[test]
    fn pdf_annotation_coexistence_with_parallel_edits() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let first = Store::new(profile.path(), "host", "pdf", "sha");
        let second = Store::new(profile.path(), "host", "pdf", "sha");
        let entry = sample();
        first.update(None, entry.clone(), false)?;
        let other = Annotation { id: 2, ..sample() };
        second.update(None, other.clone(), false)?;
        let edited = Annotation {
            note: "別の画面で更新".into(),
            ..entry.clone()
        };
        first.update(Some(&entry), edited.clone(), false)?;
        assert!(second.update(Some(&entry), entry.clone(), true).is_err());
        assert_eq!(second.load()?, vec![edited, other]);
        Ok(())
    }

    #[test]
    fn pdf_annotation_coexistence_with_synctex_marker() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let store = Store::new(profile.path(), "host", "pdf", "sha");
        let entry = sample();
        let entries = store.update(None, entry.clone(), false)?;
        let annotations = Annotations {
            store,
            entries,
            draft: None,
            notice: None,
        };
        let marker = Highlight {
            id: 0,
            page: entry.page,
            quote: String::new(),
            occurrence: 0,
            color: rgb(0xffb300).into(),
            region: Some(gpui_pdf::NormRect {
                x: 0.1,
                y: 0.2,
                w: 0.3,
                h: 0.04,
            }),
        };
        let merged =
            super::super::synctex_navigation::pdf_highlights(Some(&marker), Some(&annotations));
        assert_eq!(
            merged
                .iter()
                .map(|highlight| highlight.id)
                .collect::<Vec<_>>(),
            [0, entry.id]
        );
        let saved = super::super::synctex_navigation::pdf_highlights(None, Some(&annotations));
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].quote, entry.quote);
        assert_eq!(saved[0].occurrence, entry.occurrence);
        assert!(saved[0].region.is_none());
        assert_eq!(annotations.store.load()?, vec![entry]);
        Ok(())
    }
}
