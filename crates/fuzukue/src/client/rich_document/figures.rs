use crate::sizes::touch_button;

use std::sync::Arc;

use fuzukue_rich_document::Element;
use gpui_kit::{
    Context, Div, ObjectFit, RenderImage, Role, Task, Window,
    base::{Selectable as _, StyledExt as _},
    component::{ActiveTheme as _},
    div, img,
    prelude::*,
    px,
};

use super::{Region, Viewer, attr, column, sibling_path};
use crate::document_content::{Content, DocumentFile, Media};

pub(super) enum Figure {
    Loading { _task: Task<()> },
    Ready(Arc<RenderImage>),
    Unavailable,
}

pub(super) fn relative_reader_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains(['\\', ':', '?', '#'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| !part.is_empty())
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
pub(super) fn fixture_path(base: &std::path::Path, relative: &str) -> Option<std::path::PathBuf> {
    let directory = base.parent()?.canonicalize().ok()?;
    let path = directory.join(relative).canonicalize().ok()?;
    path.starts_with(directory).then_some(path)
}

impl Viewer {
    pub(super) fn reader_figure(
        &self,
        element: &Element,
        region: Region,
        cx: &Context<Self>,
    ) -> Div {
        let key = element.range.start;
        let alt = attr(element, "alt").unwrap_or_default();
        let theme = cx.theme();
        let source = attr(element, "src").filter(|path| relative_reader_path(path));
        let image = match source {
            Some(path) => self.figures.get(path),
            None => Some(&Figure::Unavailable),
        };
        let height = attr(element, "height")
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(260)
            .clamp(96, 520);
        let zoomed = self.zoomed_figure == Some(key);
        let mut figure = column()
            .p_3()
            .gap_2()
            .border_1()
            .rounded_md()
            .border_color(theme.border);
        if let Some(title) = attr(element, "title") {
            figure = figure.child(div().font_semibold().child(title.to_owned()));
        }
        let frame = div()
            .id(("reader-figure-image", key))
            .role(Role::Image)
            .aria_label(alt.to_owned())
            .w_full()
            .min_w_0()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .rounded_sm()
            .border_1()
            .border_color(theme.border);
        match image {
            Some(Figure::Ready(data)) => {
                let size = data.size(0);
                let image = img(data.clone()).object_fit(ObjectFit::Contain);
                let image = if zoomed {
                    image
                        .w(px((size.width.0 as f32).clamp(320., 2400.)))
                        .h(px((size.height.0 as f32).clamp(100., 1800.)))
                } else {
                    image.w_full().h(px(f32::from(height)))
                };
                figure = figure.child(frame.child(image)).child(
                    touch_button(("reader-figure-zoom", key))
                        .label(self.locale().text(if zoomed {
                            "editor-reader-figure-fit"
                        } else {
                            "editor-reader-figure-expand"
                        }))
                        .outline()
                        .selected(zoomed)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.zoomed_figure = (!zoomed).then_some(key);
                            cx.notify();
                        })),
                );
            }
            state => {
                let message = self
                    .locale()
                    .text(if matches!(state, Some(Figure::Unavailable)) {
                        "editor-reader-figure-unavailable"
                    } else {
                        "editor-reader-figure-loading"
                    });
                figure = figure.child(
                    frame.child(
                        column()
                            .min_h(px(f32::from(height)))
                            .p_3()
                            .justify_center()
                            .gap_2()
                            .child(message)
                            .when(!alt.is_empty(), |frame| frame.child(alt.to_owned())),
                    ),
                );
            }
        }
        figure.child(self.children(element, region, cx))
    }

    pub(super) fn load_visible_figures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.origin.is_some() {
            return;
        }
        let paths = if let Some(preview) = &self.tex_preview {
            if self.workspace.as_ref().and_then(super::Workspace::source_input).is_some() {
                return;
            }
            let loading = self.figures.values().filter(|figure| matches!(figure, Figure::Loading { .. })).count();
            let mut unique = std::collections::HashSet::new();
            preview.graphics.iter()
                .filter(|path| relative_reader_path(path) && !self.figures.contains_key(*path) && unique.insert(*path))
                .take(4usize.saturating_sub(loading))
                .cloned()
                .collect()
        } else {
            self.visible_figures()
        };
        for path in paths {
            if !self.figures.contains_key(&path) {
                self.load_figure(path, window, cx);
            }
        }
    }

    pub(super) fn visible_figures(&self) -> Vec<String> {
        let geometry = self.geometry.borrow();
        self.document
            .elements()
            .into_iter()
            .filter(|element| element.name == "figure")
            .filter_map(|element| {
                let (pane, bounds) = geometry.blocks.get(&element.range.start)?;
                let viewport = self.scroll(*pane).bounds();
                if bounds.top() > viewport.bottom() + px(240.) || bounds.bottom() < viewport.top() {
                    return None;
                }
                let path = attr(element, "src").filter(|path| relative_reader_path(path))?;
                Some(path.to_owned())
            })
            .collect()
    }

    pub(super) fn load_figure(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let key = path.clone();
        let cache_key = path.clone();
        let base = self.path.clone();
        let renderer = cx.svg_renderer();
        let remote = self.figure_source();
        let tex = self.is_tex();
        let task = cx.spawn_in(window, async move |view, cx| {
            let data = if let Some((address, locator, locale)) = remote {
                let mut data = None;
                if let Some(relative_path) = sibling_path(&locator.relative_path, &path) {
                    let candidates = if tex && std::path::Path::new(&relative_path).extension().is_none() {
                        ["png", "jpg", "jpeg", "webp", "gif"].map(|ext| format!("{relative_path}.{ext}")).to_vec()
                    } else {
                        vec![relative_path]
                    };
                    for relative_path in candidates {
                        let mut location = locator.clone();
                        location.relative_path = relative_path;
                        let Ok(file) = DocumentFile::resolve(address, location).await else { continue };
                        if matches!(file.media(), Media::Image(_)) {
                            if let Ok(Content::Image { data: image, .. }) = file.read(address, locale, renderer.clone()).await {
                                data = Some(image);
                                break;
                            }
                        }
                    }
                }
                data
            } else {
                local_figure(base, path, renderer).await
            };
            let _ = view.update_in(cx, |this, _, cx| {
                if this.figures.contains_key(&key) {
                    this.figures
                        .insert(key, data.map_or(Figure::Unavailable, Figure::Ready));
                    cx.notify();
                }
            });
        });
        self.figures
            .insert(cache_key, Figure::Loading { _task: task });
    }
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
async fn local_figure(
    base: std::path::PathBuf,
    path: String,
    renderer: gpui_kit::SvgRenderer,
) -> Option<Arc<RenderImage>> {
    use gpui_kit::{Image, ImageFormat};
    smol::unblock(move || {
        let path = fixture_path(&base, &path)?;
        let format = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" => ImageFormat::Png,
            "jpg" | "jpeg" => ImageFormat::Jpeg,
            "gif" => ImageFormat::Gif,
            "webp" => ImageFormat::Webp,
            _ => return None,
        };
        if std::fs::metadata(&path).ok()?.len() > 50 * 1024 * 1024 {
            return None;
        }
        Image::from_bytes(format, std::fs::read(path).ok()?)
            .to_image_data(renderer)
            .ok()
    })
    .await
}

#[cfg(not(all(target_os = "linux", feature = "headless-shot")))]
async fn local_figure(
    _: std::path::PathBuf,
    _: String,
    _: gpui_kit::SvgRenderer,
) -> Option<Arc<RenderImage>> {
    None
}
