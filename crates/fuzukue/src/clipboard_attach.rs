//! Clipboard attachments and the shared queue for reading draft attachments.

use std::{fs::File, io::{Cursor, Write}, path::PathBuf, sync::atomic::Ordering};

use fuzukue_proto::{MAX_ATTACHMENTS, MAX_ATTACHMENT_PREVIEW_BYTES};
use gpui_kit::{ClipboardEntry, ClipboardItem, Context, Image, ImageFormat};

use super::{AttachmentState, DraftAttachment, Workbench, NEXT_ATTACHMENT_ID};
use super::attachment_drop::FileTransfer;

#[derive(Debug, PartialEq, Eq)]
enum PasteAction {
    PasteText,
    AttachImage,
    AttachFiles,
}

fn paste_action(has_text: bool, has_image: bool, file_paths: &[PathBuf]) -> PasteAction {
    // A file manager can also provide the paths as text for regular editors.
    if !file_paths.is_empty() {
        PasteAction::AttachFiles
    } else if has_image && !has_text {
        PasteAction::AttachImage
    } else {
        PasteAction::PasteText
    }
}

impl Workbench {
    pub(crate) fn paste_attachment(
        &mut self,
        clipboard: &ClipboardItem,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.chat_capabilities.is_none() && !self.workspace_composer_held() {
            return false;
        }
        let mut has_text = false;
        let mut image = None;
        let mut paths = Vec::new();
        for entry in clipboard.entries() {
            match entry {
                ClipboardEntry::String(text) => has_text |= !text.text.is_empty(),
                ClipboardEntry::Image(entry) => {
                    image.get_or_insert(entry);
                }
                ClipboardEntry::ExternalPaths(entry) => paths.extend_from_slice(entry.paths()),
            }
        }
        let action = paste_action(has_text, image.is_some(), &paths);
        if self.workspace_composer_held() {
            // The composer already explains that attachments are held until
            // the switch finishes. Leave the original items on the clipboard.
            return action != PasteAction::PasteText;
        }
        let session = self.active.clone();
        match action {
            PasteAction::PasteText => return false,
            PasteAction::AttachFiles => self.add_attachments(session, paths, cx),
            PasteAction::AttachImage => {
                if !self.has_attachment_room(&session, 1, cx) {
                    return true;
                }
                let image = image.expect("the paste decision found an image").clone();
                let timestamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
                let keep_original = image.bytes.len() as u64 > MAX_ATTACHMENT_PREVIEW_BYTES
                    || image.format == ImageFormat::Svg;
                let ext = if keep_original { image.format.extension() } else { "png" };
                let name = format!("clipboard-{timestamp}.{ext}");
                self.queue_attachment(&session, name, move |file| {
                    if keep_original {
                        Ok(file.write_all(&image.bytes)?)
                    } else {
                        write_png(image, file)
                    }
                }, cx);
                cx.notify();
            }
        }
        true
    }

    pub(super) fn has_attachment_room(
        &mut self,
        session: &str,
        count: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let chat = self.chat(session, cx);
        if chat.attachments.len() + count > MAX_ATTACHMENTS {
            chat.push_error(
                tr!(
                    "chat-up-to-attachments-per-message",
                    max_attachments = MAX_ATTACHMENTS.to_string()
                ),
                cx,
            );
            return false;
        }
        true
    }

    pub(super) fn queue_attachment(
        &mut self,
        session: &str,
        name: String,
        write: impl FnOnce(&mut File) -> anyhow::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let session = session.to_owned();
        let id = NEXT_ATTACHMENT_ID.fetch_add(1, Ordering::Relaxed);
        self.chat(&session, cx).attachments.push(DraftAttachment {
            id,
            name: name.clone(),
            session: session.clone(),
            size: None,
            state: AttachmentState::Reading,
            preview: None,
        });
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move {
                let mut file = tempfile::tempfile()?;
                write(&mut file)?;
                let mut transfer = FileTransfer::from_file(file)?;
                let preview = transfer.preview(&name)?;
                Ok::<_, anyhow::Error>((transfer, preview))
            }).await;
            let _ = this.update(cx, |this, cx| {
                let Some(draft) = this
                    .chats
                    .get_mut(&session)
                    .and_then(|chat| chat.attachments.iter_mut().find(|draft| draft.id == id))
                else {
                    return;
                };
                if !matches!(draft.state, AttachmentState::Reading) {
                    return;
                }
                match result {
                    Ok((transfer, preview)) => {
                        draft.preview = preview;
                        draft.start_file_transfer(transfer);
                        this.advance_drop(id, 0, cx);
                    }
                    Err(err) => draft.state = AttachmentState::Failed(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn write_png(image: Image, output: &mut (impl Write + std::io::Seek)) -> anyhow::Result<()> {
    match image.format {
        ImageFormat::Png => {
            anyhow::ensure!(
                image::guess_format(&image.bytes).ok() == Some(image::ImageFormat::Png),
                tr!("chat-cannot-read-clipboard-image")
            );
            output.write_all(&image.bytes)?;
        }
        ImageFormat::Svg => anyhow::bail!(tr!("chat-unsupported-clipboard-image")),
        format => {
            // The clipboard backends can supply BMP (Windows DIB), TIFF and
            // other raster formats. GPUI enables their image crate codecs.
            let format = image::ImageFormat::from_extension(format.extension())
                .ok_or_else(|| anyhow::anyhow!(tr!("chat-unsupported-clipboard-image")))?;
            let mut reader = image::ImageReader::with_format(Cursor::new(image.bytes), format);
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(128 * 1024 * 1024);
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            reader.limits(limits);
            let bitmap = reader.decode()
                .map_err(|_| anyhow::anyhow!(tr!("chat-cannot-read-clipboard-image")))?;
            bitmap.write_to(output, image::ImageFormat::Png)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_paste_decision_table() {
        use PasteAction::*;

        let paths = [PathBuf::from("screenshot.png")];
        for (has_text, has_image, file_paths, expected) in [
            (false, false, &[][..], PasteText),
            (true, false, &[][..], PasteText),
            (false, true, &[][..], AttachImage),
            (true, true, &[][..], PasteText),
            (false, false, &paths[..], AttachFiles),
            (true, false, &paths[..], AttachFiles),
            (false, true, &paths[..], AttachFiles),
            (true, true, &paths[..], AttachFiles),
        ] {
            assert_eq!(paste_action(has_text, has_image, file_paths), expected);
        }
    }

    #[test]
    fn clipboard_bitmap_is_encoded_as_png() {
        let source = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            2,
            2,
            image::Rgb([42, 123, 182]),
        ));
        let mut bmp = Cursor::new(Vec::new());
        source.write_to(&mut bmp, image::ImageFormat::Bmp).unwrap();
        let mut png = Cursor::new(Vec::new());
        write_png(Image {
            format: ImageFormat::Bmp,
            bytes: bmp.into_inner(),
            id: 0,
        }, &mut png).unwrap();
        let decoded = image::load_from_memory_with_format(png.get_ref(), image::ImageFormat::Png).unwrap();
        assert_eq!(decoded.to_rgb8(), source.to_rgb8());
    }
}
