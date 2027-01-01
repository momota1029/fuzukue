//! Per-document reading list. A selection pins the edition, not the cursor.
//! A local import remains a private preview until an explicit chat request.
use super::file_dialog::{self, Choice, Servers};
use crate::appearance::rgb;
use anyhow::{bail, ensure, Context as _, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_v3::{stamp, Files, Reply, Request, Selection};
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Editor, EditorState},
        v_flex,
    },
    div,
    prelude::*,
    px, AnyElement, Context, Entity, Window,
};
use std::{collections::BTreeMap, path::PathBuf, process::Stdio, time::Duration};

const MAX_FILE: usize = 1024 * 1024;
const MAX_PDF: usize = 32 * MAX_FILE;
const MAX_SHARED: usize = 20 * MAX_FILE;
const MAX_TOTAL: usize = 4 * MAX_FILE;
const GREEN: u32 = 0x126759;
const MUTED: u32 = 0x657876;
const RULE: u32 = 0xe1e8e5;
const RED: u32 = 0xa2372b;

struct Text {
    pdf: Option<String>,
    source: String,
    sha: String,
}
impl Text {
    fn new(source: String) -> Self {
        Self {
            sha: stamp(&source),
            pdf: None,
            source,
        }
    }
}

struct Pin {
    sha: String,
    bytes: Option<[usize; 2]>,
    local: bool,
}

#[derive(Default)]
struct Shelf {
    folder: BTreeMap<String, Text>,
    local: BTreeMap<String, Text>,
    pins: BTreeMap<String, Pin>,
}

impl Shelf {
    fn text(&self, name: &str) -> Option<&Text> {
        self.local.get(name).or_else(|| self.folder.get(name))
    }
    fn add(&mut self, name: String, text: String) -> Result<()> {
        self.add_import(name, text, None)
    }
    fn add_import(&mut self, name: String, text: String, pdf: Option<String>) -> Result<()> {
        ensure!(
            self.text(&name).is_none() && !self.pins.contains_key(&name),
            tr!("v3-material-exists")
        );
        let Self { local, .. } = self;
        ensure!(
            local.len() < 64
                && local.values().map(|s| s.source.len()).sum::<usize>() + text.len() <= MAX_TOTAL,
            tr!("v3-open-limit")
        );
        local.insert(
            name,
            Text {
                pdf,
                ..Text::new(text)
            },
        );
        Ok(())
    }
    fn resolve<'a>(&'a self, name: &str, pin: &Pin) -> Result<&'a str> {
        ensure!(
            !pin.local || !self.folder.contains_key(name),
            tr!("v3-material-in-folder")
        );
        let doc = if pin.local {
            self.local.get(name)
        } else {
            self.folder.get(name)
        };
        let text = doc
            .filter(|doc| doc.sha == pin.sha)
            .context(tr!("v3-source-changed"))?;
        let excerpt = match pin.bytes {
            Some([a, b]) => text.source.get(a..b).context(tr!("v3-selection-invalid"))?,
            None => text.source.as_str(),
        };
        ensure!(
            !excerpt.is_empty() && excerpt.len() <= MAX_FILE,
            tr!("v3-selection-limit")
        );
        Ok(excerpt)
    }
    fn pin(&mut self, name: &str, bytes: Option<[usize; 2]>) -> Result<()> {
        let pin = Pin {
            local: self.local.contains_key(name),
            sha: self
                .text(name)
                .context(tr!("v3-source-missing"))?
                .sha
                .clone(),
            bytes,
        };
        self.resolve(name, &pin)?;
        self.pins.insert(name.to_owned(), pin);
        Ok(())
    }
    fn selection(&self) -> Result<Vec<Selection>> {
        ensure!(self.pins.len() <= 64, tr!("v3-count-limit"));
        let mut total = 0;
        self.pins
            .iter()
            .map(|(name, pin)| {
                let text = self
                    .resolve(name, pin)
                    .map_err(|e| anyhow::anyhow!("「{name}」　{e}"))?;
                total += text.len();
                ensure!(total <= MAX_TOTAL, tr!("v3-total-limit"));
                // Never send a local path or unselected bytes. The remote resolver
                // hashes the actual attachment, which is the excerpt in this case.
                let (sha256, bytes, attachment) = if pin.local {
                    (stamp(text), None, Some(text.to_owned()))
                } else {
                    (pin.sha.clone(), pin.bytes, None)
                };
                Ok(Selection {
                    name: name.clone(),
                    sha256,
                    bytes,
                    attachment,
                })
            })
            .collect()
    }
}

async fn pdf_text(bytes: Vec<u8>) -> Result<Vec<u8>> {
    use smol::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut command = std::process::Command::new("pdftotext");
    command.args(["-enc", "UTF-8", "-", "-"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = smol::process::Command::from(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context(tr!("v3-pdf-tool"))?;
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let convert = async move {
        let write = async move {
            input.write_all(&bytes).await?;
            input.close().await
        };
        let mut data = Vec::new();
        smol::future::try_zip(
            write,
            output.take(MAX_FILE as u64 + 1).read_to_end(&mut data),
        )
        .await?;
        ensure!(data.len() <= MAX_FILE, tr!("v3-extract-limit"));
        ensure!(child.status().await?.success(), tr!("v3-pdf-error"));
        Ok(data)
    };
    smol::future::race(convert, async {
        smol::Timer::after(Duration::from_secs(15)).await;
        bail!(tr!("v3-pdf-timeout"))
    })
    .await
}

// Poppler ends each physical page with a form feed, including blank pages.
// Keep the markers in the preview so a quoted range is sent byte for byte.
fn numbered_pages(text: &str) -> Result<String> {
    use std::fmt::Write;
    ensure!(!text.trim().is_empty(), tr!("v3-pdf-empty"));
    let mut pages = String::new();
    for (i, page) in text.split_terminator('\x0c').enumerate() {
        if i != 0 {
            pages.push_str("\n\n");
        }
        writeln!(pages, "[PDF p. {}]", i + 1)?;
        pages.push_str(page.trim_end_matches(['\r', '\n']));
        ensure!(pages.len() <= MAX_FILE, tr!("v3-page-limit"));
    }
    Ok(pages)
}

#[cfg(test)]
async fn read_file(path: PathBuf) -> Result<(String, String)> {
    read_version(path).await.map(|(name, text, _)| (name, text))
}

async fn read_version(path: PathBuf) -> Result<(String, String, Option<String>)> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context(tr!("v3-source-name-error"))?
        .to_owned();
    let is_pdf = name.to_ascii_lowercase().ends_with(".pdf");
    let limit = if is_pdf { MAX_PDF } else { MAX_FILE };
    let bytes = smol::unblock(move || -> Result<Vec<u8>> {
        use std::io::Read;
        let meta = path.metadata()?;
        ensure!(meta.is_file(), tr!("v3-choose-source"));
        let too_large = tr!("v3-source-limits");
        ensure!(meta.len() <= limit as u64, too_large);
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= limit, too_large);
        Ok(bytes)
    })
    .await?;
    with_version(name, bytes).await
}

async fn with_version(name: String, bytes: Vec<u8>) -> Result<(String, String, Option<String>)> {
    let pdf = name
        .to_ascii_lowercase()
        .ends_with(".pdf")
        .then(|| stamp(&bytes));
    let (name, text) = imported(name, bytes).await?;
    Ok((name, text, pdf))
}

async fn read_import(choice: Choice, servers: Servers) -> Result<(String, String, Option<String>)> {
    let name = choice.name()?;
    match choice {
        Choice::Local(file) => read_version(file.path).await,
        Choice::Server { server, path, .. } => {
            let bytes = smol::unblock(move || -> Result<_> {
                let Reply::Material { bytes } = servers
                    .endpoint(server)?
                    .connection()
                    .call(Request::ReadMaterial { path })?
                else {
                    bail!(tr!("v3-source-read"))
                };
                ensure!(
                    bytes.len() <= MAX_SHARED.div_ceil(3) * 4,
                    tr!("v3-source-server-limit")
                );
                let data = STANDARD.decode(bytes)?;
                ensure!(data.len() <= MAX_SHARED, tr!("v3-source-server-limit"));
                Ok(data)
            })
            .await?;
            with_version(name, bytes).await
        }
    }
}

pub(super) async fn imported(name: String, bytes: Vec<u8>) -> Result<(String, String)> {
    ensure!(
        name.len() <= 512 && !name.contains(['/', '\\']) && !name.chars().any(char::is_control),
        tr!("v3-source-name-invalid")
    );
    let is_pdf = name.to_ascii_lowercase().ends_with(".pdf");
    ensure!(is_pdf || bytes.len() <= MAX_FILE, tr!("v3-text-limit"));
    let data = if is_pdf {
        pdf_text(bytes).await?
    } else {
        bytes
    };
    let text = String::from_utf8(data).context(tr!("v3-source-type"))?;
    ensure!(
        !text.trim().is_empty() && !text.contains('\0'),
        tr!("v3-empty-text")
    );
    Ok((name, if is_pdf { numbered_pages(&text)? } else { text }))
}

pub struct Materials {
    servers: Servers,
    shelf: Shelf,
    opened: Option<(String, Entity<EditorState>)>,
    loading: bool,
    error: Option<String>,
}

impl Materials {
    pub(super) fn update_servers(&mut self, servers: Servers) {
        self.servers = servers;
    }

    pub fn new(servers: Servers) -> Self {
        Self {
            servers,
            shelf: Shelf::default(),
            opened: None,
            loading: false,
            error: None,
        }
    }
    /// Freeze selected excerpts, not the source directory or unrelated notes.
    pub(super) fn transfer(&self, manuscript: String) -> Result<Vec<(String, String)>> {
        self.shelf.selection()?;
        let mut incoming = Shelf::default();
        let mut name = "reading.yu".to_string();
        for i in 1..=65 {
            if !self.shelf.pins.contains_key(&name) {
                break;
            }
            name = format!("reading-{i}.yu");
        }
        incoming.add(name.clone(), manuscript)?;
        incoming.pin(&name, None)?;
        for (name, pin) in &self.shelf.pins {
            incoming.add(name.clone(), self.shelf.resolve(name, pin)?.to_owned())?;
            incoming.pin(name, None)?;
        }
        incoming.selection()?;
        Ok(incoming
            .local
            .into_iter()
            .map(|(name, t)| (name, t.source))
            .collect())
    }
    pub(super) fn receive(
        &mut self,
        items: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let mut incoming = Shelf::default();
        for (name, source) in items {
            incoming.add(name.clone(), source)?;
            incoming.pin(&name, None)?;
        }
        incoming.selection()?;
        self.shelf = incoming;
        cx.notify();
        Ok(())
    }
    pub fn sync(&mut self, inputs: &Files, _: &mut Window, cx: &mut Context<Self>) {
        self.shelf.folder = inputs
            .iter()
            .map(|(k, v)| (k.clone(), Text::new(v.clone())))
            .collect();
        if self.opened.as_ref().is_some_and(|(name, e)| {
            self.shelf
                .text(name)
                .is_none_or(|doc| e.read(cx).text() != doc.source.as_str())
        }) {
            self.opened = None;
            self.error = Some(tr!("v3-open-changed").into());
        }
        cx.notify()
    }
    pub fn count(&self) -> usize {
        self.shelf.pins.len()
    }
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.shelf.pins.clear();
        cx.notify();
    }
    pub fn selection(&self) -> Result<Vec<Selection>> {
        self.shelf.selection()
    }

    fn open(&mut self, name: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.shelf.text(name) else {
            return;
        };
        let e = cx.new(|cx| {
            let mut editor = EditorState::new(w, cx)
                .line_number(false)
                .soft_wrap(true)
                .default_value(text.source.clone());
            if let Some([a, b]) = self
                .shelf
                .pins
                .get(name)
                .filter(|p| p.sha == text.sha)
                .and_then(|p| p.bytes)
            {
                editor.set_selected_range_with_direction(a..b, false, cx);
            }
            editor
        });
        cx.observe(&e, |_, _, cx| cx.notify()).detach();
        self.error = None;
        self.opened = Some((name.to_owned(), e));
        cx.notify();
    }

    fn include(&mut self, part: bool, cx: &mut Context<Self>) {
        let Some((name, editor)) = &self.opened else {
            return;
        };
        if self
            .shelf
            .text(name)
            .is_none_or(|t| editor.read(cx).text() != t.source.as_str())
        {
            self.error = Some(tr!("v3-reopen").into());
            cx.notify();
            return;
        }
        let range = editor.read(cx).selected_range();
        let selected = part.then_some([range.start, range.end]);
        match self.shelf.pin(name, selected) {
            Ok(()) => {
                self.opened = None;
                self.error = None;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        cx.notify()
    }

    /// Pasting adds a local preview only. The author chooses the excerpt
    /// explicitly, exactly as for a file opened through the picker.
    pub(super) fn paste(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let result = (|| -> Result<String> {
            let text = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .filter(|s| !s.trim().is_empty())
                .context(tr!("v3-clipboard-empty"))?;
            ensure!(text.len() <= MAX_FILE, tr!("v3-paste-limit"));
            let name = (1..)
                .map(|i| tr!("v3-quote-name", i = i))
                .find(|n| self.shelf.text(n).is_none() && !self.shelf.pins.contains_key(n))
                .unwrap();
            self.shelf.add(name.clone(), text)?;
            Ok(name)
        })();
        match result {
            Ok(name) => self.open(&name, w, cx),
            Err(e) => self.error = Some(e.to_string()),
        }
        cx.notify();
    }

    pub(crate) fn pdf_matches(&self, name: &str, version: &str) -> bool {
        let Shelf { local, .. } = &self.shelf;
        local.get(name).and_then(|t| t.pdf.as_deref()) == Some(version)
    }

    pub(super) fn pick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.error = None;
        cx.notify();
        let servers = self.servers.clone();
        let picker = file_dialog::material(servers.clone(), w, cx);
        cx.spawn_in(w, async move |view, cx| {
            let result = match picker.await {
                Ok(choice) => Some(read_import(choice, servers).await),
                Err(_) => None,
            };
            let _ = view.update_in(cx, |this, w, cx| {
                this.loading = false;
                if let Some(result) = result {
                    match result.and_then(|(name, text, pdf)| {
                        this.shelf.add_import(name.clone(), text, pdf)?;
                        Ok(name)
                    }) {
                        Ok(name) => this.open(&name, w, cx),
                        Err(e) => this.error = Some(e.to_string()),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn detail(
        &self,
        name: &str,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let doc = self.shelf.text(name).unwrap();
        let range = editor.read(cx).selected_range();
        let local = self.shelf.local.contains_key(name);
        let origin = if local {
            tr!("v3-local-copy")
        } else {
            tr!("v3-manuscript-folder")
        };
        let edition = format!("{origin}　·　{:.12}", doc.sha);
        let remove = name.to_owned();
        let hint = if range.is_empty() {
            tr!("v3-select-quote").to_owned()
        } else {
            tr!("v3-selected-size", bytes = range.len())
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .flex_none()
                    .child(
                        Button::new("v3-material-back")
                            .ghost()
                            .label(tr!("v3-back-list"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.opened = None;
                                this.error = None;
                                cx.notify();
                            })),
                    )
                    .when(local, |d| {
                        d.child(
                            Button::new("v3-material-remove")
                                .ghost()
                                .label(tr!("v3-remove-list"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.shelf.local.remove(&remove);
                                    this.shelf.pins.remove(&remove);
                                    this.opened = None;
                                    this.error = None;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .font_semibold()
                    .whitespace_normal()
                    .child(name.to_owned()),
            )
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .text_size(px(12.))
                    .child(edition),
            )
            .child(
                div()
                    .id("v3-material-editor")
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        Editor::new(editor)
                            .readonly(true)
                            .aria_label(tr!("v3-quote-source"))
                            .h_full()
                            .w_full(),
                    ),
            )
            .child(div().text_color(rgb(MUTED)).text_size(px(13.)).child(hint))
            .child(
                h_flex()
                    .gap_2()
                    .flex_none()
                    .child(
                        Button::new("v3-material-all")
                            .label(tr!("v3-add-full"))
                            .flex_1()
                            .on_click(cx.listener(|this, _, _, cx| this.include(false, cx))),
                    )
                    .child(
                        Button::new("v3-material-part")
                            .label(tr!("v3-add-selection"))
                            .flex_1()
                            .disabled(range.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.include(true, cx))),
                    ),
            )
            .into_any_element()
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = v_flex()
            .id("v3-material-list")
            .flex_1()
            .min_h_0()
            .gap_2()
            .overflow_y_scroll();
        rows = rows.child(
            div()
                .text_color(rgb(GREEN))
                .font_semibold()
                .child(tr!("v3-included", count = self.count())),
        );
        if self.shelf.pins.is_empty() {
            let hint = if self.shelf.local.is_empty() && self.shelf.folder.is_empty() {
                tr!("v3-source-hint")
            } else {
                tr!("v3-add-source")
            };
            rows = rows.child(div().whitespace_normal().text_color(rgb(MUTED)).child(hint));
        }
        for (i, (name, pin)) in self.shelf.pins.iter().enumerate() {
            let resolved = self.shelf.resolve(name, pin);
            let stale = resolved.is_err();
            let detail = match resolved {
                Ok(text) => tr!(
                    "v3-source-size",
                    name = if pin.bytes.is_some() {
                        tr!("v3-excerpt")
                    } else {
                        tr!("v3-full")
                    },
                    bytes = text.len()
                ),
                Err(_) => tr!("v3-reselect").to_owned(),
            };
            let remove = name.clone();
            let open = name.clone();
            rows = rows.child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .rounded_md()
                    .p_2()
                    .bg(rgb(if stale { 0xfff0ea } else { 0xe5f3ee }))
                    .child(
                        v_flex()
                            .id(format!("v3-material-pin-{i}"))
                            .min_w_0()
                            .flex_1()
                            .cursor_pointer()
                            .child(div().font_semibold().truncate().child(name.clone()))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(if stale { RED } else { GREEN }))
                                    .child(detail),
                            )
                            .on_click(cx.listener(move |this, _, w, cx| this.open(&open, w, cx))),
                    )
                    .child(
                        Button::new(format!("v3-material-unpin-{i}"))
                            .ghost()
                            .label(tr!("v3-remove"))
                            .accessibility_label(tr!("v3-remove-named", name = name))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.shelf.pins.remove(&remove);
                                this.error = None;
                                cx.notify()
                            })),
                    ),
            );
        }
        for (key, group, items) in [
            ("local", tr!("v3-opened"), &self.shelf.local),
            ("folder", tr!("v3-manuscript-folder"), &self.shelf.folder),
        ] {
            if items.is_empty() {
                continue;
            }
            rows = rows.child(
                div()
                    .flex_none()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(RULE))
                    .font_semibold()
                    .child(group),
            );
            for (i, name) in items.keys().enumerate() {
                let file = name.clone();
                let collision = key == "folder" && self.shelf.local.contains_key(name);
                let mut row = div()
                    .id(format!("v3-material-{key}-{i}"))
                    .flex_none()
                    .rounded_md()
                    .p_2()
                    .truncate()
                    .child(name.clone());
                if collision {
                    row = row.text_color(rgb(MUTED)).child(tr!("v3-duplicate"));
                } else {
                    row = row
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(0xf0f8f5)))
                        .on_click(cx.listener(move |this, _, w, cx| this.open(&file, w, cx)));
                }
                rows = rows.child(row);
            }
        }
        rows.into_any_element()
    }
}

impl Render for Materials {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p_3()
            .gap_2()
            .bg(rgb(0xffffff))
            .text_color(rgb(0x203138))
            .text_size(px(14.))
            .line_height(px(21.));
        if let Some(message) = &self.error {
            body = body.child(
                div()
                    .text_color(rgb(RED))
                    .whitespace_normal()
                    .child(message.clone()),
            );
        }
        if let Some((name, editor)) = &self.opened {
            body = body.child(self.detail(name, editor, cx));
        } else {
            body = body.child(self.list(cx)).child(
                Button::new("v3-material-import")
                    .w_full()
                    .disabled(self.loading)
                    .label(if self.loading {
                        tr!("v3-loading")
                    } else {
                        tr!("v3-add-file")
                    })
                    .on_click(cx.listener(|this, _, w, cx| this.pick(w, cx))),
            );
        }
        let note = tr!("v3-source-info");
        body.child(
            div()
                .flex_none()
                .border_t_1()
                .border_color(rgb(RULE))
                .pt_2()
                .text_size(px(12.))
                .text_color(rgb(MUTED))
                .child(note),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_pin_keeps_bom_and_newlines_then_rejects_a_new_edition() -> Result<()> {
        let mut shelf = Shelf::default();
        let name = "章.yu";
        let text = "\u{feff}前\r\n引用📚\r\n後";
        shelf.folder.insert(name.into(), Text::new(text.into()));
        let a = text.find("引用").unwrap();
        let b = text.rfind('\r').unwrap();
        shelf.pin(name, Some([a, b]))?;
        assert!(shelf.pin(name, Some([a + 1, b])).is_err());
        let pins = shelf.selection()?;
        let pin = &pins[0];
        assert_eq!(pin.sha256, stamp(text));
        assert_eq!(pin.bytes, Some([a, b]));
        assert!(pin.attachment.is_none());
        shelf
            .folder
            .insert(name.into(), Text::new(text.replace("後", "次")));
        assert!(shelf.selection().is_err());
        assert_eq!(shelf.pins.len(), 1);
        shelf.pin(name, None)?;
        assert!(shelf.selection()?[0].bytes.is_none());
        shelf.folder.clear();
        assert!(shelf.selection().is_err());
        Ok(())
    }

    #[test]
    fn local_attachment_shares_only_the_explicit_excerpt() -> Result<()> {
        let mut shelf = Shelf::default();
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("参考.txt");
        std::fs::write(&path, "omitted\n引用\nprivate")?;
        let (name, text) = smol::block_on(read_file(path.clone()))?;
        assert_eq!(name, "参考.txt");
        shelf.add(name.clone(), text)?;
        assert!(shelf.selection()?.is_empty());
        shelf.pin(&name, Some([8, 14]))?;
        let pins = shelf.selection()?;
        let pin = &pins[0];
        assert_eq!(pin.name, "参考.txt");
        assert_eq!(pin.sha256, stamp("引用"));
        assert_eq!(pin.attachment.as_deref(), Some("引用"));
        assert!(pin.bytes.is_none());
        shelf
            .folder
            .insert(name.clone(), Text::new("another file".into()));
        assert!(shelf.selection().is_err());
        std::fs::write(&path, vec![b'x'; MAX_FILE + 1])?;
        assert!(smol::block_on(read_file(path.clone())).is_err());
        std::fs::write(&path, [0xff, 0])?;
        assert!(smol::block_on(read_file(path)).is_err());
        Ok(())
    }

    fn shared(path: &'static str, content: Vec<u8>) -> Result<(String, String)> {
        use fuzukue_v3::wire::{self, Endpoint};
        use std::net::TcpListener;
        let server = TcpListener::bind("127.0.0.1:0")?;
        let servers = Servers {
            current: 0,
            items: vec![
                ("手元".into(), Endpoint::new("127.0.0.1:0".parse()?, None)?),
                ("別端末".into(), Endpoint::new(server.local_addr()?, None)?),
            ],
        };
        let thread = std::thread::spawn(move || -> Result<()> {
            let mut io: wire::Pipe = Box::new(server.accept()?.0);
            let Request::ReadMaterial { path: request } = wire::read(&mut io)? else {
                bail!("expected material")
            };
            assert_eq!(request, path);
            wire::write(
                &mut io,
                &Reply::Material {
                    bytes: STANDARD.encode(content),
                },
            )
        });
        let choice = Choice::Server {
            server: 1,
            path: path.to_owned(),
            base: None,
        };
        let text = smol::block_on(read_import(choice, servers))?;
        thread.join().unwrap()?;
        Ok((text.0, text.1))
    }

    #[test]
    fn selected_server_material_is_a_snapshot_without_the_folder_path() -> Result<()> {
        let source = "omitted\n引用\nprivate";
        let (name, text) = shared("資料/文献/参考.txt", source.as_bytes().to_vec())?;
        assert_eq!(name, "参考.txt");
        assert_eq!(text, source);
        let mut shelf = Shelf::default();
        shelf.add(name.clone(), text)?;
        assert!(shelf.selection()?.is_empty());
        shelf.pin(&name, Some([8, 14]))?;
        let selected = shelf.selection()?;
        assert_eq!(selected[0].attachment.as_deref(), Some("引用"));
        assert_eq!(selected[0].name, "参考.txt");
        assert!(smol::block_on(imported("大.txt".into(), vec![b'x'; MAX_FILE + 1])).is_err());
        Ok(())
    }

    #[test]
    fn physical_pages_keep_blanks_and_limit_includes_page_numbers() -> Result<()> {
        assert_eq!(
            numbered_pages("a\r\n\x0c\x0c資料\n\x0c")?,
            "[PDF p. 1]\na\n\n[PDF p. 2]\n\n\n[PDF p. 3]\n資料"
        );
        assert!(numbered_pages("\x0c\n\x0c").is_err());
        assert!(numbered_pages(&"a".repeat(MAX_FILE)).is_err());
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("large.pdf");
        std::fs::File::create(&file)?.set_len(MAX_PDF as u64 + 1)?;
        let err = smol::block_on(read_file(file)).unwrap_err();
        assert!(err.to_string().contains("32 MiB"));
        Ok(())
    }

    #[test]
    #[ignore = "needs pdftotext, FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn pdf_preview_quotes_only_the_second_slide() -> Result<()> {
        let source = r#"use std::mark::format::*
use std::mark::slides::*

write_presentation manuscript::get()

...

\slide[測点]{First}

\slide[記録]{Second}
"#;
        let pdf = fuzukue_v3::layout::Composer::default().export(
            "main.yu",
            source,
            &Files::new(),
            "pdf",
        )?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("資料.PDF");
        std::fs::write(&path, &pdf)?;
        let (name, text) = smol::block_on(read_file(path))?;
        let (remote_name, remote_text) = shared("原稿/資料.PDF", pdf)?;
        assert_eq!((remote_name, remote_text), (name.clone(), text.clone()));
        assert_eq!(text.matches("[PDF p. ").count(), 2);
        let start = text.find("[PDF p. 2]").unwrap();
        assert!(text[..start].contains("測点"));
        assert!(text[start..].contains("記録"));
        let mut shelf = Shelf::default();
        shelf.add(name.clone(), text.clone())?;
        shelf.pin(&name, Some([start, text.len()]))?;
        assert_eq!(
            shelf.selection()?[0].attachment.as_deref(),
            Some(&text[start..])
        );
        Ok(())
    }
}
