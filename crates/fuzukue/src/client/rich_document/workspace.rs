use std::{
    ffi::OsString,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use fuzukue_i18n::Locale;
use gpui_kit::{
    base::{Disableable as _, Selectable as _},
    component::{
        h_flex,
        input::{Editor, EditorState, InputEvent},
        Sizable as _,
    },
    relative, PathPromptOptions,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::*;

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
type FileSelection = futures::channel::oneshot::Receiver<anyhow::Result<Option<Vec<PathBuf>>>>;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    source: bool,
    reference_open: bool,
    reference: Option<OsString>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Markdown,
    Tex,
    Source,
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
    reference: Option<Result<Reference>>,
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    shot_reference_selection: Option<FileSelection>,
}

enum Reference {
    Pdf(Entity<gpui_pdf::PdfView>),
    Document(Entity<Viewer>),
}

impl Workspace {
    fn settings_path(path: &Path) -> PathBuf {
        let key = Sha256::digest(path.as_os_str().as_encoded_bytes());
        fuzukue_proto::compat::state_home()
            .join("fuzukue/client/document-views")
            .join(format!("{key:x}.json"))
    }

    fn open(path: &Path, locale: Locale) -> Self {
        let settings_path = Self::settings_path(path);
        let settings = match fs::read(&settings_path) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("Reading document view settings"),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Preferences::default()),
            Err(error) => Err(error).context("Reading document view settings"),
        };
        let settings_error = settings.as_ref().err().map(|error| format!("{error:#}"));
        Self {
            format: format(path),
            locale,
            settings_path,
            settings: settings.unwrap_or_default(),
            settings_error,
            source: None,
            draft_base: None,
            reference: None,
            #[cfg(all(target_os = "linux", feature = "headless-shot"))]
            shot_reference_selection: None,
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
    pub(crate) fn set_rename_pending(&mut self, pending: bool) {
        self.rename_pending = pending;
    }

    pub(super) fn rename_pending_message(&self) -> &'static str {
        self.workspace.as_ref().map_or("Document rename pending", |workspace| {
            workspace.locale.text("fuzukue-client-document-rename-pending")
        })
    }

    pub(crate) fn move_view_preferences(previous: &Path, destination: &Path) -> Result<()> {
        if previous == destination {
            return Ok(());
        }
        let previous_settings = Workspace::settings_path(previous);
        let destination_settings = Workspace::settings_path(destination);
        match fs::rename(&previous_settings, &destination_settings) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let directory = destination_settings.parent().context("Missing settings directory")?;
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_file() || entry.path().extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let path = entry.path();
            let Ok(mut settings) = serde_json::from_slice::<Preferences>(&fs::read(&path)?) else {
                continue;
            };
            if settings.reference.as_deref() == Some(previous.as_os_str()) {
                settings.reference = Some(destination.as_os_str().to_owned());
                Workspace::write_settings(&path, &settings)?;
            }
        }
        Ok(())
    }

    pub(crate) fn rebind_document(&mut self, path: PathBuf) {
        if let Some(workspace) = self.workspace.as_mut() {
            workspace.format = format(&path);
            workspace.settings_path = Workspace::settings_path(&path);
        }
        self.path = path;
        self.rename_pending = false;
    }

    pub(crate) fn rebind_reference(
        &mut self,
        previous: &Path,
        destination: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if previous != destination && self.workspace.as_ref().is_some_and(|workspace| {
            workspace.settings.reference.as_deref() == Some(previous.as_os_str())
        }) {
            self.release_reference(window, cx);
            self.workspace.as_mut().unwrap().settings.reference = Some(destination.as_os_str().to_owned());
            self.load_reference(cx);
            cx.notify();
        }
    }

    pub(crate) fn start_workspace(
        &mut self,
        window: &mut Window,
        locale: Locale,
        cx: &mut Context<Self>,
    ) {
        let workspace = Workspace::open(&self.path, locale);
        let show_source = workspace.format == Format::Source || workspace.settings.source;
        self.workspace = Some(workspace);
        if show_source {
            self.start_source(window, cx);
        }
        self.load_reference(cx);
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
        cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        self.workspace.as_mut().unwrap().source = Some(input);
    }

    fn apply_source(&mut self, source: String) {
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
        let workspace = self.workspace.as_mut().unwrap();
        if let Some(input) = workspace.source.take() {
            self.apply_source(input.read(cx).value().to_string());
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
        let workspace = self.workspace.as_mut().unwrap();
        workspace.settings.source = workspace.source.is_some();
        workspace.persist();
        self.notice = None;
        cx.notify();
    }

    fn save_source(&mut self, cx: &mut Context<Self>) {
        if let Some(input) = self.workspace.as_ref().and_then(Workspace::source_input) {
            self.apply_source(input.read(cx).value().to_string());
        }
        if self
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.draft_base.is_some())
        {
            let locale = self.workspace.as_ref().unwrap().locale;
            let saved = self.save(|document| Ok(document.source.clone()));
            self.notice = saved.err().map(|error| {
                format!(
                    "{}: {error:#}",
                    locale.text("fuzukue-client-document-save-error")
                )
            });
        }
        cx.notify();
    }

    fn toggle_reference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.as_mut().unwrap();
        workspace.settings.reference_open = !workspace.settings.reference_open;
        workspace.persist();
        if workspace.settings.reference_open {
            self.load_reference(cx);
        } else {
            self.release_reference(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn release_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.release_reference(window, cx);
        self.close_origin(window, cx);
        self.workspace = None;
        self.edit = None;
    }

    fn release_reference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.reference.take())
        {
            Some(Ok(Reference::Pdf(pdf))) => pdf.update(cx, |pdf, cx| pdf.release(window, cx)),
            Some(Ok(Reference::Document(view))) => {
                view.update(cx, |view, cx| view.close_origin(window, cx))
            }
            _ => {}
        }
    }

    fn pick_reference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.workspace.as_ref().unwrap().locale;
        let prompt = |cx: &mut Context<Self>| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(locale.text("fuzukue-client-pick-reference").into()),
            })
        };
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        let selection = self
            .workspace
            .as_mut()
            .unwrap()
            .shot_reference_selection
            .take()
            .unwrap_or_else(|| prompt(cx));
        #[cfg(not(all(target_os = "linux", feature = "headless-shot")))]
        let selection = prompt(cx);
        cx.spawn_in(window, async move |view, cx| {
            let Ok(selection) = selection.await else {
                return;
            };
            let _ = view.update_in(cx, |this, window, cx| match selection {
                Ok(Some(paths)) => {
                    if let Some(path) = paths.first() {
                        this.select_reference(path, window, cx);
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    this.notice = Some(format!(
                        "{}: {error}",
                        locale.text("fuzukue-client-pick-reference-error")
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn select_reference(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.workspace.as_ref().unwrap().locale;
        let result = path
            .canonicalize()
            .context(locale.text("fuzukue-client-open-reference-error"))
            .and_then(|path| {
                ensure!(
                    path != self.path,
                    "{}",
                    locale.text("fuzukue-client-reference-self")
                );
                let reference = Self::make_reference(&path, locale, cx)?;
                Ok((path, reference))
            });
        match result {
            Ok((path, reference)) => {
                self.release_reference(window, cx);
                let workspace = self.workspace.as_mut().unwrap();
                workspace.settings.reference = Some(path.into_os_string());
                workspace.reference = workspace.settings.reference_open.then_some(Ok(reference));
                workspace.persist();
                self.notice = None;
            }
            Err(error) => self.notice = Some(format!("{error:#}")),
        }
        cx.notify();
    }

    fn load_reference(&mut self, cx: &mut Context<Self>) {
        let workspace = self.workspace.as_mut().unwrap();
        workspace.reference = workspace
            .settings
            .reference
            .as_deref()
            .filter(|_| workspace.settings.reference_open)
            .map(|path| Self::make_reference(Path::new(path), workspace.locale, cx));
    }

    fn make_reference(path: &Path, locale: Locale, cx: &mut Context<Self>) -> Result<Reference> {
        ensure!(
            path.is_file(),
            "{}: {}",
            locale.text("fuzukue-client-reference-missing"),
            path.display()
        );
        if gpui_pdf::is_pdf(&path.to_string_lossy()) {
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
                let mut pdf = gpui_pdf::PdfView::new(
                    path.to_owned(),
                    Rc::new(move || style),
                    Rc::new(|| 1.),
                    cx,
                );
                pdf.fit_width(cx);
                pdf
            });
            Ok(Reference::Pdf(pdf))
        } else {
            ensure!(
                format(path) != Format::Source,
                "{}",
                locale.text("fuzukue-client-reference-formats")
            );
            let mut document = Self::open_canonical(path.to_owned(), px(0.))?;
            document.read_only = true;
            Ok(Reference::Document(cx.new(|_| document)))
        }
    }

    pub(super) fn workspace_toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let workspace = self.workspace.as_ref().unwrap();
        let source = workspace.source.is_some();
        let theme = cx.theme();
        let source_label = if source {
            workspace.locale.text("fuzukue-client-light-editing")
        } else {
            workspace.locale.text("fuzukue-client-show-source")
        };
        h_flex()
            .id("document-toolbar")
            .h(px(44.))
            .flex_none()
            .justify_between()
            .gap_2()
            .px_3()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .child(crate::tabs::file_name(&self.path)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .when(self.edit.is_none() && self.source_is_dirty(cx), |row| {
                        row.child(
                            Button::new("save-document-source")
                                .label(workspace.locale.text("fuzukue-client-document-save"))
                                .primary()
                                .small()
                                .disabled(self.rename_pending)
                                .on_click(cx.listener(|this, _, _, cx| this.save_source(cx))),
                        )
                    })
                    .when(workspace.format != Format::Source || !source, |row| {
                        row.child(
                            Button::new("toggle-document-source")
                                .label("⟨/⟩")
                                .ghost()
                                .small()
                                .selected(source)
                                .tooltip(source_label)
                                .accessibility_label(source_label)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.switch_source(window, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("toggle-document-reference")
                            .label(workspace.locale.text("fuzukue-client-show-reference"))
                            .ghost()
                            .small()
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
        self.workspace.as_ref().is_some_and(|workspace| {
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

    pub(super) fn source_editor(&self) -> Option<gpui_kit::Stateful<Div>> {
        let workspace = self.workspace.as_ref()?;
        let input = workspace.source_input()?;
        Some(
            div()
                .id("document-source-editor")
                .flex_1()
                .min_h_0()
                .min_w_0()
                .p_4()
                .child(
                    Editor::new(input)
                        .aria_label(workspace.locale.text("fuzukue-client-document-source"))
                        .h(relative(1.))
                        .bordered(false)
                        .rounded_none()
                        .font(gpui_kit::font("monospace"))
                        .text_size(px(14.))
                        .line_height(px(22.)),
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
            .as_deref()
            .map(|path| crate::tabs::file_name(Path::new(path)))
            .unwrap_or_else(|| workspace.locale.text("fuzukue-client-reference").into());
        let content = match &workspace.reference {
            Some(Ok(Reference::Pdf(view))) => view.clone().into_any_element(),
            Some(Ok(Reference::Document(view))) => view.clone().into_any_element(),
            Some(Err(error)) => div()
                .p_4()
                .text_sm()
                .child(format!("{error:#}"))
                .into_any_element(),
            None => div()
                .p_4()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(workspace.locale.text("fuzukue-client-reference-empty"))
                .into_any_element(),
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
                        .h(px(44.))
                        .flex_none()
                        .justify_between()
                        .gap_2()
                        .px_3()
                        .bg(theme.background)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(div().min_w_0().truncate().font_semibold().child(name))
                        .child(
                            Button::new("pick-document-reference")
                                .label(workspace.locale.text("fuzukue-client-pick-reference"))
                                .ghost()
                                .small()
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
    pub(crate) fn shot_pick_reference(&mut self, selection: FileSelection) {
        self.workspace.as_mut().unwrap().shot_reference_selection = Some(selection);
    }

    pub(crate) fn shot_pdf_ready(&self, pane: Bounds<Pixels>, cx: &App) -> bool {
        let Some(Ok(Reference::Pdf(pdf))) =
            self.workspace.as_ref().and_then(|w| w.reference.as_ref())
        else {
            return false;
        };
        let pdf = pdf.read(cx);
        pdf.page_ready(0)
            && pdf
                .page_screen_bounds(0, (0., 0., 1., 1.))
                .is_some_and(|page| page.left() >= pane.left() && page.right() <= pane.right())
    }

    pub(crate) fn shot_document_reference_ready(&self) -> bool {
        matches!(
            self.workspace.as_ref().and_then(|w| w.reference.as_ref()),
            Some(Ok(Reference::Document(_)))
        )
    }

    pub(crate) fn shot_reference_is(&self, path: &Path) -> bool {
        self.shot_document_reference_ready() && self.workspace.as_ref().is_some_and(|workspace| {
            workspace.settings.reference.as_deref() == Some(path.as_os_str())
        })
    }

    pub(crate) fn shot_reference_missing(&self) -> bool {
        self.workspace
            .as_ref()
            .and_then(|w| w.reference.as_ref())
            .is_some_and(Result::is_err)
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
