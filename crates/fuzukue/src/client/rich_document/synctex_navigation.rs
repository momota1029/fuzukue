//! Queries always belong to the PDF view, including when it is a reference.
use super::*;
use crate::{document_content::DocumentFile, wire};
use fuzukue_server_protocol::{
    DocumentLocator, PdfRevision, PdfSourceLocation, Request, Response, SourcePdfLocation,
    ENVIRONMENT_DOCUMENT_ROOT,
};
use gpui_kit::{
    component::{
        h_flex,
        input::{Editor, EditorState},
    },
    WeakEntity,
};
use gpui_pdf::{Highlight, NormRect, PdfEvent};

#[derive(Default)]
pub(super) struct Navigation {
    pub(super) owner: RefCell<Option<WeakEntity<Viewer>>>,
    manuscript: Option<DocumentFile>,
    pending: Option<Task<()>>,
    source: Option<(String, Entity<EditorState>)>,
    pub(super) review_target: Option<crate::research::sources::Candidate>,
}

#[derive(Clone, Copy)]
enum Notice {
    Missing,
    Unmapped,
    Stale,
    Reference,
    Unavailable,
    Back,
}

fn navigation_text(locale: fuzukue_i18n::Locale, notice: Notice) -> &'static str {
    locale.text(match notice {
        Notice::Missing => "fuzukue-client-synctex-missing",
        Notice::Unmapped => "fuzukue-client-synctex-unmapped",
        Notice::Stale => "fuzukue-client-synctex-stale",
        Notice::Reference => "fuzukue-client-synctex-reference",
        Notice::Unavailable => "fuzukue-client-synctex-unavailable",
        Notice::Back => "fuzukue-client-synctex-back",
    })
}

impl Viewer {
    fn navigation_notice(&mut self, notice: Notice, cx: &mut Context<Self>) {
        self.notice = Some(navigation_text(self.locale(), notice).into());
        cx.notify();
    }
}

fn source_prefix<'a>(
    pdf: &'a DocumentLocator,
    manuscript: Option<&'a DocumentFile>,
) -> Option<&'a str> {
    if manuscript.is_some_and(|main| !pdf.is_manuscript_output(&main.locator)) {
        return None;
    }
    if pdf.root_id != ENVIRONMENT_DOCUMENT_ROOT {
        return Some("");
    }
    if let Some(main) = manuscript {
        let (base, _) = main.locator.relative_path.rsplit_once('/')?;
        return main.locator.relative_path.get(..base.len() + 1);
    }
    if !fuzukue_server_protocol::is_environment_path(&pdf.relative_path) {
        return None;
    }
    let path = std::path::Path::new(&pdf.relative_path);
    let base = fuzukue_server_protocol::synctex_navigation::manuscript_base(path)?;
    let prefix = base.to_str()?.trim_end_matches('/');
    pdf.relative_path
        .get(..prefix.len() + 1)
        .filter(|p| p.ends_with('/'))
}

fn source_path(
    pdf: &DocumentLocator,
    manuscript: Option<&DocumentFile>,
    source: &DocumentLocator,
) -> Option<String> {
    if pdf.toryo_id != source.toryo_id || pdf.root_id != source.root_id {
        return None;
    }
    let file = source
        .relative_path
        .strip_prefix(source_prefix(pdf, manuscript)?)?;
    valid_path(file).then(|| file.to_owned())
}

pub(super) fn valid_path(file: &str) -> bool {
    !file.contains(['\\', '\0', ':']) && file.split('/').all(|p| !matches!(p, "" | "." | ".."))
}

fn caret(text: &str, byte: usize) -> Option<(u64, u64)> {
    let before = text.get(..byte)?;
    let line = before.bytes().filter(|c| *c == b'\n').count() + 1;
    let column = before.rsplit('\n').next()?.len() + 1;
    Some((line as u64, column as u64))
}

fn line_range(text: &str, line: u64) -> Option<Range<usize>> {
    let index = usize::try_from(line.checked_sub(1)?).ok()?;
    let start = if index == 0 {
        0
    } else {
        text.match_indices('\n').nth(index - 1)?.0 + 1
    };
    let length = text.get(start..)?.lines().next()?.len();
    Some(start..start + length)
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Source {
    file: DocumentLocator,
    line: u64,
    column: u64,
}

// Project the caret through literal inputs. Comparing the complete body to
// SudaRe's buffer prevents a repeated passage, a synthetic command or a
// partially loaded include from redirecting navigation to the wrong file.
fn manuscript_caret(
    display: &str,
    byte: usize,
    files: &[(&DocumentLocator, &str)],
) -> Option<Source> {
    use fuzukue_cards::latex_book::scan;

    #[derive(Default)]
    struct Expansion {
        text: String,
        // Expanded span, input file, starting byte in that file.
        spans: Vec<(Range<usize>, usize, usize)>,
        visits: usize,
    }
    impl Expansion {
        fn expand(
            &mut self,
            index: usize,
            files: &[(&DocumentLocator, &str)],
            stack: &mut Vec<usize>,
        ) -> Option<()> {
            if stack.contains(&index) || stack.len() >= 64 || self.visits > 512 {
                return None;
            }
            stack.push(index);
            self.visits += 1;
            let (file, source) = files[index];
            let mut start = 0;
            let append = |this: &mut Self, range: Range<usize>| {
                let offset = this.text.len();
                if offset + range.len() > 2 * 1024 * 1024 {
                    return None;
                }
                if !range.is_empty() {
                    this.spans
                        .push((offset..offset + range.len(), index, range.start));
                    this.text.push_str(&source[range]);
                }
                Some(())
            };
            for (range, name) in scan::literal_inputs(source) {
                let target = [files[0].0, file].into_iter().find_map(|base| {
                    let mut path = sibling_path(&base.relative_path, name)?;
                    if !path.to_ascii_lowercase().ends_with(".tex") {
                        path.push_str(".tex")
                    }
                    files.iter().position(|(f, _)| f.relative_path == path)
                });
                append(self, start..range.start)?;
                start = range.end;
                let Some(target) = target else {
                    tex::unresolved_input(&mut self.text, source, range);
                    continue;
                };
                let include = source[range].starts_with("\\include");
                if include {
                    self.text.push_str("\n\n")
                }
                let before = self.text.len();
                self.expand(target, files, stack)?;
                if include {
                    self.text.push_str("\n\n")
                } else if self.text.len() > before && !self.text.ends_with('\n') {
                    self.text.push('\n')
                }
            }
            append(self, start..source.len())?;
            stack.pop();
            Some(())
        }
    }
    files.first()?;
    let mut expanded = Expansion::default();
    expanded.expand(0, files, &mut Vec::new())?;
    let offset = tex::preview_offset(&expanded.text, display, byte)?;
    let mut hits = expanded
        .spans
        .iter()
        .filter(|(span, _, _)| span.start <= offset && offset <= span.end);
    let (span, index, start) = hits.next()?;
    if hits.next().is_some() {
        return None;
    }
    let (file, text) = files[*index];
    let (line, column) = caret(text, start + (offset - span.start))?;
    Some(Source {
        file: file.clone(),
        line,
        column,
    })
}
impl remote::Remote {
    pub(super) fn clear_navigation(&mut self, cx: &mut Context<Viewer>) {
        self.navigation.pending = None;
        self.navigation.source = None;
        self.navigation.review_target = None;
        if let Some(pdf) = &self.pdf {
            pdf.update(cx, |pdf, cx| pdf.set_highlights(Vec::new(), cx));
        }
    }

    fn locate_request(&self, event: &PdfEvent) -> Option<Request> {
        let PdfEvent::PageClicked {
            page,
            x,
            y,
            secondary: true,
            click_count: 1,
            ..
        } = *event
        else {
            return None;
        };
        if !self.writing.synctex_navigation {
            return None;
        }
        Some(Request::LocatePdf {
            document: self.file.id.clone(),
            manuscript: self.navigation.manuscript.as_ref().map(|m| m.id.clone()),
            pdf_revision: self.pdf_revision.clone()?,
            page,
            x: x.try_into().ok()?,
            y: y.try_into().ok()?,
        })
    }

    pub(super) fn build_changed(&mut self, cx: &mut Context<Viewer>) -> Option<String> {
        let pending = self.navigation.pending.is_some();
        self.clear_navigation(cx);
        pending.then(|| navigation_text(self.locale, Notice::Stale).to_owned())
    }

    fn displaying(&self, file: &DocumentFile, revision: &PdfRevision) -> bool {
        self.writing.synctex_navigation
            && self.file == *file
            && self.pdf_revision.as_ref() == Some(revision)
    }
}

impl Viewer {
    pub(super) fn associate_manuscript(&mut self, main: &DocumentFile) {
        let Some(remote) = &mut self.remote else {
            return;
        };
        let pdf = &remote.file.locator;
        // Usually the PDF alone identifies the base. An explicit owner also
        // disambiguates a manuscript that itself lives in a folder named out.
        let base = fuzukue_server_protocol::synctex_navigation::manuscript_base(
            std::path::Path::new(&pdf.relative_path),
        );
        let dir = std::path::Path::new(&main.locator.relative_path).parent();
        remote.navigation.manuscript =
            (dir != base && pdf.is_manuscript_output(&main.locator)).then(|| main.clone());
    }

    pub(super) fn on_remote_pdf_event(
        &mut self,
        event: &PdfEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.remote.as_ref() else {
            return;
        };
        if let Some(request) = remote.locate_request(event) {
            self.navigate(request, None, window, cx);
        } else if matches!(
            event,
            PdfEvent::PageClicked {
                secondary: true,
                click_count: 1,
                ..
            }
        ) {
            if remote.writing.synctex_navigation {
                self.navigation_notice(Notice::Missing, cx);
                self.watch(window, cx);
            } else {
                self.navigation_notice(Notice::Unavailable, cx);
            }
        }
    }

    pub(super) fn source_caret(&self, cx: &App) -> Option<Source> {
        let remote = self.remote.as_ref()?;
        if self.rename_pending || self.tex_composing(cx) || !remote.writing.synctex_navigation {
            return None;
        }
        if let Some(input) = self.workspace.as_ref()?.source_input() {
            let input = input.read(cx);
            let (line, column) = caret(&input.text().to_string(), input.cursor())?;
            return Some(Source {
                file: remote.file.locator.clone(),
                line,
                column,
            });
        }
        self.manuscript_location(cx)
    }

    fn manuscript_location(&self, cx: &App) -> Option<Source> {
        let remote = self.remote.as_ref()?;
        let manuscript = self.manuscript_input()?.read(cx);
        let mut files = vec![(&remote.file.locator, self.document.source.as_str())];
        files.extend(
            self.tex_files
                .values()
                .map(|input| (&input.file.locator, input.text.as_str())),
        );
        manuscript_caret(
            manuscript.source(),
            manuscript.selection().head.byte,
            &files,
        )
    }

    pub(super) fn show_in_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reference) = self.workspace.as_ref().and_then(|w| w.reference.clone()) else {
            return self.navigation_notice(Notice::Reference, cx);
        };
        let Some(source) = self.source_caret(cx) else {
            return self.navigation_notice(Notice::Unmapped, cx);
        };
        let Some(remote) = &reference.read(cx).remote else {
            return self.navigation_notice(Notice::Reference, cx);
        };
        let Some(file) = source_path(
            &remote.file.locator,
            remote.navigation.manuscript.as_ref(),
            &source.file,
        )
        .filter(|_| remote.pdf.is_some()) else {
            return self.navigation_notice(Notice::Reference, cx);
        };
        if !remote.writing.synctex_navigation {
            return self.navigation_notice(Notice::Unavailable, cx);
        }
        let Some(pdf_revision) = remote.pdf_revision.clone() else {
            reference.update(cx, |pane, cx| pane.watch(window, cx));
            return self.navigation_notice(Notice::Missing, cx);
        };
        let request = Request::LocateSourceInPdf {
            document: remote.file.id.clone(),
            manuscript: remote.navigation.manuscript.as_ref().map(|m| m.id.clone()),
            pdf_revision,
            file,
            line: source.line,
            column: Some(source.column),
        };
        self.notice = None;
        let owner = cx.weak_entity();
        reference.update(cx, |pane, cx| {
            pane.navigate(request, Some((owner, source)), window, cx)
        });
        cx.notify();
    }

    fn navigate(
        &mut self,
        request: Request,
        origin: Option<(WeakEntity<Viewer>, Source)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = self.remote.as_mut().unwrap();
        let Some(revision) = remote.pdf_revision.clone() else {
            return;
        };
        let address = remote.address;
        let pdf = remote.file.clone();
        let manuscript = remote.navigation.manuscript.clone();
        self.notice = None;
        remote.clear_navigation(cx);
        remote.navigation.pending = Some(cx.spawn_in(window, async move |view, cx| {
            let result = async {
                let answer = wire::command(address, &request)
                    .await
                    .map_err(|_| Notice::Unavailable)?;
                match answer {
                    Response::PdfSourceLocation(hit) if hit.stale => Err(Notice::Stale),
                    Response::SourcePdfLocation(hit) if hit.stale => Err(Notice::Stale),
                    Response::SourcePdfLocation(hit) => Ok(Target::Pdf(hit)),
                    Response::PdfSourceLocation(hit) if valid_path(&hit.file) && hit.line > 0 => {
                        let mut locator = pdf.locator.clone();
                        locator.relative_path = format!(
                            "{}{}",
                            source_prefix(&locator, manuscript.as_ref()).ok_or(Notice::Unmapped)?,
                            hit.file
                        );
                        let file = DocumentFile::resolve(address, locator)
                            .await
                            .map_err(|_| Notice::Unmapped)?;
                        file.verify_locator(address)
                            .await
                            .map_err(|_| Notice::Unmapped)?;
                        let text = file
                            .read_text(address)
                            .await
                            .map_err(|_| Notice::Unmapped)?
                            .text;
                        Ok(Target::Source(file, text, hit))
                    }
                    Response::Error { code, .. } if code == "not_found" => {
                        // The ordinary server error covers both missing files and
                        // unmapped lines. Revalidate the pair even if WatchFile
                        // has seen identical PDF bytes throughout the operation.
                        let current = pdf
                            .current_pdf_build(address)
                            .await
                            .map_err(|_| Notice::Unavailable)?;
                        match current {
                            None => Err(Notice::Missing),
                            Some(build) if build != revision => Err(Notice::Stale),
                            Some(_) => Err(Notice::Unmapped),
                        }
                    }
                    Response::Error { .. } => Err(Notice::Unavailable),
                    _ => Err(Notice::Unmapped),
                }
            }
            .await;
            let _ = view.update_in(cx, |this, window, cx| {
                if let Some(remote) = &mut this.remote {
                    remote.navigation.pending = None;
                }
                if !this
                    .remote
                    .as_ref()
                    .is_some_and(|r| r.displaying(&pdf, &revision))
                {
                    return;
                }
                if let Some((owner, source)) = origin {
                    let pane = cx.entity();
                    let Ok(true) = owner.update(cx, |v, cx| {
                        v.source_caret(cx).as_ref() == Some(&source)
                            && v.workspace.as_ref().and_then(|w| w.reference.as_ref())
                                == Some(&pane)
                    }) else {
                        return;
                    };
                }
                match result {
                    Err(reason) => {
                        this.navigation_notice(reason, cx);
                        if matches!(reason, Notice::Stale | Notice::Missing) {
                            this.watch(window, cx);
                        }
                    }
                    Ok(Target::Pdf(hit)) => this.highlight(hit, cx),
                    Ok(Target::Source(file, text, hit)) => {
                        this.go_to_source(file, text, hit, window, cx)
                    }
                }
            });
        }));
        cx.notify();
    }

    fn highlight(&self, hit: SourcePdfLocation, cx: &mut Context<Self>) {
        let Some(pdf) = self.remote.as_ref().and_then(|r| r.pdf.as_ref()) else {
            return;
        };
        let (x, y) = (f32::from(hit.x), f32::from(hit.y));
        let w = hit.width.map(f32::from).unwrap_or(0.06).clamp(0.012, 1.);
        let h = hit.height.map(f32::from).unwrap_or(0.016).clamp(0.009, 1.);
        let x = if hit.width.is_some() { x } else { x - w * 0.5 };
        let y = if hit.height.is_some() { y } else { y - h * 0.5 };
        let rect = NormRect {
            x: x.clamp(0., 1. - w),
            y: y.clamp(0., 1. - h),
            w,
            h,
        };
        pdf.update(cx, |pdf, cx| {
            pdf.center_on_position(hit.page, rect.y + rect.h / 2., cx);
            pdf.set_highlights(
                vec![Highlight {
                    id: 0,
                    page: hit.page,
                    quote: String::new(),
                    occurrence: 0,
                    color: rgb(0xffb300).into(),
                    region: Some(rect),
                }],
                cx,
            );
        });
        cx.notify();
    }

    fn go_to_source(
        &mut self,
        file: DocumentFile,
        text: String,
        hit: PdfSourceLocation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(range) = line_range(&text, hit.line) else {
            return self.navigation_notice(Notice::Unmapped, cx);
        };
        let mut label = format!("{} · L{}", hit.file, hit.line);
        if let Some(card) = hit.card {
            label = format!("{} / {} · {label}", card.id, card.part)
        }
        self.open_source_range(file, text, range, label, window, cx);
    }

    /// Reuse an exact matching editor, otherwise show a read-only snapshot.
    /// A lookup must never replace the manuscript's working draft.
    pub(super) fn open_source_range(
        &mut self,
        file: DocumentFile,
        text: String,
        range: Range<usize>,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remote.as_mut().unwrap().navigation.review_target = None;
        let owner = self.remote.as_ref().unwrap().navigation.owner.borrow().clone();
        let owner = owner.and_then(|w| w.upgrade());
        let composing = window.has_marked_text(cx);
        let viewer = owner.as_ref().map_or(&*self, |view| view.read(cx));
        if !composing && viewer.remote.as_ref().is_some_and(|r| r.file == file) {
            if let Some(input) = viewer
                .workspace.as_ref()
                .and_then(Workspace::source_input)
                .cloned()
                .filter(|i| i.read(cx).text() == text.as_str())
            {
                input.update(cx, |input, cx| {
                    input.set_selected_range_with_direction(range, true, cx);
                    input.focus(window, cx);
                });
                return;
            }
        }
        let language = fuzukue_view::source_language_with_text(&file.locator.relative_path, &text);
        let input = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .line_number(true)
                .soft_wrap(true)
                .default_value(text)
        });
        input.update(cx, |input, cx| {
            input.set_readonly(true, cx);
            input.set_selected_range_with_direction(range, true, cx);
            input.focus(window, cx);
        });
        self.remote.as_mut().unwrap().navigation.source = Some((label, input));
        cx.notify();
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_synctex_caret(&self, cx: &App) -> Option<(u64, u64)> {
        // The file fixture has no PDF build. Check the position that would
        // be sent on a connection with SyncTeX navigation enabled.
        let position = self.manuscript_location(cx)?;
        (position.file == self.remote.as_ref()?.file.locator).then_some((position.line, position.column))
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_location_matches(&self, file: &str, key: &str, cx: &App) -> bool {
        self.remote.as_ref().and_then(|r| r.navigation.source.as_ref()).is_some_and(|(label, input)| {
            let input = input.read(cx);
            label.starts_with(file) && input.value().get(input.selected_range()) == Some(key)
        })
    }

    pub(super) fn located_source_focus(&self, cx: &App) -> Option<gpui_kit::FocusHandle> {
        let (_, input) = self.remote.as_ref()?.navigation.source.as_ref()?;
        Some(input.read(cx).focus_handle(cx))
    }

    pub(super) fn located_source(&self, cx: &Context<Self>) -> Option<gpui_kit::AnyElement> {
        let (label, input) = self.remote.as_ref()?.navigation.source.as_ref()?;
        Some(
            column()
                .size_full()
                .child(
                    h_flex()
                        .gap_2()
                        .p_2()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(
                            touch_button("synctex-back")
                                .ghost()
                                .label(if self.remote.as_ref()?.pdf.is_some() {
                                    navigation_text(self.locale(), Notice::Back)
                                } else {
                                    self.locale().text("citations-back")
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let nav = &mut this.remote.as_mut().unwrap().navigation;
                                    nav.source = None;
                                    nav.review_target = None;
                                    if let Some(focus) = this.edit_focus(cx) {
                                        focus.focus(window, cx);
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(div().flex_1().min_w_0().text_sm().child(label.clone())),
                )
                .child(
                    div().flex_1().min_h_0().p_2().child(
                        Editor::new(input)
                            .readonly(true)
                            .bordered(false)
                            .h(gpui_kit::relative(1.))
                            .font(gpui_kit::font("monospace"))
                            .text_size(px(14.))
                            .line_height(px(22.)),
                    ),
                )
                .into_any_element(),
        )
    }
}

enum Target {
    Pdf(SourcePdfLocation),
    Source(DocumentFile, String, PdfSourceLocation),
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::document_content::DocumentFile;
    use fuzukue_i18n::Locale;
    use fuzukue_server_protocol::{DocumentLocator, PdfRevision};

    #[test]
    fn only_a_modified_click_on_a_negotiated_build_prepares_a_lookup() {
        let file = DocumentFile {
            id: "pdf".into(),
            locator: DocumentLocator {
                toryo_id: "host".into(),
                root_id: "root".into(),
                relative_path: "paper.pdf".into(),
            },
        };
        let viewer = Viewer::remote(
            "127.0.0.1:1".parse().unwrap(),
            file,
            Locale::JAPANESE,
            px(0.),
        );
        let mut remote = viewer.remote.unwrap();
        let click = |secondary, click_count| PdfEvent::PageClicked {
            page: 2,
            x: 0.25,
            y: 0.75,
            position: Point::default(),
            secondary,
            click_count,
        };
        let modified = click(true, 1);
        remote.writing.synctex_navigation = true;
        assert!(remote.locate_request(&modified).is_none());
        let build = PdfRevision::from_build(b"pdf", b"sync");
        remote.pdf_revision = Some(build.clone());
        remote.writing.synctex_navigation = false;
        remote.writing.citations = true;
        assert!(remote.locate_request(&modified).is_none());
        remote.writing.synctex_navigation = true;
        assert!(remote.displaying(&remote.file, &build));
        assert!(!remote.displaying(&remote.file, &PdfRevision::from_build(b"pdf", b"other")));
        let mut replaced = remote.file.clone();
        replaced.id = "other".into();
        assert!(!remote.displaying(&replaced, &build));
        assert!(remote.locate_request(&click(false, 1)).is_none());
        assert!(remote.locate_request(&click(true, 2)).is_none());
        assert!(matches!(
            remote.locate_request(&modified),
            Some(Request::LocatePdf { document, manuscript: None, pdf_revision, page: 2, x, y })
                if document == "pdf" && pdf_revision == build
                    && f32::from(x) == 0.25 && f32::from(y) == 0.75
        ));
    }

    fn locator(path: &str) -> DocumentLocator {
        DocumentLocator {
            toryo_id: "host".into(),
            root_id: "project".into(),
            relative_path: path.into(),
        }
    }

    #[test]
    fn utf8_byte_columns_and_exact_line_selections() {
        let text = "first\r\n章の名前\r\nlast";
        assert_eq!(caret(text, 10), Some((2, 4)));
        assert_eq!(caret(text, 9), None);
        assert_eq!(&text[line_range(text, 2).unwrap()], "章の名前");
        assert!(line_range(text, 0).is_none());
        assert!(line_range(text, 4).is_none());
    }

    #[test]
    fn manuscript_maps_duplicate_lines_in_an_included_file() {
        let root = locator("manuscript/main.tex");
        let sub = locator("manuscript/part.tex");
        let files = [(&root, "same\n\\input{part}\nsame\n"), (&sub, "same\n章末")];
        let display = "same\nsame\n章末\n\nsame\n";
        let hit = manuscript_caret(display, 7, &files).unwrap();
        assert_eq!((hit.file, hit.line, hit.column), (sub.clone(), 1, 3));
        let hit = manuscript_caret(display, 13, &files).unwrap();
        assert_eq!((hit.file, hit.line, hit.column), (sub.clone(), 2, 4));
        assert!(manuscript_caret("different", 7, &files).is_none());
    }

    #[test]
    fn missing_inline_input_does_not_shift_the_next_child_caret() {
        let root = locator("manuscript/main.tex");
        let sub = locator("manuscript/章.tex");
        let files = [
            (&root, "前\\input{不在}後\n\\input{章}"),
            (&sub, "測定値 $x$"),
        ];
        let display = "前\n% (!) \\input{不在}\n後\n測定値 $x$\n";
        let hit = manuscript_caret(display, display.find('値').unwrap(), &files).unwrap();
        assert_eq!((hit.file, hit.line, hit.column), (sub.clone(), 1, 7));
        assert!(manuscript_caret(display, display.find("不在").unwrap(), &files).is_none());
    }

    #[test]
    fn manuscript_maps_title_and_body_but_not_synthetic_tex() {
        let root = locator("main.tex");
        let source = "\\title{Sample}\n\\begin{document}\n\\maketitle\nBody\n\\end{document}";
        let files = [(&root, source)];
        let start = source.find("\\maketitle").unwrap();
        let display = format!("{}\\section*{{Sample}}\nBody\n", " ".repeat(start));
        assert_eq!(
            manuscript_caret(&display, display.find("Sample").unwrap(), &files)
                .unwrap()
                .line,
            1
        );
        assert_eq!(
            manuscript_caret(&display, display.find("Body").unwrap(), &files)
                .unwrap()
                .line,
            4
        );
        assert!(manuscript_caret(&display, start + 2, &files).is_none());
    }

    #[test]
    fn abstract_before_title_maps_edits_and_included_prose_to_original_lines() {
        let root = locator("manuscript/main.tex");
        let sub = locator("manuscript/part.tex");
        let source = concat!(
            "\\title{改訂版}\n\\author{Writer}\n\\begin{document}\n",
            "\\begin{abstract}\nSummary \\input{part}\n\\end{abstract}\n",
            "\\maketitle\n\\section{Introduction}\n\\end{document}"
        );
        let files = [(&root, source), (&sub, "子資料")];
        // The live projection still has the shorter preamble from before
        // the title edit. All following file offsets must use the new text.
        let start = source.find(r"\begin{abstract}").unwrap() - "改訂".len();
        let display = format!(
            "{}\\section*{{改訂版}}\nWriter\n\\begin{{abstract}}\nSummary 子資料\n\n\
             \\end{{abstract}}\n\\section{{Introduction}}\n",
            " ".repeat(start)
        );
        for (word, file, line, column) in [
            ("版", &root, 1, 14),
            ("Writer", &root, 2, 9),
            ("Summary", &root, 5, 1),
            ("資料", &sub, 1, 4),
            ("Introduction", &root, 8, 10),
        ] {
            let hit = manuscript_caret(&display, display.find(word).unwrap(), &files).unwrap();
            assert_eq!((&hit.file, hit.line, hit.column), (file, line, column));
        }
        assert!(manuscript_caret(&display, start + 1, &files).is_none());
        assert!(manuscript_caret(&display.replace("Summary", "Changed"), start + 10, &files).is_none());
    }

    #[test]
    fn output_paths_round_trip_split_inputs_within_the_same_root() {
        for (root, prefix, input) in [
            ("project", "papers/a/", "papers/a/chapters/body.tex"),
            (ENVIRONMENT_DOCUMENT_ROOT, "/papers/a/", "chapters/body.tex"),
            (
                ENVIRONMENT_DOCUMENT_ROOT,
                "D:/papers/a/",
                "chapters/body.tex",
            ),
            (
                ENVIRONMENT_DOCUMENT_ROOT,
                "//server/share/papers/a/",
                "chapters/body.tex",
            ),
        ] {
            for output in ["", "output/", "out/", "build/", "build/entries/chapters/"] {
                let mut pdf = locator(&format!("{prefix}{output}main.pdf"));
                pdf.root_id = root.into();
                let mut source = DocumentLocator {
                    relative_path: format!("{prefix}chapters/body.tex"),
                    ..pdf.clone()
                };
                assert_eq!(source_path(&pdf, None, &source).as_deref(), Some(input));
                assert_eq!(
                    format!("{}{input}", source_prefix(&pdf, None).unwrap()),
                    source.relative_path
                );
                source.root_id = "another".into();
                assert!(source_path(&pdf, None, &source).is_none());
            }
        }
    }

    #[test]
    fn environment_paths_stay_under_the_pdf_project_on_the_same_host() {
        let mut pdf = locator("/papers/a/build/main.pdf");
        pdf.root_id = ENVIRONMENT_DOCUMENT_ROOT.into();
        let mut input = DocumentLocator {
            relative_path: "/papers/a/notes.md".into(),
            ..pdf.clone()
        };
        assert_eq!(source_path(&pdf, None, &input).as_deref(), Some("notes.md"));
        pdf.relative_path = "/papers/a/build/entries/chapters/main.pdf".into();
        assert_eq!(source_path(&pdf, None, &input).as_deref(), Some("notes.md"));
        input.relative_path = "/papers/a/../b/notes.md".into();
        assert_eq!(source_path(&pdf, None, &input), None);
        input.toryo_id = "elsewhere".into();
        input.relative_path = "/papers/a/notes.md".into();
        assert_eq!(source_path(&pdf, None, &input), None);
        for path in ["/output/main.pdf", "C:/out/main.pdf"] {
            pdf.relative_path = path.into();
            assert_eq!(source_prefix(&pdf, None), path.strip_suffix("main.pdf"));
        }
    }

    #[test]
    fn custom_folder_uses_the_registered_manuscript_in_both_directions() {
        let mut pdf = locator("/papers/a/release/print/final.pdf");
        pdf.root_id = ENVIRONMENT_DOCUMENT_ROOT.into();
        let file = |id: &str, path: &str| DocumentFile {
            id: id.into(),
            locator: DocumentLocator {
                relative_path: path.into(),
                ..pdf.clone()
            },
        };
        let main = file("main", "/papers/a/main.tex");
        let chapter = file("chapter", "/papers/a/sections/part.tex");
        let mut view = Viewer::remote(
            "127.0.0.1:1".parse().unwrap(),
            file("pdf", &pdf.relative_path),
            Locale::JAPANESE,
            px(0.),
        );
        view.associate_manuscript(&main);
        let paired = view.remote.as_ref().unwrap().navigation.manuscript.as_ref();
        assert_eq!(paired.unwrap().id, "main");
        let source = source_path(&pdf, paired, &chapter.locator).unwrap();
        assert_eq!(source, "sections/part.tex");
        assert_eq!(
            format!("{}{source}", source_prefix(&pdf, paired).unwrap()),
            chapter.locator.relative_path
        );
        let mut unrelated = main.clone();
        unrelated.locator.toryo_id = "other".into();
        assert!(source_prefix(&pdf, Some(&unrelated)).is_none());
        assert!(!pdf.is_manuscript_output(&file("other", "/papers/ab/main.tex").locator));
        assert!(!pdf.is_manuscript_output(&file("other", "/main.tex").locator));
        assert!(!pdf.is_manuscript_output(&file("other", "/papers/a/../main.tex").locator));

        let local = file("local", "/papers/a/out/main.tex");
        let output = file("output", "/papers/a/out/main.pdf");
        let mut view = Viewer::remote(
            "127.0.0.1:1".parse().unwrap(),
            output,
            Locale::JAPANESE,
            px(0.),
        );
        view.associate_manuscript(&local);
        let remote = view.remote.as_ref().unwrap();
        assert_eq!(
            source_prefix(&remote.file.locator, remote.navigation.manuscript.as_ref()),
            Some("/papers/a/out/")
        );
    }
}

impl Viewer {
    pub(super) fn desk_inverse(
        &mut self,
        page: usize,
        x: f32,
        y: f32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(remote) = &self.remote else {
            return false;
        };
        if remote.navigation.pending.is_some()
            || remote
                .pdf
                .as_ref()
                .is_none_or(|p| page >= p.read(cx).page_count())
        {
            return false;
        }
        let event = PdfEvent::PageClicked {
            page,
            x,
            y,
            position: Default::default(),
            secondary: true,
            click_count: 1,
        };
        let Some(request) = remote.locate_request(&event) else {
            return false;
        };
        self.navigate(request, None, w, cx);
        true
    }
}
