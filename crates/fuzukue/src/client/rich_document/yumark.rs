//! A single, cancellable worker owns the renderer for this source editor.
mod canvas;
mod engine;
mod inputs;
use inputs::Tracking;
pub(crate) use inputs::YumarkDrafts;

use std::time::Duration;

use fuzukue_i18n::Locale;
use gpui_kit::{base::Scrollbar, component::h_flex, img, relative, ObjectFit};
use smol::channel;

use super::*;
use engine::{Engine, Page};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Request {
    revision: u64,
    page: usize,
}

pub(super) struct Preview {
    requested: Request,
    pending: bool,
    page: Option<Page>,
    error: Option<String>,
    actual_size: bool,
    scroll: ScrollHandle,
    wake: channel::Sender<()>,
    _worker: Task<()>,
    tracking: Tracking,
}

impl Preview {
    fn new(wake: channel::Sender<()>, worker: Task<()>, tracking: Tracking) -> Self {
        let mut preview = Self {
            requested: Request::default(),
            pending: true,
            page: None,
            error: None,
            actual_size: false,
            scroll: ScrollHandle::new(),
            wake,
            _worker: worker,
            tracking,
        };
        preview.schedule();
        preview
    }

    fn edited(&mut self) {
        self.requested.revision += 1;
        self.schedule();
    }

    fn schedule(&mut self) {
        self.pending = true;
        self.error = None;
        // One outstanding wakeup is enough. Read the latest rope only when
        // ready to build, without copying or queuing every keystroke.
        let _ = self.wake.try_send(());
    }

    // Only the page displaced by an accepted result needs atlas eviction.
    fn finish(&mut self, request: Request, result: Result<Page, String>) -> Option<Page> {
        if request != self.requested {
            return None;
        }
        self.pending = false;
        match result {
            Err(message) => self.error = Some(message),
            Ok(page) => {
                self.requested.page = page.index;
                if self
                    .page
                    .as_ref()
                    .is_some_and(|old| old.index != page.index)
                {
                    self.scroll.set_offset(Default::default());
                }
                return self.page.replace(page);
            }
        }
        None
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
            .child(div().flex_1().min_w_0().truncate().child(if self.pending {
                locale.text("editor-yumark-building")
            } else if self.error.is_some() && self.page.is_some() {
                locale.text("editor-yumark-previous")
            } else {
                locale.text("editor-yumark-output")
            }));
        if let Some(page) = &self.page {
            let zoom = locale.text(if self.actual_size {
                "editor-yumark-fit"
            } else {
                "editor-yumark-actual"
            });
            header = header.child(
                touch_button("yumark-zoom")
                    .ghost()
                    .flex_none()
                    .label(if self.actual_size { zoom } else { "100%" })
                    .tooltip(zoom)
                    .accessibility_label(zoom)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(preview) = this.yumark_mut() {
                            preview.actual_size = !preview.actual_size;
                            preview.scroll.set_offset(Default::default());
                            cx.notify();
                        }
                    })),
            );
            let disabled = self.pending || self.error.is_some();
            let turn = |id, key, label, index: usize, end| {
                touch_button(id)
                    .ghost()
                    .flex_none()
                    .label(label)
                    .disabled(disabled || end)
                    .tooltip(locale.text(key))
                    .accessibility_label(locale.text(key))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(preview) = this.yumark_mut() {
                            preview.requested.page = index;
                            preview.schedule();
                            cx.notify();
                        }
                    }))
            };
            header = header
                .child(turn(
                    "yumark-prev",
                    "editor-yumark-prev",
                    "‹",
                    page.index.saturating_sub(1),
                    page.index == 0,
                ))
                .child(div().whitespace_nowrap().child(format!(
                    "{} / {}",
                    page.index + 1,
                    page.count
                )))
                .child(turn(
                    "yumark-next",
                    "editor-yumark-next",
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
            .w(relative(0.5))
            .h_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .child(header)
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
                            .children(self.page.as_ref().map(|page| {
                                let size = page.image.size(0);
                                div()
                                    .id("yumark-sheet")
                                    .relative()
                                    .map(|sheet| {
                                        if self.actual_size {
                                            sheet.w(px(page.width_pt * 96. / 72.))
                                        } else {
                                            sheet.w_full()
                                        }
                                    })
                                    .aspect_ratio(size.width.0 as f32 / size.height.0 as f32)
                                    .shadow_sm()
                                    .child(
                                        img(page.image.clone())
                                            .absolute()
                                            .inset_0()
                                            .size_full()
                                            .object_fit(ObjectFit::Contain),
                                    )
                            })),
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

    pub(super) fn desk_yumark(
        &mut self,
        page: Option<u32>,
        cx: &mut Context<Self>,
    ) -> fuzukue_server_protocol::ui::Status {
        use fuzukue_server_protocol::ui::Status::*;
        let Some(preview) = self.yumark_mut() else {
            return Unavailable;
        };
        let Some(current) = preview.page.as_ref() else {
            return Busy;
        };
        if let Some(page) = page {
            if preview.pending || preview.error.is_some() {
                return Busy;
            }
            if page == 0 || page as usize > current.count {
                return OutOfRange;
            }
            if current.index + 1 == page as usize {
                return Applied;
            }
            preview.requested.page = page as usize - 1;
            preview.schedule();
            cx.notify();
            Queued
        } else {
            preview.actual_size = !preview.actual_size;
            preview.scroll.set_offset(Default::default());
            cx.notify();
            Applied
        }
    }

    pub(super) fn yumark_changed(&mut self, cx: &mut Context<Self>) {
        self.publish_yumark_draft(cx);
        if let Some(preview) = self.yumark_mut() {
            preview.edited();
        }
    }

    pub(super) fn close_yumark(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(preview) = self.workspace.as_mut().and_then(|w| w.yumark.take()) {
            if let Some(page) = preview.page {
                cx.drop_image(page.image, Some(window));
            }
            // Dropping the task cancels outstanding I/O and kills/reaps the child.
        }
    }

    pub(super) fn toggle_yumark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.yumark_mut().is_some() {
            self.close_yumark(window, cx);
        } else {
            let Some(remote) = &self.remote else { return };
            let (file, locale) = (remote.file.clone(), remote.locale);
            let (tracking, mut cache) = Tracking::start(self, cx);
            let (wake, changes) = channel::bounded(1);
            let worker = cx.spawn_in(window, async move |viewer, cx| {
                let mut engine: Option<Engine> = None;
                while changes.recv().await.is_ok() {
                    // Bound latency even during sustained typing. No second build
                    // can overtake one that is still on the wire.
                    smol::Timer::after(Duration::from_millis(55)).await;
                    let _ = changes.try_recv();
                    let Ok(work) = viewer.update(cx, |this, cx| {
                        let workspace = this.workspace.as_mut()?;
                        let text = workspace.source_input()?.read(cx).text().clone();
                        let preview = workspace.yumark.as_mut()?;
                        let snapshot = preview
                            .tracking
                            .snapshot(&file, workspace.yumark_drafts.read(cx))?;
                        Some((preview.requested, text, snapshot))
                    }) else {
                        break;
                    };
                    // The initial directory reply will wake us if it hasn't arrived.
                    let Some((request, text, snapshot)) = work else {
                        continue;
                    };
                    let entry = file
                        .locator
                        .relative_path
                        .rsplit('/')
                        .next()
                        .unwrap()
                        .to_owned();
                    let (next_cache, session, result, retry_read) = cx
                        .background_spawn(async move {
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
                                    None => engine.insert(Engine::open(&entry, locale)?),
                                };
                                session
                                    .render(
                                        request.revision,
                                        request.page,
                                        &text.to_string(),
                                        inputs,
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
                                if let Some(old) = preview.finish(request, result) {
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
            self.workspace.as_mut().unwrap().yumark = Some(Preview::new(wake, worker, tracking));
        }
        if let Some(focus) = self.edit_focus(cx) {
            focus.focus(window, cx);
        }
        cx.notify();
    }
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
impl Viewer {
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
            index: 0,
            count: 1,
            width_pt: 1.,
            image: Arc::new(RenderImage::new([image::Frame::new(
                image::RgbaImage::new(1, 1),
            )])),
        }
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
        let old = preview.finish(preview.requested, Ok(page())).unwrap();
        assert!(Arc::ptr_eq(&original, &old.image));
        assert!(!preview.pending && preview.error.is_none());
        drop(preview);
        assert!(changes.is_closed());
    }
}
