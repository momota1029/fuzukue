use std::{net::SocketAddr, sync::Arc, time::Duration};

use anyhow::Result;
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{
    negotiation::WritingCapabilities, DocumentEditContext, DocumentRange, DocumentSnapshot,
    DocumentWriteOutcome, PdfRevision,
};
use gpui_kit::{component::input::{Editor, EditorState}, img, ObjectFit, RenderImage, Task};

use super::*;
mod conflict;
use conflict::Conflict;
use crate::document_content::{recovery_notice, write_document, Content, DocumentFile, Media};

pub(super) struct Remote {
    pub(super) address: SocketAddr,
    pub(super) file: DocumentFile,
    pub(super) locale: Locale,
    pub(super) writing: WritingCapabilities,
    pub(super) pdf_revision: Option<PdfRevision>,
    revision: Option<String>,
    read_task: Option<Task<()>>,
    save_task: Option<Task<()>>,
    read_notice: Option<String>,
    save_notice: Option<SaveNotice>,
    view_text: Option<Entity<EditorState>>,
    latest: Option<DocumentSnapshot>,
    pub(super) pdf: Option<Entity<gpui_pdf::PdfView>>,
    pub(super) study_selection: Option<(usize, String)>,
    pub(super) annotations: Option<pdf_annotation::Annotations>,
    pub(super) pending_pdf: Option<Content>,
    pub(super) navigation: synctex_navigation::Navigation,
    image: Option<Arc<RenderImage>>,
    fragment: Option<String>,
}

enum SaveNotice {
    Conflict(Box<Conflict>),
    Status(String),
}

impl SaveNotice {
    fn text(&self) -> &str {
        match self {
            Self::Conflict(conflict) => &conflict.message,
            Self::Status(message) => message,
        }
    }
}

fn confirmed_write(
    outcome: Result<DocumentWriteOutcome, String>,
    file: &DocumentFile,
    text: &str,
    locale: Locale,
) -> Result<(String, Option<String>), SaveNotice> {
    match outcome {
        Ok(DocumentWriteOutcome::Saved { revision, concurrent_save })
            if DocumentSnapshot::new(text.to_owned()).revision == revision =>
        {
            let warning = concurrent_save.map(|notice| {
                recovery_notice(locale, "fuzukue-client-document-concurrent-save", notice)
            });
            Ok((revision, warning))
        }
        Ok(DocumentWriteOutcome::RevisionChanged { current_revision, latest }) => {
            let snapshot = latest.map(|text| DocumentSnapshot { text, revision: current_revision });
            Err(SaveNotice::Conflict(Box::new(Conflict::new(file, snapshot, locale))))
        }
        Ok(DocumentWriteOutcome::RecoveryNeeded { notice }) => Err(SaveNotice::Status(
            recovery_notice(locale, "fuzukue-client-document-recovery-needed", notice),
        )),
        Ok(DocumentWriteOutcome::Saved { .. }) => Err(SaveNotice::Status(
            locale.text("fuzukue-client-document-save-unconfirmed").into(),
        )),
        Err(error) => Err(SaveNotice::Status(error)),
    }
}

pub(super) enum Save {
    Source,
    Block { value: String, replacement: String },
    Position,
}

impl Viewer {
    pub(crate) fn remote(
        address: SocketAddr,
        file: DocumentFile,
        locale: Locale,
        inset: Pixels,
    ) -> Self {
        let mut viewer = Self::from_source(
            file.locator.relative_path.clone().into(),
            inset,
            String::new(),
        );
        viewer.remote = Some(Remote {
            address,
            file,
            locale,
            writing: WritingCapabilities::default(),
            pdf_revision: None,
            revision: None,
            read_task: None,
            save_task: None,
            read_notice: None,
            save_notice: None,
            view_text: None,
            latest: None,
            pdf: None,
            study_selection: None,
            annotations: None,
            pending_pdf: None,
            navigation: Default::default(),
            image: None,
            fragment: None,
        });
        viewer
    }

    pub(super) fn read_only_file(
        address: SocketAddr,
        file: DocumentFile,
        locale: Locale,
        fragment: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let mut viewer = Self::remote(address, file, locale, px(0.));
            viewer.read_only = true;
            viewer.remote.as_mut().unwrap().fragment = fragment;
            viewer.watch(window, cx);
            viewer
        })
    }

    pub(super) fn figure_source(&self) -> Option<(std::net::SocketAddr, fuzukue_server_protocol::DocumentLocator, Locale)> {
        self.remote.as_ref().map(|remote| (remote.address, remote.file.locator.clone(), remote.locale))
    }

    pub(super) fn locale(&self) -> Locale {
        self.remote.as_ref().map_or_else(
            || {
                #[cfg(any(all(target_os = "linux", feature = "headless-shot"),
                    all(target_os = "macos", feature = "study-window-check")))]
                if let Some(locale) = std::env::var("FUZUKUE_HARNESS_LANG")
                    .ok()
                    .as_deref()
                    .and_then(Locale::supported)
                {
                    return locale;
                }
                Locale::supported("en").unwrap_or(Locale::JAPANESE)
            },
            |remote| remote.locale,
        )
    }

    pub(crate) fn supports_document_command(&self) -> bool {
        self.remote.as_ref().is_some_and(|remote| remote.view_text.is_none() && matches!(remote.file.media(), Media::Text))
    }

    pub(crate) fn command_context(&self, cx: &App) -> Option<DocumentEditContext> {
        if !self.supports_document_command() || !self.is_editable_text() {
            return None;
        }
        let source = self.workspace.as_ref().and_then(Workspace::source_input);
        let mut text = self.document.source.clone();
        let mut selection = None;
        if let Some(input) = source {
            let input = input.read(cx);
            if self.source_is_dirty(cx) {
                text = input.text().to_string();
            }
            let range = input.selected_range();
            if !range.is_empty() && input.text() == text.as_str() && text.get(range.clone()).is_some() {
                selection = Some(DocumentRange { start: range.start, end: range.end });
            }
        } else if let Some(edit) = self.edit.as_ref().filter(|edit| edit.is_dirty(cx)) {
            text = self.document.replace(&edit.id, &edit.expected, &edit.replacement(cx)).ok()?;
        }
        Some(DocumentEditContext { base: DocumentSnapshot::new(text), selection })
    }

    pub(crate) fn is_editable_text(&self) -> bool {
        !self.reading_only()
            && self.remote.as_ref().is_none_or(|remote| {
                remote.revision.is_some() && matches!(remote.file.media(), Media::Text)
            })
    }

    pub(super) fn watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let remote = self.remote.as_mut().unwrap();
        let address = remote.address;
        let file = remote.file.clone();
        let locale = remote.locale;
        remote.writing = WritingCapabilities::default();
        let svg_renderer = cx.svg_renderer();
        remote.read_task = Some(cx.spawn_in(window, async move |view, cx| loop {
            let result = file.read(address, locale, svg_renderer.clone()).await;
            let revision = result
                .as_ref()
                .ok()
                .map(|content| content.revision().to_owned());
            if view
                .update_in(cx, |this, window, cx| {
                    this.receive_content(result, window, cx)
                })
                .is_err()
            {
                break;
            }
            if let Some(revision) = revision {
                // Reuse the document watch handshake. The sending connection
                // checks its own negotiation again before writing any request.
                let changed = file.wait_for_change(address, revision, |writing| {
                    let _ = view.update(cx, |this, cx| this.set_writing(writing, cx));
                }).await;
                if changed.is_ok() {
                    continue;
                }
            }
            if view.update(cx, |this, cx| this.set_writing(WritingCapabilities::default(), cx)).is_err() {
                break;
            }
            smol::Timer::after(Duration::from_secs(2)).await;
        }));
    }

    fn set_writing(&mut self, writing: WritingCapabilities, cx: &mut Context<Self>) {
        if let Some(remote) = &mut self.remote {
            if remote.writing != writing {
                remote.writing = writing;
                cx.notify();
            }
        }
    }

    pub(super) fn receive_content(
        &mut self,
        result: Result<Content>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.saving() {
            // The save receipt restarts the watch from the server's current content.
            return;
        }
        let dirty = self.has_unsaved_changes(cx) || self.edit.is_some() || self.drag.is_some()
            || self.tex_composing(cx);
        let remote = self.remote.as_mut().unwrap();
        let content = match result {
            Ok(content) => content,
            Err(error) => {
                let key = if remote.revision.is_some() {
                    "fuzukue-client-document-read-interrupted"
                } else {
                    "fuzukue-client-document-unavailable"
                };
                remote.read_notice = Some(format!("{} {error}", remote.locale.text(key)));
                cx.notify();
                return;
            }
        };
        remote.read_notice = None;
        if matches!(&content, Content::Pdf { .. }) {
            if remote.revision.as_deref() != Some(content.revision())
                && remote.annotations.as_ref().is_some_and(pdf_annotation::Annotations::editing)
            {
                // Keep the editor and its byte revision together until Save or Cancel.
                remote.clear_navigation(cx);
                remote.pdf_revision = None;
                remote.pending_pdf = Some(content);
                cx.notify();
                return;
            }
            remote.pending_pdf = None;
        }
        if let Content::Pdf { pdf_revision, .. } = &content {
            // A rebuilt sidecar can change without changing the PDF bytes.
            if &remote.pdf_revision != pdf_revision {
                if let Some(notice) = remote.build_changed(cx) {
                    self.notice = Some(notice);
                }
                remote.pdf_revision.clone_from(pdf_revision);
            }
        }
        if remote.revision.as_deref() == Some(content.revision()) {
            remote.latest = None;
            if matches!(&remote.save_notice, Some(SaveNotice::Conflict(conflict)) if conflict.file.id == remote.file.id) {
                remote.save_notice = None;
            }
            if let Some(edit) = &mut self.edit {
                edit.conflict = None;
            }
        } else if let Content::Text(snapshot) = content {
            if dirty {
                if let Some(SaveNotice::Conflict(conflict)) = &mut remote.save_notice {
                    if conflict.file.id == remote.file.id {
                        conflict.refresh(&snapshot);
                    }
                }
                remote.latest = Some(snapshot);
                self.update_block_conflict();
            } else {
                remote.latest = None;
                remote.revision = Some(snapshot.revision);
                // Reader anchors are consumed by the jump. Line references keep selecting
                // the same excerpt when the original is rendered or refreshed.
                let path = &remote.file.locator.relative_path;
                let fragment = remote.fragment.take_if(|fragment| {
                    fuzukue_view::parse_file_ref(&format!("{path}#{fragment}")).1.is_none()
                });
                // Keep long sources out of the rich parser, editable TeX inputs and drafts.
                if snapshot.text.len() > fuzukue_server_protocol::MAX_DOCUMENT_BYTES {
                    remote.view_text = Some(cx.new(|cx| {
                        EditorState::new(window, cx).soft_wrap(true).default_value(snapshot.text)
                    }));
                    self.replace_source(String::new(), window, cx);
                } else {
                    remote.view_text = None;
                    self.replace_source(snapshot.text, window, cx);
                }
                if self.document.reader().is_some() {
                    if let Some(fragment) = fragment.filter(|fragment| !fragment.is_empty()) {
                        self.jump(&fragment, None, window, cx);
                    }
                }
            }
        } else if let Content::Pdf { revision, bytes, .. } = content {
            remote.annotations = Some(pdf_annotation::Annotations::open(&remote.file, &revision, remote.locale));
            remote.revision = Some(revision);
            if let Some(pdf) = remote.pdf.take() {
                pdf.update(cx, |pdf, cx| pdf.release(window, cx));
            }
            let path = self.path.clone();
            let fragment = remote.fragment.as_deref();
            let page = fragment
                .and_then(|fragment| fragment.strip_prefix("page="))
                .and_then(|page| page.parse::<usize>().ok());
            let theme = cx.theme();
            let style = gpui_pdf::PdfStyle {
                bg: theme.muted,
                border: theme.border,
                placeholder_bg: theme.secondary,
                placeholder_fg: theme.muted_foreground,
                header_fg: theme.foreground,
                header_muted: theme.muted_foreground,
            };
            let pdf = cx.new(|cx| {
                let mut pdf = gpui_pdf::PdfView::from_bytes(
                    path,
                    bytes,
                    Rc::new(move || style),
                    Rc::new(|| 1.),
                    cx,
                );
                pdf.set_fixed_locale(remote.locale, cx);
                if let Some(page) = page {
                    pdf.restore_reading_position(
                        gpui_pdf::ReadingPosition {
                            page: page.saturating_sub(1),
                            x: 0.,
                            y: 0.,
                            zoom: None,
                            fit_page: false,
                        },
                        cx,
                    );
                } else if self.read_only {
                    pdf.fit_width(cx);
                }
                pdf
            });
            remote.study_selection = None;
            cx.subscribe_in(&pdf, window, |this, pdf, event: &gpui_pdf::PdfEvent, window, cx| {
                if this.remote_pdf() != Some(pdf) {
                    return;
                }
                this.track_study_selection(event);
                this.on_remote_pdf_event(event, window, cx);
            }).detach();
            pdf_annotation::bind(&pdf, remote.locale, cx);
            remote.pdf = Some(pdf);
            remote.render_pdf_highlights(cx);
        } else if let Content::Image { revision, data } = content {
            remote.revision = Some(revision);
            remote.image = Some(data);
        }
        cx.notify();
    }

    pub(super) fn apply_latest_if_clean(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hide_comparison();
        if self.saving()
            || self.edit.is_some()
            || self.drag.is_some()
            || self.has_unsaved_changes(cx)
        {
            return;
        }
        let Some(remote) = &mut self.remote else {
            return;
        };
        if matches!(remote.save_notice, Some(SaveNotice::Conflict(_))) {
            remote.save_notice = None;
            cx.notify();
        }
        if let Some(snapshot) = remote.latest.take() {
            self.receive_content(Ok(Content::Text(snapshot)), window, cx);
        }
    }

    fn replace_source(&mut self, source: String, window: &mut Window, cx: &mut Context<Self>) {
        self.update_document(source);
        if self.reading_only() {
            self.reader_focus.get_or_insert_with(|| cx.focus_handle());
            self.close_source_editor();
        } else if let Some(input) = self
            .workspace
            .as_ref()
            .and_then(Workspace::source_input)
            .cloned()
        {
            input.update(cx, |input, cx| {
                input.set_value(self.document.source.clone(), window, cx)
            });
        }
        self.restore_source_editor(window, cx);
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_notice_contains(&self, key: &str) -> bool {
        self.shot_notice_mentions(self.locale().text(key))
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_notice_mentions(&self, text: &str) -> bool {
        [self.workspace_notice(), self.notice.as_deref()]
            .into_iter()
            .chain(self.remote_notices())
            .flatten()
            .any(|notice| notice.contains(text))
    }

    fn update_block_conflict(&mut self) {
        if let Some((edit, latest)) = self
            .edit
            .as_mut()
            .zip(self.remote.as_ref().and_then(|r| r.latest.as_ref()))
        {
            let latest = Document::parse(latest.text.clone());
            edit.conflict = latest.by_id(&edit.id).and_then(|element| {
                let current = element.raw(&latest.source);
                (current != edit.expected).then(|| {
                    similar::TextDiff::from_lines(edit.expected.as_str(), current)
                        .unified_diff()
                        .to_string()
                })
            });
        }
    }

    pub(super) fn viewing_long_text(&self) -> bool {
        self.remote.as_ref().is_some_and(|remote| remote.view_text.is_some())
    }

    pub(super) fn remote_body(&self, cx: &Context<Self>) -> Option<gpui_kit::AnyElement> {
        let remote = self.remote.as_ref()?;
        if let Some(reference) = self.workspace.as_ref().and_then(|w| w.reference.as_ref()) {
            if let Some(pane) = &reference.read(cx).remote {
                pane.navigation.owner.replace(Some(cx.weak_entity()));
            }
        }
        if let Some(pdf) = &remote.pdf {
            return Some(self.located_source(cx).unwrap_or_else(|| {
                column().size_full()
                    .when(!self.read_only || remote.fragment.is_none(), |panel| {
                        panel.child(self.pdf_study_action(cx))
                    })
                    .children(self.pdf_annotation_panel(cx))
                    .child(div().flex_1().min_h_0().child(pdf.clone()))
                    .into_any_element()
            }));
        }
        if let Some(image) = &remote.image {
            return Some(
                img(image.clone())
                    .id("document-image")
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
            );
        }
        if remote.revision.is_none() {
            return Some(
                div()
                    .p_4()
                    .text_sm()
                    .children(
                        remote
                            .read_notice
                            .is_none()
                            .then(|| remote.locale.text("fuzukue-client-folder-loading")),
                    )
                    .into_any_element(),
            );
        }
        if let Some(input) = &remote.view_text {
            return Some(div().id("document-view-text").size_full().p_4()
                .child(crate::fonts::editing(cx).styled(Editor::new(input)
                    .readonly(true).bordered(false).h(gpui_kit::relative(1.))
                    .aria_label(remote.locale.text("fuzukue-client-document-source"))))
                .into_any_element());
        }
        if self.read_only && (remote.fragment.is_some() || self.is_source_format()) {
            let text = remote.fragment.as_ref().map_or_else(
                || self.document.source.clone(),
                |fragment| {
                    let name = format!("{}#{fragment}", self.path.display());
                    original_lines(&name, self.document.source.clone())
                },
            );
            return Some(
                div()
                    .id("original-text")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.body)
                    .focusable()
                    .on_key_down(cx.listener(Self::scroll_body_line))
                    .p_4()
                    .child(raw(&text, cx))
                    .into_any_element(),
            );
        }
        None
    }

    pub(super) fn remote_notices(&self) -> [Option<&str>; 3] {
        self.remote.as_ref().map_or([None; 3], |remote| {
            [
                remote.read_notice.as_deref().or_else(|| remote.view_text.as_ref()
                    .map(|_| remote.locale.text("fuzukue-client-document-view-only"))),
                remote
                    .save_notice
                    .as_ref()
                    .map(|notice| notice.text()),
                remote
                    .latest
                    .as_ref()
                    .filter(|_| !matches!(&remote.save_notice, Some(SaveNotice::Conflict(conflict)) if conflict.file.id == remote.file.id))
                    .map(|_| remote.locale.text("fuzukue-client-document-external-edit")),
            ]
        })
    }

    pub(super) fn release_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(remote) = &mut self.remote {
            remote.read_task = None;
            remote.clear_navigation(cx);
            if let Some(pdf) = remote.pdf.take() {
                pdf.update(cx, |pdf, cx| pdf.release(window, cx));
            }
        }
    }

    pub(crate) fn saving(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(|remote| remote.save_task.is_some())
    }

    pub(super) fn save_manuscript(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewing_long_text() || self.saving() || self.rename_pending || self.tex_composing(cx) {
            return;
        }
        let Some(remote) = &mut self.remote else { return };
        let Some(revision) = remote.revision.clone() else { return };
        let mut writes = self
            .tex_files
            .values()
            .filter(|file| file.dirty())
            .map(|file| (file.file.clone(), file.base.revision.clone(), file.text.clone()))
            .collect::<Vec<_>>();
        writes.sort_by(|a, b| a.0.id.cmp(&b.0.id));
        if self.workspace.as_ref().is_some_and(|w| w.draft_base.is_some()) {
            writes.push((remote.file.clone(), revision, self.document.source.clone()));
        }
        if writes.is_empty() {
            return;
        }
        let locale = remote.locale;
        if writes.iter().any(|(_, _, text)| !fuzukue_server_protocol::valid_document_text(text)) {
            remote.save_notice =
                Some(SaveNotice::Status(locale.text("fuzukue-client-document-invalid-text").into()));
            cx.notify();
            return;
        }
        let address = remote.address;
        remote.save_notice = None;
        remote.save_task = Some(cx.spawn_in(window, async move |view, cx| {
            let mut messages = Vec::new();
            let mut conflict = None;
            for (file, expected, text) in writes {
                let outcome = write_document(address, &file.id, expected, text.clone(), locale).await;
                match confirmed_write(outcome, &file, &text, locale) {
                    Ok((revision, warning)) => {
                        // Each receipt advances only its own base. Typing during a save
                        // remains a draft against the bytes that just reached disk.
                        if view
                            .update_in(cx, |this, _, cx| {
                                let remote = this.remote.as_mut().unwrap();
                                if file.id == remote.file.id {
                                    remote.revision = Some(revision);
                                    remote.latest = None;
                                    if let Some(workspace) = &mut this.workspace {
                                        workspace.draft_base = (this.document.source != text).then_some(text);
                                    }
                                } else if let Some(input) = this.tex_files.get_mut(&file.id) {
                                    Arc::make_mut(input).base = DocumentSnapshot { text, revision };
                                }
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                        if let Some(warning) = warning {
                            messages.push(warning);
                        }
                    }
                    Err(SaveNotice::Conflict(mut changed)) => {
                        messages.push(changed.message);
                        changed.message = messages.join("\n");
                        conflict = Some(changed);
                        break;
                    }
                    Err(notice) => {
                        messages.push(format!("{} — {}", file.locator.relative_path, notice.text()));
                        break;
                    }
                }
            }
            let _ = view.update_in(cx, |this, window, cx| {
                let remote = this.remote.as_mut().unwrap();
                remote.save_task = None;
                remote.save_notice = Some(if let Some(changed) = conflict {
                    SaveNotice::Conflict(changed)
                } else if messages.is_empty() {
                    SaveNotice::Status(locale.text("fuzukue-client-document-saved").into())
                } else {
                    SaveNotice::Status(messages.join("\n"))
                });
                this.watch(window, cx);
                if this.tex_preview.is_some() && !this.tex_files.is_empty() {
                    this.load_tex_includes(window, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn save_text(
        &mut self,
        text: String,
        save: Save,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = &mut self.remote else {
            return;
        };
        let Some(expected_revision) = remote.revision.clone() else {
            return;
        };
        if remote.view_text.is_some() || remote.save_task.is_some() {
            return;
        }
        if self.rename_pending {
            remote.save_notice = Some(SaveNotice::Status(
                remote.locale.text("fuzukue-client-document-rename-pending").into(),
            ));
            cx.notify();
            return;
        }
        if !fuzukue_server_protocol::valid_document_text(&text) {
            remote.save_notice = Some(SaveNotice::Status(
                remote
                    .locale
                    .text("fuzukue-client-document-invalid-text")
                    .into(),
            ));
            cx.notify();
            return;
        }
        let address = remote.address;
        let document_id = remote.file.id.clone();
        let locale = remote.locale;
        remote.save_task = Some(cx.spawn_in(window, async move |view, cx| {
            let outcome = write_document(address, &document_id, expected_revision, text.clone(), locale).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.finish_save(outcome, text, save, window, cx);
            });
        }));
        cx.notify();
    }

    fn finish_save(
        &mut self,
        outcome: Result<DocumentWriteOutcome, String>,
        text: String,
        save: Save,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = self.remote.as_mut().unwrap();
        remote.save_task = None;
        let locale = remote.locale;
        let notice = match confirmed_write(outcome, &remote.file, &text, locale) {
            Ok((revision, warning)) => {
                remote.revision = Some(revision);
                remote.latest = None;
                if let Save::Block { value, replacement } = &save {
                    if let Some(edit) = &mut self.edit {
                        if edit.input.read(cx).value().as_ref() == value.as_str() {
                            self.edit = None;
                        } else {
                            // Edits typed during the save belong to the next draft.
                            edit.expected.clone_from(replacement);
                            edit.initial_value.clone_from(value);
                            edit.conflict = None;
                        }
                    }
                }
                if let Some(workspace) = &mut self.workspace {
                    let working_source =
                        workspace.source_input().map(|input| input.read(cx).value());
                    workspace.draft_base = working_source
                        .as_ref()
                        .filter(|working| working.as_ref() != text)
                        .map(|_| text.clone());
                    self.update_document(text);
                }
                SaveNotice::Status(warning.unwrap_or_else(|| {
                    locale.text(if matches!(save, Save::Position) {
                        "fuzukue-client-document-position-saved"
                    } else {
                        "fuzukue-client-document-saved"
                    }).to_owned()
                }))
            }
            Err(notice) => notice,
        };
        self.remote.as_mut().unwrap().save_notice = Some(notice);
        self.watch(window, cx);
        cx.notify();
    }

    pub(crate) fn remote_pdf(&self) -> Option<&Entity<gpui_pdf::PdfView>> {
        self.remote.as_ref()?.pdf.as_ref()
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_view_text_matches(&self, text: &str, cx: &App) -> bool {
        self.remote.as_ref().and_then(|r| r.view_text.as_ref())
            .is_some_and(|input| input.read(cx).text() == text)
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_content_ready(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(|remote| remote.revision.is_some())
    }

    pub(super) fn remote_read_failed(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(|remote| remote.read_notice.is_some())
    }
}
