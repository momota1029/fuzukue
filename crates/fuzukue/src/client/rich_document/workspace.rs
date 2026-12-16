use crate::sizes::touch_button;

use std::{
    ffi::OsString,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::Result;
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{negotiation::WritingCapabilities, DocumentLocator};
use gpui_kit::{
    base::{Disableable as _, Selectable as _},
    component::{
        h_flex,
        input::{Editor, EditorState, InputEvent},
    },
    relative, Task,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::*;
use crate::{
    document_browser::{document_roots, DocumentBrowser},
    document_content::DocumentFile,
    document_paths::DocumentPaths,
};

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum SavedReference {
    File(DocumentFile),
    Legacy(OsString),
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    source: bool,
    reference_open: bool,
    reference: Option<SavedReference>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Markdown,
    Tex,
    Source,
}

// The shared toolbar follows the active editor, including SudaRe in TeX manuscript mode.
fn writing_commands(
    format: Format,
    source: bool,
    editable: bool,
    negotiated: WritingCapabilities,
) -> WritingCapabilities {
    if editable && (format == Format::Tex || (format == Format::Markdown && source)) {
        negotiated
    } else {
        WritingCapabilities::default()
    }
}

fn format(path: &Path) -> Format {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some(ext)
            if ["md", "markdown"]
                .iter()
                .any(|kind| ext.eq_ignore_ascii_case(kind)) =>
        {
            Format::Markdown
        }
        Some(ext) if ext.eq_ignore_ascii_case("tex") => Format::Tex,
        _ => Format::Source,
    }
}

pub(super) struct Workspace {
    format: Format,
    locale: Locale,
    settings_path: PathBuf,
    settings: Preferences,
    settings_error: Option<String>,
    source: Option<Entity<EditorState>>,
    // The disk version while the shared document has unapplied changes.
    pub(super) draft_base: Option<String>,
    pub(super) reference: Option<Entity<Viewer>>,
    reference_error: Option<String>,
    reference_task: Option<Task<()>>,
    paths: Option<DocumentPaths>,
}

impl Workspace {
    fn open(file: &DocumentFile, locale: Locale, paths: Option<DocumentPaths>) -> Self {
        let directory = crate::client_state_dir().join("document-views");
        let key = Sha256::digest(file.id.as_bytes());
        let settings_path = directory.join(format!("{key:x}.json"));
        let bytes = fs::read(&settings_path).or_else(|error| {
            if error.kind() != ErrorKind::NotFound {
                return Err(error);
            }
            let path = paths
                .as_ref()
                .and_then(|paths| paths.previous_view_path(&file.locator));
            match path {
                Some(path) => {
                    let key = Sha256::digest(path.as_os_str().as_encoded_bytes());
                    fs::read(directory.join(format!("{key:x}.json")))
                }
                None => Err(error),
            }
        });
        let settings = match bytes {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(anyhow::Error::from),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Preferences::default()),
            Err(error) => Err(error.into()),
        };
        let settings_error = settings.as_ref().err().map(|error| {
            format!(
                "{} {error}",
                locale.text("fuzukue-client-document-preferences-read-error")
            )
        });
        Self {
            format: format(Path::new(&file.locator.relative_path)),
            locale,
            settings_path,
            settings: settings.unwrap_or_default(),
            settings_error,
            source: None,
            draft_base: None,
            reference: None,
            reference_error: None,
            reference_task: None,
            paths,
        }
    }

    fn persist(&mut self) {
        let result = Self::write_settings(&self.settings_path, &self.settings);
        self.settings_error = result.err().map(|error| {
            format!(
                "{}: {error}",
                self.locale
                    .text("fuzukue-client-document-preferences-error")
            )
        });
    }

    fn write_settings(path: &Path, settings: &Preferences) -> Result<()> {
        let parent = path.parent().context("Missing settings directory")?;
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(temp.as_file_mut(), settings)?;
        temp.persist(path)?;
        Ok(())
    }

    pub(super) fn source_input(&self) -> Option<&Entity<EditorState>> {
        self.source.as_ref()
    }

    pub(super) fn reference_width(&self, available: Pixels) -> Pixels {
        if self.settings.reference_open {
            (available * 0.38).clamp(px(0.), px(580.))
        } else {
            px(0.)
        }
    }
}

impl Viewer {
    pub(crate) fn set_rename_pending(&mut self, pending: bool, cx: &mut Context<Self>) {
        self.rename_pending = pending;
        cx.notify();
    }

    pub(crate) fn rename_pending(&self) -> bool {
        self.rename_pending
    }

    /// Follows a renamed file by its document ID. Drafts and view settings stay with the ID.
    pub(crate) fn follow_rename(
        &mut self,
        document_id: &str,
        locator: &DocumentLocator,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(remote) = self.remote.as_mut().filter(|remote| remote.file.id == document_id) {
            remote.file.locator = locator.clone();
            self.path = locator.relative_path.clone().into();
            self.refresh_study();
            self.rename_pending = false;
            let is_tex = self.is_tex();
            if let Some(workspace) = &mut self.workspace {
                workspace.format = format(&self.path);
                if is_tex || workspace.format == Format::Tex {
                    self.tex_preview = None;
                    self.tex_task = None;
                    self.figures.clear();
                }
                self.watch(window, cx);
                self.restore_source_editor(window, cx);
            }
            cx.notify();
        }
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        let Some(SavedReference::File(file)) = &mut workspace.settings.reference else {
            return;
        };
        if file.id == document_id && file.locator != *locator {
            file.locator = locator.clone();
            workspace.persist();
            self.release_reference(window, cx);
            self.load_reference(window, cx);
            cx.notify();
        }
    }

    pub(crate) fn start_workspace(
        &mut self,
        paths: Option<DocumentPaths>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = self.remote.as_ref().unwrap();
        self.workspace = Some(Workspace::open(&remote.file, remote.locale, paths));
        self.watch(window, cx);
        self.load_reference(window, cx);
    }

    pub(super) fn close_source_editor(&mut self) {
        if let Some(workspace) = &mut self.workspace {
            workspace.source = None;
        }
    }

    pub(super) fn restore_source_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_editable_text()
            && self.workspace.as_ref().is_some_and(|workspace| {
                workspace.source.is_none()
                    && (workspace.format == Format::Source || workspace.settings.source)
            })
        {
            self.start_source(window, cx);
        }
    }

    pub(super) fn is_source_format(&self) -> bool {
        format(&self.path) == Format::Source
    }

    pub(super) fn is_tex(&self) -> bool {
        self.workspace.as_ref().map_or_else(
            || self.read_only && format(&self.path) == Format::Tex,
            |workspace| workspace.format == Format::Tex,
        )
    }

    fn start_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let language = fuzukue_view::source_language_with_text(
            &self.path.to_string_lossy(),
            &self.document.source,
        );
        let input = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .soft_wrap(true)
                .default_value(self.document.source.clone())
        });
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.apply_latest_if_clean(window, cx);
                cx.notify();
            }
        })
        .detach();
        self.workspace.as_mut().unwrap().source = Some(input);
    }

    pub(super) fn apply_source(&mut self, source: String) {
        if source == self.document.source {
            return;
        }
        let previous = std::mem::take(&mut self.document.source);
        let workspace = self.workspace.as_mut().unwrap();
        let base = workspace.draft_base.take().unwrap_or(previous);
        if source != base {
            workspace.draft_base = Some(base);
        }
        self.update_document(source);
    }

    fn switch_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving() || !self.is_editable_text() || window.has_marked_text(cx) {
            return;
        }
        let workspace = self.workspace.as_mut().unwrap();
        if let Some(input) = workspace.source.take() {
            self.apply_source(input.read(cx).value().to_string());
            if self.is_tex() && self.is_editable_text() {
                self.ensure_manuscript(window, cx);
                if let Some(focus) = self.tex_focus(cx) {
                    focus.focus(window, cx);
                }
            }
        } else {
            if let Some(edit) = self.edit.take() {
                if let Some(element) = self.document.by_id(&edit.id) {
                    if edit.is_dirty(cx) {
                        let mut source = self.document.source.clone();
                        source.replace_range(element.range.clone(), &edit.replacement(cx));
                        self.apply_source(source);
                    }
                }
            }
            self.close_origin(window, cx);
            self.start_source(window, cx);
            if let Some(focus) = self.edit_focus(cx) {
                focus.focus(window, cx);
            }
        }
        if self.reading_only() {
            self.close_source_editor();
        }
        let workspace = self.workspace.as_mut().unwrap();
        workspace.settings.source = workspace.source.is_some();
        workspace.persist();
        self.notice = None;
        self.apply_latest_if_clean(window, cx);
        cx.notify();
    }

    pub(crate) fn save_focused_tex_source(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_tex()
            || !self.edit_focus(cx).is_some_and(|focus| focus.is_focused(window))
            || !self.source_is_dirty(cx)
        {
            return false;
        }
        self.save_source(window, cx);
        true
    }

    fn save_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving() || window.has_marked_text(cx) {
            return;
        }
        if let Some(input) = self.workspace.as_ref().and_then(Workspace::source_input) {
            self.apply_source(input.read(cx).value().to_string());
        }
        if self.reading_only() {
            self.close_source_editor();
        }
        if self.tex_files.values().any(|file| file.dirty()) || self.is_tex() {
            self.save_manuscript(window, cx);
        } else if self.source_is_dirty(cx) {
            self.save_text(
                self.document.source.clone(),
                remote::Save::Source,
                window,
                cx,
            );
        }
    }

    fn toggle_reference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.as_mut().unwrap();
        workspace.settings.reference_open = !workspace.settings.reference_open;
        workspace.persist();
        if workspace.settings.reference_open {
            self.load_reference(window, cx);
        } else {
            self.release_reference(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn release_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.release_study_pdf(window, cx);
        self.release_reference(window, cx);
        self.release_remote(window, cx);
        self.close_origin(window, cx);
        self.workspace = None;
        self.tex_task = None;
        self.edit = None;
    }

    fn release_reference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(workspace) = &mut self.workspace {
            workspace.reference_task = None;
            workspace.reference_error = None;
            if let Some(view) = workspace.reference.take() {
                view.update(cx, |view, cx| view.release_tab(window, cx));
            }
        }
    }

    fn pick_reference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let remote = self.remote.as_ref().unwrap();
        let view = cx.weak_entity();
        DocumentBrowser::open(
            remote.address,
            remote.locale,
            "fuzukue-client-pick-reference",
            window,
            cx,
            move |file, window, cx| {
                let _ = view.update(cx, |this, cx| this.select_reference(file, window, cx));
            },
        );
    }

    fn select_reference(
        &mut self,
        file: DocumentFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        if file.id == self.remote.as_ref().unwrap().file.id {
            self.notice = Some(
                workspace
                    .locale
                    .text("fuzukue-client-reference-self")
                    .into(),
            );
            cx.notify();
            return;
        }
        self.release_reference(window, cx);
        let workspace = self.workspace.as_mut().unwrap();
        workspace.settings.reference = Some(SavedReference::File(file));
        workspace.persist();
        self.notice = None;
        self.load_reference(window, cx);
        cx.notify();
    }

    fn load_reference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.as_mut().unwrap();
        if !workspace.settings.reference_open {
            return;
        }
        let remote = self.remote.as_ref().unwrap();
        let address = remote.address;
        let locale = workspace.locale;
        match &workspace.settings.reference {
            Some(SavedReference::File(file)) => {
                workspace.reference = Some(Self::read_only_file(
                    address,
                    file.clone(),
                    locale,
                    None,
                    window,
                    cx,
                ));
            }
            Some(SavedReference::Legacy(path)) => {
                let path = PathBuf::from(path);
                let paths = workspace.paths.clone();
                workspace.reference_task = Some(cx.spawn_in(window, async move |view, cx| {
                    let result = async {
                        let paths =
                            paths.context(locale.text("fuzukue-client-reference-missing"))?;
                        let locator = paths.locate(&path, &document_roots(address).await?)?;
                        DocumentFile::resolve(address, locator).await
                    }
                    .await;
                    let _ = view.update_in(cx, |this, window, cx| match result {
                        Ok(file) => this.select_reference(file, window, cx),
                        Err(error) => {
                            let workspace = this.workspace.as_mut().unwrap();
                            workspace.reference_task = None;
                            workspace.reference_error = Some(format!(
                                "{} {error:#}",
                                locale.text("fuzukue-client-reference-missing")
                            ));
                            cx.notify();
                        }
                    });
                }));
            }
            None => {}
        }
    }

    pub(super) fn workspace_toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let workspace = self.workspace.as_ref().unwrap();
        let source = workspace.source.is_some();
        let writing = writing_commands(
            workspace.format,
            source,
            self.is_editable_text() && (source || self.manuscript_input().is_some()),
            self.remote.as_ref().map(|remote| remote.writing).unwrap_or_default(),
        );
        let theme = cx.theme();
        let source_label = workspace.locale.text(match (workspace.format, source) {
            (Format::Tex, true) => "fuzukue-client-document-manuscript",
            (Format::Tex, false) => "fuzukue-client-document-tex-source",
            (_, true) => "fuzukue-client-light-editing",
            (_, false) => "fuzukue-client-show-source",
        });
        h_flex()
            .id("document-toolbar")
            .h(crate::sizes::CONTROL_HEIGHT)
            .flex_none()
            .justify_end()
            .gap_2()
            .px_3()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .flex_none()
                    .gap(crate::sizes::TARGET_GAP)
                    .when(
                        self.edit.is_none() && (self.source_is_dirty(cx) || self.saving()),
                        |row| {
                            row.child(
                                touch_button("save-document-source")
                                    .label(workspace.locale.text(if self.saving() {
                                        "fuzukue-client-document-saving"
                                    } else {
                                        "fuzukue-client-document-save"
                                    }))
                                    .disabled(self.saving() || self.rename_pending)
                                    .primary()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_source(window, cx)
                                    })),
                            )
                        },
                    )
                    .when(
                        (workspace.format != Format::Source || !source) && self.is_editable_text(),
                        |row| {
                            row.child(
                                touch_button("toggle-document-source")
                                    .label(if workspace.format == Format::Tex { source_label } else { "⟨/⟩" })
                                    .ghost()
                                    .selected(source)
                                    .disabled(self.saving())
                                    .tooltip(source_label)
                                    .accessibility_label(source_label)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.switch_source(window, cx)
                                    })),
                            )
                        },
                    )
                    .when(writing.synctex_navigation, |row| {
                        row.child(
                            touch_button("show-in-pdf")
                                .label(workspace.locale.text("fuzukue-client-show-in-pdf"))
                                .ghost()
                                .disabled(self.saving() || self.rename_pending)
                                .on_click(cx.listener(|this, _, window, cx| this.show_in_pdf(window, cx))),
                        )
                    })
                    .when(writing.citations, |row| {
                        row.child(
                            touch_button("insert-citation")
                                .label(workspace.locale.text("fuzukue-client-insert-citation"))
                                .ghost()
                                .disabled(self.saving() || self.rename_pending)
                                .on_click(cx.listener(|this, _, window, cx| this.insert_citation(window, cx))),
                        )
                    })
                    .when(writing.citations && writing.citation_locations, |row| {
                        row.child(
                            touch_button("show-citing-locations")
                                .label(workspace.locale.text("citations-show"))
                                .ghost()
                                .tooltip(workspace.locale.text("citations-at-key"))
                                .disabled(self.saving() || self.rename_pending)
                                .on_click(cx.listener(|this, _, window, cx| this.show_citing_locations(window, cx))),
                        )
                    })
                    .child(
                        touch_button("toggle-document-reference")
                            .label(workspace.locale.text("fuzukue-client-show-reference"))
                            .ghost()
                            .selected(workspace.settings.reference_open)
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.toggle_reference(window, cx)
                                }),
                            ),
                    ),
            )
    }

    pub(super) fn source_is_dirty(&self, cx: &App) -> bool {
        self.tex_files.values().any(|file| file.dirty()) || self.workspace.as_ref().is_some_and(|workspace| {
            let base = workspace
                .draft_base
                .as_deref()
                .unwrap_or(&self.document.source);
            workspace.source.as_ref().map_or_else(
                || workspace.draft_base.is_some(),
                |input| input.read(cx).text() != base,
            )
        })
    }

    pub(super) fn workspace_notice(&self) -> Option<&str> {
        self.workspace.as_ref()?.settings_error.as_deref()
    }

    pub(super) fn source_editor(&self, cx: &App) -> Option<gpui_kit::Stateful<Div>> {
        let workspace = self.workspace.as_ref()?;
        let input = workspace.source_input()?;
        let font = crate::fonts::editing(cx);
        Some(
            div()
                .id("document-source-editor")
                .flex_1()
                .min_h_0()
                .min_w_0()
                .p_4()
                .child(
                    font.styled(Editor::new(input)
                        .aria_label(workspace.locale.text("fuzukue-client-document-source"))
                        .h(relative(1.))
                        .bordered(false)
                        .rounded_none()
                        .font(gpui_kit::font("monospace"))
                        .text_size(px(14.))
                        .line_height(font.size().map_or(px(22.), |size| size * (22. / 14.)))),
                ),
        )
    }

    pub(super) fn reference_pane(
        &self,
        width: Pixels,
        cx: &Context<Self>,
    ) -> Option<gpui_kit::Stateful<Div>> {
        let workspace = self.workspace.as_ref()?;
        if !workspace.settings.reference_open {
            return None;
        }
        let theme = cx.theme();
        let name = workspace
            .settings
            .reference
            .as_ref()
            .map(|reference| {
                let path = match reference {
                    SavedReference::File(file) => Path::new(&file.locator.relative_path),
                    SavedReference::Legacy(path) => Path::new(path),
                };
                crate::tabs::file_name(path)
            })
            .unwrap_or_else(|| workspace.locale.text("fuzukue-client-reference").into());
        let content = if let Some(view) = &workspace.reference {
            view.clone().into_any_element()
        } else {
            let status = if let Some(error) = &workspace.reference_error {
                error
            } else if workspace.reference_task.is_some() {
                workspace.locale.text("fuzukue-client-folder-loading")
            } else {
                workspace.locale.text("fuzukue-client-reference-empty")
            };
            div()
                .p_4()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(status.to_owned())
                .into_any_element()
        };
        Some(
            div()
                .id("document-reference-pane")
                .flex()
                .flex_col()
                .flex_none()
                .w(width)
                .h_full()
                .min_h_0()
                .border_l_1()
                .border_color(theme.border)
                .bg(theme.muted)
                .child(
                    h_flex()
                        .h(crate::sizes::CONTROL_HEIGHT)
                        .flex_none()
                        .justify_between()
                        .gap_2()
                        .px_3()
                        .bg(theme.background)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(div().min_w_0().truncate().font_semibold().child(name))
                        .child(
                            touch_button("pick-document-reference")
                                .label(workspace.locale.text("fuzukue-client-pick-reference"))
                                .ghost()
                                .flex_none()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pick_reference(window, cx)
                                })),
                        ),
                )
                .child(
                    div()
                        .min_h_0()
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .child(content),
                ),
        )
    }
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
impl Viewer {
    pub(crate) fn shot_pdf_ready(&self, pane: Bounds<Pixels>, cx: &App) -> bool {
        let Some(pdf) = self
            .workspace
            .as_ref()
            .and_then(|w| w.reference.as_ref())
            .and_then(|v| v.read(cx).remote_pdf())
        else {
            return false;
        };
        let pdf = pdf.read(cx);
        pdf.page_ready(0)
            && pdf
                .page_screen_bounds(0, (0., 0., 1., 1.))
                .is_some_and(|page| page.left() >= pane.left() && page.right() <= pane.right())
    }

    pub(crate) fn shot_document_reference_ready(&self, cx: &App) -> bool {
        self.workspace
            .as_ref()
            .and_then(|w| w.reference.as_ref())
            .is_some_and(|v| v.read(cx).shot_content_ready())
    }

    pub(crate) fn shot_reference_is(&self, relative_path: &str, cx: &App) -> bool {
        self.shot_document_reference_ready(cx) && self.workspace.as_ref().is_some_and(|workspace| {
            matches!(&workspace.settings.reference,
                Some(SavedReference::File(file)) if file.locator.relative_path == relative_path)
        })
    }

    pub(crate) fn shot_reference_missing(&self, cx: &App) -> bool {
        self.workspace.as_ref().is_some_and(|w| {
            w.reference_error.is_some()
                || w.reference
                    .as_ref()
                    .is_some_and(|v| v.read(cx).remote_read_failed())
        })
    }

    pub(crate) fn shot_working_source(&self, cx: &App) -> String {
        self.workspace
            .as_ref()
            .and_then(Workspace::source_input)
            .map_or_else(
                || self.document.source.clone(),
                |input| input.read(cx).value().to_string(),
            )
    }
}

#[cfg(test)]
mod writing_tests {
    use super::*;

    #[test]
    fn writing_commands_follow_the_active_editor_and_negotiation() {
        let none = WritingCapabilities::default();
        let both = WritingCapabilities { synctex_navigation: true, citations: true, ..Default::default() };
        let citations = WritingCapabilities { citations: true, ..none };
        let navigation = WritingCapabilities { synctex_navigation: true, ..none };
        for source in [false, true] {
            for negotiated in [both, citations, navigation, none] {
                assert_eq!(writing_commands(Format::Tex, source, true, negotiated), negotiated);
                assert_eq!(writing_commands(Format::Tex, source, false, negotiated), none);
                assert_eq!(writing_commands(Format::Source, source, true, negotiated), none);
                let expected = if source { negotiated } else { none };
                assert_eq!(writing_commands(Format::Markdown, source, true, negotiated), expected);
                assert_eq!(writing_commands(Format::Markdown, source, false, negotiated), none);
            }
        }
    }
}
