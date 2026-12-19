//! A single, cancellable worker owns the renderer for this source editor.
mod assets;
mod canvas;
mod draft;
mod engine;
mod export;
mod ink;
mod inputs;
mod mapping;
mod paper;
mod picture;
mod placement;
mod raster;
mod reflow;
mod slides;
use inputs::Tracking;
pub(crate) use inputs::YumarkDrafts;

use std::time::Duration;

use fuzukue_i18n::Locale;
use fuzukue_server_protocol::ui::Status;
use gpui_kit::{base::Scrollbar, component::h_flex, img, relative, ObjectFit};
use smol::channel;

use super::*;
use engine::{Engine, Page};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Request {
    revision: u64,
    page: usize,
}

// Entering paper editing is a view change, independent of the build revision.
struct SplitLayout {
    page: usize,
    offset: Point<Pixels>,
    actual_size: bool,
    show_slides: bool,
}

pub(super) struct Preview {
    saved_split: Option<SplitLayout>,
    requested: Request,
    pending: bool,
    page: Option<Page>,
    page_revision: Option<u64>,
    recent: Vec<Page>,
    error: Option<String>,
    actual_size: bool,
    show_slides: bool,
    slide_scroll: ScrollHandle,
    scroll: ScrollHandle,
    wake: channel::Sender<()>,
    _worker: Task<()>,
    tracking: Tracking,
    selected: Option<paper::Selection>,
    reveal: Option<paper::Reveal>,
    local: Option<reflow::Projection>,
    holding: bool,
    draft: draft::State,
    drag: Option<placement::Motion>,
    _cursor: Option<gpui_kit::Subscription>,
    export: Option<export::State>,
    message: Option<String>,
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    shot_destination: Option<PathBuf>,
}

impl Preview {
    fn new(wake: channel::Sender<()>, worker: Task<()>, tracking: Tracking) -> Self {
        let mut preview = Self {
            saved_split: None,
            requested: Request::default(),
            pending: true,
            page: None,
            page_revision: None,
            recent: Vec::new(),
            error: None,
            actual_size: false,
            show_slides: false,
            slide_scroll: ScrollHandle::new(),
            scroll: ScrollHandle::new(),
            wake,
            _worker: worker,
            tracking,
            selected: None,
            reveal: None,
            local: None,
            holding: false,
            draft: draft::State::default(),
            drag: None,
            _cursor: None,
            export: None,
            message: None,
            #[cfg(all(target_os = "linux", feature = "headless-shot"))]
            shot_destination: None,
        };
        preview.schedule();
        preview
    }

    fn edited(&mut self) {
        // Keep all changes (including companion files) in the editor until
        // the caret leaves an open command. No partially typed calls go out.
        if self.holding && self.reveal.is_some() {
            return;
        }
        self.holding = false;
        self.requested.revision += 1;
        self.schedule();
    }

    fn schedule(&mut self) {
        self.drag = None;
        self.draft.clear();
        self.pending = true;
        self.export = None;
        self.message = None;
        self.error = None;
        // One outstanding wakeup is enough. Read the latest rope only when
        // ready to build, without copying or queuing every keystroke.
        let _ = self.wake.try_send(());
    }

    // Return only images that are no longer needed in the window's atlas.
    fn finish(&mut self, request: Request, result: Result<Page, String>) -> Vec<Page> {
        if request != self.requested || self.holding {
            return Vec::new();
        }
        self.pending = false;
        let same_book = self.page_revision == Some(request.revision);
        let mut retired = if same_book && result.is_ok() {
            Vec::new()
        } else {
            std::mem::take(&mut self.recent)
        };
        match result {
            Err(message) => {
                self.error = Some(message);
                self.page_revision = None;
            }
            Ok(page) => {
                self.page_revision = Some(request.revision);
                let changed = self
                    .page
                    .as_ref()
                    .is_some_and(|old| old.index != page.index);
                if let Some(old) = self.present(page) {
                    if same_book && changed {
                        self.recent.push(old);
                        // Keep the displayed page and its two most recent neighbours.
                        // A 16:9 slide takes about 3.1 MiB at the preview scale.
                        if self.recent.len() > 2 {
                            retired.push(self.recent.remove(0));
                        }
                    } else {
                        retired.push(old);
                    }
                }
            }
        }
        retired
    }

    fn present(&mut self, page: Page) -> Option<Page> {
        self.local = None;
        self.requested.page = page.index;
        if self.paper_only() && self.page.as_ref().is_some_and(|p| p.slides.is_empty()) {
            self.show_slides = !page.slides.is_empty();
        }
        if page.slides.is_empty() {
            self.show_slides = false;
        } else if self.show_slides {
            self.slide_scroll
                .scroll_to_item(page.slides.index(page.index));
        }
        if !page.sites.iter().any(|s| s.kind == mapping::Kind::Spelling) {
            self.reveal = None;
        }
        if self
            .page
            .as_ref()
            .is_some_and(|old| old.index != page.index)
        {
            self.scroll.set_offset(Default::default());
        }
        self.page.replace(page)
    }

    // Toolbar and desk actions must leave an in-progress paper edit, drag or export intact.
    fn turn_page(&mut self, frame: Request, index: usize) -> Status {
        if !self.ready() || self.requested != frame {
            return Status::Busy;
        }
        let current = self.page.as_ref().unwrap();
        if index >= current.count {
            return Status::OutOfRange;
        }
        if current.index == index {
            return Status::Applied;
        }
        self.requested.page = index;
        self.selected = None;
        if self.reveal.take().is_some() {
            self.edited();
            return Status::Queued;
        }
        // A cache hit leaves the worker's patch base on the last page it fetched.
        if self.page_revision == Some(frame.revision) {
            if let Some(i) = self.recent.iter().position(|p| p.index == index) {
                self.message = None;
                self.draft.clear();
                let page = self.recent.remove(i);
                if let Some(old) = self.present(page) {
                    self.recent.push(old);
                }
                return Status::Applied;
            }
        }
        self.schedule();
        Status::Queued
    }

    fn toggle_zoom(&mut self) -> Status {
        if !self.ready() {
            return Status::Busy;
        }
        self.actual_size = !self.actual_size;
        self.scroll.set_offset(Default::default());
        Status::Applied
    }

    pub(super) fn paper_only(&self) -> bool {
        self.saved_split.is_some()
    }

    fn toggle_paper(&mut self) {
        let Some(page) = &self.page else { return };
        let slides = !page.slides.is_empty();
        let mut offset = Point::default();
        if let Some(split) = self.saved_split.take() {
            self.actual_size = split.actual_size;
            self.show_slides = slides && split.show_slides;
            if page.index == split.page {
                offset = split.offset;
            }
        } else {
            self.saved_split = Some(SplitLayout {
                page: page.index,
                offset: self.scroll.offset(),
                actual_size: self.actual_size,
                show_slides: self.show_slides,
            });
            self.actual_size = false;
            self.show_slides = slides;
        }
        self.scroll.set_offset(offset);
        if self.show_slides {
            self.slide_scroll
                .scroll_to_item(page.slides.index(page.index));
        }
    }

    pub fn pane(&self, locale: Locale, cx: &Context<Viewer>) -> impl IntoElement {
        let theme = cx.theme();
        let mut header = h_flex()
            .w_full()
            .flex_wrap()
            .min_h(crate::sizes::CONTROL_HEIGHT)
            .flex_none()
            .px_2()
            .gap_1()
            .bg(theme.background)
            .border_b_1()
            .border_color(theme.border)
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(div().flex_1().min_w_0().truncate().map(|label| {
                if let Some(point) = self.drag.as_ref().and_then(placement::Motion::coordinates) {
                    return label.text_color(theme.foreground).child(point);
                }
                label.child(if self.holding {
                    locale.text("editor-yumark-local")
                } else if self.pending {
                    locale.text("editor-yumark-building")
                } else if self.error.is_some() && self.page.is_some() {
                    locale.text("editor-yumark-previous")
                } else if self.export.is_some() {
                    locale.text("editor-yumark-exporting")
                } else if self.paper_only() {
                    locale.text(
                        if self
                            .page
                            .as_ref()
                            .is_some_and(|p| p.slides.insertion(p.index).is_some())
                        {
                            "editor-yumark-slides-drop"
                        } else if self.page.as_ref().is_some_and(|p| !p.slides.is_empty()) {
                            "editor-yumark-slides"
                        } else {
                            "editor-yumark-document"
                        },
                    )
                } else {
                    locale.text("editor-yumark-output")
                })
            }));
        if let Some(page) = &self.page {
            let zoom = locale.text(if self.actual_size {
                "editor-yumark-fit"
            } else {
                "editor-yumark-actual"
            });
            let disabled = !self.ready();
            let is_slide = !page.slides.is_empty();
            let (id, label) = if self.paper_only() {
                ("yumark-show-source", "editor-yumark-show-source")
            } else if is_slide {
                ("yumark-edit-slides", "editor-yumark-edit-slides")
            } else {
                ("yumark-edit-document", "editor-yumark-edit-document")
            };
            // Keep the way back to the source available even on a bad edit.
            header = header.child(
                touch_button(id)
                    .ghost()
                    .flex_none()
                    .disabled(self.drag.is_some() || self.export.is_some())
                    .label(locale.text(label))
                    .accessibility_label(locale.text(label))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.toggle_paper_view(window, cx)),
                    ),
            );
            if is_slide {
                header = header.child(
                    touch_button("yumark-list")
                        .ghost()
                        .selected(self.show_slides)
                        .disabled(disabled)
                        .flex_none()
                        .label(locale.text("editor-yumark-list"))
                        .tooltip(locale.text("editor-yumark-toggle-list"))
                        .accessibility_label(locale.text("editor-yumark-toggle-list"))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_slide_list(cx))),
                );
            }
            if page.features.latex {
                let label = locale.text("editor-yumark-export");
                header = header.child(
                    touch_button("yumark-tex")
                        .ghost()
                        .flex_none()
                        .disabled(disabled)
                        .label("TeX…")
                        .tooltip(label)
                        .accessibility_label(label)
                        .on_click(cx.listener(Viewer::export_latex)),
                );
            }
            header = header.child(
                touch_button("yumark-zoom")
                    .disabled(disabled)
                    .ghost()
                    .flex_none()
                    .label(if self.actual_size { zoom } else { "100%" })
                    .tooltip(zoom)
                    .accessibility_label(zoom)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(preview) = this.yumark_mut() {
                            preview.toggle_zoom();
                            cx.notify();
                        }
                    })),
            );

            let frame = self.requested;
            let turn = |id, key, label, index: usize, end| {
                touch_button(id)
                    .ghost()
                    .flex_none()
                    .label(label)
                    .disabled(disabled || end)
                    .tooltip(locale.text(key))
                    .accessibility_label(locale.text(key))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.turn_yumark(frame, index, cx);
                    }))
            };
            header = header
                .child(turn(
                    "yumark-prev",
                    if is_slide {
                        "editor-yumark-prev-step"
                    } else {
                        "editor-yumark-prev"
                    },
                    "‹",
                    page.index.saturating_sub(1),
                    page.index == 0,
                ))
                .child(
                    div()
                        .whitespace_nowrap()
                        .child(page.slides.counter(page.index, page.count)),
                )
                .child(turn(
                    "yumark-next",
                    if is_slide {
                        "editor-yumark-next-step"
                    } else {
                        "editor-yumark-next"
                    },
                    "›",
                    page.index + 1,
                    page.index + 1 >= page.count,
                ));
        }
        div()
            .id("yumark-preview")
            .flex()
            .flex_col()
            .flex_none()
            .when(self.paper_only(), |v| {
                v.absolute().inset_0().w_full().occlude()
            })
            .when(!self.paper_only(), |v| {
                v.w(relative(0.5)).border_l_1().border_color(theme.border)
            })
            .h_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(theme.muted)
            .child(header)
            .children(self.slide_list(locale, cx))
            .children(self.message.as_ref().map(|message| {
                div()
                    .px_3()
                    .py_1()
                    .text_sm()
                    .bg(theme.background)
                    .child(message.clone())
            }))
            .children(self.error.as_ref().map(|detail| {
                div()
                    .id("yumark-diagnostic")
                    .max_h(px(120.))
                    .overflow_y_scroll()
                    .px_3()
                    .py_2()
                    .bg(theme.background)
                    .text_sm()
                    .text_color(theme.danger)
                    .child(detail.clone())
            }))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id("yumark-paper")
                            .size_full()
                            .overflow_scroll()
                            .track_scroll(&self.scroll)
                            .p_3()
                            .children(self.page.as_ref().map(|page| self.sheet(page, cx))),
                    )
                    .child(
                        Scrollbar::new(&self.scroll)
                            .id("yumark-scrollbar")
                            .viewport_from_layout(),
                    ),
            )
    }
}

impl Viewer {
    fn yumark_mut(&mut self) -> Option<&mut Preview> {
        self.workspace.as_mut()?.yumark.as_mut()
    }

    pub(super) fn desk_yumark(&mut self, page: Option<u32>, cx: &mut Context<Self>) -> Status {
        let Some(preview) = self.yumark_mut() else {
            return Status::Unavailable;
        };
        let status = match page {
            Some(0) => Status::OutOfRange,
            Some(page) => preview.turn_page(preview.requested, page as usize - 1),
            None => preview.toggle_zoom(),
        };
        if matches!(status, Status::Applied | Status::Queued) {
            cx.notify();
        }
        status
    }

    pub(super) fn yumark_changed(&mut self, cx: &mut Context<Self>) {
        self.publish_yumark_draft(cx);
        if let Some(app) = self.workspace.as_mut().and_then(|w| w.yumark_app.as_mut()) {
            app.edited();
            return;
        }
        self.sync_paper(true, cx);
        if let Some(preview) = self.yumark_mut() {
            preview.edited();
        }
    }

    pub(super) fn close_yumark(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(workspace) = &mut self.workspace {
            workspace.yumark_app = None;
        }
        if let Some(preview) = self.workspace.as_mut().and_then(|w| w.yumark.take()) {
            if let Some(drag) = preview.drag {
                drag.dispose(window, cx);
            }
            for page in preview.page.into_iter().chain(preview.recent) {
                cx.drop_image(page.image, Some(window));
            }
            // Dropping the task cancels outstanding I/O and kills/reaps the child.
        }
    }

    fn toggle_paper_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_marked_text(cx) {
            return;
        }
        let Some(p) = self.yumark_mut() else { return };
        if p.drag.is_some() || p.export.is_some() || p.page.is_none() {
            return;
        }
        p.toggle_paper();
        if p.paper_only() && p.selected.is_none() {
            // Wait for a click on the sheet before typing into
            // a source location the author cannot see.
            window.blur(cx);
        } else if let Some(focus) = self.edit_focus(cx) {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_yumark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.yumark_mut().is_some();
        self.close_yumark(window, cx);
        if !open {
            let Some(remote) = &self.remote else { return };
            let (file, locale, address) = (remote.file.clone(), remote.locale, remote.address);
            let (tracking, mut cache) = Tracking::start(self, cx);
            let (wake, changes) = channel::bounded(1);
            let worker = cx.spawn_in(window, async move |viewer, cx| {
                let mut engine: Option<Engine> = None;
                while changes.recv().await.is_ok() {
                    // Bound latency even during sustained typing. No second build
                    // can overtake one that is still on the wire.
                    let accepted = engine.as_ref().and_then(Engine::revision);
                    let Ok(Some(delay)) = viewer.update(cx, |this, _| {
                        this.yumark_mut().map(|p| {
                            if p.pending && Some(p.requested.revision) == accepted {
                                Duration::ZERO
                            } else if p.drag.is_some() {
                                Duration::from_millis(4)
                            } else {
                                p.draft.delay()
                            }
                        })
                    }) else {
                        break;
                    };
                    if !delay.is_zero() {
                        smol::Timer::after(delay).await;
                    }
                    let _ = changes.try_recv();
                    let Ok(placement) = viewer.update(cx, |this, _| {
                        this.yumark_mut().and_then(Preview::take_placement)
                    }) else {
                        break;
                    };
                    if let Some(ticket) = placement {
                        let (next, result) = cx
                            .background_spawn(async move {
                                let Some(mut session) = engine else {
                                    return (
                                        None,
                                        Err(locale.text("editor-yumark-setup").to_string()),
                                    );
                                };
                                match ticket.render(&mut session, locale).await {
                                    Ok(result) => (Some(session), result),
                                    Err(error) => (None, Err(format!("{error:#}"))),
                                }
                            })
                            .await;
                        engine = next;
                        if viewer
                            .update_in(cx, |this, window, cx| {
                                ticket.present(this, result, window, cx);
                            })
                            .is_err()
                        {
                            break;
                        }
                        continue;
                    }
                    let Ok(draft) = viewer.update(cx, |this, _| {
                        this.yumark_mut().and_then(Preview::take_draft)
                    }) else {
                        break;
                    };
                    if let Some(ticket) = draft {
                        let Some(mut session) = engine.take() else {
                            continue;
                        };
                        let (session, ticket, result) = cx
                            .background_spawn(async move {
                                let result = ticket.render(&mut session, locale).await;
                                (session, ticket, result)
                            })
                            .await;
                        // A rejected draft keeps the current local approximation.
                        // Drop a broken stream so the next real build starts clean.
                        let Ok(result) = result else { continue };
                        engine = Some(session);
                        if let Some(page) = result {
                            if viewer
                                .update_in(cx, |this, window, cx| {
                                    ticket.present(this, page, window, cx)
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                        continue;
                    }
                    let Ok(export) = viewer.update(cx, |this, _| {
                        this.yumark_mut().and_then(Preview::take_export)
                    }) else {
                        break;
                    };
                    if let Some(request) = export {
                        let response = match &mut engine {
                            Some(session) => match session.latex(request.revision, locale).await {
                                Ok(response) => response,
                                Err(problem) => {
                                    engine = None;
                                    Err(format!("{problem:#}"))
                                }
                            },
                            None => Err(locale.text("editor-yumark-setup").to_owned()),
                        };
                        if viewer
                            .update_in(cx, |this, window, cx| {
                                this.save_latex(request, response, window, cx);
                            })
                            .is_err()
                        {
                            break;
                        }
                        continue;
                    }
                    let Ok(work) = viewer.update(cx, |this, cx| {
                        let workspace = this.workspace.as_mut()?;
                        let input = workspace.source_input()?.clone();
                        let preview = workspace.yumark.as_mut()?;
                        if preview.holding || !preview.pending {
                            return None;
                        }
                        let anchor = slides::Anchor::at(
                            preview.page.as_ref().map(|p| &p.slides),
                            preview.requested.page,
                        );
                        // Leave companion invalidations for the next real build.
                        if Some(preview.requested.revision) == accepted {
                            return Some((preview.requested, anchor, None));
                        }
                        let text = input.read(cx).text().clone();
                        let snapshot = preview
                            .tracking
                            .snapshot(&file, workspace.yumark_drafts.read(cx))?;
                        Some((
                            preview.requested,
                            anchor,
                            Some((
                                text,
                                snapshot,
                                preview.reveal.as_ref().map(|r| r.range.clone()),
                            )),
                        ))
                    }) else {
                        break;
                    };
                    // The initial directory reply will wake us if it hasn't arrived.
                    let Some((request, anchor, build)) = work else {
                        continue;
                    };
                    let entry = file
                        .locator
                        .relative_path
                        .rsplit('/')
                        .next()
                        .unwrap()
                        .to_owned();
                    let image_file = file.clone();
                    let (next_cache, session, result, retry_read) = cx
                        .background_spawn(async move {
                            let Some((text, snapshot, reveal)) = build else {
                                // The matching revision above guarantees the engine exists.
                                let session = engine.as_mut().unwrap();
                                return match session.view(request.revision, anchor, locale).await {
                                    Ok(page) => (cache, engine, Ok(page), false),
                                    Err(error) => (cache, None, Err(format!("{error:#}")), false),
                                };
                            };
                            let inputs = match cache.load(snapshot).await {
                                Ok(inputs) => inputs,
                                Err(err) => {
                                    let message =
                                        format!("{} {err:#}", locale.text("editor-yumark-inputs"));
                                    return (cache, engine, Err(message), true);
                                }
                            };
                            let result = async {
                                let session = match &mut engine {
                                    Some(session) => session,
                                    None => {
                                        let session = engine.insert(Engine::open(&entry, locale)?);
                                        session.images.owner = Some((address, image_file));
                                        session
                                    }
                                };
                                session
                                    .render(
                                        request.revision,
                                        anchor,
                                        &text.to_string(),
                                        inputs,
                                        reveal,
                                        locale,
                                    )
                                    .await
                            }
                            .await;
                            match result {
                                Ok(reply) => (cache, engine, reply, false),
                                Err(error) => (cache, None, Err(format!("{error:#}")), false),
                            }
                        })
                        .await;
                    cache = next_cache;
                    engine = session;
                    if viewer
                        .update_in(cx, |this, window, cx| {
                            if let Some(preview) = this.yumark_mut() {
                                if request == preview.requested {
                                    preview.tracking.retry_read = retry_read;
                                }
                                for old in preview.finish(request, result) {
                                    cx.drop_image(old.image, Some(window));
                                }
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
            let workspace = self.workspace.as_mut().unwrap();
            let mut preview = Preview::new(wake, worker, tracking);
            preview._cursor = workspace.source_input().map(|input| {
                cx.observe_in(input, window, |this, _, window, cx| {
                    if !window.has_marked_text(cx) {
                        this.sync_paper(false, cx);
                    }
                })
            });
            workspace.yumark = Some(preview);
        }
        if let Some(focus) = self.edit_focus(cx) {
            focus.focus(window, cx);
        }
        cx.notify();
    }
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
impl Viewer {
    pub(crate) fn shot_pause_draft(&mut self, paused: bool) -> bool {
        let preview = self.yumark_mut().unwrap();
        preview.draft.paused = paused;
        if !paused && preview.draft.due.is_some() {
            let _ = preview.wake.try_send(());
        }
        preview.page.as_ref().is_some_and(|p| p.features.draft)
    }
    pub(crate) fn shot_deferred(&self) -> Option<usize> {
        self.workspace.as_ref()?.yumark.as_ref()?.draft.deferred
    }
    pub(crate) fn shot_yumark_reveal(&self) -> Option<Range<usize>> {
        Some(
            self.workspace
                .as_ref()?
                .yumark
                .as_ref()?
                .reveal
                .as_ref()?
                .range
                .clone(),
        )
    }
    pub(crate) fn shot_yumark_placement(&self) -> Option<(u32, u32)> {
        self.workspace
            .as_ref()?
            .yumark
            .as_ref()?
            .drag
            .as_ref()?
            .shown()
    }
    pub(crate) fn shot_yumark_revision(&self) -> Option<u64> {
        Some(self.workspace.as_ref()?.yumark.as_ref()?.requested.revision)
    }
    pub(crate) fn shot_yumark_local(&self) -> Option<(u64, f32)> {
        let p = self.workspace.as_ref()?.yumark.as_ref()?;
        Some((p.requested.revision, p.local.as_ref()?.shift))
    }
    pub(crate) fn shot_paper_hit(&self, offset: usize) -> Option<(f32, f32)> {
        let preview = self.workspace.as_ref()?.yumark.as_ref()?;
        let sites = if let Some(local) = &preview.local {
            &local.sites
        } else if preview.ready() {
            &preview.page.as_ref()?.sites
        } else {
            return None;
        };
        let s = sites.iter().find(|s| s.range.start == offset)?;
        Some((s.left + (s.right - s.left) * 0.25, (s.top + s.bottom) * 0.5))
    }

    pub(crate) fn shot_paper_spelling(&self) -> bool {
        self.workspace
            .as_ref()
            .and_then(|w| w.yumark.as_ref())
            .and_then(|v| v.page.as_ref())
            .is_some_and(|page| page.sites.iter().any(|s| s.kind == mapping::Kind::Spelling))
    }

    pub(crate) fn shot_save_tex(&mut self, path: PathBuf) {
        self.yumark_mut().unwrap().shot_destination = Some(path);
    }

    pub(crate) fn shot_tex_result(&self) -> Option<&str> {
        self.workspace.as_ref()?.yumark.as_ref()?.message.as_deref()
    }

    pub(crate) fn shot_yumark(&self) -> Option<(usize, std::sync::Arc<gpui_kit::RenderImage>)> {
        let preview = self.workspace.as_ref()?.yumark.as_ref()?;
        if preview.pending {
            return None;
        }
        let page = preview.page.as_ref()?;
        Some((page.index, page.image.clone()))
    }

    pub(crate) fn shot_yumark_has_file(&self, name: &str) -> bool {
        self.workspace
            .as_ref()
            .and_then(|w| w.yumark.as_ref())
            .is_some_and(|preview| preview.tracking.has_file(name))
    }

    pub(crate) fn shot_yumark_error(&self) -> Option<&str> {
        self.workspace.as_ref()?.yumark.as_ref()?.error.as_deref()
    }

    pub(crate) fn shot_yumark_scroll(&self) -> Option<ScrollHandle> {
        Some(self.workspace.as_ref()?.yumark.as_ref()?.scroll.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::RenderImage;
    use std::sync::Arc;

    fn page() -> Page {
        Page {
            slides: Default::default(),
            index: 0,
            count: 1,
            width_pt: 1.,
            height_pt: 1.,
            area: None,
            features: engine::Features::default(),
            sites: vec![],
            source: "".into(),
            image: Arc::new(RenderImage::new([image::Frame::new(
                image::RgbaImage::new(1, 1),
            )])),
        }
    }

    #[test]
    fn navigation_respects_held_commands_and_clears_revealed_source_on_page_turn() {
        let (wake, changes) = channel::bounded(1);
        let mut preview = Preview::new(wake, Task::ready(()), Tracking::default());
        changes.try_recv().unwrap();
        let mut first = page();
        first.count = 2;
        preview.finish(preview.requested, Ok(first));
        preview.reveal = Some(paper::Reveal {
            range: 0..3,
            source: "$x$".into(),
        });
        preview.selected = Some(paper::Selection {
            range: 1..1,
            head: 1,
        });
        preview.holding = true;
        let frame = preview.requested;
        assert_eq!(preview.turn_page(frame, 1), Status::Busy);
        assert_eq!(preview.toggle_zoom(), Status::Busy);
        assert!(!preview.actual_size && changes.is_empty());
        preview.holding = false;
        preview.export = Some(export::State::Queued);
        assert_eq!(preview.turn_page(frame, 1), Status::Busy);
        preview.export = None;
        assert_eq!(preview.turn_page(frame, 2), Status::OutOfRange);
        assert_eq!(preview.turn_page(frame, 0), Status::Applied);
        assert!(preview.selected.is_some() && preview.reveal.is_some());
        assert_eq!(preview.toggle_zoom(), Status::Applied);
        assert!(preview.actual_size);
        assert_eq!(preview.turn_page(frame, 1), Status::Queued);
        assert_eq!(preview.requested.page, 1);
        assert_eq!(preview.requested.revision, 1);
        assert!(preview.selected.is_none() && preview.reveal.is_none());
        assert_eq!(changes.len(), 1);
    }

    #[test]
    fn recent_pages_switch_without_waking_the_worker_and_expire_on_edit() {
        let (wake, changes) = channel::bounded(1);
        let mut preview = Preview::new(wake, Task::ready(()), Tracking::default());
        let respond = |preview: &mut Preview| {
            changes.try_recv().unwrap();
            let mut next = page();
            next.index = preview.requested.page;
            next.count = 4;
            preview.finish(preview.requested, Ok(next))
        };
        assert!(respond(&mut preview).is_empty());
        let original = preview.page.as_ref().unwrap().image.clone();
        for index in [1, 2] {
            assert_eq!(preview.turn_page(preview.requested, index), Status::Queued);
            assert!(respond(&mut preview).is_empty());
        }
        assert_eq!(preview.turn_page(preview.requested, 0), Status::Applied);
        assert!(changes.is_empty() && !preview.pending);
        assert!(Arc::ptr_eq(
            &preview.page.as_ref().unwrap().image,
            &original
        ));
        assert_eq!(preview.turn_page(preview.requested, 3), Status::Queued);
        let retired = respond(&mut preview);
        assert_eq!(retired.len(), 1);
        assert_eq!(retired[0].index, 1);
        let stale = preview.requested;
        preview.edited();
        assert_eq!(respond(&mut preview).len(), 3);
        assert_eq!(preview.turn_page(stale, 0), Status::Busy);
        assert!(changes.is_empty());
        assert_eq!(preview.turn_page(preview.requested, 0), Status::Queued);
        assert!(preview.pending);
        assert!(respond(&mut preview).is_empty());
        assert!(!Arc::ptr_eq(
            &preview.page.as_ref().unwrap().image,
            &original
        ));
    }

    #[test]
    fn coalesces_edits_ignores_stale_frames_and_retains_the_last_good_page() {
        let (wake, changes) = channel::bounded(1);
        let mut preview = Preview::new(wake, Task::ready(()), Tracking::default());
        changes.try_recv().unwrap();
        let first = page();
        let original = first.image.clone();
        preview.finish(preview.requested, Ok(first));
        preview.edited();
        let stale = preview.requested;
        for _ in 0..20 {
            preview.edited();
        }
        assert_eq!(changes.len(), 1);
        preview.finish(stale, Ok(page()));
        preview.finish(stale, Err("obsolete".into()));
        assert!(preview.pending && preview.error.is_none());
        preview.finish(preview.requested, Err("main.yu:5".into()));
        assert!(!preview.pending);
        assert_eq!(preview.error.as_deref(), Some("main.yu:5"));
        assert!(Arc::ptr_eq(
            &original,
            &preview.page.as_ref().unwrap().image
        ));
        preview.edited();
        let old = preview.finish(preview.requested, Ok(page())).pop().unwrap();
        assert!(Arc::ptr_eq(&original, &old.image));
        assert!(!preview.pending && preview.error.is_none());
        drop(preview);
        assert!(changes.is_closed());
    }
}
