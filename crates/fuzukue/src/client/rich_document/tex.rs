use std::{net::SocketAddr, sync::Arc, time::Duration};

use fuzukue_cards::latex_book::scan;
use fuzukue_server_protocol::DocumentLocator;
use gpui_kit::{ClickEvent, EventEmitter};
use sudare_gpui::{Affinity, SourcePoint, SourceRange, SudaRe, SudaReOptions, Theme};

use super::*;
use crate::document_content::DocumentFile;

const MANUSCRIPT_WIDTH: Pixels = px(740.);
const MAX_INCLUDE_DEPTH: usize = 64;
const MAX_INCLUDE_VISITS: usize = 512;
const MAX_EXPANDED_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct SourceLocation {
    pub(crate) document_id: String,
    pub(super) revision: String,
    pub(super) range: Range<usize>,
}

impl EventEmitter<SourceLocation> for Viewer {}

#[derive(PartialEq, Eq)]
struct Origin {
    file: DocumentFile,
    revision: String,
}

#[derive(PartialEq, Eq)]
struct Segment {
    expanded: Range<usize>,
    source_start: usize,
    // The root uses the editor's current draft, including unsaved changes.
    origin: Option<Arc<Origin>>,
}

#[derive(Default)]
struct Manuscript {
    text: String,
    segments: Vec<Segment>,
}

impl Manuscript {
    // SudaRe treats a document class or package as an opaque tail, and a
    // document environment as a single node. Mask just the wrappers in the
    // preview, keeping macro definitions and every UTF-8 byte offset intact.
    fn prepare_preview(&mut self) -> SourceRange {
        let Some((begin, end)) = scan::document(&self.text) else {
            return SourceRange::new(0, self.text.len());
        };
        let start = scan::whitespace(&self.text, begin.end).min(end.start);
        let directives = sudare_math::core::preamble_directives(&self.text[..begin.start]);
        let mut bytes = std::mem::take(&mut self.text).into_bytes();
        let finish = end.start;
        for span in directives
            .into_iter()
            .map(|d| d.start..d.end)
            .chain([begin, end])
        {
            for byte in &mut bytes[span] {
                if !matches!(*byte, b'\n' | b'\r') {
                    *byte = b' ';
                }
            }
        }
        self.text = String::from_utf8(bytes).expect("complete TeX command ranges");
        if let Some(display) = self.with_title(start..finish) {
            *self = display;
            return SourceRange::new(start, self.text.len());
        }
        SourceRange::new(start, finish)
    }

    // Expand a literal opening \maketitle, with hits going to the
    // corresponding arguments in the preamble, never to synthetic TeX.
    fn with_title(&self, visible: Range<usize>) -> Option<Self> {
        let body = &self.text[visible.clone()];
        let command = scan::tokens(body).next()?;
        if command.start != 0 || &body[command.clone()] != r"\maketitle" {
            return None;
        }
        let mut title = None;
        let mut author = None;
        let mut depth = 0usize;
        let preamble = &self.text[..visible.start];
        for token in scan::tokens(preamble) {
            let field = match &preamble[token.clone()] {
                "{" => {
                    depth += 1;
                    continue;
                }
                "}" => {
                    depth = depth.saturating_sub(1);
                    continue;
                }
                r"\title" if depth == 0 => &mut title,
                r"\author" if depth == 0 => &mut author,
                _ => continue,
            };
            if let Some((text, end)) = scan::argument(preamble, token.end, '{', '}') {
                *field = Some(end - 1 - text.len()..end - 1);
            }
        }
        let mut display = Self::default();
        display.text.push_str(preamble);
        display.text.push_str(r"\section*{");
        display.append_mapped(self, title?);
        display.text.push('}');
        if let Some(author) = author {
            display.text.push('\n');
            display.append_mapped(self, author);
        }
        display.append_mapped(self, visible.start + command.end..visible.end);
        Some(display)
    }

    fn append_mapped(&mut self, source: &Self, range: Range<usize>) {
        let base = self.text.len();
        self.text.push_str(&source.text[range.clone()]);
        for segment in &source.segments {
            let start = range.start.max(segment.expanded.start);
            let end = range.end.min(segment.expanded.end);
            if start < end {
                self.segments.push(Segment {
                    expanded: base + (start - range.start)..base + (end - range.start),
                    source_start: segment.source_start + (start - segment.expanded.start),
                    origin: segment.origin.clone(),
                });
            }
        }
    }

    fn append(&mut self, source: &str, range: Range<usize>, origin: Option<&Arc<Origin>>) {
        if range.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(&source[range.clone()]);
        self.segments.push(Segment {
            expanded: start..self.text.len(),
            source_start: range.start,
            origin: origin.cloned(),
        });
    }
}

struct Input {
    origin: Arc<Origin>,
    text: String,
}

struct Assembly {
    address: SocketAddr,
    root: DocumentLocator,
    lookups: HashMap<String, Option<Arc<Input>>>,
    visits: usize,
    unresolved: bool,
    bytes_left: usize,
    manuscript: Manuscript,
}

impl Assembly {
    fn new(address: SocketAddr, root: DocumentLocator) -> Self {
        Self {
            address,
            root,
            lookups: HashMap::new(),
            visits: 0,
            unresolved: false,
            bytes_left: MAX_EXPANDED_BYTES,
            manuscript: Manuscript::default(),
        }
    }

    async fn expand(
        &mut self,
        file: &DocumentFile,
        source: &str,
        origin: Option<&Arc<Origin>>,
        stack: &mut Vec<String>,
    ) {
        stack.push(file.id.clone());
        let mut cursor = 0;
        for (range, name) in scan::literal_inputs(source) {
            if stack.len() >= MAX_INCLUDE_DEPTH || self.visits >= MAX_INCLUDE_VISITS {
                break;
            }
            self.visits += 1;
            let Some(input) = self.input(&file.locator, name).await else {
                self.unresolved = true;
                continue;
            };
            if stack.contains(&input.origin.file.id) || input.text.len() + 4 > self.bytes_left {
                continue;
            }
            self.bytes_left -= input.text.len() + 4;
            self.manuscript.append(source, cursor..range.start, origin);
            let include = source[range.clone()].starts_with(r"\include");
            if include {
                self.manuscript.text.push_str("\n\n");
            }
            let start = self.manuscript.text.len();
            Box::pin(self.expand(&input.origin.file, &input.text, Some(&input.origin), stack))
                .await;
            if include {
                self.manuscript.text.push_str("\n\n");
            } else if self.manuscript.text.len() > start && !self.manuscript.text.ends_with('\n') {
                self.manuscript.text.push('\n');
            }
            cursor = range.end;
        }
        self.manuscript.append(source, cursor..source.len(), origin);
        stack.pop();
    }

    async fn input(&mut self, local: &DocumentLocator, name: &str) -> Option<Arc<Input>> {
        // Follow v1's lookup order: the manuscript directory, then the including file's directory.
        for base in [&self.root.relative_path, &local.relative_path] {
            let Some(mut path) = sibling_path(base, name) else {
                continue;
            };
            if !path
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("tex"))
            {
                path.push_str(".tex");
            }
            if let Some(cached) = self.lookups.get(&path) {
                if cached.is_some() {
                    return cached.clone();
                }
                continue;
            }
            let locator = DocumentLocator {
                relative_path: path.clone(),
                ..self.root.clone()
            };
            let input = async {
                let file = DocumentFile::resolve(self.address, locator).await.ok()?;
                let snapshot = file.read_text(self.address).await.ok()?;
                Some(Arc::new(Input {
                    origin: Arc::new(Origin {
                        file,
                        revision: snapshot.revision,
                    }),
                    text: snapshot.text,
                }))
            }
            .await;
            self.lookups.insert(path, input.clone());
            if input.is_some() {
                return input;
            }
        }
        None
    }
}

pub(super) struct Preview {
    view: Entity<SudaRe>,
    segments: Vec<Segment>,
}

impl Preview {
    fn new(manuscript: Manuscript, range: SourceRange, cx: &mut App) -> Self {
        let Manuscript { text, segments } = manuscript;
        let theme = if cx.theme().mode.is_dark() {
            Theme::dark()
        } else {
            Theme::light()
        };
        let view = cx.new(|cx| {
            let mut view = SudaRe::preview(text, range, SudaReOptions::default(), cx);
            view.set_theme(theme, cx);
            view
        });
        Self { view, segments }
    }
}

impl Viewer {
    fn load_tex_includes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote) = &self.remote else {
            return;
        };
        let source = self.document.source.clone();
        let address = remote.address;
        let file = remote.file.clone();
        self.tex_task = Some(cx.spawn_in(window, async move |viewer, cx| loop {
            let mut assembly = Assembly::new(address, file.locator.clone());
            assembly.expand(&file, &source, None, &mut Vec::new()).await;
            let Assembly {
                mut manuscript,
                lookups,
                unresolved,
                ..
            } = assembly;
            if viewer
                .update_in(cx, |this, _, cx| {
                    let range = manuscript.prepare_preview();
                    let unchanged = this.tex_preview.as_ref().is_some_and(|preview| {
                        preview.view.read(cx).source() == manuscript.text
                            && preview.segments == manuscript.segments
                    });
                    if !unchanged {
                        this.tex_preview = Some(Preview::new(manuscript, range, cx));
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }

            let mut ids = HashSet::new();
            let watches = lookups
                .into_values()
                .flatten()
                .filter(|input| {
                    input.origin.file.id != file.id && ids.insert(input.origin.file.id.clone())
                })
                .map(|input| {
                    Box::pin(async move {
                        input
                            .origin
                            .file
                            .wait_for_change(address, input.origin.revision.clone())
                            .await
                    })
                })
                .collect::<Vec<_>>();
            if watches.is_empty() && !unresolved {
                break;
            }
            let wait = async {
                if watches.is_empty() || futures::future::select_all(watches).await.0.is_err() {
                    smol::Timer::after(Duration::from_secs(2)).await;
                }
            };
            if unresolved {
                smol::future::race(wait, async {
                    smol::Timer::after(Duration::from_secs(5)).await;
                })
                .await;
            } else {
                wait.await;
            }
        }));
    }

    pub(super) fn tex_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.tex_preview.is_none() {
            let mut manuscript = Manuscript::default();
            manuscript.append(&self.document.source, 0..self.document.source.len(), None);
            let range = manuscript.prepare_preview();
            self.tex_preview = Some(Preview::new(manuscript, range, cx));
            if scan::literal_inputs(&self.document.source).next().is_some() {
                self.load_tex_includes(window, cx);
            }
        }
        let view = self.tex_preview.as_ref().unwrap().view.clone();
        let theme = if cx.theme().mode.is_dark() {
            Theme::dark()
        } else {
            Theme::light()
        };
        if *view.read(cx).theme() != theme {
            view.update(cx, |view, cx| view.set_theme(theme, cx));
        }
        let editable = self.is_editable_text() && !self.saving() && !self.rename_pending;
        div().flex_1().min_h_0().min_w_0().child(
            div()
                .id("document-tex-preview")
                .size_full()
                .flex()
                .justify_center()
                .when(editable, |preview| {
                    let view = view.clone();
                    preview.on_click(cx.listener(move |_, event: &ClickEvent, window, cx| {
                        if is_source_click(event) {
                            let view = view.clone();
                            let position = event.position();
                            cx.defer_in(window, move |this, window, cx| {
                                this.edit_tex_at(&view, position, window, cx);
                            });
                        }
                    }))
                })
                .child(
                    div()
                        .id("document-tex-manuscript")
                        .w_full()
                        .h_full()
                        .max_w(MANUSCRIPT_WIDTH)
                        .min_h(crate::sizes::TOUCH_TARGET)
                        .child(view),
                ),
        )
    }

    fn edit_tex_at(
        &mut self,
        view: &Entity<SudaRe>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_editable_text() || self.saving() || self.rename_pending {
            return;
        }
        let Some(preview) = self
            .tex_preview
            .as_ref()
            .filter(|preview| &preview.view == view)
        else {
            return;
        };
        let Some((point, fragment)) = view.read(cx).source_at(position) else {
            return;
        };
        let Some((origin, range)) = resolve_segment(&preview.segments, point, fragment) else {
            return;
        };
        if let Some(origin) = origin {
            cx.emit(SourceLocation {
                document_id: origin.file.id.clone(),
                revision: origin.revision.clone(),
                range,
            });
        } else {
            self.edit_tex_range(range, window, cx);
        }
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_tex_bounds(&self, source: &str, cx: &App) -> Option<Bounds<Pixels>> {
        let view = self.tex_preview.as_ref()?.view.read(cx);
        let start = view.source().find(source)?;
        let range = SourceRange::new(start, start + source.len());
        let bounds = view.source_bounds(range)?;
        let (_, fragment) = view.source_at(bounds.center())?;
        (fragment == range).then_some(bounds)
    }
}

fn is_source_click(event: &ClickEvent) -> bool {
    match event {
        ClickEvent::Mouse(event) => {
            let delta = event.up.position - event.down.position;
            event.down.click_count == 1 && delta.x.abs() <= px(3.) && delta.y.abs() <= px(3.)
        }
        ClickEvent::Touch(event) => event.tap_count == 1 && !event.long_press,
        ClickEvent::Keyboard(_) => false,
    }
}

fn resolve_segment(
    segments: &[Segment],
    point: SourcePoint,
    fragment: SourceRange,
) -> Option<(Option<&Origin>, Range<usize>)> {
    let index = segments.partition_point(|segment| {
        segment.expanded.end < point.byte
            || (segment.expanded.end == point.byte && point.affinity == Affinity::After)
    });
    let segment = segments.get(index)?;
    if point.byte < segment.expanded.start {
        return None;
    }
    let start = fragment.start.max(segment.expanded.start);
    let end = fragment.end.min(segment.expanded.end);
    (start < end).then(|| {
        let offset = |byte| segment.source_start + byte - segment.expanded.start;
        (segment.origin.as_deref(), offset(start)..offset(end))
    })
}
