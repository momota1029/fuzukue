//! One ordered JSON stream per open manuscript. The engine owns the incremental
//! compiler, while the editor supplies all inputs (including the unsaved entry).
use std::{
    collections::HashMap,
    env,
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

const SYMBOLS: &str = "𝑎𝑏𝑐𝑑𝑒𝑓𝑔ℎ𝑖𝑗𝑘𝑙𝑚𝑛𝑜𝑝𝑞𝑟𝑠𝑡𝑢𝑣𝑤𝑥𝑦𝑧+−=0123456789√()×,⋅≤≥→∑∫C";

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
}

pub(super) struct Page {
    pub image: Arc<RenderImage>,
    pub width_pt: f32,
    pub index: usize,
    pub count: usize,
}

pub(super) struct Engine {
    child: Child,
    diagnostics: smol::Task<String>,
    output: BufReader<ChildStdout>,
    entry: String,
    sent: Files,
    book: Option<(u64, Book)>,
    canvas: Canvas,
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
            .arg(SYMBOLS);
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
            book: None,
            canvas: Canvas::default(),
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

    // A source diagnostic keeps the process alive. A broken stream discards the
    // whole session so the next edit starts from a complete snapshot.
    pub async fn render(
        &mut self,
        revision: u64,
        page: usize,
        source: &str,
        mut inputs: Files,
        locale: Locale,
    ) -> Result<Result<Page, String>> {
        if self.book.as_ref().map(|(id, _)| *id) != Some(revision) {
            inputs.insert(self.entry.clone(), normalize(source));
            let changes = delta(&self.sent, &inputs);
            // Even a failed build has applied its changes to the engine's input map.
            self.sent = inputs;
            let request = json!({"op":"build","revision":revision,"english":locale != Locale::JAPANESE,"changes":changes});
            let built = match self.request::<Built>(request, locale).await? {
                Reply::Error { error } => return Ok(Err(error.message())),
                Reply::Data(built) => built,
            };
            let book: Book = serde_json::from_str(&built.info)?;
            ensure!(book.count > 0, "Yumark · 0 pages");
            self.book = Some((revision, book));
        }
        let count = self.book.as_ref().unwrap().1.count;
        let index = page.min(count - 1);
        let request = json!({"op":"view","revision":revision,"first":index,"end":index+1,"base":self.canvas.base(index)});
        let frame = match self.request::<Frame>(request, locale).await? {
            Reply::Error { error } => bail!("{}", error.message()),
            Reply::Data(frame) => frame,
        };
        let book = &self.book.as_ref().unwrap().1;
        let image = self.canvas.draw(revision, index, book, frame)?;
        Ok(Ok(Page {
            image,
            width_pt: book.width,
            index,
            count,
        }))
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
            json!({"info":r#"{"width":1200,"height":30,"count":1}"#}),
            json!({"view":r#"{"first":0,"pages":[{"start":0,"end":0,"items":[]}]}"#,"patch":true,"paths":[]}),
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
                .render(1, 0, "\u{feff}a\r\nb\r", inputs.clone(), locale)
                .await?
                .is_ok());
            let diagnostic = engine
                .render(2, 0, "oops", inputs.clone(), locale)
                .await?
                .err()
                .unwrap();
            assert!(diagnostic.contains("main.yu:1") && diagnostic.contains("Unknown name"));
            assert!(engine.render(3, 0, "a\nb\n", inputs, locale).await?.is_ok());
            let lines = fs::read_to_string(dir.path().join("requests"))?;
            let requests = lines
                .lines()
                .map(serde_json::from_str::<Value>)
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(requests.len(), 5);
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
