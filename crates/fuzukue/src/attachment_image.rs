//! Image attachments in the composer and the transcript.

use std::{io::Cursor, path::Path, sync::Arc};

use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    WindowExt as _,
};
use gpui_kit::{
    img, prelude::*, px, App, Asset, IntoElement, ObjectFit, RenderImage, SharedString, Window,
};
use image::{ImageFormat, ImageReader};

use super::{attachment_chip, status_speech};
use crate::conn::HttpTarget;
use fuzukue_view::source_file::PreviewError;

pub(super) fn attachment_image_format(name: &str) -> Option<ImageFormat> {
    match Path::new(name)
        .extension()?
        .to_str()?
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "gif" => Some(ImageFormat::Gif),
        "webp" => Some(ImageFormat::WebP),
        "bmp" => Some(ImageFormat::Bmp),
        _ => None,
    }
}

fn thumbnail_size(width: u32, height: u32) -> (f32, f32) {
    let (width, height) = (f64::from(width), f64::from(height));
    let scale = (240. / width).min(160. / height).min(1.);
    ((width * scale) as f32, (height * scale) as f32)
}

pub(super) struct AttachmentImage {
    render: Arc<RenderImage>,
    width: u32,
    height: u32,
}

pub(super) fn decode_attachment_image(name: &str, bytes: &[u8]) -> Option<Arc<AttachmentImage>> {
    decode_image(name, bytes, Some((1600, 1200)), false)
}

fn decode_image(
    name: &str, bytes: &[u8], preview_size: Option<(u32, u32)>, tool_image: bool,
) -> Option<Arc<AttachmentImage>> {
    let format = attachment_image_format(name)?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    let max_dimension = if tool_image { 4096 } else { 8192 };
    limits.max_image_width = Some(max_dimension);
    limits.max_image_height = Some(max_dimension);
    reader.limits(limits);
    let mut decoded = reader.decode().ok()?;
    let (width, height) = (decoded.width(), decoded.height());
    if width == 0 || height == 0 {
        return None;
    }
    if let Some((max_width, max_height)) = preview_size {
        if width > max_width || height > max_height {
            decoded = decoded.resize(max_width, max_height, image::imageops::FilterType::Triangle);
        }
    }
    Some(Arc::new(AttachmentImage {
        render: crate::image_render::from_rgba(decoded.into_rgba8()),
        width,
        height,
    }))
}

#[derive(Clone, Hash)]
pub(super) enum ImageSource {
    Attachment(String),
    ToolPreview(String),
    ToolFull(String),
}

impl ImageSource {
    fn name(&self) -> &str {
        match self {
            Self::Attachment(path) | Self::ToolPreview(path) | Self::ToolFull(path) => path,
        }
    }
}

struct SavedImage;

impl Asset for SavedImage {
    type Source = (u64, HttpTarget, ImageSource);
    type Output = Result<Option<Arc<AttachmentImage>>, PreviewError>;

    fn load(
        (_, http, source): Self::Source,
        _: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        async move {
            match source {
                ImageSource::Attachment(path) => Ok(decode_attachment_image(&path, &http.fetch_attachment(&path)?)),
                ImageSource::ToolPreview(id) => Ok(http.fetch_tool_image(&id).and_then(|bytes| decode_image(&id, &bytes, Some((480, 320)), true))),
                ImageSource::ToolFull(id) => Ok(http.fetch_tool_image(&id).and_then(|bytes| decode_image(&id, &bytes, None, true))),
            }
        }
    }
}

#[derive(IntoElement)]
pub(super) struct AttachmentThumbnail {
    pub id: SharedString,
    pub name: String,
    pub label: String,
    pub decoded: Option<Arc<AttachmentImage>>,
    pub saved: Option<(u64, HttpTarget, ImageSource)>,
}

impl RenderOnce for AttachmentThumbnail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let preview = self.saved.as_ref().filter(|source| attachment_image_format(source.2.name()).is_some());
        let rendered = if self.decoded.is_none() {
            preview.and_then(|source| window.use_asset::<SavedImage>(source, cx))
        } else {
            None
        };
        let label = if matches!(rendered, Some(Err(PreviewError::TooLarge))) {
            format!("{} · {}", tr!("chat-attachment-preview-too-large"), self.label)
        } else {
            self.label
        };
        let Some(image) = self.decoded.or_else(|| rendered.and_then(Result::ok).flatten()) else {
            return attachment_chip(&label, cx).into_any_element();
        };
        let (width, height) = thumbnail_size(image.width, image.height);
        let name = self.name;
        let full_image = match self.saved {
            Some((epoch, http, ImageSource::ToolPreview(id))) => Some((epoch, http, ImageSource::ToolFull(id))),
            _ => None,
        };
        Button::new(self.id)
            .ghost()
            .p_0()
            .w(px(width))
            .h(px(height))
            .min_w_0()
            .max_w_full()
            .rounded_md()
            .overflow_hidden()
            .tooltip(status_speech(&label))
            .accessibility_label(tr!("chat-attachment-enlarge", name = name.as_str()))
            .child(
                img(image.render.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .rounded_md(),
            )
            .on_click(move |_, window, cx| {
                let (name, render, full_image) = (name.clone(), image.render.clone(), full_image.clone());
                window.open_dialog(cx, move |dialog, window, cx| {
                    let viewport = window.viewport_size();
                    let render = full_image.as_ref()
                        .and_then(|source| window.use_asset::<SavedImage>(source, cx).and_then(Result::ok).flatten())
                        .map_or_else(|| render.clone(), |image| image.render.clone());
                    dialog
                        .title(name.clone())
                        .overlay_closable(true)
                        .w(viewport.width * 0.9)
                        .max_w(px(1440.))
                        .child(
                            img(render)
                                .id("chat-attachment-full-image")
                                .w_full()
                                .h(viewport.height * 0.76)
                                .object_fit(ObjectFit::Contain)
                                .rounded_md(),
                        )
                });
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_supported_attachment_extensions() {
        for (name, format) in [
            ("inbox/test.PNG", ImageFormat::Png),
            ("test.jpg", ImageFormat::Jpeg),
            ("test.JPEG", ImageFormat::Jpeg),
            ("test.gif", ImageFormat::Gif),
            ("test.webp", ImageFormat::WebP),
            ("test.bmp", ImageFormat::Bmp),
        ] {
            assert_eq!(attachment_image_format(name), Some(format));
        }
        for name in [
            "test",
            "test.svg",
            "file.png.txt",
            "dir.png/test",
            "test.png/other",
        ] {
            assert_eq!(attachment_image_format(name), None);
        }
    }

    #[test]
    fn thumbnails_preserve_aspect_ratio_and_do_not_upscale() {
        assert_eq!(thumbnail_size(1200, 600), (240., 120.));
        assert_eq!(thumbnail_size(300, 600), (80., 160.));
        assert_eq!(thumbnail_size(64, 32), (64., 32.));
    }

    #[test]
    fn decodes_the_supported_formats_for_gpui() {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            12,
            16,
            image::Rgba([40, 100, 200, 255]),
        ));
        for extension in ["png", "jpg", "gif", "webp", "bmp"] {
            let name = format!("attachment.{extension}");
            let mut bytes = Cursor::new(Vec::new());
            image
                .write_to(&mut bytes, attachment_image_format(&name).unwrap())
                .unwrap();
            let decoded = decode_attachment_image(&name, bytes.get_ref()).unwrap();
            assert_eq!((decoded.width, decoded.height), (12, 16));
            let pixel = &decoded.render.as_bytes(0).unwrap()[..4];
            if extension == "jpg" {
                assert!(pixel[0] > pixel[1] && pixel[1] > pixel[2]);
            } else {
                assert_eq!(pixel, [200, 100, 40, 255]);
            }
        }
        assert!(decode_attachment_image("broken.png", b"invalid png").is_none());
    }
}
