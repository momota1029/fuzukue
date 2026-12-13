use crate::sizes::touch_button;

use gpui_kit::component::scroll::ScrollableElement as _;
use crate::{unexpected, wire, Client};
use anyhow::{ensure, Context as _, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_server_protocol::{
    Attachment, Request, Response, ATTACHMENT_CHUNK_SIZE, MAX_ATTACHMENT_SIZE,
    MAX_MESSAGE_ATTACHMENTS,
};
use gpui_kit::{
    assets::IconName,
    base::Disableable as _,
    component::{
        button::ButtonVariants as _,
        h_flex, v_flex, ActiveTheme as _,
    },
    div, img,
    prelude::*,
    px, ClipboardEntry, ClipboardItem, Context, Image, ImageFormat, ObjectFit, PathPromptOptions,
    RenderImage,
};
use smol::io::{AsyncRead, AsyncReadExt as _};
use std::{
    io::{BufRead, BufReader, Cursor, Seek},
    net::SocketAddr,
    path::PathBuf,
    sync::Arc,
};

#[derive(Default)]
pub(super) struct Attachments {
    pub(super) pending: Vec<PendingFile>,
    pub(super) inbox: Vec<Attachment>,
    pub(super) github_inbox: Vec<fuzukue_server_protocol::GitHubInboxItem>,
    inbox_request: u64,
    pub(super) github_inbox_request: u64,
}

#[derive(Clone)]
pub(super) struct TranscriptImage {
    render: Arc<RenderImage>,
    width: u32,
    height: u32,
}

fn transcript_image_width(width: u32, height: u32) -> f32 {
    (width as f32).min(320.).min(320. * (width as f32 / height as f32))
}

pub(super) struct PendingFile {
    pub(super) token: u128,
    name: String,
    pub(super) stored: Option<Attachment>,
    thumbnail: Option<Arc<Image>>,
    source: Source,
    pub(super) error: Option<String>,
    uploading: bool,
    reduced_dimensions: Option<(u32, u32)>,
}

impl PendingFile {
    pub(super) fn ready_attachment(&self) -> Option<&Attachment> {
        self.stored.as_ref().filter(|_| !self.uploading)
    }

    fn can_reduce(&self) -> bool {
        !self.uploading && self.source.can_reduce() && match &self.stored {
            Some(file) => file.size > fuzukue_server_protocol::CLAUDE_IMAGE_LIMIT,
            None => self.error.is_some(),
        }
    }
}

#[derive(Clone)]
enum Source {
    Path(PathBuf),
    Clipboard(Image),
}

impl Source {
    fn can_reduce(&self) -> bool {
        match self {
            Self::Clipboard(_) => true,
            Self::Path(path) => path.extension().and_then(|ext| ext.to_str())
                .and_then(image::ImageFormat::from_extension)
                .is_some_and(|format| matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Bmp)),
        }
    }

    fn name(&self) -> String {
        match self {
            Self::Path(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            Self::Clipboard(_) => format!(
                "clipboard-{}.png",
                chrono::Local::now().format("%Y%m%d-%H%M%S")
            ),
        }
    }
}

impl Client {
    pub(super) fn paste_files(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let Some(thread) = self.selected.clone() else {
            return false;
        };
        let mut paths = Vec::new();
        let mut image = None;
        let mut text = false;
        for entry in item.entries() {
            match entry {
                ClipboardEntry::ExternalPaths(entry) => paths.extend_from_slice(entry.paths()),
                ClipboardEntry::Image(entry) => {
                    image.get_or_insert(entry);
                }
                ClipboardEntry::String(entry) => text |= !entry.text.is_empty(),
            }
        }
        // Match the original composer: file lists take precedence, then ordinary text.
        if !paths.is_empty() {
            self.queue_paths(thread, paths, cx);
            true
        } else if let Some(image) = image.filter(|_| !text) {
            self.queue_files(thread, [Source::Clipboard(image.clone())], cx);
            true
        } else {
            false
        }
    }

    pub(super) fn choose_files(&mut self, cx: &mut Context<Self>) {
        let Some(thread) = self.selected.clone() else {
            return;
        };
        let draft = self.drafts.get_mut(&thread).expect("attachment draft");
        if draft.picking_attachments {
            return;
        }
        draft.picking_attachments = true;
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(self.locale.text("fuzukue-client-attach").into()),
        });
        cx.spawn(async move |view, cx| {
            let result = selection.await;
            let _ = view.update(cx, |this, cx| {
                this.drafts.get_mut(&thread).expect("attachment draft").picking_attachments = false;
                match result {
                    Ok(Ok(Some(paths))) => this.queue_paths(thread, paths, cx),
                    Ok(Err(error)) => this.attachment_error(&thread, error.to_string(), cx),
                    _ => {}
                }
            });
        })
        .detach();
    }

    pub(super) fn queue_paths(
        &mut self,
        thread: String,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.queue_files(thread, paths.into_iter().map(Source::Path), cx);
    }

    fn queue_files(
        &mut self,
        thread: String,
        sources: impl IntoIterator<Item = Source>,
        cx: &mut Context<Self>,
    ) {
        let draft = self.drafts.get_mut(&thread).expect("attachment draft");
        if draft.post.as_ref().is_some_and(|post| post.sending) {
            return;
        }
        draft.error = None;
        let room = MAX_MESSAGE_ATTACHMENTS - draft.attachments.pending.len();
        let mut sources = sources.into_iter();
        let queued = sources
            .by_ref()
            .take(room)
            .map(|source| {
                let name = source.name();
                let token = rand::random();
                draft.attachments.pending.push(PendingFile {
                    token,
                    name: name.clone(),
                    stored: None,
                    thumbnail: None,
                    source: source.clone(),
                    error: None,
                    uploading: true,
                    reduced_dimensions: None,
                });
                (token, name, source)
            })
            .collect::<Vec<_>>();
        if sources.next().is_some() {
            draft.error = Some(self.locale.text("fuzukue-client-attachment-count").into());
        }
        if queued.is_empty() {
            cx.notify();
            return;
        }
        self.upload_files(thread, queued, false, cx);
    }

    fn retry_file(&mut self, thread: String, token: u128, reduce: bool, cx: &mut Context<Self>) {
        let draft = self.drafts.get_mut(&thread).expect("attachment draft");
        if draft.post.as_ref().is_some_and(|post| post.sending) {
            return;
        }
        let Some(file) = draft.attachments.pending.iter_mut().find(|file| file.token == token) else {
            return;
        };
        let allowed = if reduce {
            file.can_reduce()
        } else {
            !file.uploading && file.stored.is_none() && file.error.is_some()
        };
        if !allowed {
            return;
        }
        file.error = None;
        file.uploading = true;
        let queued = vec![(token, file.name.clone(), file.source.clone())];
        self.upload_files(thread, queued, reduce, cx);
    }

    fn upload_files(
        &mut self,
        thread: String,
        queued: Vec<(u128, String, Source)>,
        reduce: bool,
        cx: &mut Context<Self>,
    ) {
        let address = self.address;
        let locale = self.locale.clone();
        cx.spawn(async move |view, cx| {
            for (token, name, source) in queued {
                let result = if reduce {
                    send_reduced_image(address, &thread, &name, source).await
                } else {
                    send_file(address, &thread, name, source, &locale).await
                        .map(|(stored, thumbnail)| (stored, thumbnail, None))
                };
                let _ = view.update(cx, |this, cx| {
                    let draft = this.drafts.get_mut(&thread).expect("attachment draft");
                    if let Some(file) = draft.attachments.pending.iter_mut().find(|file| file.token == token) {
                        file.uploading = false;
                        match result {
                            Ok((stored, thumbnail, dimensions)) => {
                                file.stored = Some(stored);
                                file.thumbnail = thumbnail;
                                file.reduced_dimensions = dimensions;
                            }
                            Err(error) => file.error = Some(format!("{error:#}")),
                        }
                    }
                    if this.right_area == Some(super::RightArea::Inbox) && this.selected.as_deref() == Some(&thread) {
                        this.refresh_inbox(&thread, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn attachment_error(&mut self, thread: &str, error: String, cx: &mut Context<Self>) {
        if let Some(draft) = self.drafts.get_mut(thread) {
            draft.error = Some(error);
            cx.notify();
        }
    }

    pub(super) fn refresh_inbox(&mut self, thread: &str, cx: &mut Context<Self>) {
        self.refresh_github_inbox(thread, cx);
        let inbox = &mut self
            .drafts
            .get_mut(thread)
            .expect("inbox draft")
            .attachments;
        inbox.inbox_request += 1;
        let request_id = inbox.inbox_request;
        let address = self.address;
        let thread_id = thread.to_owned();
        cx.spawn(async move |view, cx| {
            let files = Request::ListAttachments { thread_id: thread_id.clone() };
            let response = wire::command(address, &files).await;
            let _ = view.update(cx, |this, cx| {
                let Some(draft) = this.drafts.get_mut(&thread_id) else { return };
                if draft.attachments.inbox_request != request_id {
                    return;
                }
                match response {
                    Ok(Response::Attachments { attachments }) => {
                        draft.attachments.inbox = attachments
                    }
                    Ok(response) => draft.error = Some(unexpected(response).to_string()),
                    Err(error) => draft.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_inbox_file(&mut self, file: Attachment, cx: &mut Context<Self>) {
        let address = self.address;
        cx.spawn(async move |view, cx| {
            let Attachment { id, thread_id, .. } = file;
            let response = wire::command(
                address,
                &Request::RemoveAttachment {
                    thread_id: thread_id.clone(),
                    attachment_id: id.clone(),
                },
            )
            .await;
            let _ = view.update(cx, |this, cx| match response {
                Ok(Response::AttachmentRemoved) => {
                    let attachments = &mut this
                        .drafts
                        .get_mut(&thread_id)
                        .expect("inbox draft")
                        .attachments;
                    attachments
                        .pending
                        .retain(|entry| entry.stored.as_ref().is_none_or(|stored| stored.id != id));
                    this.refresh_inbox(&thread_id, cx);
                }
                Ok(response) => {
                    this.attachment_error(&thread_id, unexpected(response).to_string(), cx)
                }
                Err(error) => this.attachment_error(&thread_id, error.to_string(), cx),
            });
        })
        .detach();
    }

    pub(super) fn load_transcript_images(&mut self, files: Vec<Attachment>, cx: &mut Context<Self>) {
        let files = files
            .into_iter()
            .filter(|file| file.is_image())
            .filter_map(|file| {
                use std::collections::hash_map::Entry;
                if let Entry::Vacant(entry) = self.attachment_images.entry(file.id.clone()) {
                    entry.insert(None);
                    Some(file)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        if files.is_empty() {
            return;
        }
        let address = self.address;
        cx.spawn(async move |view, cx| {
            for file in files {
                let mut data = Vec::new();
                let preview = match receive_file(address, &file, |chunk| {
                    data.extend_from_slice(chunk);
                    Ok(())
                })
                .await
                {
                    Ok(()) => smol::unblock(move || {
                        let image = decode_image(Cursor::new(data))?;
                        Ok::<_, anyhow::Error>(TranscriptImage {
                            width: image.width(),
                            height: image.height(),
                            render: crate::image_render::from_rgba(image.into_rgba8()),
                        })
                    })
                        .await
                        .ok(),
                    Err(_) => None,
                };
                let _ = view.update(cx, |this, cx| {
                    if let Some(image) = preview {
                        if let Some(transcript) = &this.transcript {
                            for (row, line) in transcript.lines.iter().enumerate() {
                                if line.attachments.iter().any(|attachment| attachment.id == file.id) {
                                    this.scroll.remeasure_items(row..row + 1);
                                }
                            }
                        }
                        this.attachment_images.insert(file.id, Some(image));
                        cx.notify();
                    } else {
                        this.attachment_images.remove(&file.id);
                    }
                });
            }
        })
        .detach();
    }

    fn open_attachment(&mut self, file: Attachment, cx: &mut Context<Self>) {
        let address = self.address;
        cx.spawn(async move |view, cx| {
            let result = open_file(address, &file).await;
            let _ = view.update(cx, |this, cx| match result {
                Ok(dir) => this.opened_attachments.push(dir),
                Err(error) => this.attachment_error(&file.thread_id, error.to_string(), cx),
            });
        })
        .detach();
    }

    pub(super) fn message_files(
        &self,
        files: &[Attachment],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let open = self.locale.text("fuzukue-client-open-attachment");
        v_flex().w_full().min_w_0().gap(crate::sizes::TARGET_GAP).children(files.iter().map(|file| {
            let id = format!("message-attachment-{}", file.id);
            let image = self
                .attachment_images
                .get(&file.id)
                .and_then(|image| image.clone());
            let item = file.clone();
            div()
                .id(id)
                .flex().flex_col().justify_center()
                .min_h(crate::sizes::ROW_HEIGHT)
                .w_full()
                .min_w_0()
                .cursor_pointer()
                .children(image.map(|image| {
                    div()
                        .id(format!("message-attachment-image-{}", file.id))
                        .relative()
                        .w(px(transcript_image_width(image.width, image.height)))
                        .max_w_full()
                        .aspect_ratio(image.width as f32 / image.height as f32)
                        .rounded_sm()
                        .overflow_hidden()
                        .child(
                            img(image.render)
                                .absolute()
                                .inset_0()
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        )
                }))
                .child(div().text_sm().child(file.name.clone()))
                .aria_label(format!("{open} {}", file.name))
                .on_click(cx.listener(move |this, _, _, cx| this.open_attachment(item.clone(), cx)))
        }))
    }

    pub(super) fn pending_files(&self, thread: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = &self.drafts[thread];
        let locked = draft.post.as_ref().is_some_and(|post| post.sending);
        let uploading = self.locale.text("fuzukue-client-uploading");
        let remove = self.locale.text("fuzukue-client-remove-attachment");
        let border = cx.theme().border;
        let danger = cx.theme().danger;
        let retry = self.locale.text("fuzukue-client-retry-attachment");
        let reduce = self.locale.text("fuzukue-client-reduce-attachment");
        h_flex()
            .gap_2()
            .flex_wrap()
            .children(draft.attachments.pending.iter().map(|file| {
                let thread = thread.to_owned();
                let retry_thread = thread.clone();
                let reduce_thread = thread.clone();
                let token = file.token;
                let claude_limit = self.chat_image_limit;
                let warning = file.stored.as_ref().and_then(|stored| {
                    claude_attachment_warning(stored, claude_limit, &self.locale)
                });
                h_flex()
                    .gap(crate::sizes::TARGET_GAP)
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .children(file.thumbnail.clone().map(|image| preview(image, 40., 34.)))
                    .child(
                        div()
                            .max_w(px(170.))
                            .truncate()
                            .text_sm()
                            .child(file.stored.as_ref().map_or_else(|| file.name.clone(), |stored| stored.name.clone())),
                    )
                    .children(file.reduced_dimensions.zip(file.stored.as_ref()).map(|((width, height), stored)| {
                        div().text_xs().child(format!("{width} × {height} · {}", size_label(stored.size)))
                    }))
                    .when(file.uploading, |row| {
                        row.child(div().text_xs().child(uploading))
                    })
                    .children(file.error.as_ref().map(|error| {
                        div().max_w(px(300.)).text_xs().text_color(danger).child(error.clone())
                    }))
                    .children(warning.map(|warning| div().max_w(px(300.)).text_xs().child(warning)))
                    .when(file.error.is_some() && file.stored.is_none(), |row| row.child(
                        touch_button(format!("retry-attachment-{token}"))
                            .label(retry)
                            .ghost()
                            .disabled(locked)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.retry_file(retry_thread.clone(), token, false, cx);
                            })),
                    ))
                    .when(file.can_reduce(), |row| row.child(
                        touch_button(format!("reduce-attachment-{token}"))
                            .label(reduce)
                            .ghost()
                            .disabled(locked)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.retry_file(reduce_thread.clone(), token, true, cx);
                            })),
                    ))
                    .child(
                        touch_button(format!("detach-{token}"))
                            .icon(IconName::Close)
                            .ghost()
                            .accessibility_label(remove)
                            .tooltip(remove)
                            .disabled(locked)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.drafts
                                    .get_mut(&thread)
                                    .expect("attachment draft")
                                    .attachments
                                    .pending
                                    .retain(|file| file.token != token);
                                cx.notify();
                            })),
                    )
            }))
    }

    pub(super) fn inbox_panel(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let draft = self.drafts.get(self.selected.as_ref()?)?;
        let generated = self.transcript.as_ref().map_or(&[][..], |t| t.generated_documents.as_slice());
        let muted = cx.theme().muted_foreground;
        let open = self.locale.text("fuzukue-client-open-attachment");
        let remove = self.locale.text("fuzukue-client-remove-attachment");
        Some(
            v_flex()
                .id("attachment-inbox")
                .h_full()
                .overflow_y_scrollbar().id("attachment-inbox")
                .px_3()
                .py_2()
                .gap(crate::sizes::TARGET_GAP)
                .when(draft.attachments.inbox.is_empty() && draft.attachments.github_inbox.is_empty() && generated.is_empty(), |panel| {
                    panel.child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(self.locale.text("fuzukue-client-inbox-empty")),
                    )
                })
                .children(self.github_inbox_rows(&draft.attachments.github_inbox, cx))
                .children(generated.iter().map(|document| {
                    let id = document.id.clone();
                    touch_button(format!("inbox-generated-{id}")).ghost()
                        .label(document.display_name.clone())
                        .tooltip(document.locator.relative_path.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_document_id(id.clone(), window, cx);
                        }))
                }))
                .children(draft.attachments.inbox.iter().map(|file| {
                    let to_open = file.clone();
                    let to_remove = file.clone();
                    let date = chrono::DateTime::from_timestamp(file.uploaded_at as i64, 0)
                        .map(|time| {
                            time.with_timezone(&chrono::Local)
                                .format("%Y-%m-%d %H:%M")
                                .to_string()
                        })
                        .unwrap_or_default();
                    h_flex()
                        .gap_2()
                        .child(
                            touch_button(format!("open-{}", file.id))
                                .label(file.name.clone())
                                .ghost()
                                .accessibility_label(format!("{open} {}", file.name))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_attachment(to_open.clone(), cx)
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .child(format!(
                                    "{} · {} · {date}",
                                    file.media_type,
                                    size_label(file.size)
                                )),
                        )
                        .child(
                            touch_button(format!("remove-{}", file.id))
                                .icon(IconName::Close)
                                .ghost()
                                .accessibility_label(format!("{remove} {}", file.name))
                                .tooltip(remove)
                                .disabled(draft.post.as_ref().is_some_and(|post| post.sending))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_inbox_file(to_remove.clone(), cx)
                                })),
                        )
                })),
        )
    }
}

fn preview(image: Arc<Image>, width: f32, height: f32) -> impl IntoElement {
    img(image)
        .w(px(width))
        .h(px(height))
        .object_fit(ObjectFit::Contain)
        .rounded_sm()
}

fn size_label(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MiB", bytes as f64 / (1024. * 1024.))
    }
}

async fn send_file(
    address: SocketAddr,
    thread: &str,
    name: String,
    source: Source,
    locale: &fuzukue_i18n::Locale,
) -> Result<(Attachment, Option<Arc<Image>>)> {
    match source {
        Source::Path(path) => {
            let mut file = smol::fs::File::open(&path).await?;
            let metadata = file.metadata().await?;
            ensure!(metadata.is_file(), "Select a file");
            check_upload_size(metadata.len(), locale)?;
            let mut header = vec![0; metadata.len().min(32) as usize];
            file.read_exact(&mut header).await?;
            let media_type = media_type(&name, &header);
            let file = upload(
                address,
                thread,
                name,
                media_type,
                metadata.len(),
                header.as_slice().chain(file),
            )
            .await?;
            let preview = if file.is_image() {
                smol::unblock(move || thumbnail(BufReader::new(std::fs::File::open(path)?)))
                    .await
                    .ok()
            } else {
                None
            };
            Ok((file, preview))
        }
        Source::Clipboard(image) => {
            let png = smol::unblock(move || {
                let mut out = Cursor::new(Vec::new());
                crate::chat_ui::write_clipboard_png(image, &mut out)?;
                Ok::<_, anyhow::Error>(out.into_inner())
            })
            .await?;
            check_upload_size(png.len() as u64, locale)?;
            let file = upload(
                address,
                thread,
                name,
                "image/png",
                png.len() as u64,
                png.as_slice(),
            )
            .await?;
            let preview = smol::unblock(move || thumbnail(Cursor::new(png)))
                .await
                .ok();
            Ok((file, preview))
        }
    }
}

fn claude_attachment_warning(
    file: &Attachment,
    limit: Option<u64>,
    locale: &fuzukue_i18n::Locale,
) -> Option<String> {
    let limit = limit?;
    if !file.media_type.starts_with("image/") {
        return None;
    }
    if !file.is_image() {
        return Some(locale.text("fuzukue-client-claude-image-format").to_owned());
    }
    if file.size > limit {
        let mut args = fuzukue_i18n::FluentArgs::new();
        args.set("limit", format!("{} MiB", limit / (1024 * 1024)));
        return Some(locale.format("fuzukue-client-claude-image-size", &args));
    }
    None
}

fn check_upload_size(size: u64, locale: &fuzukue_i18n::Locale) -> Result<()> {
    if size > MAX_ATTACHMENT_SIZE {
        let mut args = fuzukue_i18n::FluentArgs::new();
        args.set("size", format!("{size} B"));
        args.set("limit", format!("{} MiB", MAX_ATTACHMENT_SIZE / (1024 * 1024)));
        anyhow::bail!("{}", locale.format("fuzukue-client-attachment-too-large", &args));
    }
    Ok(())
}

fn media_type(name: &str, header: &[u8]) -> &'static str {
    match image::guess_format(header).ok() {
        Some(image::ImageFormat::Png) => "image/png",
        Some(image::ImageFormat::Jpeg) => "image/jpeg",
        Some(image::ImageFormat::Gif) => "image/gif",
        Some(image::ImageFormat::WebP) => "image/webp",
        _ => match mime_guess::from_path(name).first_raw() {
            Some("image/png" | "image/jpeg" | "image/gif" | "image/webp") | None => {
                "application/octet-stream"
            }
            Some(media_type) => media_type,
        },
    }
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
pub(super) async fn profile_transfer(address: SocketAddr, thread: &str) -> Result<()> {
    use std::time::Instant;
    let bytes: Vec<_> = (0..4 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
    let start = Instant::now();
    let file = upload(address, thread, "test.bin".into(), "application/octet-stream",
        bytes.len() as u64, bytes.as_slice()).await?;
    let upload_ms = start.elapsed().as_millis();
    let mut received = Vec::new();
    let start = Instant::now();
    receive_file(address, &file, |chunk| {
        received.extend_from_slice(chunk);
        Ok(())
    }).await?;
    let download_ms = start.elapsed().as_millis();
    ensure!(received == bytes, "Attachment content changed during transfer");
    eprintln!("attachment_transfer bytes={} upload_ms={upload_ms} download_ms={download_ms}", bytes.len());
    Ok(())
}

// Bound queued attachment payloads to 3 MiB before base64. Never send
// FinishAttachment until all chunk receipts have been checked.
const TRANSFER_WINDOW: usize = 8;

async fn upload(
    address: SocketAddr,
    thread: &str,
    name: String,
    media_type: &str,
    size: u64,
    mut reader: impl AsyncRead + Unpin,
) -> Result<Attachment> {
    let mut connection = wire::Connection::open(
        address,
        &Request::BeginAttachment {
            thread_id: thread.to_owned(),
            name,
            media_type: media_type.into(),
            size,
        },
    )
    .await?;
    match connection.bounded_receive().await? {
        Response::AttachmentUploadReady => {}
        response => return Err(unexpected(response)),
    }
    let mut bytes = vec![0; ATTACHMENT_CHUNK_SIZE];
    let mut remaining = size;
    let mut pending = 0;
    while remaining > 0 {
        let chunk = &mut bytes[..remaining.min(ATTACHMENT_CHUNK_SIZE as u64) as usize];
        reader.read_exact(chunk).await?;
        connection.send(&Request::AppendAttachment { data: STANDARD.encode(&*chunk) }).await?;
        pending += 1;
        remaining -= chunk.len() as u64;
        while pending >= TRANSFER_WINDOW || (remaining == 0 && pending > 0) {
            match connection.bounded_receive().await? {
                Response::AttachmentChunkAccepted => pending -= 1,
                response => return Err(unexpected(response)),
            }
        }
    }
    match connection.exchange(&Request::FinishAttachment).await? {
        Response::AttachmentStored { attachment } => Ok(attachment),
        response => Err(unexpected(response)),
    }
}

async fn receive_file(
    address: SocketAddr,
    file: &Attachment,
    mut write: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let request = |offset| Request::ReadAttachment {
        thread_id: file.thread_id.clone(),
        attachment_id: file.id.clone(),
        offset,
    };
    let mut connection = wire::Connection::connect(address).await?;
    let mut requested = 0;
    let mut window = TRANSFER_WINDOW;
    let mut received = 0;
    loop {
        while requested == received || (requested < file.size
            && requested - received < (window * ATTACHMENT_CHUNK_SIZE) as u64)
        {
            connection.send(&request(requested)).await?;
            requested += ATTACHMENT_CHUNK_SIZE as u64;
        }
        let response = connection.bounded_receive().await?;
        let Response::AttachmentChunk { data, end } = response else {
            return Err(unexpected(response));
        };
        ensure!(
            data.len() <= 4 * ATTACHMENT_CHUNK_SIZE / 3,
            "Invalid attachment frame"
        );
        let bytes = STANDARD.decode(data)?;
        received += bytes.len() as u64;
        ensure!(
            received <= file.size && (end == (received == file.size)),
            "Invalid attachment length"
        );
        write(&bytes)?;
        if end {
            return Ok(());
        }
        ensure!(!bytes.is_empty(), "Empty attachment frame");
        if bytes.len() < ATTACHMENT_CHUNK_SIZE {
            // A legacy peer can return short non-final chunks. Discard any
            // speculative offsets and resume sequentially from the actual end.
            if window > 1 {
                connection = wire::Connection::connect(address).await?;
                window = 1;
            }
            requested = received;
        }
    }
}

async fn send_reduced_image(
    address: SocketAddr,
    thread: &str,
    name: &str,
    source: Source,
) -> Result<(Attachment, Option<Arc<Image>>, Option<(u32, u32)>)> {
    let (png, dimensions) = smol::unblock(move || {
        let image = match source {
            Source::Path(path) => decode_image(BufReader::new(std::fs::File::open(path)?))?,
            Source::Clipboard(image) => decode_image(Cursor::new(image.bytes))?,
        };
        reduced_png(image, fuzukue_server_protocol::CLAUDE_IMAGE_LIMIT)
    })
    .await
    .context("Could not reduce image")?;
    let stem = std::path::Path::new(name).file_stem().and_then(|stem| stem.to_str()).unwrap_or("image");
    let file = upload(
        address, thread, format!("{stem}-reduced.png"), "image/png", png.len() as u64, png.as_slice(),
    ).await?;
    let preview = smol::unblock(move || thumbnail(Cursor::new(png))).await.ok();
    Ok((file, preview, Some(dimensions)))
}

fn reduced_png(mut image: image::DynamicImage, limit: u64) -> Result<(Vec<u8>, (u32, u32))> {
    // Re-encoding can remove enough metadata to fit at the original dimensions.
    loop {
        let dimensions = (image.width(), image.height());
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png)?;
        if out.get_ref().len() as u64 <= limit {
            return Ok((out.into_inner(), dimensions));
        }
        ensure!(dimensions != (1, 1), "Even the smallest PNG exceeds the limit");
        image = image.thumbnail((dimensions.0 * 3 / 4).max(1), (dimensions.1 * 3 / 4).max(1));
    }
}

fn decode_image(input: impl BufRead + Seek) -> Result<image::DynamicImage> {
    let mut reader = image::ImageReader::new(input).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    Ok(reader.decode()?)
}

fn thumbnail(input: impl BufRead + Seek) -> Result<Arc<Image>> {
    let image = decode_image(input)?.thumbnail(560, 400);
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(Arc::new(Image::from_bytes(
        ImageFormat::Png,
        out.into_inner(),
    )))
}

async fn open_file(address: SocketAddr, file: &Attachment) -> Result<tempfile::TempDir> {
    use std::io::Write as _;
    let dir = tempfile::Builder::new()
        .prefix("fuzukue-attachment-")
        .tempdir()?;
    let name: String = file
        .name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let name = name.trim_end_matches([' ', '.']);
    let name = if name.is_empty() || name.len() > 240 {
        "attachment"
    } else {
        name
    };
    let path = dir.path().join(format!("file-{name}"));
    let mut output = std::fs::File::create_new(&path)?;
    receive_file(address, file, |chunk| Ok(output.write_all(chunk)?)).await?;
    output.flush()?;
    drop(output);
    smol::unblock(move || open_local(path))
        .await
        .context("Opening attachment")?;
    Ok(dir)
}

#[cfg(not(windows))]
fn open_local(path: PathBuf) -> Result<()> {
    Ok(open::that_detached(path)?)
}

#[cfg(windows)]
fn open_local(path: PathBuf) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        core::PCWSTR,
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // The argument points to a NUL-terminated path for the duration of the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    ensure!(
        result.0 as isize > 32,
        "Windows could not open the attachment"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_server_protocol::CLAUDE_IMAGE_LIMIT;

    #[test]
    fn transcript_image_width_preserves_native_size_and_caps_height() {
        assert_eq!(transcript_image_width(64, 32), 64.);
        assert_eq!(transcript_image_width(600, 1200), 160.);
        assert_eq!(transcript_image_width(1200, 600), 320.);
    }

    #[test]
    fn reduction_respects_byte_limit_and_preserves_aspect_ratio() {
        use rand::{RngExt as _, SeedableRng as _};

        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let image = image::RgbImage::from_fn(128, 64, |_, _| image::Rgb(rng.random()));
        let (png, (width, height)) = reduced_png(image.into(), 2048).unwrap();
        assert!(png.len() <= 2048);
        assert!(width < 128 && height < 64);
        assert!(width.abs_diff(height * 2) <= 2);
        let decoded = image::load_from_memory(&png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (width, height));
    }

    #[test]
    fn warns_about_claude_path_only_attachments() {
        let locale = fuzukue_i18n::Locale::JAPANESE;
        let limit = Some(CLAUDE_IMAGE_LIMIT);
        let mut file = Attachment {
            id: "fixture".into(),
            thread_id: "thread".into(),
            name: "screen.png".into(),
            media_type: "image/png".into(),
            size: CLAUDE_IMAGE_LIMIT,
            uploaded_at: 0,
        };
        assert!(claude_attachment_warning(&file, limit, &locale).is_none());
        file.size += 1;
        assert!(claude_attachment_warning(&file, limit, &locale).unwrap().contains("5 MiB"));
        assert!(claude_attachment_warning(&file, None, &locale).is_none());
        file.media_type = "image/bmp".into();
        assert!(claude_attachment_warning(&file, limit, &locale).unwrap().contains("形式"));
        file.media_type = "text/plain".into();
        assert!(claude_attachment_warning(&file, limit, &locale).is_none());
    }
}
