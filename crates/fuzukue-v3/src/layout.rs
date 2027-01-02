pub mod document;
mod labels;
pub mod registers;
use crate::{Files, PreviewSite, View};
use anyhow::{bail, ensure, Context, Result};
pub use labels::{tex_labels, tex_names, TexNames};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

const MAX_LINE: u64 = 32 * 1024 * 1024;
// Page baselines can outlive a compositor when two readers split after an edit.
// A patch from a different process in this server must never match such a page.
static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

/// Virtual canvas input. Never create a sibling file with this name.
pub const REFERENCE_INPUT: &str = ".yumark-reference";

/// Keep source examples out of manuscript navigation and figure expansion.
#[derive(Default)]
pub struct CodeFence(Option<(char, usize)>);

impl CodeFence {
    pub fn skip(&mut self, line: &str) -> bool {
        let line = line.trim();
        if let Some((marker, length)) = self.0 {
            if line.len() >= length && line.trim_matches(marker).is_empty() {
                self.0 = None;
            }
            return true;
        }
        if let Some(marker @ ('\u{60}' | '\'' | '~')) = line.chars().next() {
            let length = line.len() - line.trim_start_matches(marker).len();
            if length >= 3 && !line[length..].contains(&line[..length]) {
                self.0 = Some((marker, length));
                return true;
            }
        }
        false
    }
}

struct Exported {
    bytes: Vec<u8>,
    figures: Option<Vec<String>>,
}

/// Source labels emitted by the Japanese compositor and app definitions.
/// Match these in any UI locale. Display text comes from the client catalogs.
pub mod source_labels {
    pub const DEFINITION: &str = "定義";
    pub const THEOREM: &str = "定理";
    pub const PROPOSITION: &str = "命題";
    pub const LEMMA: &str = "補題";
    pub const COROLLARY: &str = "系";
    pub const PROOF: &str = "証明";
    pub const ALTERNATIVE_PROOF: &str = "別証";
    pub const EQUATION: &str = "式";
    pub const EXERCISE: &str = "演習";
    pub const PROBLEM: &str = "問題";
    pub const HINT: &str = "手掛かり";
    pub const ANSWER: &str = "解答";
    pub const MODEL_ANSWER: &str = "模範答案";
    pub const BIBLIOGRAPHY: &str = "参考文献";
    pub const CONTENTS: &str = "目次";
    pub const FIGURE: &str = "図";
    pub const TABLE: &str = "表";
    pub const LEGACY_MEMO: &str = "メモ";
    pub const METHOD: &str = "手法開発";
    pub const COMPARISON: &str = "文献比較";
    pub const PRACTICE: &str = "証明・演習";
    pub const ILLUSTRATION: &str = "図解";
    pub const TALK: &str = "発表";
    pub const REHEARSAL: &str = "リハーサル";
}

/// The canvas currently reports a missing indented body as text in
/// either language, independent of the client's locale. The language
/// server uses the English prefix. Ignore any example following it.
pub fn missing_yumark_body(message: &str) -> bool {
    message.starts_with("「:」の後に本文が必要")
        || message.starts_with("expected an indented Yumark body")
}

/// Keep new slides in the same composition pass as their neighbours so
/// section labels, progress bars, and frame numbers follow edits. The
/// compositor separately supplies the only valid insertion offsets.
pub fn uses_frames(source: &str) -> bool {
    let mut preamble = true;
    source.trim_start_matches('\u{feff}').lines().any(|line| {
        let line = line.trim();
        if line == "..." {
            preamble = false;
        }
        (preamble && (line.starts_with("beamer(") || line.starts_with("talk(")))
            || line.starts_with(r"\frame[")
            || line.starts_with(r"\frame(")
    })
}

pub fn valid_reference(value: &str) -> bool {
    value.len() <= 768 * 1024
        && value
            .strip_prefix("g1.")
            .and_then(|s| s.split_once('|'))
            .is_some_and(|(signature, rows)| {
                signature.len() == 32
                    && signature.bytes().all(|b| b.is_ascii_hexdigit())
                    && !rows.is_empty()
                    && rows
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b',' | b'|' | b'~'))
            })
}

/// The editable document stays independent of the reference PDF.
/// Reusing an older map after even one edit must not pin the new text.
pub fn reference_input(map: &[u8]) -> Option<(String, String)> {
    #[derive(serde::Deserialize)]
    struct Draft<'a> {
        revision: &'a str,
    }
    #[derive(serde::Deserialize)]
    struct Layout<'a> {
        #[serde(borrow)]
        draft: Draft<'a>,
        layout_guide: &'a str,
    }
    if map.len() > crate::SOURCE_MAP_BYTES
        || !std::str::from_utf8(map).ok()?.contains(r#""layout_guide""#)
    {
        return None;
    }
    let data: Layout<'_> = serde_json::from_slice(map).ok()?;
    (valid_reference(data.layout_guide) && data.draft.revision.len() == 64)
        .then(|| (data.draft.revision.to_owned(), data.layout_guide.to_owned()))
}

fn read_reply(reader: &mut impl BufRead, pdf: bool) -> Result<(Value, Vec<u8>)> {
    let mut line = Vec::new();
    reader.take(MAX_LINE).read_until(b'\n', &mut line)?;
    ensure!(line.ends_with(b"\n"), "host reply missing or too large");
    let reply: Value = serde_json::from_slice(&line)?;
    let mut payload = Vec::new();
    // Only a successful PDF request switches from JSONL to an exact-length
    // binary payload. Preserve any buffered bytes for the next request.
    if pdf && reply.get("error").is_none() {
        let count = reply["bytes"].as_u64().context("missing PDF size")?;
        ensure!(
            (1..=crate::PDF_BYTES as u64).contains(&count),
            "PDF のサイズが範囲外です（上限 64 MiB）"
        );
        payload.resize(count as usize, 0);
        reader.read_exact(&mut payload)?;
        ensure!(payload.starts_with(b"%PDF-"), "invalid PDF reply");
    }
    Ok((reply, payload))
}

enum Workload {
    Interactive,
    Batch,
    LargeBatch,
}

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Interactive,
    Preview(usize),
    Export,
    Pdf,
}

// Building the complete book can take much longer than reading a page of
// draw commands. Both the local canvas and the remote renderer size this
// deadline from the manuscript, even if only one input buffer changed.
// Dense 140 KiB articles can exceed 30 s with other books rendering.
// Short interactive buffers and individual frame requests stay on 30 s.
pub(crate) fn preview_timeout(source_bytes: usize) -> Duration {
    Duration::from_secs(if source_bytes >= 1024 * 1024 {
        600
    } else if source_bytes >= 64 * 1024 {
        180
    } else {
        30
    })
}

impl Workload {
    fn deadline(&mut self, op: Operation, request_bytes: usize) -> Duration {
        // The same canvas can be used again for typing immediately after
        // exporting. Never promote an interactive session permanently.
        match (&*self, op) {
            (Self::Interactive, Operation::Preview(size)) => preview_timeout(size),
            (Self::Interactive, Operation::Pdf | Operation::Export) => {
                Self::Batch.timeout(request_bytes)
            }
            _ => self.timeout(request_bytes),
        }
    }

    fn timeout(&mut self, request_bytes: usize) -> Duration {
        // A book is sent in the build command. The following PDF command is
        // only a few bytes but can still need the whole book's layout time.
        if matches!(self, Self::Batch) && request_bytes >= 1024 * 1024 {
            *self = Self::LargeBatch;
        }
        Duration::from_secs(match self {
            Self::Interactive => 30,
            Self::Batch => 180,
            Self::LargeBatch => 600,
        })
    }
}

/// One owner per stdio session. Never inherit the transport's input or stdout.
pub struct Host {
    child: Child,
    workload: Workload,
    commands: mpsc::SyncSender<(Vec<u8>, bool)>,
    replies: mpsc::Receiver<Result<(Value, Vec<u8>)>>,
}
impl Host {
    pub fn launch(var: &str, args: &[&str]) -> Result<Self> {
        Self::launch_canvas(var, args, false)
    }
    fn launch_canvas(var: &str, args: &[&str], reader: bool) -> Result<Self> {
        let exe = std::env::var_os(var).with_context(|| format!("{var} が未設定"))?;
        let mut cmd = Command::new(exe);
        // Keep the pipe open until read_reply finishes. If an editor
        // terminates the sync CLI mid-request, EOF also stops its canvas.
        if var == "FUZUKUE_YUMARK_CANVAS" {
            cmd.env("YUMARK_EXIT_ON_STDIN_CLOSE", "1");
            cmd.env("YUMARK_READER_LABELS", if reader { "1" } else { "0" });
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("{var} の起動に失敗"))?;
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let mut writer = child.stdin.take().unwrap();
        let (commands, rx) = mpsc::sync_channel::<(Vec<u8>, bool)>(1);
        let (tx, replies) = mpsc::sync_channel(1);
        // A single deadline covers writing the request, reading its header
        // and reading the entire payload. A protocol failure ends the session.
        std::thread::spawn(move || {
            while let Ok((bytes, pdf)) = rx.recv() {
                let reply = (|| {
                    writer.write_all(&bytes)?;
                    writer.flush()?;
                    read_reply(&mut reader, pdf)
                })();
                let failed = reply.is_err();
                if tx.send(reply).is_err() || failed {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            workload: Workload::Interactive,
            commands,
            replies,
        })
    }
    fn exchange(&mut self, req: Value, op: Operation) -> Result<(Value, Vec<u8>)> {
        let mut bytes = serde_json::to_vec(&req)?;
        let timeout = self.workload.deadline(op, bytes.len());
        bytes.push(b'\n');
        self.commands
            .send((bytes, op == Operation::Pdf))
            .map_err(|_| anyhow::anyhow!("host is closed"))?;
        self.replies.recv_timeout(timeout).map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => {
                anyhow::anyhow!("host did not respond within {} seconds", timeout.as_secs())
            }
            mpsc::RecvTimeoutError::Disconnected => anyhow::anyhow!("host closed before replying"),
        })?
    }
    /// A batch import can lay out an entire book in a single request.
    /// Frame reads and ordinary editor requests keep their short deadline.
    pub fn for_batch(mut self) -> Self {
        self.workload = Workload::Batch;
        self
    }

    pub fn request(&mut self, req: Value) -> Result<Value> {
        Ok(self.exchange(req, Operation::Interactive)?.0)
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Session {
    host: Host,
    entry: String,
    sent: Files,
    info: Option<String>,
    count: usize,
    source_key: String,
    revision: u64,
    delivered: Option<u64>,
}
#[derive(Default)]
pub struct Composer {
    reader_labels: bool,
    session: Option<Session>,
    fonts: Option<String>,
    batch: bool,
    reserved: Option<u64>,
}
pub fn normalize(text: &str) -> String {
    text.trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}
fn normalized_files(file: &str, source: &str, inputs: &Files) -> Files {
    let mut next = inputs
        .iter()
        .map(|(k, v)| (k.clone(), normalize(v)))
        .collect::<Files>();
    next.insert(crate::leaf(file).to_owned(), normalize(source));
    next
}

impl Composer {
    pub fn reader() -> Self {
        Self {
            reader_labels: true,
            ..Self::default()
        }
    }
    /// Use an alternate bundle for this session only. Other open
    /// manuscripts retain their own font metrics and page offsets.
    pub fn with_fonts(path: String) -> Self {
        Self {
            fonts: Some(path),
            ..Self::default()
        }
    }

    /// Give a reopened, pre-rendered book a fresh patch namespace. A first
    /// cache miss starts a new process for exactly that same revision.
    pub fn deferred() -> (Self, u64) {
        let id = NEXT_REVISION.fetch_add(1, Ordering::Relaxed);
        (
            Self {
                reserved: Some(id),
                ..Self::default()
            },
            id,
        )
    }
    /// Select the book export deadline without changing any live session.
    pub fn for_batch(mut self) -> Self {
        self.batch = true;
        self.session = None;
        self
    }
    /// A remote drag is scoped to the same open book on the same connection.
    /// Do not start another session or execute a modified manuscript here.
    #[allow(clippy::too_many_arguments)]
    pub fn place(
        &mut self,
        file: &str,
        source: &str,
        inputs: &Files,
        revision: u64,
        page: usize,
        panel: usize,
        x: u32,
        y: u32,
    ) -> Result<View> {
        let s = self.session.as_ref().context("missing slide preview")?;
        ensure!(
            s.entry == file && s.sent == normalized_files(file, source, inputs),
            "原稿か組版用ファイルが更新されました"
        );
        self.place_current(revision, page, panel, x, y)
    }

    /// Use the frozen commands from the currently displayed revision. Neither
    /// this trial nor its glyph paths can become a baseline for canvas patches.
    pub fn place_current(
        &mut self,
        revision: u64,
        page: usize,
        panel: usize,
        x: u32,
        y: u32,
    ) -> Result<View> {
        let s = self.session.as_ref().context("missing slide preview")?;
        ensure!(
            s.info.is_some() && s.revision == revision && s.delivered == Some(revision),
            "outdated slide preview"
        );
        let mut s = self.session.take().unwrap();
        let mut frame = s
            .host
            .request(json!({"op":"place","revision":revision,"panel":panel,"x":x,"y":y}))?;
        self.session = Some(s);
        if let Some(error) = frame.get("error") {
            bail!("{error}")
        }
        let Some(Value::String(info)) = frame.get_mut("info").map(Value::take) else {
            bail!("missing placement info")
        };
        let book: Value = serde_json::from_str(&info)?;
        let count = book["count"].as_u64().context("missing page count")? as usize;
        let placed = &book["area"]["panels"][panel];
        ensure!(
            page < count
                && placed["page"] == page
                && placed["x"] == x
                && placed["y"] == y
                && frame["patch"] == false,
            "invalid slide placement"
        );
        Ok(View {
            revision,
            page,
            count,
            info,
            cached: false,
            frame,
        })
    }

    fn prepare(
        &mut self,
        file: &str,
        source: &str,
        inputs: &Files,
        op: Operation,
    ) -> Result<Session> {
        if self.session.as_ref().is_none_or(|s| s.entry != file) {
            let fonts = self
                .fonts
                .clone()
                .or_else(|| std::env::var("YUMARK_FONTS").ok())
                .context("YUMARK_FONTS が未設定")?;
            let host = Host::launch_canvas(
                "FUZUKUE_YUMARK_CANVAS",
                &[crate::leaf(file), &fonts, ""],
                self.reader_labels && !self.batch,
            )?;
            self.session = Some(Session {
                host: if self.batch { host.for_batch() } else { host },
                entry: file.to_owned(),
                sent: Files::new(),
                info: None,
                count: 0,
                source_key: String::new(),
                revision: 0,
                delivered: None,
            });
        }
        let mut s = self.session.take().unwrap();
        let next = normalized_files(file, source, inputs);
        if s.info.is_none() || next != s.sent {
            let mut changes = BTreeMap::new();
            for (key, text) in &next {
                if s.sent.get(key) != Some(text) {
                    let body = if key.ends_with(".yu") {
                        crate::math::for_composer(text).text
                    } else {
                        text.clone()
                    };
                    changes.insert(key, Some(body));
                }
            }
            for key in s.sent.keys() {
                if !next.contains_key(key) {
                    changes.insert(key, None);
                }
            }
            s.revision = self
                .reserved
                .take()
                .unwrap_or_else(|| NEXT_REVISION.fetch_add(1, Ordering::Relaxed));
            let (reply, _) = s.host.exchange(
                json!({"op":"build","revision":s.revision,"changes":changes,"english":false}),
                op,
            )?;
            s.sent = next;
            s.info = reply["info"].as_str().map(str::to_owned);
            if let Some(e) = reply.get("error") {
                s.info = None;
                self.session = Some(s);
                bail!("{e}")
            }
            #[derive(serde::Deserialize)]
            struct Header {
                count: usize,
            }
            let info = s.info.as_deref().context("missing frame info")?;
            s.count = serde_json::from_str::<Header>(info)?.count;
            ensure!(s.count > 0, "空の紙面");
        }
        ensure!(s.info.is_some(), "missing frame info");
        Ok(s)
    }

    /// Export the canonical book without requesting a frame or changing
    /// the canvas patch baseline. A failed build never exports the old book.
    pub fn export(
        &mut self,
        file: &str,
        source: &str,
        inputs: &Files,
        format: &str,
    ) -> Result<Vec<u8>> {
        self.export_with_images(file, source, inputs, format, |_| {
            bail!("PDF に使う画像が渡されていません。")
        })
    }

    /// Resolve only image buffers actually used by the canonical slide
    /// layout, including offscreen pages. No paths are opened by the host.
    pub fn export_with_images(
        &mut self,
        file: &str,
        source: &str,
        inputs: &Files,
        format: &str,
        resolve: impl FnOnce(&[String]) -> Result<BTreeMap<String, String>>,
    ) -> Result<Vec<u8>> {
        self.export_document(file, source, inputs, format, &TexNames::default(), resolve)
            .map(|result| result.bytes)
    }

    /// Restore the author's original keys on this TeX export only. Names
    /// and source maps never become inputs to the live composition session.
    pub fn export_tex(
        &mut self,
        file: &str,
        source: &str,
        inputs: &Files,
        labels: &[(String, String)],
    ) -> Result<Vec<u8>> {
        self.export_tex_with_names(
            file,
            source,
            inputs,
            &TexNames {
                labels: labels.to_vec(),
                ..Default::default()
            },
        )
    }

    pub fn export_tex_with_names(
        &mut self,
        file: &str,
        source: &str,
        inputs: &Files,
        names: &TexNames,
    ) -> Result<Vec<u8>> {
        self.export_document(file, source, inputs, "tex", names, |_| {
            bail!("TeX export does not request image buffers")
        })
        .map(|result| result.bytes)
    }

    /// The canonical scene supplies image names for every page. A code
    /// listing that mentions a filename cannot add a file to the archive.
    pub fn export_tex_package(
        &mut self,
        file: &str,
        source: &str,
        inputs: &Files,
        names: &TexNames,
    ) -> Result<(Vec<u8>, Vec<String>)> {
        let result = self.export_document(file, source, inputs, "tex", names, |_| {
            bail!("TeX export does not request image buffers")
        })?;
        let figures = result.figures.context(
            "図の一覧を取得できません。TeX 一式の書き出しに対応する組版エンジンに更新してください",
        )?;
        Ok((result.bytes, figures))
    }

    fn export_document(
        &mut self,
        file: &str,
        source: &str,
        inputs: &Files,
        format: &str,
        names: &TexNames,
        resolve: impl FnOnce(&[String]) -> Result<BTreeMap<String, String>>,
    ) -> Result<Exported> {
        let op = match format {
            "pdf" => "pdf",
            "tex" => "latex",
            _ => bail!("書き出せる形式は pdf と tex です"),
        };
        let mut s = self.prepare(file, source, inputs, Operation::Export)?;
        let mut request = json!({"op":op,"revision":s.revision});
        if !names.labels.is_empty() {
            request["labels"] = serde_json::to_value(&names.labels)?;
            if !names.aliases.is_empty() {
                request["label_aliases"] = serde_json::to_value(&names.aliases)?;
            }
        }
        let (mut reply, mut bytes) = s.host.exchange(
            request,
            if op == "pdf" {
                Operation::Pdf
            } else {
                Operation::Export
            },
        )?;
        self.session = Some(s);
        if op == "pdf" && reply.get("error").is_some() {
            if let Some(names) = reply.get_mut("required_images") {
                let names: Vec<String> = serde_json::from_value(names.take())?;
                ensure!(!names.is_empty(), "画像名がありません");
                // A missing file is recoverable. Keep the frame and patch
                // baseline alive while the caller obtains the buffers.
                let images = resolve(&names)?;
                let mut s = self.session.take().unwrap();
                (reply, bytes) = s.host.exchange(
                    json!({"op":"pdf_with_images","revision":s.revision,"images":images}),
                    Operation::Pdf,
                )?;
                self.session = Some(s);
            }
        }
        if let Some(error) = reply.get("error") {
            if op == "pdf"
                && error
                    .as_str()
                    .is_some_and(|m| m.starts_with("slide image "))
            {
                bail!("スライド画像の PDF 出力に失敗しました。画像と組版エンジンの版を確認してください。");
            }
            if let Some(message) = error.as_str() {
                bail!("{message}")
            }
            bail!("{error}")
        }
        if op == "pdf" {
            return Ok(Exported {
                bytes,
                figures: None,
            });
        }
        let Some(Value::String(text)) = reply.get_mut("latex").map(Value::take) else {
            bail!("missing LaTeX source")
        };
        ensure!(
            (1..=crate::INLINE_FILE_BYTES).contains(&text.len()),
            "TeX のサイズが範囲外です（上限 20 MiB）"
        );
        let figures = reply
            .get_mut("figures")
            .map(Value::take)
            .map(serde_json::from_value)
            .transpose()?;
        Ok(Exported {
            bytes: text.into_bytes(),
            figures,
        })
    }

    pub fn view(
        &mut self,
        file: &str,
        source: &str,
        inputs: &Files,
        page: usize,
        previous: Option<u64>,
    ) -> Result<View> {
        let mut s = self.prepare(file, source, inputs, Operation::Preview(source.len()))?;
        let reset = previous.is_none() || previous != s.delivered;
        // The server validates this exact (pre-normalization) revision.
        s.source_key = crate::stamp(source);
        self.read_page(s, page, previous, reset, true)
    }

    /// Only the connection that received the full preview owns this book.
    /// A request for any other revision must start with another checked view.
    pub fn has_view(&self, file: &str, base: &str, revision: u64) -> bool {
        self.session.as_ref().is_some_and(|s| {
            s.entry == file
                && s.source_key == base
                && s.info.is_some()
                && s.revision == revision
                && s.delivered == Some(revision)
        })
    }

    /// Optional read of the current revision, independent of page/outline caches.
    /// Call only after a view with navigation metadata.
    pub fn navigation_current(&mut self, revision: u64, first: usize, end: usize) -> Result<Value> {
        let s = self.session.as_mut().context("missing preview")?;
        ensure!(
            s.delivered == Some(revision)
                && s.revision == revision
                && first < end
                && end <= s.count,
            "outdated navigation"
        );
        let mut reply=s.host.request(json!({"op":"navigation","revision":revision,"request_id":revision,"first":first,"end":end}))?;
        ensure!(
            reply["revision"] == revision && reply["navigation"]["version"] == 1,
            "invalid navigation"
        );
        Ok(reply["navigation"].take())
    }

    /// Locate a source byte without touching the compositor's canvas or outline baseline.
    pub fn locate_current(&mut self, revision: u64, offset: usize) -> Result<Option<PreviewSite>> {
        let s = self.session.as_mut().context("missing preview")?;
        ensure!(
            s.info.is_some() && s.revision == revision && s.delivered == Some(revision),
            "outdated preview"
        );
        let reply = s.host.request(json!({
            "op": "locate", "revision": revision, "file": crate::leaf(&s.entry), "offset": offset
        }))?;
        if let Some(error) = reply.get("error") {
            bail!("{error}");
        }
        let hit = reply.get("hit").context("missing source location")?;
        if hit.is_null() {
            return Ok(None);
        }
        let site: PreviewSite = serde_json::from_value(hit["placement"].clone())?;
        ensure!(site.valid(s.count), "invalid source location");
        Ok(Some(site))
    }

    /// Request a different page in the same accepted book. No file copies,
    /// normalization or rebuild, and the client still has the glyph cache.
    pub fn view_current(
        &mut self,
        revision: u64,
        page: usize,
        previous: Option<u64>,
    ) -> Result<View> {
        self.read_current(revision, page, previous, false)
    }

    /// On a reader switch, send every required outline for this page.
    /// The text and geometry of the frozen edition remain unchanged.
    pub fn read_current(
        &mut self,
        revision: u64,
        page: usize,
        previous: Option<u64>,
        reset: bool,
    ) -> Result<View> {
        let session = self.session.as_ref().context("missing preview")?;
        ensure!(
            session.info.is_some()
                && session.revision == revision
                && session.delivered == Some(revision),
            "outdated preview"
        );
        let session = self.session.take().unwrap();
        // Outline delivery is per session, patch bases are per page.
        self.read_page(session, page, previous, reset, false)
    }

    fn read_page(
        &mut self,
        mut s: Session,
        page: usize,
        previous: Option<u64>,
        reset: bool,
        send_info: bool,
    ) -> Result<View> {
        let count = s.count;
        let info = if send_info {
            s.info.clone().context("missing frame info")?
        } else {
            String::new()
        };
        // The caller's baseline belongs to the requested page. When an
        // edit removes it, return a full replacement for the new last page.
        let previous = previous.filter(|_| page < count);
        let page = page.min(count - 1);
        let revision = s.revision;
        let frame=s.host.request(json!({"op":"view","revision":revision,"first":page,"end":page+1,"base":previous,"reset":reset}))?;
        if let Some(e) = frame.get("error") {
            bail!("{e}")
        }
        s.delivered = Some(revision);
        self.session = Some(s);
        Ok(View {
            revision,
            page,
            count,
            info,
            cached: true,
            frame,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn shortening_a_book_never_patches_the_removed_pages_baseline() -> Result<()> {
        let mut book = Composer::default();
        let files = Files::default();
        let first = "use std::mark::format::*\nuse std::mark::typeset::*\nuse std::mark::*\nuse std::mark::js::*\nuse std::mark::print::*\njsarticle(margin=20, manuscript::get())\n...\n\n最初の本文。\n";
        let two = format!("{first}\n\\newpage()\n\n次の本文。\n");
        let second = book.view("paper.yu", &two, &files, 1, None)?;
        assert_eq!((second.page, second.count), (1, 2));
        let other = book.view_current(second.revision, 0, None)?;
        assert_eq!(other.page, 0);
        assert!(second.cached && !second.info.is_empty() && other.info.is_empty());
        assert!(book.has_view("paper.yu", &crate::stamp(&two), second.revision));
        assert!(!book.has_view("other.yu", &crate::stamp(&two), second.revision));
        assert!(!book.has_view("paper.yu", &crate::stamp(first), second.revision));
        let shorter = book.view("paper.yu", first, &files, 1, Some(second.revision))?;
        assert_eq!((shorter.page, shorter.count), (0, 1));
        assert_eq!(shorter.frame["patch"], false);
        assert!(!book.has_view("paper.yu", &crate::stamp(&two), second.revision));
        Ok(())
    }

    #[test]
    fn exporting_after_a_cold_start_leaves_preview_deadlines_alone() {
        let mut live = Workload::Interactive;
        let expected = |seconds| Duration::from_secs(seconds);
        assert_eq!(live.deadline(Operation::Export, 120_000), expected(180));
        assert_eq!(live.deadline(Operation::Pdf, 40), expected(180));
        assert_eq!(live.deadline(Operation::Pdf, 2 << 20), expected(600));
        assert_eq!(live.deadline(Operation::Interactive, 120_000), expected(30));
        let mut batch = Workload::Batch;
        assert_eq!(batch.deadline(Operation::Export, 2 << 20), expected(600));
        assert_eq!(batch.deadline(Operation::Pdf, 40), expected(600));
    }

    #[test]
    fn only_rebuilding_a_large_manuscript_extends_the_interactive_deadline() {
        let mut live = Workload::Interactive;
        for (source, seconds) in [
            (64 * 1024 - 1, 30),
            (64 * 1024, 180),
            (1024 * 1024 - 1, 180),
            (1024 * 1024, 600),
            (16, 30),
        ] {
            let build = Operation::Preview(source);
            assert_eq!(live.deadline(build, 40), Duration::from_secs(seconds));
            assert_eq!(live.deadline(build, 2 << 20), Duration::from_secs(seconds));
            assert_eq!(live.deadline(Operation::Interactive, source).as_secs(), 30);
        }
    }

    #[test]
    fn large_batch_deadline_follows_the_book_into_export_only() {
        let mut live = Workload::Interactive;
        let mut batch = Workload::Batch;
        let size = 1024 * 1024;
        assert_eq!(live.timeout(size * 2).as_secs(), 30);
        assert_eq!(batch.timeout(size - 1).as_secs(), 180);
        assert_eq!(batch.timeout(size).as_secs(), 600);
        assert_eq!(batch.timeout(32).as_secs(), 600);
        assert_eq!(live.timeout(32).as_secs(), 30);
        assert_eq!(Workload::Batch.timeout(32).as_secs(), 180);
    }

    #[test]
    fn pdf_payload_allows_newlines_and_preserves_next_json() -> Result<()> {
        let mut stream = &b"{\"bytes\":9}\n%PDF-\n\0\xff\n{\"latex\":\"next\"}\n"[..];
        assert_eq!(read_reply(&mut stream, true)?.1, b"%PDF-\n\0\xff\n");
        assert_eq!(read_reply(&mut stream, false)?.0["latex"], "next");
        let mut stream = &b"{\"error\":\"unknown\"}\n{\"bytes\":7}\n"[..];
        assert_eq!(read_reply(&mut stream, true)?.0["error"], "unknown");
        assert_eq!(read_reply(&mut stream, false)?.0["bytes"], 7);
        Ok(())
    }

    #[test]
    fn reject_oversized_truncated_or_invalid_pdf() {
        let line = format!("{{\"bytes\":{}}}\n", crate::PDF_BYTES + 1);
        assert!(read_reply(&mut line.as_bytes(), true)
            .unwrap_err()
            .to_string()
            .contains("64 MiB"));
        assert!(read_reply(&mut &b"{\"bytes\":99}\n%PDF-"[..], true).is_err());
        assert!(read_reply(&mut &b"{\"bytes\":5}\nwrong"[..], true).is_err());
    }
}
