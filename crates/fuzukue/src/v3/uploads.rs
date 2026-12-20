//! An unsent selection belongs to one desk and one conversation. No upload
//! occurs until the chat request. Inbox metadata comes from the server.
use super::*;
use anyhow::ensure;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_v3::{InboxItem, Upload, UPLOAD_COUNT, UPLOAD_LIMIT};
use gpui_kit::Focusable as _;
use gpui_kit::{ClipboardEntry, ClipboardItem, Image, ImageFormat};
use std::{
    collections::HashSet,
    io::{Cursor, Read},
    sync::Arc,
};

#[derive(Default)]
pub(super) struct Shelf {
    staging: HashMap<String, Vec<Pending>>,
    loading: HashSet<String>,
    pub supported: bool,
    pub items: Vec<InboxItem>,
    pub preview: Option<(String, Preview)>,
    serial: u64,
}
impl Shelf {
    pub(super) fn unsent(&self) -> bool {
        !self.loading.is_empty() || self.staging.values().any(|items| !items.is_empty())
    }
}
pub(super) struct Pending {
    pub upload: Upload,
    pub bytes: usize,
    pub image: Option<Arc<Image>>,
}
pub(super) enum Preview {
    Image(Arc<Image>),
    Text(String),
    Loading,
}

impl Shelf {
    pub fn switch(&mut self) {
        self.supported = false;
        self.items.clear();
        self.preview = None;
        self.serial += 1;
    }
    pub fn rename(&mut self, old: &str, new: &str) {
        if let Some(files) = self.staging.remove(old) {
            self.staging.insert(new.to_owned(), files);
        }
    }
    pub fn close_preview(&mut self) {
        self.preview = None;
        self.serial += 1;
    }
    pub fn pending(&self, file: &str) -> &[Pending] {
        self.staging.get(file).map_or(&[], Vec::as_slice)
    }
    pub fn loading(&self, file: &str) -> bool {
        self.loading.contains(file)
    }
    pub fn accept(&mut self, file: &str, uploads: &[Upload]) {
        if let Some(staged) = self.staging.get_mut(file) {
            staged.retain(|p| !uploads.contains(&p.upload));
        }
    }
    pub fn remove(&mut self, file: &str, i: usize) {
        if let Some(p) = self.staging.get_mut(file) {
            if i < p.len() {
                p.remove(i);
            }
        }
    }
}

enum Source {
    Local(PathBuf),
    Selected(file_dialog::Choice),
    Clipboard(Image),
}

fn thumbnail(data: &[u8]) -> Result<Option<Arc<Image>>> {
    if !matches!(
        image::guess_format(data),
        Ok(image::ImageFormat::Png | image::ImageFormat::Jpeg)
    ) {
        return Ok(None);
    }
    let mut reader = image::ImageReader::new(Cursor::new(data)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    let thumb = reader.decode()?.thumbnail(600, 450);
    let mut out = Cursor::new(vec![]);
    thumb.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(Some(Arc::new(Image::from_bytes(
        ImageFormat::Png,
        out.into_inner(),
    ))))
}

impl Source {
    fn load(self, servers: &file_dialog::Servers, limit: usize) -> Result<Pending> {
        let (name, bytes) = match self {
            Self::Local(path) => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .context(tr!("v3-source-name-error"))?
                    .to_string();
                let meta = path.metadata()?;
                ensure!(meta.is_file(), tr!("v3-choose-source"));
                ensure!(meta.len() <= limit as u64, tr!("v3-file-limit"));
                let mut bytes = vec![];
                std::fs::File::open(path)?
                    .take(limit as u64 + 1)
                    .read_to_end(&mut bytes)?;
                (name, bytes)
            }
            Self::Selected(file_dialog::Choice::Local(p)) => {
                return Self::Local(p.path).load(servers, limit)
            }
            Self::Selected(choice) => {
                let name = choice.name()?;
                let file_dialog::Choice::Server { server, path, .. } = choice else {
                    unreachable!()
                };
                let Reply::Material { bytes } = servers
                    .endpoint(server)?
                    .connection()
                    .call(Request::ReadMaterial { path })?
                else {
                    bail!(tr!("v3-source-read"))
                };
                ensure!(bytes.len() <= limit.div_ceil(3) * 4, tr!("v3-file-limit"));
                (name, STANDARD.decode(bytes)?)
            }
            Self::Clipboard(image) => {
                let mut out = Cursor::new(vec![]);
                chat_ui::write_clipboard_png(image, &mut out)?;
                let bytes = out.into_inner();
                (format!("image-{}.png", &stamp(&bytes)[..8]), bytes)
            }
        };
        ensure!(bytes.len() <= limit, tr!("v3-file-limit"));
        Ok(Pending {
            image: thumbnail(&bytes)?,
            bytes: bytes.len(),
            upload: Upload {
                name,
                data: STANDARD.encode(bytes),
            },
        })
    }
}

impl Desk {
    pub(super) fn attach_from_tree(&mut self, path: String, w: &mut Window, cx: &mut Cx) {
        let file = file_dialog::Choice::Server {
            server: self.servers.current,
            path,
            base: None,
        };
        self.chatting = true;
        self.queue_uploads(vec![Source::Selected(file)], cx);
        w.focus(&self.prompt.read(cx).focus_handle(cx), cx);
    }

    pub(super) fn pick_attachment(&mut self, w: &mut Window, cx: &mut Cx) {
        let file = self.file.clone();
        let picker = file_dialog::material(self.servers.clone(), w, cx);
        cx.spawn_in(w, async move |desk, cx| {
            if let Ok(choice) = picker.await {
                let _ = desk.update_in(cx, |s, w, cx| {
                    if s.file == file && s.dialogue() {
                        s.queue_uploads(vec![Source::Selected(choice)], cx);
                        w.focus(&s.prompt.read(cx).focus_handle(cx), cx);
                    }
                });
            }
        })
        .detach();
    }
    pub(super) fn paste_files(&mut self, item: &ClipboardItem, cx: &mut Cx) -> bool {
        let mut paths = vec![];
        let mut image = None;
        let mut text = false;
        for entry in item.entries() {
            match entry {
                ClipboardEntry::ExternalPaths(p) => paths.extend_from_slice(p.paths()),
                ClipboardEntry::Image(i) => image = Some(i),
                ClipboardEntry::String(s) => text |= !s.text.is_empty(),
            }
        }
        if !paths.is_empty() {
            self.drop_files(&paths, cx);
        } else if let Some(image) = image.filter(|_| !text) {
            self.queue_uploads(vec![Source::Clipboard(image.clone())], cx);
        } else {
            return false;
        }
        true
    }

    pub(super) fn drop_files(&mut self, paths: &[PathBuf], cx: &mut Cx) {
        self.queue_uploads(paths.iter().cloned().map(Source::Local).collect(), cx);
    }
    fn queue_uploads(&mut self, sources: Vec<Source>, cx: &mut Cx) {
        if self.archive.is_some() {
            return;
        }
        let file = self.room_key();
        let staged = self.uploads.pending(&file);
        if sources.len() + staged.len() > UPLOAD_COUNT {
            self.status = tr!("v3-file-limit").into();
            cx.notify();
            return;
        }
        let mut left = UPLOAD_LIMIT - staged.iter().map(|p| p.bytes).sum::<usize>();
        if !self.uploads.loading.insert(file.clone()) {
            self.status = tr!("v3-loading-attachments").into();
            cx.notify();
            return;
        }
        let servers = self.servers.clone();
        cx.notify();
        cx.spawn(async move |desk, cx| {
            let result = smol::unblock(move || {
                sources
                    .into_iter()
                    .map(|src| {
                        let p = src.load(&servers, left)?;
                        left -= p.bytes;
                        Ok(p)
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .await;
            let _ = desk.update(cx, |s, cx| {
                s.uploads.loading.remove(&file);
                match result {
                    Ok(pending) => {
                        let list = s.uploads.staging.entry(file.clone()).or_default();
                        for p in pending {
                            if !list.iter().any(|q| q.upload == p.upload) {
                                list.push(p)
                            }
                        }
                        if s.room_key() == file && s.status == tr!("v3-loading-attachments") {
                            s.status.clear()
                        }
                    }
                    Err(e) => s.status = format!("{} · {e}", tr!("v3-attachment-error")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn preview_attachment(&mut self, item: InboxItem, cx: &mut Cx) {
        self.inbox = "@files".into();
        let request = Request::ReadInbox {
            app_id: if self.archive.is_some() {
                String::new()
            } else {
                self.tab_app().to_owned()
            },
            file: self.file.clone(),
            name: item.name.clone(),
        };
        self.preview_file(item.name, request, Some(item.sha256), cx);
    }

    pub(super) fn preview_tree_file(&mut self, path: String, cx: &mut Cx) {
        self.preview_file(path.clone(), Request::ReadMaterial { path }, None, cx);
    }

    fn preview_file(
        &mut self,
        name: String,
        request: Request,
        expected: Option<String>,
        cx: &mut Cx,
    ) {
        self.uploads.serial += 1;
        let serial = self.uploads.serial;
        self.uploads.preview = Some((name.clone(), Preview::Loading));
        let mut remote = self.config.endpoint.connection();
        cx.notify();
        cx.spawn(async move |desk, cx| {
            let preview = async {
                let (bytes, image) = smol::unblock(move || -> Result<_> {
                    let Reply::Material { bytes } = remote.call(request)? else {
                        bail!(tr!("v3-source-read"))
                    };
                    let limit = if expected.is_some() {
                        UPLOAD_LIMIT
                    } else {
                        20 * 1024 * 1024
                    };
                    ensure!(bytes.len() <= limit.div_ceil(3) * 4, tr!("v3-file-limit"));
                    let bytes = STANDARD.decode(bytes)?;
                    if let Some(hash) = expected {
                        ensure!(stamp(&bytes) == hash, tr!("v3-attachment-error"));
                    }
                    let image = thumbnail(&bytes)?;
                    Ok((bytes, image))
                })
                .await?;
                if let Some(i) = image {
                    return Ok(Preview::Image(i));
                }
                if bytes.starts_with(b"%PDF-") {
                    return materials::imported("file.pdf".into(), bytes)
                        .await
                        .map(|(_, t)| Preview::Text(t));
                }
                match String::from_utf8(bytes) {
                    Ok(text) if !text.contains('\0') => {
                        Ok(Preview::Text(text.chars().take(16384).collect()))
                    }
                    _ => Ok(Preview::Text(tr!("v3-binary").into())),
                }
            }
            .await
            .unwrap_or_else(|e: anyhow::Error| Preview::Text(e.to_string()));
            let _ = desk.update(cx, |s, cx| {
                if s.uploads.serial == serial {
                    s.uploads.preview = Some((name, preview));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
