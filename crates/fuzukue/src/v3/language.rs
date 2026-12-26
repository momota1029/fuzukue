//! A single lazy stdio LSP session. The uncommitted buffer is never written
//! to a user's path. Answers are applied only to the edition requested.
use super::*;
use gpui_kit::{
    base::input::{TextDecoration, TextDecorationCollection},
    HighlightStyle,
};
use std::{
    io::{BufRead, BufReader, Read, Write},
    ops::Range,
    process::{Child, ChildStdout, Command, Stdio},
};

struct Session {
    child: Child,
    reader: BufReader<ChildStdout>,
    folder: tempfile::TempDir,
    uri: String,
    version: u64,
    legend: Vec<String>,
    pub(crate) error: String,
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Session {
    fn new() -> Result<Self> {
        let path = std::env::var_os("FUZUKUE_YULANG_LSP")
            .map(PathBuf::from)
            .unwrap_or(std::env::current_exe()?.with_file_name(if cfg!(windows) {
                "yulang-lsp.exe"
            } else {
                "yulang-lsp"
            }));
        anyhow::ensure!(path.is_absolute() && path.is_file(), tr!("v3-no-lsp"));
        let folder = tempfile::tempdir()?;
        let uri = url::Url::from_file_path(folder.path().join("main.yu"))
            .ok()
            .context("LSP URI")?
            .to_string();
        let mut cmd = Command::new(path);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .current_dir(folder.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let reader = BufReader::new(child.stdout.take().unwrap());
        let mut server = Self {
            child,
            reader,
            folder,
            uri,
            version: 0,
            legend: vec![],
            error: String::new(),
        };
        let capabilities = server.request(
            "initialize",
            json!({"processId":std::process::id(),"capabilities":{}}),
        )?;
        server.legend = serde_json::from_value(
            capabilities["capabilities"]["semanticTokensProvider"]["legend"]["tokenTypes"].clone(),
        )?;
        server.send(json!({"method":"initialized","params":{}}))?;
        Ok(server)
    }
    fn send(&mut self, mut obj: Value) -> Result<()> {
        obj["jsonrpc"] = json!("2.0");
        let body = serde_json::to_vec(&obj)?;
        let io = self.child.stdin.as_mut().context("LSP closed")?;
        write!(io, "Content-Length: {}\r\n\r\n", body.len())?;
        io.write_all(&body)?;
        io.flush()?;
        Ok(())
    }
    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.send(json!({"id":1,"method":method,"params":params}))?;
        loop {
            let mut length = None;
            loop {
                let mut header = String::new();
                anyhow::ensure!(self.reader.read_line(&mut header)? > 0, "LSP ended");
                if header == "\r\n" {
                    break;
                }
                if let Some(n) = header.strip_prefix("Content-Length:") {
                    length = Some(n.trim().parse::<usize>()?)
                }
            }
            let mut body = vec![0; length.filter(|n| *n <= 32 << 20).context("LSP frame")?];
            self.reader.read_exact(&mut body)?;
            let reply: Value = serde_json::from_slice(&body)?;
            if reply["id"] == 1 {
                return Ok(reply["result"].clone());
            }
            if reply["method"] == "textDocument/publishDiagnostics"
                && reply["params"]["uri"] == self.uri
            {
                self.error = reply["params"]["diagnostics"][0]["message"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
            }
        }
    }
    fn analyze(
        &mut self,
        source: &str,
        files: &Files,
        cursor: usize,
        complete: bool,
    ) -> Result<Analysis> {
        if self.version == 0 {
            for (name, data) in files {
                if name != "main.yu" && name.ends_with(".yu") && !name.contains(['/', '\\', ':']) {
                    let path = self.folder.path().join(name);
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(path)?
                        .write_all(data.as_bytes())?;
                }
            }
        }
        self.version += 1;
        let doc = json!({"uri":self.uri});
        if self.version == 1 {
            self.send(json!({"method":"textDocument/didOpen","params":{"textDocument":{"languageId":"yulang-yumark","uri":self.uri,"version":self.version,"text":source}}}))?;
        } else {
            self.send(json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":self.uri,"version":self.version},"contentChanges":[{"text":source}]}}))?;
        }
        let result = self.request(
            "textDocument/semanticTokens/full",
            json!({"textDocument":doc}),
        )?;
        let tokens: Vec<u32> = serde_json::from_value(result["data"].clone())?;
        let spans = decode(source, &tokens, &self.legend);
        let mut candidates = vec![];
        if complete && source.is_char_boundary(cursor) {
            let start = source[..cursor].rfind('\n').map_or(0, |i| i + 1);
            let pos = json!({"line":source[..start].matches('\n').count(),"character":source[start..cursor].encode_utf16().count()});
            let menu = self.request(
                "textDocument/completion",
                json!({"textDocument":doc,"position":pos}),
            )?;
            for item in menu["items"].as_array().into_iter().flatten().take(24) {
                let edit = &item["textEdit"];
                let range = &edit["range"];
                let offset = |pos: &Value| -> Option<usize> {
                    if pos["line"] != source[..start].matches('\n').count() {
                        return None;
                    }
                    let col = pos["character"].as_u64()? as usize;
                    Some(start + utf8(source[start..].split('\n').next()?, col)?)
                };
                if let (Some(a), Some(b), Some(word)) = (
                    offset(&range["start"]),
                    offset(&range["end"]),
                    edit["newText"].as_str(),
                ) {
                    if a <= cursor && cursor <= b {
                        candidates.push((a..b, word.to_owned()))
                    }
                }
            }
        }
        Ok(Analysis {
            spans,
            candidates,
            error: self.error.clone(),
        })
    }
}
struct Analysis {
    spans: Vec<(Range<usize>, u32)>,
    candidates: Vec<(Range<usize>, String)>,
    error: String,
}

fn utf8(line: &str, column: usize) -> Option<usize> {
    let mut offset = 0;
    for (i, c) in line.char_indices() {
        if offset == column {
            return Some(i);
        }
        offset += c.len_utf16();
        if offset > column {
            return None;
        }
    }
    (offset == column).then_some(line.len())
}

fn decode(source: &str, data: &[u32], legend: &[String]) -> Vec<(Range<usize>, u32)> {
    let mut spans = vec![];
    let mut line = 0usize;
    let starts: Vec<_> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let mut offset = 0;
    for row in data.chunks_exact(5) {
        if row[0] != 0 {
            line += row[0] as usize;
            offset = 0
        }
        let Some(&start) = starts.get(line) else {
            break;
        };
        let text = &source[start..starts.get(line + 1).copied().unwrap_or(source.len())];
        // Consecutive token starts are delta encoded in UTF-16 units.
        let Some(delta) = utf8(&text[offset..], row[1] as usize) else {
            break;
        };
        offset += delta;
        let Some(size) = utf8(&text[offset..], row[2] as usize) else {
            break;
        };
        let color = match legend.get(row[3] as usize).map(String::as_str) {
            Some("keyword" | "operator") => 0x754999,
            Some("string" | "number" | "regexp") => 0x995322,
            Some("function" | "namespace") => 0x4167a0,
            Some("type" | "label" | "property") => 0x126759,
            Some("comment") => 0x657876,
            _ => continue,
        };
        spans.push((start + offset..start + offset + size, color))
    }
    spans
}
#[derive(PartialEq)]
pub(crate) struct Key(String, String, u64, bool);

pub struct Support {
    colors: TextDecorationCollection,
    server: Option<Session>,
    busy: bool,
    completion: bool,
    pub(crate) last: Option<Key>,
    pub(crate) choices: Vec<(Range<usize>, String)>,
    pub(crate) error: String,
}
impl Support {
    pub fn new(source: &Input, cx: &mut Cx) -> Self {
        Self {
            colors: source.update(cx, |s, cx| s.create_decorations_collection(vec![], cx)),
            server: None,
            busy: false,
            completion: false,
            last: None,
            choices: vec![],
            error: String::new(),
        }
    }
    pub fn complete(&mut self) {
        self.completion = true
    }
}
impl Desk {
    pub(crate) fn language_key(&self) -> Key {
        Key(
            self.file.clone(),
            self.known.inputs.clone(),
            self.draw_id,
            self.appearance.dark,
        )
    }
    pub fn language_tick(&mut self, cx: &mut Cx) {
        if self.article.is_some()
            || !self.panes.code()
            || self.language.busy
            || self.file.is_empty()
            || is_dialogue(&self.file)
            || self.known.source.is_empty()
            || self.special()
            || self.dialogue()
        {
            return;
        }
        let key = self.language_key();
        if !self.language.completion
            && (self.language.last.as_ref() == Some(&key)
                || self.editing.elapsed() < Duration::from_millis(130))
        {
            return;
        }
        let complete = std::mem::take(&mut self.language.completion);
        let mut session = self.language.server.take().filter(|_| {
            self.language
                .last
                .as_ref()
                .is_some_and(|old| old.0 == key.0 && old.1 == key.1)
        });
        let files = if session.is_none() {
            self.inputs.clone()
        } else {
            Files::default()
        };
        let source = text(&self.source, cx);
        let cursor = self.source.read(cx).cursor();
        self.language.busy = true;
        cx.spawn(async move |desk, cx| {
            let (reply, session) = smol::unblock(move || {
                let reply = (|| {
                    if session.is_none() {
                        session = Some(Session::new()?)
                    }
                    session
                        .as_mut()
                        .unwrap()
                        .analyze(&source, &files, cursor, complete)
                })();
                if reply.is_err() {
                    session = None
                }
                (reply, session)
            })
            .await;
            let _ = desk.update(cx, |s, cx| {
                s.language.busy = false;
                if s.language_key() != key {
                    return;
                }
                s.language.last = Some(key);
                s.language.server = session;
                s.language.choices.clear();
                match reply {
                    Ok(a) => {
                        s.language.error = a.error;
                        if cursor == s.source.read(cx).cursor() {
                            s.language.choices = a.candidates
                        }
                        s.language.colors.set(
                            a.spans
                                .into_iter()
                                .map(|(range, ink)| {
                                    TextDecoration::new(
                                        range,
                                        HighlightStyle {
                                            color: Some(appearance::rgb(ink).into()),
                                            ..Default::default()
                                        },
                                    )
                                })
                                .collect(),
                            cx,
                        );
                    }
                    Err(e) => s.language.error = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_tokens() {
        let source = "文📗手\r\n\\label";
        assert_eq!(
            decode(source, &[0, 3, 1, 0, 0, 1, 1, 5, 0, 0], &["label".into()]),
            [(7..10, 0x126759), (13..18, 0x126759)]
        );
        assert_eq!(utf8(source, 2), None);
    }
    #[test]
    #[ignore = "needs the native language server"]
    fn edit_and_complete() -> Result<()> {
        let mut session = Session::new()?;
        let result = session.analyze("my book = 3\nbo", &Files::new(), 14, true)?;
        assert!(!result.spans.is_empty());
        assert!(result.candidates.contains(&(12..14, "book".into())));
        let next = session.analyze("my book = 3\nsay book", &Files::new(), 0, false)?;
        assert!(next.error.is_empty(), "{}", next.error);
        Ok(())
    }

    #[test]
    #[ignore = "needs the native language server"]
    fn complete_and_repair_inside_an_indented_document() -> Result<()> {
        let mut server = Session::new()?;
        let files = Files::new();
        let start = "use std::mark::format::*\nuse std::mark::ams::theorem::*\nuse std::mark::article::*\n\nwrite_article manuscript::get()\n\n...\n\n\\proof:\n    ";
        let broken = server.analyze(start, &files, start.len(), false)?;
        assert!(
            broken.error.contains("indented Yumark body"),
            "{}",
            broken.error
        );
        let partial = format!("{start}\\pr");
        let menu = server.analyze(&partial, &files, partial.len(), true)?;
        assert!(menu
            .candidates
            .contains(&(partial.len() - 2..partial.len(), "proof".into())));
        let complete = format!("{start}日本語の本文と $x$。\n");
        let done = server.analyze(&complete, &files, complete.len(), false)?;
        assert!(done.error.is_empty(), "{}", done.error);
        assert!(done
            .spans
            .iter()
            .any(|(range, _)| range.start >= start.len()));
        Ok(())
    }
}
