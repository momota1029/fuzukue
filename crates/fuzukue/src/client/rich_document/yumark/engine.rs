//! One ordered JSON stream per open manuscript. The engine owns the incremental
//! compiler, while the editor supplies all inputs (including the unsaved entry).
use std::{
    collections::HashMap,
    env,
    ops::Range,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use anyhow::{bail, ensure, Context as _, Result};
use fuzukue_i18n::Locale;
use gpui_kit::RenderImage;
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use smol::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    process::{Child, ChildStdout},
    Timer,
};

use super::canvas::{Book, Canvas, Frame};
use super::inputs::{normalize, Files};

use super::mapping::{normalized_range, Site};
use super::slides::Anchor;

fn runtime() -> Result<(PathBuf, PathBuf)> {
    let name = format!("yumark_canvas{}", env::consts::EXE_SUFFIX);
    let binary = match env::var_os("FUZUKUE_YUMARK_CANVAS") {
        Some(path) => PathBuf::from(path),
        None => env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(&name))
            .find(|file| file.is_file())
            .context("yumark_canvas · FUZUKUE_YUMARK_CANVAS / PATH")?,
    };
    let fonts = env::var_os("YUMARK_FONTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| binary.with_file_name("fonts"));
    check_runtime(&binary, &fonts)?;
    Ok((binary, fonts))
}

fn check_runtime(binary: &Path, fonts: &Path) -> Result<()> {
    ensure!(
        binary.is_absolute() && binary.is_file(),
        "FUZUKUE_YUMARK_CANVAS · {}",
        binary.display()
    );
    ensure!(
        fonts.is_absolute() && fonts.is_dir(),
        "YUMARK_FONTS · {}",
        fonts.display()
    );
    for name in ["HaranoAjiMincho-Regular.otf", "HaranoAjiGothic-Medium.otf"] {
        ensure!(
            fonts.join(name).is_file(),
            "YUMARK_FONTS · {}",
            fonts.join(name).display()
        );
    }
    ensure!(
        fonts.join("latinmodern-math.otf").is_file()
            || fonts.join("STIXTwoMath-Regular.otf").is_file(),
        "YUMARK_FONTS · {} · latinmodern-math.otf / STIXTwoMath-Regular.otf",
        fonts.display()
    );
    Ok(())
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Problem {
    Located(String, String, usize, usize, usize),
    Message(String),
}

impl Problem {
    fn message(self) -> String {
        match self {
            Self::Located(message, file, start, end, line) => {
                format!("{file}:{line} · {message} ({start}..{end})")
            }
            Self::Message(message) => message,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Reply<T> {
    Error { error: Problem },
    Data(T),
}

#[derive(Deserialize)]
struct Built {
    info: String,
    #[serde(default)]
    features: Vec<String>,
}

#[derive(Deserialize)]
struct Draft {
    info: String,
    deferred: usize,
    #[serde(flatten)]
    frame: Frame,
}

#[derive(Deserialize)]
struct Export {
    latex: String,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Features {
    pub latex: bool,
    pub reveal: bool,
    pub draft: bool,
    pub place: bool,
}

pub(super) struct Page {
    pub slides: super::slides::Slides,
    pub image: Arc<RenderImage>,
    pub sites: Vec<Site>,
    pub source: Arc<str>,
    pub features: Features,
    pub width_pt: f32,
    pub height_pt: f32,
    pub area: Option<super::reflow::Area>,
    pub index: usize,
    pub count: usize,
}

// Source offsets, even for identical pixels, belong to one accepted build.
struct Accepted {
    revision: u64,
    book: Book,
    source: Arc<str>,
}

pub(super) struct Engine {
    child: Child,
    diagnostics: smol::Task<String>,
    output: BufReader<ChildStdout>,
    entry: String,
    sent: Files,
    accepted: Option<Accepted>,
    canvas: Canvas,
    pub(super) images: super::raster::Images,
    features: Features,
}

fn delta(before: &Files, after: &Files) -> HashMap<String, Option<Arc<str>>> {
    let mut changes = HashMap::new();
    for (name, text) in after {
        if before.get(name) != Some(text) {
            changes.insert(name.clone(), Some(text.clone()));
        }
    }
    // A JSON null removes a file, which is distinct from an empty draft.
    for name in before.keys() {
        if !after.contains_key(name) {
            changes.insert(name.clone(), None);
        }
    }
    changes
}

impl Engine {
    pub fn open(entry: &str, locale: Locale) -> Result<Self> {
        let (binary, fonts) = runtime().context(locale.text("editor-yumark-setup"))?;
        Self::start(&binary, &fonts, entry).context(locale.text("editor-yumark-setup"))
    }

    fn start(binary: &Path, fonts: &Path, entry: &str) -> Result<Self> {
        let mut command = Command::new(binary);
        command
            .current_dir(binary.parent().context("yumark_canvas")?)
            .arg(entry)
            .arg(fonts)
            .arg(""); // Use the symbol repertoire shipped with the renderer.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let mut child = smol::process::Command::from(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .reap_on_drop(true)
            .spawn()?;
        let output = BufReader::new(child.stdout.take().context("yumark_canvas stdout")?);
        let mut stderr = child.stderr.take().context("yumark_canvas stderr")?;
        // A full diagnostics pipe must never block a build. Retain only a
        // bounded startup message (for example the name of a missing font).
        let diagnostics = smol::spawn(async move {
            let mut log = Vec::new();
            let _ = (&mut stderr).take(4096).read_to_end(&mut log).await;
            let _ = smol::io::copy(stderr, smol::io::sink()).await;
            String::from_utf8_lossy(&log).trim().to_owned()
        });
        Ok(Self {
            child,
            diagnostics,
            output,
            entry: entry.to_owned(),
            sent: Files::new(),
            accepted: None,
            canvas: Canvas::default(),
            images: Default::default(),
            features: Features::default(),
        })
    }

    async fn request<T: DeserializeOwned>(
        &mut self,
        data: Value,
        locale: Locale,
    ) -> Result<Reply<T>> {
        let mut bytes = serde_json::to_vec(&data)?;
        bytes.push(b'\n');
        let input = self.child.stdin.as_mut().context("yumark_canvas stdin")?;
        let diagnostics = &mut self.diagnostics;
        let output = &mut self.output;
        let exchange = async {
            let mut line = Vec::new();
            if input.write_all(&bytes).await.is_ok() && input.flush().await.is_ok() {
                (&mut *output)
                    .take(32 * 1024 * 1024)
                    .read_until(b'\n', &mut line)
                    .await?;
            }
            if line.is_empty() {
                bail!(
                    "{} {}",
                    locale.text("editor-yumark-setup"),
                    diagnostics.await
                );
            }
            ensure!(line.last() == Some(&b'\n'), "Yumark frame exceeds 32 MiB");
            serde_json::from_slice(&line).context("yumark_canvas JSON")
        };
        smol::future::race(exchange, async {
            Timer::after(Duration::from_secs(30)).await;
            bail!("{}", locale.text("editor-yumark-timeout"))
        })
        .await
    }

    // The provisional image must never become the base of a page patch.
    pub async fn place(
        &mut self,
        revision: u64,
        page: usize,
        panel: usize,
        (x, y): (u32, u32),
        locale: Locale,
    ) -> Result<Result<Arc<RenderImage>, String>> {
        ensure!(
            self.features.place && self.revision() == Some(revision),
            "Yumark · stale placement"
        );
        let request = json!({"op":"place","revision":revision,"panel":panel,"x":x,"y":y});
        let result = match self.request::<Draft>(request, locale).await? {
            Reply::Error { error } => return Ok(Err(error.message())),
            Reply::Data(result) => result,
        };
        let book: Book = serde_json::from_str(&result.info)?;
        ensure!(
            page < book.count
                && book
                    .area
                    .as_ref()
                    .and_then(|a| a.panels.get(panel))
                    .is_some_and(|p| (p.page, p.x, p.y) == (page, x, y)),
            "Yumark · unexpected placement"
        );
        Ok(Ok(Canvas::default()
            .draw_with_images(revision, page, &book, result.frame, &mut self.images)
            .await?))
    }

    // Ask the accepted reveal session to lay out a literal spelling. Neither
    // the input delta nor the page-patch base belongs to this temporary view.
    pub async fn draft(
        &mut self,
        revision: u64,
        page: usize,
        source: Arc<str>,
        range: Range<usize>,
        locale: Locale,
    ) -> Result<Option<(Page, usize)>> {
        if !self.features.draft || self.revision() != Some(revision) {
            return Ok(None);
        }
        let Some(raw) = source.get(range) else {
            return Ok(None);
        };
        let request = json!({"op":"draft","revision":revision,"text":normalize(raw),"page":page});
        let Reply::Data(result) = self.request::<Draft>(request, locale).await? else {
            return Ok(None);
        };
        let book: Book = serde_json::from_str(&result.info)?;
        book.slides.validate(book.count)?;
        if page >= book.count {
            return Ok(None);
        }
        let mut canvas = Canvas::default();
        let image = canvas
            .draw_with_images(revision, page, &book, result.frame, &mut self.images)
            .await?;
        Ok(Some((
            Page {
                slides: book.slides,
                image,
                width_pt: book.width,
                height_pt: book.height,
                area: book.area,
                sites: canvas.map().for_source(&self.entry, &source),
                source,
                features: self.features,
                index: page,
                count: book.count,
            },
            result.deferred,
        )))
    }

    // Share the ordered session with rendering. Never export a saved
    // file as a fallback for an unavailable or out-of-date draft.
    pub async fn latex(&mut self, revision: u64, locale: Locale) -> Result<Result<String, String>> {
        ensure!(
            self.features.latex && self.revision() == Some(revision),
            "Outdated Yumark revision"
        );
        let request = json!({"op":"latex","revision":revision});
        match self.request::<Export>(request, locale).await? {
            Reply::Data(data) => Ok(Ok(data.latex)),
            Reply::Error { error } => Ok(Err(error.message())),
        }
    }

    // A source diagnostic keeps the process alive. A broken stream discards the
    // whole session so the next edit starts from a complete snapshot.
    pub async fn render(
        &mut self,
        revision: u64,
        anchor: Anchor,
        source: &str,
        mut inputs: Files,
        reveal: Option<Range<usize>>,
        locale: Locale,
    ) -> Result<Result<Page, String>> {
        if self.revision() != Some(revision) {
            inputs.insert(self.entry.clone(), normalize(source));
            let changes = delta(&self.sent, &inputs);
            // Even a failed build has applied its changes to the engine's input map.
            self.sent = inputs;
            self.accepted = None;
            let mut request = json!({"op":"build","revision":revision,"english":locale != Locale::JAPANESE,"changes":changes});
            if let Some(range) = reveal.and_then(|r| normalized_range(source, r)) {
                request["reveal"] =
                    json!({"file":self.entry, "start":range.start, "end":range.end});
            }
            let built = match self.request::<Built>(request, locale).await? {
                Reply::Error { error } => return Ok(Err(error.message())),
                Reply::Data(built) => built,
            };
            let book: Book = serde_json::from_str(&built.info)?;
            ensure!(book.count > 0, "Yumark · 0 pages");
            self.features = Features {
                latex: built.features.iter().any(|name| name == "latex"),
                reveal: built.features.iter().any(|name| name == "reveal"),
                place: built.features.iter().any(|name| name == "place"),
                draft: built.features.iter().any(|name| name == "draft"),
            };
            book.slides.validate(book.count)?;
            self.accepted = Some(Accepted {
                revision,
                book,
                source: source.into(),
            });
        }
        self.view(revision, anchor, locale).await.map(Ok)
    }

    pub fn revision(&self) -> Option<u64> {
        self.accepted.as_ref().map(|a| a.revision)
    }

    /// The wire patch base stays on the last page fetched from this build.
    pub async fn view(&mut self, revision: u64, anchor: Anchor, locale: Locale) -> Result<Page> {
        let accepted = self.accepted.as_ref().context("Missing Yumark book")?;
        ensure!(accepted.revision == revision, "Outdated Yumark revision");
        let index = anchor
            .resolve(&accepted.book.slides)
            .min(accepted.book.count - 1);
        let request = json!({"op":"view","revision":revision,"first":index,"end":index+1,"base":self.canvas.base(index)});
        let frame = match self.request::<Frame>(request, locale).await? {
            Reply::Error { error } => bail!("{}", error.message()),
            Reply::Data(frame) => frame,
        };
        let accepted = self.accepted.as_ref().unwrap();
        let book = &accepted.book;
        let image = self
            .canvas
            .draw_with_images(revision, index, book, frame, &mut self.images)
            .await?;
        Ok(Page {
            image,
            width_pt: book.width,
            height_pt: book.height,
            slides: book.slides.clone(),
            area: book.area.clone(),
            sites: self.canvas.map().for_source(&self.entry, &accepted.source),
            source: accepted.source.clone(),
            features: self.features,
            index,
            count: book.count,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_runtime_names_the_setting_and_missing_font() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let binary = dir.path().join("yumark_canvas");
        let fonts = dir.path().join("fonts");
        assert!(check_runtime(&binary, &fonts)
            .unwrap_err()
            .to_string()
            .contains("FUZUKUE_YUMARK_CANVAS"));
        std::fs::write(&binary, "")?;
        std::fs::create_dir(&fonts)?;
        for name in [
            "HaranoAjiMincho-Regular.otf",
            "HaranoAjiGothic-Medium.otf",
            "latinmodern-math.otf",
        ] {
            let error = check_runtime(&binary, &fonts).unwrap_err().to_string();
            assert!(error.contains("YUMARK_FONTS") && error.contains(name));
            std::fs::write(fonts.join(name), "")?;
        }
        check_runtime(&binary, &fonts)
    }

    #[test]
    fn limits_inputs_to_supported_sibling_names() {
        use super::super::inputs::supported;
        for name in ["章.yu", "sources.bib", "table.csv", "note.txt", "book.toml"] {
            assert!(supported(name));
        }
        for name in [
            "../other.yu",
            "dir/other.yu",
            r"..\other.yu",
            "photo.png",
            "app.rs",
        ] {
            assert!(!supported(name));
        }
    }

    #[test]
    fn sends_only_changed_siblings_and_distinguishes_empty_from_deleted() {
        let mut files = Files::from([
            ("main.yu".into(), "entry".into()),
            ("section.yu".into(), "chapter".into()),
            ("refs.bib".into(), "original".into()),
            ("data.csv".into(), "a,b".into()),
        ]);
        let before = files.clone();
        assert!(delta(&before, &files).is_empty());
        files.insert("refs.bib".into(), "draft".into());
        files.insert("title.txt".into(), "".into());
        files.remove("data.csv");
        assert_eq!(
            json!(delta(&before, &files)),
            json!({
                "refs.bib":"draft", "title.txt":"", "data.csv":null
            })
        );
        assert_eq!(
            json!(delta(&files, &before)),
            json!({
                "refs.bib":"original", "title.txt":null, "data.csv":"a,b"
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn ordered_stream_uses_failed_edits_as_the_next_delta_base() -> Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt as _};

        let dir = tempfile::tempdir()?;
        let binary = dir.path().join("canvas");
        let replies = [
            json!({"info":r#"{"width":1200,"height":30,"count":1}"#}),
            json!({"view":r#"{"first":0,"pages":[[]]}"#,"patch":false,"paths":[]}),
            json!({"error":["Unknown name","main.yu",0,4,1]}),
            json!({"info":r#"{"width":1200,"height":30,"count":1}"#, "features":["reveal","latex","draft"]}),
            json!({"view":r#"{"first":0,"pages":[{"start":0,"end":0,"items":[]}]}"#,"patch":true,"paths":[]}),
            json!({"info":r#"{"width":1200,"height":30,"count":1}"#, "features":["reveal","latex","draft"]}),
            json!({"view":r#"{"first":0,"pages":[{"start":0,"end":0,"items":[]}]}"#,"patch":true,"paths":[]}),
            json!({"error":"cannot lay out this trial"}),
            json!({"info":r#"{"width":700,"height":40,"count":2}"#,"deferred":3,
                "view":r#"{"first":0,"pages":[[]]}"#,"patch":false,"paths":[]}),
            json!({"error":"cannot export"}),
            json!({"latex":"canonical"}),
        ];
        let mut script = String::from("#!/bin/sh\nset -e\n");
        for reply in replies {
            script.push_str(&format!("IFS= read -r line\nprintf '%s\\n' \"$line\" >> requests\nprintf '%s\\n' '{reply}'\n"));
        }
        fs::write(&binary, script)?;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700))?;

        smol::block_on(async {
            let inputs = Files::from([("章.yu".into(), "chapter".into())]);
            let mut engine = Engine::start(&binary, dir.path(), "main.yu")?;
            let locale = Locale::JAPANESE;
            assert!(engine
                .render(
                    1,
                    Anchor::default(),
                    "\u{feff}a\r\nb\r",
                    inputs.clone(),
                    None,
                    locale
                )
                .await?
                .is_ok());
            let diagnostic = engine
                .render(2, Anchor::default(), "oops", inputs.clone(), None, locale)
                .await?
                .err()
                .unwrap();
            assert!(diagnostic.contains("main.yu:1") && diagnostic.contains("Unknown name"));
            assert!(engine.latex(1, locale).await.is_err());
            assert!(engine
                .render(3, Anchor::default(), "a\nb\n", inputs.clone(), None, locale)
                .await?
                .is_ok());
            let rendered = engine
                .render(
                    4,
                    Anchor::default(),
                    "\u{feff}a\r\nb\r",
                    inputs,
                    Some(6..7),
                    locale,
                )
                .await?
                .unwrap();
            assert!(rendered.features.latex && rendered.features.reveal);
            let source: Arc<str> = "前$x\r\n$後".into();
            let draft = 3..8;
            let sent = engine.sent.clone();
            assert!(engine
                .draft(3, 0, source.clone(), draft.clone(), locale)
                .await?
                .is_none());
            assert!(engine
                .draft(4, 0, source.clone(), draft.clone(), locale)
                .await?
                .is_none());
            let (page, runs) = engine
                .draft(4, 0, source.clone(), draft, locale)
                .await?
                .unwrap();
            assert_eq!(page.source, source);
            assert_eq!((page.count, page.width_pt, runs), (2, 700., 3));
            assert_eq!(engine.canvas.base(0), Some(4));
            assert_eq!(engine.accepted.as_ref().unwrap().book.width, 1200.);
            assert_eq!(engine.sent, sent);
            assert!(engine.latex(3, locale).await.is_err());
            assert_eq!(engine.latex(4, locale).await?, Err("cannot export".into()));
            assert_eq!(engine.latex(4, locale).await?.unwrap(), "canonical");
            let lines = fs::read_to_string(dir.path().join("requests"))?;
            let requests = lines
                .lines()
                .map(serde_json::from_str::<Value>)
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(requests.len(), 11);
            assert!(requests[0].get("reveal").is_none());
            assert_eq!(requests[5]["changes"], json!({}));
            assert_eq!(
                requests[5]["reveal"],
                json!({"file":"main.yu","start":2,"end":3})
            );
            assert_eq!(
                requests[7],
                json!({"op":"draft","revision":4,"text":"$x\n$","page":0})
            );
            assert_eq!(requests[8], requests[7]);
            assert_eq!(requests[10], json!({"op":"latex","revision":4}));
            assert_eq!(
                requests[0]["changes"],
                json!({"main.yu":"a\nb\n","章.yu":"chapter"})
            );
            assert!(requests[1]["base"].is_null());
            assert_eq!(requests[2]["changes"], json!({"main.yu":"oops"}));
            assert_eq!(requests[3]["changes"], json!({"main.yu":"a\nb\n"}));
            assert_eq!(requests[4]["base"], 1);
            assert_eq!(requests[4]["revision"], 3);
            Ok(())
        })
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dropping_the_session_reaps_a_stalled_engine() -> Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt as _};
        let dir = tempfile::tempdir()?;
        let binary = dir.path().join("canvas");
        fs::write(&binary, "#!/bin/sh\nexec sleep 60\n")?;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700))?;
        let session = Engine::start(&binary, dir.path(), "main.yu")?;
        let process = PathBuf::from(format!("/proc/{}", session.child.id()));
        assert!(process.exists());
        drop(session);
        for _ in 0..100 {
            if !process.exists() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        bail!("Yumark process still present after closing the preview")
    }
}
