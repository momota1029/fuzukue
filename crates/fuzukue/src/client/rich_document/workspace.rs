use crate::sizes::touch_button;

mod pdf;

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
        button::Button,
        h_flex,
        input::{Editor, EditorState, InputEvent},
        popover::Popover,
        v_flex, Icon,
    },
    relative, Anchor, StyleRefinement, Task,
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

fn caption(text: &'static str) -> Div {
    div().text_size(px(14.)).whitespace_nowrap().child(text)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Cite,
    Pdf,
    Locations,
    Reference,
}

fn writing_tools(format: Format, writing: WritingCapabilities) -> impl Iterator<Item = Tool> {
    [
        writing.citations.then_some(Tool::Cite),
        (format == Format::Tex || writing.synctex_navigation).then_some(Tool::Pdf),
        (writing.citations && writing.citation_locations).then_some(Tool::Locations),
        Some(Tool::Reference),
    ]
    .into_iter()
    .flatten()
}

impl Tool {
    // Reserve both mode buttons, the reference toggle and the widest save label.
    fn minimum_width(self) -> Pixels {
        px(match self {
            Self::Reference => 318.,
            Self::Cite => 420.,
            Self::Pdf => 510.,
            Self::Locations => 640.,
        })
    }

    fn button(self, locale: Locale, reference: bool, busy: bool, menu: bool) -> Button {
        let (id, key, short) = match self {
            Self::Cite => (
                "insert-citation",
                "fuzukue-client-insert-citation",
                locale.text("editor-cite"),
            ),
            Self::Pdf => ("show-in-pdf", "fuzukue-client-show-in-pdf", "PDF"),
            Self::Locations => (
                "show-citing-locations",
                "citations-show",
                locale.text("editor-citing-locations"),
            ),
            Self::Reference => (
                "toggle-document-reference",
                if reference {
                    "editor-hide-reference"
                } else {
                    "fuzukue-client-show-reference"
                },
                locale.text("fuzukue-client-reference"),
            ),
        };
        let label = locale.text(key);
        let button = touch_button(id)
            .ghost()
            .flex_none()
            .accessibility_label(label)
            .disabled(busy && self != Self::Reference)
            .when(self == Self::Reference, |b| {
                b.selected(reference).toggled(reference)
            });
        if menu {
            button.w_full().justify_start().child(caption(label))
        } else if self == Self::Reference {
            button
                .tooltip(label)
                .icon(Icon::default().data(include_bytes!("../../../assets/icons/book-open.svg")))
        } else {
            button
                .tooltip(if self == Self::Locations {
                    locale.text("citations-at-key")
                } else {
                    label
                })
                .child(caption(short))
        }
    }

    fn run(self, viewer: &mut Viewer, window: &mut Window, cx: &mut Context<Viewer>) {
        match self {
            Self::Cite => viewer.insert_citation(window, cx),
            Self::Pdf => viewer.open_manuscript_pdf(window, cx),
            Self::Locations => viewer.show_citing_locations(window, cx),
            Self::Reference => viewer.toggle_reference(window, cx),
        }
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
    pub(super) locale: Locale,
    settings_path: PathBuf,
    settings: Preferences,
    settings_error: Option<String>,
    source: Option<Entity<EditorState>>,
    pub(super) yumark: Option<yumark::Preview>,
    pub(super) yumark_app: Option<yumark_app::Instances>,
    pub(super) last_app_number: u64,
    pub(super) yumark_drafts: Entity<YumarkDrafts>,
    // Inactive inputs must not participate in saving, shortcuts or citation insertion.
    paused_source: Option<Entity<EditorState>>,
    pub(super) previous_manuscript: Option<Entity<sudare_gpui::SudaRe>>,
    // The disk version while the shared document has unapplied changes.
    pub(super) draft_base: Option<String>,
    pub(super) reference: Option<Entity<Viewer>>,
    reference_error: Option<String>,
    reference_task: Option<Task<()>>,
    jump: Option<synctex_navigation::Source>,
    reference_observer: Option<gpui_kit::Subscription>,
    paths: Option<DocumentPaths>,
}

impl Workspace {
    fn open(file: &DocumentFile, locale: Locale, paths: Option<DocumentPaths>, yumark_drafts: Entity<YumarkDrafts>) -> Self {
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
            settings_path,
            settings: settings.unwrap_or_default(),
            settings_error,
            paths,
            ..Self::empty(format(Path::new(&file.locator.relative_path)), locale, yumark_drafts)
        }
    }

    fn empty(format: Format, locale: Locale, yumark_drafts: Entity<YumarkDrafts>) -> Self {
        Self {
            format,
            locale,
            settings_path: PathBuf::new(),
            settings: Preferences::default(),
            settings_error: None,
            source: None,
            yumark: None,
            yumark_app: None,
            last_app_number: 0,
            yumark_drafts,
            paused_source: None,
            previous_manuscript: None,
            draft_base: None,
            reference: None,
            reference_error: None,
            reference_task: None,
            jump: None,
            reference_observer: None,
            paths: None,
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
        if self.settings.reference_open && available >= px(660.) {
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
            remote.resume_manuscript = false;
            remote.file.locator = locator.clone();
            self.path = locator.relative_path.clone().into();
            self.close_yumark(window, cx);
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
                self.publish_yumark_draft(cx);
                if is_tex || self.is_tex() {
                    // Keep the explicit reference, but rebind navigation to
                    // the renamed owner. Automatic matches must be rediscovered.
                    self.release_reference(window, cx);
                    self.load_reference(window, cx);
                }
            }
            cx.notify();
        }
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        let Some(SavedReference::File(file)) = &mut workspace.settings.reference else {
            if workspace.reference.as_ref().is_some_and(|v| {
                v.read(cx).remote.as_ref().is_some_and(|r| r.file.id == document_id)
            }) {
                self.release_reference(window, cx);
                self.load_reference(window, cx);
            }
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

    pub(crate) fn book(
        locale: Locale, drafts: Entity<YumarkDrafts>, window: &mut Window, cx: &mut Context<Self>,
    ) -> Self {
        let mut viewer = Self::from_source(PathBuf::new(), px(0.), String::new());
        viewer.bundled_app = true;
        let mut workspace = Workspace::empty(Format::Source, locale, drafts);
        workspace.source = Some(cx.new(|cx| EditorState::new(window, cx)
            .default_value(include_str!("../../../assets/apps/book.yu"))));
        viewer.workspace = Some(workspace);
        viewer.toggle_yumark_app(window, cx);
        viewer
    }

    pub(crate) fn start_workspace(
        &mut self,
        paths: Option<DocumentPaths>,
        yumark_drafts: Entity<YumarkDrafts>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = self.remote.as_ref().unwrap();
        self.workspace = Some(Workspace::open(&remote.file, remote.locale, paths, yumark_drafts));
        self.watch(window, cx);
        self.load_reference(window, cx);
    }

    pub(super) fn close_source_editor(&mut self, window: &mut Window, cx: &mut App) {
        self.close_yumark(window, cx);
        if let Some(workspace) = &mut self.workspace {
            workspace.source = None;
            workspace.paused_source = None;
            workspace.previous_manuscript = None;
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

    pub(crate) fn is_tex(&self) -> bool {
        self.workspace.as_ref().map_or_else(
            || self.read_only && format(&self.path) == Format::Tex,
            |workspace| workspace.format == Format::Tex,
        )
    }

    fn start_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let language =
            fuzukue_view::source_language_with_text(&self.path.to_string_lossy(), &self.document.source);
        let workspace = self.workspace.as_mut().unwrap();
        // Reuse the editor only while its text still matches the current draft. A
        // block edit, manuscript edit or watch update must never revive stale text.
        if let Some(input) = workspace.paused_source.take().filter(|input| {
            let state = input.read(cx);
            state.language_name().as_ref() == language && state.text() == self.document.source.as_str()
        }) {
            workspace.source = Some(input);
            return;
        }
        let input = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .soft_wrap(true)
                .default_value(self.document.source.clone())
        });
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.apply_latest_if_clean(window, cx);
                this.yumark_changed(cx);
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
        let manuscript = self.manuscript_input().cloned();
        let previous = std::mem::take(&mut self.document.source);
        let workspace = self.workspace.as_mut().unwrap();
        if manuscript.is_some() {
            workspace.previous_manuscript = manuscript;
        }
        let base = workspace.draft_base.take().unwrap_or(previous);
        if source != base {
            workspace.draft_base = Some(base);
        }
        self.update_document(source);
    }

    fn switch_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving() || !self.is_editable_text() || window.has_marked_text(cx) || self.tex_composing(cx) {
            return;
        }
        if let Some(remote) = &mut self.remote {
            remote.resume_manuscript = false;
        }
        let workspace = self.workspace.as_mut().unwrap();
        if let Some(input) = workspace.source.take() {
            let text = input.read(cx).value().to_string();
            workspace.paused_source = Some(input);
            self.apply_source(text);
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
            self.close_source_editor(window, cx);
        }
        let workspace = self.workspace.as_mut().unwrap();
        workspace.settings.source = workspace.source.is_some();
        workspace.persist();
        self.notice = None;
        self.apply_latest_if_clean(window, cx);
        cx.notify();
    }

    pub(crate) fn save_focused_manuscript(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !(self.is_tex()
            || self
                .workspace
                .as_ref()
                .is_some_and(|workspace| workspace.format == Format::Markdown && workspace.source.is_some()))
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
            self.close_source_editor(window, cx);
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

    pub(crate) fn open_manuscript_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        if workspace.format != Format::Tex || workspace.reference.is_some() {
            return self.show_in_pdf(window, cx);
        }
        let jump = self.source_caret(cx);
        let workspace = self.workspace.as_mut().unwrap();
        workspace.jump = jump;
        if !workspace.settings.reference_open {
            workspace.settings.reference_open = true;
            workspace.persist();
        }
        if workspace.reference_task.is_none() {
            self.load_reference(window, cx);
        }
        cx.notify();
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
        self.forget_yumark_draft(cx);
        self.close_yumark(window, cx);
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
            workspace.jump = None;
            workspace.reference_observer = None;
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

    fn display_reference(
        &mut self,
        file: DocumentFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.as_mut().unwrap();
        let address = self.remote.as_ref().unwrap().address;
        let pane = Self::read_only_file(address, file, workspace.locale, None, window, cx);
        let owner = &self.remote.as_ref().unwrap().file;
        pane.update(cx, |pane, _| pane.associate_manuscript(owner));
        if let Some(source) = workspace.jump.take() {
            // The file read and WatchFile capability handshake complete separately.
            // Only follow the original click if the editor still points there.
            workspace.reference_observer =
                Some(cx.observe_in(&pane, window, move |this, pane, window, cx| {
                    let Some(remote) = &pane.read(cx).remote else {
                        return;
                    };
                    if remote.pdf.is_none() || !remote.writing.synctex_navigation {
                        return;
                    }
                    let Some(workspace) = &mut this.workspace else {
                        return;
                    };
                    workspace.reference_observer = None;
                    if remote.pdf_revision.is_some()
                        && this.source_caret(cx).as_ref() == Some(&source)
                    {
                        this.show_in_pdf(window, cx);
                    }
                }));
        }
        workspace.reference = Some(pane);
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
        workspace.reference_error = None;
        match &workspace.settings.reference {
            Some(SavedReference::File(file)) => {
                let file = file.clone();
                self.display_reference(file, window, cx);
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
            None if workspace.format == Format::Tex => {
                let manuscript = remote.file.clone();
                workspace.reference_task = Some(cx.spawn_in(window, async move |view, cx| {
                    let result = pdf::discover(address, &manuscript).await;
                    let _ = view.update_in(cx, |this, window, cx| {
                        let Some(workspace) = &mut this.workspace else {
                            return;
                        };
                        if !workspace.settings.reference_open
                            || workspace.settings.reference.is_some()
                            || this.remote.as_ref().is_none_or(|r| r.file != manuscript)
                        {
                            return;
                        }
                        workspace.reference_task = None;
                        let key = match result {
                            Ok(pdf::Match::Found(file)) => {
                                return this.display_reference(file, window, cx)
                            }
                            Ok(pdf::Match::Ambiguous) => "fuzukue-client-pdf-ambiguous",
                            Ok(pdf::Match::Missing) => "fuzukue-client-pdf-missing",
                            Err(_) => "fuzukue-client-reference-missing",
                        };
                        workspace.jump = None;
                        workspace.reference_error = Some(locale.text(key).into());
                        cx.notify();
                    });
                }));
            }
            None => {}
        }
    }

    pub(super) fn workspace_toolbar(&self, width: Pixels, cx: &Context<Self>) -> impl IntoElement {
        let workspace = self.workspace.as_ref().unwrap();
        let locale = workspace.locale;
        let source = workspace.source.is_some();
        let editable = self.is_editable_text();
        let writing = writing_commands(
            workspace.format,
            source,
            editable && (source || self.manuscript_input().is_some()),
            self.remote.as_ref().map(|r| r.writing).unwrap_or_default(),
        );
        let saving = self.saving();
        let busy = saving || self.rename_pending;
        let reference = workspace.settings.reference_open;
        let mut row = h_flex()
            .id("document-toolbar")
            .min_h(crate::sizes::CONTROL_HEIGHT)
            .flex_none()
            .flex_wrap()
            .px(if width < px(250.) { px(0.) } else { px(4.) })
            .border_b_1()
            .border_color(cx.theme().border);

        if editable && (workspace.format != Format::Source || !source) {
            let tex = workspace.format == Format::Tex;
            let preview = locale.text(if tex {
                "editor-manuscript"
            } else if self.edit.is_some() {
                "editor-block"
            } else {
                "editor-preview"
            });
            let raw = match (tex, width >= px(510.)) {
                (true, true) => locale.text("fuzukue-client-document-tex-source"),
                (true, false) => "TeX",
                _ => locale.text("editor-source"),
            };
            let switch = locale.text(match (tex, source) {
                (true, true) => "fuzukue-client-document-manuscript",
                (true, false) => "fuzukue-client-document-tex-source",
                (_, true) => "fuzukue-client-light-editing",
                (_, false) => "fuzukue-client-show-source",
            });
            let toggle = touch_button("toggle-document-source")
                .ghost()
                .flex_none()
                .disabled(saving)
                .tooltip(switch)
                .accessibility_label(switch)
                .on_click(cx.listener(|this, _, window, cx| this.switch_source(window, cx)));
            let current = if source { raw } else { preview };
            if width < px(334.) {
                let mode = format!("{current} · {switch}");
                row = row.child(
                    toggle
                        .tooltip(mode.clone())
                        .accessibility_label(mode)
                        .when(width >= px(274.), |b| {
                            b.icon(
                                Icon::default()
                                    .data(include_bytes!("../../../assets/icons/arrow-left-right.svg")),
                            )
                        })
                        .when(width >= px(238.), |b| b.child(caption(current)))
                        .when(width < px(238.), |b| {
                            b.icon(Icon::default().data(if source {
                                include_bytes!("../../../assets/icons/file-text.svg").as_slice()
                            } else {
                                include_bytes!("../../../assets/icons/book-open.svg").as_slice()
                            }))
                        }),
                );
            } else {
                let active = touch_button("current-document-mode")
                    .ghost()
                    .flex_none()
                    .selected(true)
                    .toggled(true)
                    .accessibility_label(current)
                    .child(caption(current));
                row = if source {
                    row.child(toggle.child(caption(preview))).child(active)
                } else {
                    row.child(active).child(toggle.child(caption(raw)))
                };
            }
        }
        if editable && source && self.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("yu")) {
            let protected = self.app_has_draft();
            let hold = locale.text("editor-app-pending");
            let open = workspace.yumark.is_some();
            let label = locale.text(if open { "editor-yumark-hide" } else { "editor-yumark-show" });
            row = row.child(
                touch_button("toggle-yumark-preview").disabled(protected)
                    .ghost().flex_none().selected(open).toggled(open)
                    .tooltip(if protected { hold } else { label }).accessibility_label(label)
                    .child(caption(if width < px(360.) { "Yumark" } else { locale.text("editor-yumark") }))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_yumark(window, cx))),
            );
            let live = workspace.yumark_app.is_some();
            if live || yumark_app::configured() {
                let label = locale.text(if live { "editor-app-stop" } else { "editor-app-start" });
                row = row.child(
                    touch_button("toggle-yumark-app").disabled(protected)
                        .ghost().flex_none().selected(live).toggled(live)
                        .tooltip(if protected { hold } else { label }).accessibility_label(label)
                        .child(caption(locale.text("editor-app")))
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_yumark_app(window, cx))),
                );
            }
        }
        row = row.child(div().flex_1().min_w_0());

        let mut overflow = Vec::new();
        for tool in writing_tools(workspace.format, writing) {
            if width >= tool.minimum_width() {
                row = row.child(
                    tool.button(locale, reference, busy, false)
                        .when(tool == Tool::Reference && width >= px(630.), |button| {
                            button.child(caption(locale.text("fuzukue-client-reference")))
                        })
                        .on_click(cx.listener(move |this, _, window, cx| tool.run(this, window, cx))),
                );
            } else {
                overflow.push(tool);
            }
        }
        if !overflow.is_empty() {
            let viewer = cx.weak_entity();
            let more = locale.text("editor-more");
            row = row.child(
                Popover::new("document-tools")
                    .anchor(Anchor::TopRight)
                    .trigger_style(
                        StyleRefinement::default()
                            .size(crate::sizes::TOUCH_TARGET)
                            .flex_none(),
                    )
                    .trigger(
                        touch_button("more-document-tools")
                            .ghost()
                            .icon(Icon::default().data(include_bytes!("../../../assets/icons/ellipsis.svg")))
                            .accessibility_label(more)
                            .tooltip(more),
                    )
                    .content(move |_, _, cx| {
                        v_flex().children(overflow.iter().copied().map(|tool| {
                            let viewer = viewer.clone();
                            tool.button(locale, reference, busy, true).on_click(cx.listener(
                                move |menu, _, window, cx| {
                                    menu.dismiss(window, cx);
                                    let _ = viewer.update(cx, |this, cx| tool.run(this, window, cx));
                                },
                            ))
                        }))
                    }),
            );
        }

        if editable && self.edit.is_none() {
            let dirty = self.source_is_dirty(cx);
            let label = locale.text(if saving {
                "fuzukue-client-document-saving"
            } else if !dirty && self.saved() {
                "editor-saved"
            } else {
                "fuzukue-client-document-save"
            });
            let hint = if dirty && !saving {
                format!("{} · {label}", locale.text("editor-unsaved"))
            } else {
                label.to_owned()
            };
            row = row.child(
                touch_button("save-document-source")
                    .w(px(88.))
                    .flex_none()
                    .disabled(!dirty || busy)
                    .map(|button| {
                        if dirty && !saving {
                            button.primary()
                        } else {
                            button.ghost()
                        }
                    })
                    .tooltip(hint.clone())
                    .accessibility_label(hint)
                    .when(dirty && !saving, |button| {
                        button.child(
                            div()
                                .size(px(6.))
                                .rounded_full()
                                .bg(cx.theme().primary_foreground),
                        )
                    })
                    .child(caption(label).when(!dirty || saving, |text| {
                        text.text_color(cx.theme().muted_foreground)
                    }))
                    .on_click(cx.listener(|this, _, window, cx| this.save_source(window, cx))),
            );
        }
        row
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

    pub(super) fn source_editor(
        &self,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::Stateful<Div>> {
        let workspace = self.workspace.as_ref()?;
        let input = workspace.source_input()?;
        let manuscript = workspace.format != Format::Source;
        let split = workspace.yumark.is_some() || workspace.yumark_app.is_some();
        let compact = (manuscript && width < px(540.)) || (split && width < px(640.));
        input.update(cx, |state, cx| state.set_line_number(!compact, window, cx));
        let font = crate::fonts::editing(cx);
        let size = font.size().unwrap_or(px(if manuscript { 16. } else { 14. }));
        Some(
            div()
                .id("document-source-editor")
                .capture_key_down(cx.listener(Self::escape_paper))
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .justify_center()
                .py(px(6.))
                .px(if compact { px(4.) } else { px(12.) })
                .child(
                    font.styled(
                        Editor::new(input)
                            .aria_label(workspace.locale.text("fuzukue-client-document-source"))
                            .w_full()
                            .when(manuscript, |editor| editor.max_w(size * 55.))
                            .h(relative(1.))
                            .bordered(false)
                            .rounded_none()
                            .font(gpui_kit::font("monospace"))
                            .text_size(size)
                            .line_height(size * if manuscript { 1.75 } else { 22. / 14. }),
                    ),
                ),
        )
    }

    pub(super) fn reference_pane(&self, width: Pixels, cx: &Context<Self>) -> Option<gpui_kit::Stateful<Div>> {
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
            .or_else(|| {
                let file = &workspace.reference.as_ref()?.read(cx).remote.as_ref()?.file;
                Some(crate::tabs::file_name(Path::new(&file.locator.relative_path)))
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
                .min_h_0()
                .map(|pane| {
                    if width == px(0.) {
                        pane.w_full().h(relative(0.34)).border_t_1()
                    } else {
                        pane.w(width).h_full().border_l_1()
                    }
                })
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
                                .label(workspace.locale.text(if width < px(340.) {
                                    "editor-choose-reference"
                                } else {
                                    "fuzukue-client-pick-reference"
                                }))
                                .accessibility_label(workspace.locale.text("fuzukue-client-pick-reference"))
                                .tooltip(workspace.locale.text("fuzukue-client-pick-reference"))
                                .ghost()
                                .flex_none()
                                .on_click(cx.listener(|this, _, window, cx| this.pick_reference(window, cx))),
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
    pub(crate) fn shot_source_input(&self) -> Option<Entity<EditorState>> {
        self.workspace.as_ref()?.source_input().cloned()
    }

    pub(crate) fn shot_source_position(
        &self,
        window: &Window,
        cx: &App,
    ) -> Option<(Range<usize>, bool, Point<Pixels>)> {
        let input = self.workspace.as_ref()?.source_input()?.read(cx);
        input.focus_handle(cx).is_focused(window).then(|| {
            (
                input.selected_range(),
                input.is_selection_reversed(),
                input.scroll_offset(),
            )
        })
    }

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

    pub(crate) fn shot_citations_ready(&self) -> bool {
        self.remote.as_ref().is_some_and(|r| r.writing.citations)
    }

    pub(crate) fn shot_reference_position(&self, cx: &App) -> Option<(usize, f32, bool)> {
        let reference = self.workspace.as_ref()?.reference.as_ref()?;
        let pdf = reference.read(cx).remote_pdf()?.read(cx);
        let position = pdf.reading_position()?;
        Some((position.page, position.y, pdf.page_visible(1) && pdf.page_ready(1)))
    }

    pub(crate) fn shot_reference_is(&self, relative_path: &str, cx: &App) -> bool {
        self.shot_document_reference_ready(cx)
            && self
                .workspace
                .as_ref()
                .and_then(|w| w.reference.as_ref())
                .and_then(|v| v.read(cx).remote.as_ref())
                .is_some_and(|r| r.file.locator.relative_path == relative_path)
    }

    pub(crate) fn shot_reference_missing(&self, cx: &App) -> bool {
        self.workspace.as_ref().is_some_and(|w| {
            w.reference_error.is_some()
                || w.reference
                    .as_ref()
                    .is_some_and(|v| v.read(cx).read_failed())
        })
    }

    pub(crate) fn shot_pdf_message(&self, key: &str) -> bool {
        self.workspace.as_ref().is_some_and(|w| {
            let expected = w.locale.text(key);
            expected != "�" && w.reference_error.as_deref() == Some(expected)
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
    fn tex_can_open_pdf_without_a_navigation_capability() {
        let none = WritingCapabilities::default();
        assert_eq!(writing_tools(Format::Tex, none).collect::<Vec<_>>(), [Tool::Pdf, Tool::Reference]);
        assert_eq!(writing_tools(Format::Markdown, none).collect::<Vec<_>>(), [Tool::Reference]);
    }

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


mod desk_actions;
