//! Tool discovery and command construction shared by TeX builders.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use std::sync::LazyLock;

use anyhow::{bail, ensure, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::latex_book::Engine;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    #[default]
    Auto,
    Latexmk,
    Direct,
    Tectonic,
    Custom,
}

impl Tool {
    pub fn is_auto(&self) -> bool {
        *self == Self::Auto
    }
}

/// Append installation directories while preserving the order of the inherited PATH.
pub fn search_paths(path: Option<&OsStr>) -> Vec<PathBuf> {
    let mut dirs = path.map(env::split_paths).into_iter().flatten().collect::<Vec<_>>();
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let mut additions = vec![PathBuf::from("/Library/TeX/texbin")];
        if let Some(prefix) = env::var_os("HOMEBREW_PREFIX") {
            additions.push(PathBuf::from(prefix).join("bin"));
        }
        additions.extend(
            ["/opt/homebrew/bin", "/usr/local/bin", "/home/linuxbrew/.linuxbrew/bin"]
                .map(PathBuf::from),
        );
        let mut releases = subdirectories(Path::new("/usr/local/texlive"));
        releases.sort_unstable_by(|a, b| b.cmp(a));
        let platform = match (env::consts::OS, env::consts::ARCH) {
            ("macos", _) => "universal-darwin",
            ("linux", "x86_64") => "x86_64-linux",
            ("linux", "aarch64") => "aarch64-linux",
            _ => "",
        };
        for release in releases {
            let mut bins = subdirectories(&release.join("bin"));
            bins.retain(|bin| bin.file_name().and_then(OsStr::to_str).is_some_and(|name| {
                let os = if cfg!(target_os = "macos") { "darwin" } else { "linux" };
                name.contains(os)
            }));
            bins.sort_unstable_by_key(|bin| bin.file_name() != Some(OsStr::new(platform)));
            additions.extend(bins);
        }
        additions.extend(["/usr/bin", "/bin"].map(PathBuf::from));
        for dir in additions {
            if dir.is_dir() && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    dirs
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn subdirectories(root: &Path) -> Vec<PathBuf> {
    fs::read_dir(root).into_iter().flatten().flatten()
        .map(|entry| entry.path()).filter(|path| path.is_dir()).collect()
}

pub fn program_hint(tex: &str) -> Option<String> {
    static PROGRAM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?im)^[ \t]*%[ \t]*![ \t]*TeX[ \t]+(?:TS-)?program[ \t]*=[ \t]*([a-z][a-z0-9_-]*)").unwrap()
    });
    PROGRAM.captures(tex).map(|m| m[1].to_ascii_lowercase())
}

pub fn engine_hint(program: &str) -> Option<Engine> {
    Some(match program {
        "uplatex" | "uplatex-dvipdfmx" => Engine::UpLaTeX,
        "platex" | "platex-dvipdfmx" => Engine::PLaTeX,
        "pdflatex" => Engine::PdfLaTeX,
        "lualatex" => Engine::LuaLaTeX,
        "xelatex" => Engine::XeLaTeX,
        _ => return None,
    })
}

pub fn engine_program(engine: Engine) -> &'static str {
    match engine {
        Engine::UpLaTeX => "uplatex",
        Engine::PLaTeX => "platex",
        _ => engine.name(),
    }
}

pub fn launch_unavailable(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied)
        || error.raw_os_error() == Some(8) // ENOEXEC on the supported Unix hosts
}

/// Recognize interpreter failures without matching messages from a TeX run.
pub fn latexmk_interpreter_failed(output: &Output) -> bool {
    if output.status.success() || !output.stdout.is_empty() {
        return false;
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    stderr.lines().next().is_some_and(|line| {
        ((line.starts_with("/usr/bin/env:") || line.starts_with("env:")) && line.contains("perl")
            && (line.contains("No such file or directory") || line.contains("not found")))
            || (line.contains("bad interpreter") && line.contains("perl"))
            || (line.starts_with("Can't locate ") && line.contains(" in @INC ")
                && line.contains("latexmk"))
    })
}

pub fn tectonic_command(cwd: &Path, source: &Path, out: &Path) -> Command {
    let mut command = Command::new("tectonic");
    command.args(["-X", "compile", "--untrusted", "--synctex", "--keep-logs", "--keep-intermediates", "--outdir"])
        .arg(out).arg(source).current_dir(cwd);
    command
}

/// Drive a direct engine after each successful pass. The caller owns execution
/// so interactive builds can cancel the entire subprocess group.
pub struct DirectBuild<'a> {
    engine: Engine,
    cwd: &'a Path,
    source: &'a Path,
    out: &'a Path,
    aux: PathBuf,
    pass: usize,
    bibliography: Option<(Bibliography, Vec<String>)>,
    previous_aux: Option<Vec<u8>>,
    after_bibliography: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bibliography {
    Bibtex,
    Biber,
}

impl<'a> DirectBuild<'a> {
    pub fn new(engine: Engine, cwd: &'a Path, source: &'a Path, out: &'a Path) -> Result<Self> {
        // LaTeX writes a separate .aux file for each literal \include.
        if let Ok(tex) = fs::read_to_string(cwd.join(source)) {
            use crate::latex_book::scan::{argument, tokens};
            for token in tokens(&tex) {
                if &tex[token.clone()] != r"\include" {
                    continue;
                }
                let Some((name, _)) = argument(&tex, token.end, '{', '}') else { continue };
                let Some(parent) = Path::new(name).parent() else { continue };
                if !parent.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir)) {
                    continue;
                }
                let mut path = out.to_owned();
                for part in parent.components() {
                    path.push(part);
                    match fs::create_dir(&path) {
                        Ok(()) => {}
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                            ensure!(path.symlink_metadata()?.is_dir(), "invalid TeX output directory: {}", path.display());
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
            }
        }
        let aux = out.join(source.file_name().context("missing TeX filename")?).with_extension("aux");
        Ok(Self { engine, cwd, source, out, aux, pass: 0, bibliography: None,
            previous_aux: None, after_bibliography: false })
    }

    pub fn engine_command(&mut self) -> Command {
        self.pass += 1;
        let mut command = Command::new(engine_program(self.engine));
        let mut output_dir = OsString::from("-output-directory=");
        output_dir.push(self.out);
        command.args(["-synctex=1", "-interaction=nonstopmode", "-halt-on-error",
            "-file-line-error", "-no-shell-escape", "-recorder"])
            .arg(output_dir).arg(self.source).current_dir(self.cwd);
        command
    }

    pub fn bibliography_command(&mut self, log: &str) -> Result<Option<Command>> {
        let aux = bibliography_aux(self.out, &self.aux);
        let bcf = self.aux.with_extension("bcf");
        let controls = if bcf.is_file() && log.contains("biblatex")
            && (log.contains("Biber") || aux.is_empty())
        {
            (Bibliography::Biber, vec![fs::read_to_string(bcf)?])
        } else if aux.iter().any(|line| line.starts_with(r"\bibdata{")) {
            (Bibliography::Bibtex, aux)
        } else {
            return Ok(None);
        };
        if self.bibliography.as_ref() == Some(&controls) {
            return Ok(None);
        }
        self.after_bibliography = true;
        let tool = match (controls.0, self.engine) {
            (Bibliography::Biber, _) => "biber",
            (Bibliography::Bibtex, Engine::UpLaTeX) => "upbibtex",
            (Bibliography::Bibtex, Engine::PLaTeX) => "pbibtex",
            (Bibliography::Bibtex, _) => "bibtex",
        };
        self.bibliography = Some(controls);
        let stem = self.aux.file_stem().context("missing TeX job name")?;
        let mut command = Command::new(tool);
        // Prefix an option-like job name and preserve the TeX installation's default search.
        command.arg(Path::new(".").join(stem)).current_dir(self.out);
        for key in ["BIBINPUTS", "BSTINPUTS", "TEXINPUTS"] {
            let old = env::var_os(key).unwrap_or_default();
            command.env(key, env::join_paths(std::iter::once(self.cwd.to_path_buf())
                .chain(env::split_paths(&old)))?);
        }
        Ok(Some(command))
    }

    pub fn should_rerun(&mut self, log: &str) -> bool {
        let aux = fs::read(&self.aux).ok();
        let changed = aux.is_some() && self.previous_aux != aux;
        self.previous_aux = aux;
        let after_bibliography = std::mem::take(&mut self.after_bibliography);
        let log = log.to_ascii_lowercase();
        self.pass < 6 && (changed || after_bibliography
            || ["rerun to get", "rerun latex", "please rerun", "please (re)run latex"]
                .iter().any(|message| log.contains(message)))
    }

    pub fn converter_command(&self) -> Option<Command> {
        if !matches!(self.engine, Engine::UpLaTeX | Engine::PLaTeX) {
            return None;
        }
        let mut command = Command::new("dvipdfmx");
        command.arg("-o").arg(self.aux.with_extension("pdf"))
            .arg(self.aux.with_extension("dvi")).current_dir(self.cwd);
        Some(command)
    }
}

fn bibliography_aux(out: &Path, root: &Path) -> Vec<String> {
    let mut pending = vec![root.to_owned()];
    let mut seen = std::collections::BTreeSet::new();
    let mut controls = Vec::new();
    while let Some(path) = pending.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let Ok(aux) = fs::read_to_string(path) else { continue };
        for line in aux.lines() {
            if [r"\citation{", r"\bibdata{", r"\bibstyle{"].iter().any(|prefix| line.starts_with(prefix)) {
                controls.push(line.to_owned());
            } else if let Some(included) = line.strip_prefix(r"\@input{").and_then(|line| line.strip_suffix('}')) {
                let included = Path::new(included);
                if included.extension() == Some(OsStr::new("aux"))
                    && included.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
                {
                    pending.push(out.join(included));
                }
            }
        }
    }
    controls
}

/// File-line diagnostics from TeX engines and Tectonic.
pub fn file_error(line: &str) -> Option<(&str, usize, &str)> {
    static FILE_LINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:error: )?(.+\.(?:tex|sty|cls|bib|bbl|aux)):(\d+):\s*(.+)$").unwrap()
    });
    let parts = FILE_LINE.captures(line.trim())?;
    Some((parts.get(1)?.as_str(), parts[2].parse().ok()?, parts.get(3)?.as_str()))
}

pub fn first_error(log: &str, source: &Path) -> Option<String> {
    let mut lines = log.lines();
    while let Some(line) = lines.next() {
        if let Some((file, number, message)) = file_error(line) {
            return Some(format!("{file}:{number}: {message}"));
        }
        if let Some(message) = line.strip_prefix("! ") {
            let number = lines.take_while(|line| !line.starts_with("! "))
                .find_map(|line| line.strip_prefix("l.")
                    .and_then(|rest| rest.split_whitespace().next())
                    .and_then(|number| number.parse::<usize>().ok()));
            return Some(match number {
                Some(number) => format!("{}:{number}: {message}", source.with_extension("tex").display()),
                None => message.to_owned(),
            });
        }
    }
    None
}

pub fn output_text(output: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

pub fn version_banner(program: &str, log: &str) -> Option<String> {
    log.lines().map(str::trim).find(|line| {
        match program {
            "latexmk" => line.contains("Latexmk") && (line.contains("Version") || line.contains("version")),
            "tectonic" => line.starts_with("Tectonic ") || line.starts_with("tectonic "),
            "biber" => line.contains("This is Biber") || line.starts_with("biber version:"),
            "dvipdfmx" => line.starts_with("dvipdfmx version"),
            _ => line.starts_with("This is ") && line.contains("Version"),
        }
    }).map(str::to_owned)
}

pub fn custom_command(args: &[String], cwd: &Path, source: &Path, out: &Path) -> Result<Command> {
    let Some((program, args)) = args.split_first().filter(|(program, _)| !program.trim().is_empty()) else {
        bail!("missing custom TeX command");
    };
    let tex = cwd.join(source);
    let pdf = out.join(source.file_name().context("missing TeX filename")?).with_extension("pdf");
    let executable = Path::new(program);
    let mut command = if executable.components().count() > 1 {
        Command::new(cwd.join(executable))
    } else {
        Command::new(executable)
    };
    command.current_dir(cwd).args(args.iter().map(|arg| {
        // Replace only placeholders from the original argument.
        static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{(tex|outdir|pdf)\}").unwrap());
        PLACEHOLDER.replace_all(arg, |capture: &regex::Captures<'_>| {
            match &capture[1] { "tex" => &tex, "outdir" => out, _ => &pdf }.to_string_lossy().into_owned()
        }).into_owned()
    }));
    Ok(command)
}
