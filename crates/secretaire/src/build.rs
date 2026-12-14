//! デッキから PDF を組み立てる。カードの TeX を \input して SyncTeX の逆引きを保つ。

use std::ffi::OsString;
use std::fmt::{self, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use fuzukue_cards::latex_book::Engine;
use fuzukue_cards::tex_build::{self, Tool};
use fuzukue_cards::{AspectRatio, Card, DeckConfig, DeckMeta, Graph, HarnessBuild};
use serde::Deserialize;
use serde_yaml::Value;
use tokio::process::Command;

use crate::cancellation::{Cancellation, Cancelled};

#[path = "build_tools.rs"]
mod tools;
#[path = "harness_build.rs"]
pub(crate) mod harness;
#[path = "paper_batch.rs"]
pub(crate) mod batch;

const HEADER: &str =
    "% fuzukue が structure.yaml から作った。手で編集しない（カードの .tex を直す）。\n";
const ARTICLE: &str = "\\documentclass[uplatex,dvipdfmx,11pt]{jsarticle}\n";
const MATH: &str = "\\usepackage{amsmath,amssymb,amsthm,mathtools}\n\\usepackage{enumitem}\n";
const LINKS: &str = "\\usepackage[dvipdfmx,hidelinks]{hyperref}\n";
const CLEVEREF: &str = "\\usepackage[capitalise,nameinlink]{cleveref}\n";
const CREF_NAMES: &str = concat!(
    "\\crefname{theorem}{定理}{定理}\\crefname{lemma}{補題}{補題}\\crefname{proposition}{命題}{命題}\n",
    "\\crefname{corollary}{系}{系}\\crefname{definition}{定義}{定義}\\crefname{example}{例}{例}\n"
);
const BODY_MARKER: &str = "%%LABO-BODY%%";
const PREAMBLE_MARKER: &str = "%%LABO-PREAMBLE%%";

fn env_of(kind: &str) -> Option<&str> {
    match kind {
        "definition" | "theorem" | "lemma" | "proposition" | "corollary" | "example" | "remark" => {
            Some(kind)
        }
        _ => None,
    }
}

fn macros(meta: &DeckMeta) -> String {
    let mut tex = String::new();
    for (name, body) in &meta.macros {
        writeln!(tex, "\\newcommand{{\\{name}}}{{{body}}}").unwrap();
    }
    for (name, (body, n)) in &meta.macros_with_args {
        writeln!(tex, "\\newcommand{{\\{name}}}[{n}]{{{body}}}").unwrap();
    }
    tex
}

fn theorems(number_within: &str) -> String {
    format!(
        "\\theoremstyle{{plain}}\n\\newtheorem{{theorem}}{{定理}}{number_within}\n{}",
        concat!(
            "\\newtheorem{lemma}[theorem]{補題}\n",
            "\\newtheorem{proposition}[theorem]{命題}\n\\newtheorem{corollary}[theorem]{系}\n",
            "\\theoremstyle{definition}\n\\newtheorem{definition}[theorem]{定義}\n",
            "\\newtheorem{example}[theorem]{例}\n",
            "\\theoremstyle{remark}\n\\newtheorem{remark}[theorem]{注意}\n"
        )
    )
}

fn input(path: &Path) -> String {
    let mut tex = String::from("\\input{../");
    for ch in path.to_string_lossy().chars() {
        if ch == std::path::MAIN_SEPARATOR {
            tex.push('/');
        } else if ch.is_ascii_control() || matches!(ch, ' ' | '\\' | '{' | '}' | '#' | '$' | '%' | '&' | '~' | '^') {
            // Construct literal filename characters after tokenization so that
            // TeX's comment and grouping characters cannot change the command.
            write!(tex, "\\csname char_generate:nn\\endcsname{{{}}}{{12}}", ch as u32).unwrap();
        } else {
            tex.push(ch);
        }
    }
    tex.push_str("}\n");
    tex
}

fn card_input(card: &Card, stem: &str) -> Option<String> {
    let file = card
        .tex
        .iter()
        .find(|p| p.file_stem().is_some_and(|s| s == stem))?;
    // card.path は外部デッキへの相対パスも含む。.tex は card.md と同じフォルダにある。
    Some(input(&card.path.with_file_name(file.file_name()?)))
}

fn statement(card: &Card, show_title: bool) -> String {
    let id = &card.id;
    let Some(source) = card_input(card, "statement") else {
        return format!("% カード {id} に statement.tex がない\n");
    };
    let label = format!("\\label{{card:{id}}}\n");
    if let Some(env) = env_of(&card.kind) {
        let title = if show_title && !card.title.is_empty() {
            format!("[{}]", card.title)
        } else {
            String::new()
        };
        format!("\\begin{{{env}}}{title}{label}{source}\\end{{{env}}}\n")
    } else {
        label + &source
    }
}

fn section_body(graph: &Graph, structure: &Value, heading: &str, subheading: &str) -> String {
    let mut tex = String::new();
    for sec in structure["sections"].as_sequence().into_iter().flatten() {
        let title = sec["title"].as_str().unwrap_or("");
        writeln!(tex, "\n{heading}{{{title}}}").unwrap();
        for item in sec["items"].as_sequence().into_iter().flatten() {
            if let Some(sub) = item["subsection"].as_str() {
                writeln!(tex, "{subheading}{{{sub}}}").unwrap();
                continue;
            }
            let Some(id) = item.as_str() else { continue };
            let Some(card) = graph.cards.get(id) else {
                writeln!(tex, "% カード {id} がない").unwrap();
                continue;
            };
            writeln!(tex, "% card {id}").unwrap();
            tex.push_str(&statement(card, true));
            if let Some(proof) = card_input(card, "proof") {
                writeln!(tex, "\\begin{{proof}}\n{proof}\\end{{proof}}").unwrap();
            }
            tex.push_str("% end card\n");
        }
    }
    tex
}

fn paper_tex(meta: &DeckMeta, graph: &Graph, structure: &Value) -> String {
    let title = structure["title"].as_str().unwrap_or(&meta.title);
    let macros = macros(meta);
    let theorems = theorems("[section]");
    let body = section_body(graph, structure, "\\section", "\\subsection");
    format!(
        "{HEADER}{ARTICLE}{MATH}{LINKS}{CLEVEREF}{macros}{theorems}{CREF_NAMES}\\title{{{title}}}\n         \\date{{}}\n\\begin{{document}}\n\\maketitle\n{body}\\end{{document}}\n"
    )
}

#[derive(Deserialize)]
struct Slides {
    #[serde(default)]
    sections: Vec<SlideSection>,
}

#[derive(Deserialize)]
struct SlideSection {
    title: String,
    #[serde(alias = "items")]
    frames: Vec<Frame>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Frame {
    Card(String),
    Group { frame: String, cards: Vec<String> },
    Tex { frame: String, tex: String },
}

fn aspect_option(ratio: &AspectRatio) -> Result<String> {
    let ratio = match ratio {
        AspectRatio::Code(code) => code.to_string(),
        AspectRatio::Text(text) => text.replace(':', ""),
    };
    ensure!(
        matches!(
            ratio.as_str(),
            "2013" | "1610" | "169" | "149" | "141" | "54" | "43" | "32"
        ),
        "Beamer のアスペクト比に対応していない: {ratio}"
    );
    Ok(format!(",aspectratio={ratio}"))
}

fn slide_card<'a>(graph: &'a Graph, id: &str) -> Result<&'a Card> {
    graph
        .cards
        .get(id)
        .with_context(|| format!("カード {id} がない"))
}

fn slide_card_body(tex: &mut String, card: &Card, show_title: bool) {
    writeln!(tex, "% card {}", card.id).unwrap();
    if let Some(source) = card_input(card, "slide") {
        write!(tex, "\\label{{card:{}}}\n{source}", card.id).unwrap();
    } else {
        tex.push_str(&statement(card, show_title));
    }
    tex.push_str("% end card\n");
}

fn slides_tex(deck: &Path, meta: &DeckMeta, graph: &Graph, structure: Value) -> Result<String> {
    let title = structure["title"].as_str().unwrap_or(&meta.title);
    let options = meta.slides.as_ref();
    let ratio = options
        .and_then(|opts| opts.aspect_ratio.as_ref())
        .map(aspect_option)
        .transpose()?
        .unwrap_or_default();
    let mut tex = format!(
        "{HEADER}\\documentclass[dvipdfmx,uplatex,notheorems{ratio}]{{beamer}}\n         \\usepackage{{bxdpx-beamer,pxjahyper,mathtools}}\n"
    );
    if let Some(theme) = options.and_then(|opts| opts.theme.as_deref()) {
        writeln!(tex, "\\usetheme{{{theme}}}").unwrap();
    }
    tex.push_str(&macros(meta));
    tex.push_str(&theorems(""));
    let title = options
        .and_then(|opts| opts.title.as_deref())
        .unwrap_or(title);
    let author = options
        .and_then(|opts| opts.author.as_deref())
        .or(meta.author.as_deref())
        .unwrap_or("");
    let date = options
        .and_then(|opts| opts.date.as_deref())
        .or(meta.date.as_deref())
        .unwrap_or("");
    writeln!(
        tex,
        "\\title{{{title}}}\n\\author{{{author}}}\n\\date{{{date}}}"
    )
    .unwrap();
    tex.push_str("\\begin{document}\n\\begin{frame}\\titlepage\\end{frame}\n");

    let slides: Slides =
        serde_yaml::from_value(structure).context("スライドの structure.yaml を読めない")?;
    for sec in slides.sections {
        writeln!(tex, "\n\\section{{{}}}", sec.title).unwrap();
        for frame in sec.frames {
            match frame {
                Frame::Card(id) => {
                    let card = slide_card(graph, &id)?;
                    writeln!(tex, "\\begin{{frame}}{{{}}}", card.title).unwrap();
                    slide_card_body(&mut tex, card, false);
                }
                Frame::Group { frame, cards } => {
                    writeln!(tex, "\\begin{{frame}}{{{frame}}}").unwrap();
                    for id in cards {
                        slide_card_body(&mut tex, slide_card(graph, &id)?, true);
                    }
                }
                Frame::Tex { frame, tex: file } => {
                    let path = relative_file(deck, &file)?;
                    writeln!(tex, "\\begin{{frame}}{{{frame}}}").unwrap();
                    tex.push_str(&input(path));
                }
            }
            tex.push_str("\\end{frame}\n");
        }
    }
    tex.push_str("\\end{document}\n");
    Ok(tex)
}

fn relative_file<'a>(root: &Path, file: &'a str) -> Result<&'a Path> {
    let path = Path::new(file);
    ensure!(path.is_relative(), "相対パスで指定する: {file}");
    let full = crate::safe_join(root, file).with_context(|| format!("{file} を開けない"))?;
    ensure!(full.is_file(), "{file} はファイルではない");
    Ok(path)
}

fn document_tex(
    project: &Path,
    meta: &DeckMeta,
    graph: &Graph,
    structure: &Value,
) -> Result<String> {
    let template = meta.template.as_deref().unwrap_or("article");
    let title = structure["title"].as_str().unwrap_or(&meta.title);
    let author = meta.author.as_deref().unwrap_or("");
    let date = meta.date.as_deref().unwrap_or("");
    let macros = macros(meta);
    let (class, heading, subheading, counter) = match template {
        "article" => (ARTICLE, "\\section", "\\subsection", "[section]"),
        "report" => (
            "\\documentclass[uplatex,dvipdfmx,11pt]{jsreport}\n",
            "\\chapter",
            "\\section",
            "[chapter]",
        ),
        "letter" => (
            "\\documentclass[uplatex,dvipdfmx,11pt,a4paper]{letter}\n",
            "\\laboheading",
            "\\labosubheading",
            "",
        ),
        file if file.ends_with(".tex") => {
            let path = match relative_file(project, file) {
                Ok(path) => project.join(path),
                Err(error) if Path::new(file).starts_with("templates") => {
                    crate::rules::resolve(project)?.template(project, file)?.ok_or(error)?
                }
                Err(error) => return Err(error),
            };
            let source = std::fs::read_to_string(&path)
                .with_context(|| format!("テンプレート {file} を読めない"))?;
            return fill_template(
                &source,
                &macros,
                &section_body(graph, structure, "\\section", "\\subsection"),
            )
            .with_context(|| format!("テンプレート {file}"));
        }
        _ => bail!("未知の書類テンプレート: {template}"),
    };
    let body = section_body(graph, structure, heading, subheading);
    let theorems = theorems(counter);
    let mut tex = format!(
        "{HEADER}{class}{MATH}{LINKS}\\usepackage{{pxjahyper}}\n{CLEVEREF}{macros}{theorems}{CREF_NAMES}"
    );
    if template == "letter" {
        tex.push_str(concat!(
            "\\newcommand{\\laboheading}[1]{\\par\\medskip\\noindent\\textbf{#1}\\par\\smallskip}\n",
            "\\newcommand{\\labosubheading}[1]{\\par\\smallskip\\noindent\\textbf{#1}\\par}\n"
        ));
        writeln!(
            tex,
            "\\signature{{{author}}}\n\\date{{{date}}}\n\\begin{{document}}\n             \\begin{{letter}}{{}}\n\\opening{{{title}}}\n{body}\\closing{{敬具}}\n\\end{{letter}}"
        ).unwrap();
    } else {
        writeln!(
            tex,
            "\\title{{{title}}}\n\\author{{{author}}}\n\\date{{{date}}}\n             \\begin{{document}}\n\\maketitle\n{body}"
        ).unwrap();
    }
    tex.push_str("\\end{document}\n");
    Ok(tex)
}

fn fill_template(source: &str, macros: &str, body: &str) -> Result<String> {
    let (head, tail) = source
        .split_once(BODY_MARKER)
        .context("%%LABO-BODY%% がない")?;
    ensure!(!tail.contains(BODY_MARKER), "%%LABO-BODY%% は 1 か所に置く");
    let head = if head.contains(PREAMBLE_MARKER) {
        head.replace(PREAMBLE_MARKER, macros)
    } else if macros.is_empty() {
        head.to_string()
    } else {
        let document = head
            .find("\\begin{document}")
            .context("\\begin{document} がない")?;
        format!("{}{macros}{}", &head[..document], &head[document..])
    };
    Ok(format!("{HEADER}{head}{body}{tail}"))
}

pub(crate) fn deck_tex(project: &Path, deck_rel: &str) -> Result<(&'static str, String)> {
    let deck = project.join(deck_rel);
    let cfg = DeckConfig::read_in_workspace(&deck, project)?;
    if cfg.meta.imported_latex {
        let (_, tex) = fuzukue_cards::latex_book::render(&deck, &cfg)?;
        return Ok((deck_target(&cfg.meta), tex));
    }
    let graph = Graph::open_in_project(&deck, &[], Some(project))?;
    let structure = read_structure(&deck, &cfg)?;
    let meta = &cfg.meta;
    let tex = match meta.kind.as_str() {
        "slides" => slides_tex(&deck, meta, &graph, structure)?,
        "document" => document_tex(project, meta, &graph, &structure)?,
        _ => paper_tex(meta, &graph, &structure),
    };
    Ok((deck_target(meta), tex))
}

pub(crate) fn deck_target(meta: &DeckMeta) -> &'static str {
    match meta.kind.as_str() {
        "slides" => "slides",
        "document" => "document",
        _ => "paper",
    }
}

pub(crate) fn uses_harness(cfg: &DeckConfig, graph: &Graph) -> bool {
    // Some folder-card decks also use harness.toml for their settings.
    cfg.harness
        && (cfg.html.html_out.is_some()
            || graph.cards.values().all(|card| card.external)
            || graph
                .cards
                .values()
                .any(|card| !card.external && !card.path.ends_with("card.md")))
}

pub(crate) fn read_structure(deck: &Path, cfg: &DeckConfig) -> Result<Value> {
    let path = deck.join(&cfg.structure);
    let source = std::fs::read_to_string(&path).with_context(|| {
        if cfg.structure == Path::new("structure.yaml") {
            "structure.yaml がない".to_owned()
        } else {
            format!("{} を読めない", path.display())
        }
    })?;
    serde_yaml::from_str(&source).with_context(|| format!("{} を解析できない", path.display()))
}

pub struct Built {
    pub ok: bool,
    pub pdf: String,
    pub log: String,
    pub log_path: Option<String>,
    pub tex_root: Option<String>,
    pub engine: Option<&'static str>,
    pub tool: Option<&'static str>,
    pub additional_pdfs: Vec<String>,
    pub pdf_audit: Vec<fuzukue_proto::PdfAudit>,
    pub tex_diagnostics: Vec<fuzukue_proto::TexDiagnostic>,
}

struct BuildOutputs {
    ok: bool,
    pdf: PathBuf,
    additional_pdfs: Vec<PathBuf>,
}

enum LatexMode<'a> {
    Generated(Option<Engine>),
    Harness(Engine),
    Imported(Engine),
    Source(Engine, &'a Path),
}

impl LatexMode<'_> {
    fn engine(&self) -> Engine {
        match *self {
            Self::Generated(engine) => engine.unwrap_or(Engine::UpLaTeX),
            Self::Harness(engine) | Self::Imported(engine) | Self::Source(engine, _) => engine,
        }
    }
}

const COMMON_ARGS: &[&str] = &["-synctex=1", "-interaction=nonstopmode", "-halt-on-error"];
const ALLOWED_EXTRA_ARGS: &[&str] = &[
    "-file-line-error",
    "-g",
    "-norc",
    "-quiet",
    "-recorder",
    "-silent",
    "-time",
    "-verbose",
    "-Werror",
];

fn validate_extra_args(extra: &[String]) -> Result<()> {
    for arg in extra {
        ensure!(
            ALLOWED_EXTRA_ARGS.contains(&arg.as_str()),
            "[build].latexmk_extra に対応していない引数: {arg:?}"
        );
    }
    Ok(())
}

fn latexmk_command(cwd: &Path, source: &Path, mode: &LatexMode<'_>, extra: &[String]) -> Command {
    let mut command = Command::new("latexmk");
    match *mode {
        LatexMode::Generated(None) => {
            command.args([
                "-pdfdvi",
                "-latex=uplatex -synctex=1 -interaction=nonstopmode -halt-on-error %O %S",
                "-e",
                "$dvipdf = q/dvipdfmx %O -o %D %S/",
            ]);
        }
        LatexMode::Generated(Some(engine)) | LatexMode::Harness(engine) => {
            command.args(engine.args()).args(COMMON_ARGS);
        }
        LatexMode::Imported(engine) => {
            command
                .args(Engine::COMMON_ARGS)
                .args(engine.args())
                .arg("-outdir=build");
        }
        LatexMode::Source(engine, out) => {
            if out.is_relative() {
                // Keep latexmk from substituting the absolute output path
                // back into its shell command.
                command.args(["-e", "$normalize_names = 0;"]);
            }
            let mut outdir = OsString::from("-outdir=");
            outdir.push(out);
            command
                .args(engine.args())
                .args(COMMON_ARGS)
                .arg("-file-line-error")
                .arg(outdir);
        }
    }
    if matches!(mode, LatexMode::Generated(_)) {
        command.arg("-file-line-error");
    }
    command.args(extra).arg(source).current_dir(cwd);
    command
}

#[cfg(target_os = "macos")]
fn latexmk_environment(command: &Command) -> String {
    let command = command.as_std();
    let path = command.get_envs().find_map(|(key, value)| (key == "PATH").then_some(value).flatten());
    let cwd = command.get_current_dir().unwrap_or_else(|| Path::new("."));
    let executable = path.and_then(|path| std::env::split_paths(path)
        .map(|dir| cwd.join(dir).join(command.get_program()))
        .find(|candidate| candidate.is_file()
            && rustix::fs::access(candidate, rustix::fs::Access::EXEC_OK).is_ok()));
    format!("executable: {}\nPATH: {}\ncwd: {}\nargs: {:?}",
        executable.as_deref().map(|path| path.display().to_string()).unwrap_or_else(|| "not found".into()),
        path.unwrap_or_default().to_string_lossy(), cwd.display(), command.get_args())
}

pub(crate) fn latexmk_accepts_root_name(name: &str) -> bool {
    // latexmk rejects some characters, strips quotes, and substitutes
    // the filename inside double quotes in its commands to the shell.
    !name.starts_with('&')
        && !name.contains(['$', '%', '\\', '~', '"', '`'])
        && !name.chars().any(char::is_control)
}

fn source_command(root: &Path, out: &Path, engine: Engine, extra: &[String]) -> Result<Command> {
    let cwd = root.parent().context("TeX root のディレクトリがない")?;
    let name = root.file_name().context("TeX root のファイル名がない")?;
    ensure!(
        name.to_str().is_some_and(latexmk_accepts_root_name),
        crate::l10n::cli_format("lab-latexmk-filename", &[("name", format!("{name:?}"))])
    );
    // Keep the normal absolute output path for tools that need TEXMFOUTPUT.
    // Use a relative path when latexmk's double quotes would allow expansion.
    let relative;
    let output = if out.to_string_lossy().contains(['$', '"', '\\', '`', '\n', '\r']) {
        relative = fuzukue_cards::workspace_paths::relative(cwd, out)?;
        &relative
    } else {
        out
    };
    let source = Path::new(".").join(name);
    Ok(latexmk_command(
        cwd,
        &source,
        &LatexMode::Source(engine, output),
        extra,
    ))
}

fn resolve_tex_root(deck: &Path, root: &Path) -> Result<PathBuf> {
    ensure!(
        root.is_relative() && !root.components().any(|c| c == Component::ParentDir),
        "[build].tex_root はデッキ内の相対パスで指定する: {}",
        root.display()
    );
    let full = deck
        .join(root)
        .canonicalize()
        .with_context(|| format!("[build].tex_root のファイルを開けない: {}", root.display()))?;
    ensure!(
        full.starts_with(deck),
        "[build].tex_root がデッキの外を指している: {}",
        root.display()
    );
    ensure!(
        full.is_file(),
        "[build].tex_root はファイルではない: {}",
        root.display()
    );
    // latexmk can substitute <path>.tex for an existing path with another suffix.
    ensure!(
        full.extension().is_some_and(|ext| ext == "tex"),
        "[build].tex_root は .tex ファイルで指定する: {}",
        root.display()
    );
    Ok(full)
}

#[derive(Default)]
struct BuildLog {
    tex_root: Option<String>,
    engine: Option<&'static str>,
    tool: Option<&'static str>,
    full: String,
    tail: String,
    diagnostics: Option<batch::Diagnostics>,
    recorded: Option<Vec<RecordedRun>>,
    output_log: Option<PathBuf>,
    tex_diagnostics: Vec<fuzukue_proto::TexDiagnostic>,
}

pub(crate) struct RecordedRun {
    pub(crate) cwd: PathBuf,
    pub(crate) log: PathBuf,
}

pub(crate) struct RecordedBuild {
    pub(crate) built: Built,
    pub(crate) runs: Vec<RecordedRun>,
    pub(crate) diagnostics: serde_json::Value,
}

impl BuildLog {
    fn line(&mut self, line: fmt::Arguments<'_>) {
        writeln!(self.full, "{line}").unwrap();
        writeln!(self.tail, "{line}").unwrap();
    }

    fn start(&mut self, root: &Path, engine: Engine) {
        self.tex_root
            .get_or_insert_with(|| root.to_string_lossy().into_owned());
        self.engine.get_or_insert(engine.name());
        self.line(format_args!(
            "tex_root: {root:?}\nengine: {}",
            engine.name()
        ));
    }

    fn record(&mut self, run: &std::process::Output, engine_log: Option<&str>, log_path: &Path) {
        let output = tex_build::output_text(run);
        writeln!(self.full, "{output}").unwrap();
        if let Some(log) = engine_log {
            writeln!(self.full, "\n{log}").unwrap();
        }
        if !run.status.success() {
            let root = self.tex_root.as_deref().map(Path::new).unwrap_or(log_path);
            if let Some(detail) = tex_build::first_error(&output, root)
                .or_else(|| engine_log.and_then(|log| tex_build::first_error(log, root)))
            {
                self.line(format_args!("{}", crate::l10n::cli_format("tex-build-first-error", &[("detail", detail)])));
            }
        }
        let remaining = 15usize.saturating_sub(self.tail.lines().count()).max(3);
        for line in output.lines().rev().take(remaining).collect::<Vec<_>>().into_iter().rev() {
            writeln!(self.tail, "{line}").unwrap();
        }
    }

    async fn run(
        &mut self,
        command: &mut Command,
        log_path: &Path,
        cancel: &Cancellation,
        latexmk: bool,
        track: bool,
    ) -> Result<std::process::Output> {
        if let Some(runs) = &mut self.recorded {
            let cwd = command.as_std().get_current_dir().context("TeX working directory")?;
            if !runs.iter().any(|run| run.log == log_path) {
                runs.push(RecordedRun { cwd: cwd.to_owned(), log: log_path.to_owned() });
                // Discard old intermediate files in the private build copy.
                if latexmk {
                    command.arg("-gg");
                }
            }
            if latexmk {
                command.arg("-recorder");
            }
        } else if track && self.diagnostics.is_some() {
            // Start each target afresh, even when the snapshot includes an old build.
            if latexmk {
                command.arg("-g");
            }
            command.env("MISSFONT_LOG", "missfont.log").env_remove("TEXMFOUTPUT");
            match tokio::fs::remove_file(log_path).await {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("{} を削除できない", log_path.display()))
                }
            }
        }
        let cmd = command.as_std();
        let program = cmd.get_program().to_string_lossy().into_owned();
        let argv = std::iter::once(cmd.get_program()).chain(cmd.get_args())
            .map(|word| format!("{word:?}")).collect::<Vec<_>>().join(" ");
        self.line(format_args!("{}", crate::l10n::cli_format("tex-build-tool", &[("tool", program.clone())])));
        self.line(format_args!("{}", crate::l10n::cli_format("tex-build-command", &[("command", argv)])));
        let before = std::fs::metadata(log_path).and_then(|meta| meta.modified()).ok();
        let run = run_latex(command, cancel).await;
        #[cfg(target_os = "macos")]
        if run.as_ref().map_or(true, |run| !run.status.success()) {
            self.line(format_args!("{}", latexmk_environment(command)));
        }
        let run = run?;
        let output = tex_build::output_text(&run);
        let engine_log = (!run.status.success()
            && std::fs::metadata(log_path).and_then(|meta| meta.modified()).ok() != before)
            .then(|| std::fs::read_to_string(log_path).ok()).flatten();
        let version = tex_build::version_banner(&program, &output)
            .or_else(|| engine_log.as_deref().and_then(|log| tex_build::version_banner(&program, log)));
        let version = match version {
            Some(version) => Some(version),
            None if program == "tectonic" || (latexmk && output.contains("Latexmk")) => {
                let mut probe = Command::new(&program);
                probe.arg(if latexmk { "-v" } else { "--version" });
                if let Some(cwd) = command.as_std().get_current_dir() {
                    probe.current_dir(cwd);
                }
                tokio::time::timeout(std::time::Duration::from_secs(2), run_latex(&mut probe, cancel)).await
                    .ok().and_then(Result::ok)
                    .and_then(|version| tex_build::version_banner(&program, &tex_build::output_text(&version)))
            }
            None => None,
        };
        cancel.check()?;
        let version = version.unwrap_or_else(|| crate::l10n::cli_text("tex-build-version-unknown").into());
        self.line(format_args!("{}", crate::l10n::cli_format("tex-build-version", &[("version", version)])));
        if self.diagnostics.is_none() || self.recorded.is_some() {
            self.record(&run, engine_log.as_deref(), log_path);
        }
        Ok(run)
    }

    fn produced_pdf(&mut self, status: std::process::ExitStatus, pdf: &Path) -> bool {
        if !status.success() {
            return false;
        }
        if !pdf.is_file() {
            self.line(format_args!("{}: {}", crate::l10n::cli_text("tex-build-no-pdf"), pdf.display()));
            return false;
        }
        true
    }

    fn diagnose(&mut self, run: &std::process::Output, log_path: &Path) {
        if let Some(diagnostics) = &mut self.diagnostics {
            diagnostics.record(run, log_path);
        }
    }

    fn finish(
        mut self,
        deck: &Path,
        deck_rel: &Path,
        result: Result<BuildOutputs>,
    ) -> Result<Built> {
        let relative = |pdf: PathBuf| deck_rel.join(pdf).to_string_lossy().into_owned();
        let (ok, pdf, additional_pdfs) = match result {
            Ok(output) => (
                output.ok,
                relative(output.pdf),
                output.additional_pdfs.into_iter().map(relative).collect(),
            ),
            Err(error) if self.tex_root.is_none() || error.is::<Cancelled>() => return Err(error),
            Err(error) => {
                self.line(format_args!("{error:#}"));
                (false, String::new(), Vec::new())
            }
        };
        let log_path = if self.tex_root.is_some() {
            let path = self.output_log.as_deref().unwrap_or(Path::new("build/fuzukue-latexmk-output.txt"));
            match self.save(&deck.join(path)) {
                Ok(()) => Some(deck_rel.join(path).to_string_lossy().into_owned()),
                Err(error) => {
                    self.line(format_args!("ビルドログを保存できない: {error:#}"));
                    None
                }
            }
        } else {
            None
        };
        Ok(Built {
            ok,
            pdf,
            log: self.tail,
            log_path,
            tex_root: self.tex_root,
            engine: self.engine,
            tool: self.tool,
            additional_pdfs,
            pdf_audit: Vec::new(),
            tex_diagnostics: self.tex_diagnostics,
        })
    }

    fn save(&self, path: &Path) -> Result<()> {
        let out = path.parent().context("ビルドログの出力先がない")?;
        ensure!(!out.is_symlink(), "build/ には実ディレクトリが必要");
        let mut file = tempfile::NamedTempFile::new_in(out)
            .with_context(|| format!("Create temporary build log in {}", out.display()))?;
        std::io::Write::write_all(&mut file, self.full.as_bytes())
            .with_context(|| format!("Write temporary build log {}", file.path().display()))?;
        file.persist(path)
            .with_context(|| format!("Publish build log to {}", path.display()))?;
        Ok(())
    }
}

/// デッキ（プロジェクトからの相対パス）の PDF を作る。
#[cfg(test)]
pub async fn build(project: &Path, deck_rel: &str) -> Result<Built> {
    build_entry(project, deck_rel, None, &Cancellation::default()).await
}

pub(crate) async fn build_entry(
    project: &Path,
    deck_rel: &str,
    entry: Option<&Path>,
    cancel: &Cancellation,
) -> Result<Built> {
    cancel.check()?;
    let deck = fuzukue_cards::workspace_paths::resolve(project, project, Path::new(deck_rel))?;
    let mut log = BuildLog::default();
    let result = build_deck(project, deck_rel, &deck, entry, cancel, &mut log).await;
    log.finish(&deck, Path::new(deck_rel), result)
}

/// Use the ordinary renderer in a private copy, retaining recorder and diagnostic artifacts.
pub(crate) async fn build_recorded(project: &Path, deck_rel: &str, cancel: &Cancellation) -> Result<RecordedBuild> {
    let deck = fuzukue_cards::workspace_paths::resolve(project, project, Path::new(deck_rel))?;
    let mut log = BuildLog {
        diagnostics: Some(batch::Diagnostics::default()),
        recorded: Some(Vec::new()),
        ..BuildLog::default()
    };
    let result = build_deck(project, deck_rel, &deck, None, cancel, &mut log).await;
    let diagnostics = serde_json::to_value(log.diagnostics.as_ref())?;
    let runs = log.recorded.take().unwrap_or_default();
    let built = log.finish(&deck, Path::new(deck_rel), result)?;
    Ok(RecordedBuild { built, runs, diagnostics })
}

pub(crate) async fn build_tex_document(
    project: &Path,
    root: &Path,
    pdf: &Path,
    cancel: &Cancellation,
) -> Result<Built> {
    let project = project.canonicalize()?;
    let source = resolve_tex_root(&project, root)?;
    let engine = Engine::detect(&tokio::fs::read_to_string(&source).await?, None)?;
    let mut log = BuildLog::default();
    log.start(root, engine);
    log.output_log = Some(pdf.with_extension("latexmk-output.txt"));
    let options = SourceOptions { engine, fallback_engine: None, settings: None, standalone: true };
    let result = build_tex_source(&project, &project, &source, pdf.to_owned(), options, cancel, &mut log).await;
    log.finish(&project, Path::new(""), result)
}

struct SourceOptions<'a> {
    engine: Engine,
    fallback_engine: Option<Engine>,
    settings: Option<&'a HarnessBuild>,
    standalone: bool,
}

async fn build_tex_source(
    project: &Path,
    base: &Path,
    source: &Path,
    pdf: PathBuf,
    options: SourceOptions<'_>,
    cancel: &Cancellation,
    log: &mut BuildLog,
) -> Result<BuildOutputs> {
    let SourceOptions { engine, fallback_engine, settings, standalone } = options;
    let named_log = log.output_log.take();
    ensure!(pdf.file_stem() == source.file_stem(), "TeX root resolves to a different filename: {:?}", source);
    let mut out = base.to_path_buf();
    for component in pdf.parent().context("Missing PDF output directory")?.components() {
        ensure!(matches!(component, Component::Normal(_)), "Invalid build directory: {:?}", pdf);
        out.push(component.as_os_str());
        ensure!(!out.is_symlink(), "Build directory is a symlink: {:?}", out);
    }
    tokio::fs::create_dir_all(&out).await
        .with_context(|| format!("Create TeX output directory {}", out.display()))?;
    log.output_log = named_log;
    let name = source.file_name().context("Missing TeX root filename")?;
    let standalone_args = ["-norc".to_owned(), "-no-shell-escape".to_owned()];
    let extra = if standalone { &standalone_args } else { latexmk_extra(settings) };
    let cwd = source.parent().context("missing TeX directory")?;
    let source_argument = Path::new(".").join(name);
    let request = tools::Request {
        cwd, source: &source_argument, out: &out, base, mode: LatexMode::Source(engine, &out),
        settings, extra, standalone, retry_synctex: false, fallback_engine,
    };
    let log_path = out.join(name).with_extension("log");
    let pdf_path = out.join(name).with_extension("pdf");
    let artifacts = [pdf_path.clone(), out.join(name).with_extension("synctex.gz")];
    let previous = tempfile::tempdir_in(&out)?;
    for (index, artifact) in artifacts.iter().enumerate() {
        match tokio::fs::symlink_metadata(artifact).await {
            Ok(info) => {
                ensure!(info.is_file(), "Build artifact is not a regular file: {:?}", artifact);
                let backup = previous.path().join(index.to_string());
                tokio::fs::copy(artifact, &backup).await?;
                std::fs::File::open(backup)?.set_modified(info.modified()?)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let run = request.run(log, cancel).await;
    let ok = run.as_ref().is_ok_and(|run| log.produced_pdf(run.status, &pdf_path));
    if !ok {
        for (index, artifact) in artifacts.iter().enumerate() {
            let backup = previous.path().join(index.to_string());
            if backup.is_file() {
                tokio::fs::rename(backup, artifact).await?;
            } else if let Err(error) = tokio::fs::remove_file(artifact).await {
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(error.into());
                }
            }
        }
    }
    let run = run?;
    log.diagnose(&run, &log_path);
    if !ok {
        let cwd = source.parent().unwrap();
        log.tex_diagnostics = tex_diagnostics(project, cwd, &log.full);
    }
    Ok(BuildOutputs { ok, pdf, additional_pdfs: Vec::new() })
}

fn tex_diagnostics(project: &Path, cwd: &Path, log: &str) -> Vec<fuzukue_proto::TexDiagnostic> {
    let mut diagnostics = Vec::new();
    for output in log.lines() {
        let Some((filename, line, message)) = tex_build::file_error(output) else { continue };
        let Ok(file) = cwd.join(filename).canonicalize() else { continue };
        let Ok(path) = file.strip_prefix(project) else { continue };
        if line == 0 || !crate::tex_editor::is_source(path) || path.starts_with("threads") {
            continue;
        }
        let diagnostic = fuzukue_proto::TexDiagnostic {
            path: path.to_string_lossy().into_owned(), line, message: message.trim().to_owned(),
        };
        if !diagnostics.contains(&diagnostic) {
            diagnostics.push(diagnostic);
        }
        if diagnostics.len() == 3 {
            break;
        }
    }
    diagnostics
}

fn latexmk_extra(settings: Option<&HarnessBuild>) -> &[String] {
    settings.map(|build| build.latexmk_extra.as_slice()).unwrap_or_default()
}

async fn build_deck(
    project: &Path,
    deck_rel: &str,
    deck: &Path,
    entry: Option<&Path>,
    cancel: &Cancellation,
    log: &mut BuildLog,
) -> Result<BuildOutputs> {
    let cfg = DeckConfig::read_in_workspace(deck, project)?;
    let settings = cfg.meta.build.as_ref();
    log.engine = settings.and_then(|build| build.engine).map(Engine::name);
    let extra = latexmk_extra(settings);
    if settings.is_none_or(|build| matches!(build.tool, Tool::Auto | Tool::Latexmk)) {
        validate_extra_args(extra)?;
    }
    let entries = settings.map(|build| build.entries.as_slice()).unwrap_or_default();
    let legacy = settings.and_then(|build| build.tex_root.as_deref());
    let selected = match entry {
        Some(root) if legacy == Some(root) => None,
        Some(root) => Some(entries.iter().find(|entry| entry.tex_root == root)
            .with_context(|| crate::l10n::cli_format("tolab-unknown-entry", &[("path", format!("{root:?}"))]))?),
        None => entries.first(),
    };
    let root = selected.map(|entry| entry.tex_root.as_path())
        .or(legacy);
    if let Some(root) = root {
        let deck = deck.canonicalize()?;
        let source = resolve_tex_root(&deck, root)?;
        let tex = tokio::fs::read_to_string(&source).await.unwrap_or_default();
        let explicit_engine = selected.and_then(|entry| entry.engine)
            .or_else(|| settings.and_then(|build| build.engine))
            .or_else(|| tex_build::program_hint(&tex).as_deref().and_then(tex_build::engine_hint));
        let engine = explicit_engine.unwrap_or(Engine::UpLaTeX);
        let fallback_engine = explicit_engine.is_none()
            .then(|| Engine::detect(&tex, cfg.meta.language.as_deref()).ok()).flatten();
        let root = source.strip_prefix(&deck)?;
        log.start(&Path::new(deck_rel).join(root), engine);
        let name = source.file_name().context("Missing TeX root filename")?;
        let pdf = selected.map(|entry| entry.pdf())
            .unwrap_or_else(|| Path::new("build").join(name).with_extension("pdf"));
        if selected.is_some() {
            log.output_log = Some(pdf.with_extension("latexmk-output.txt"));
        }
        let options = SourceOptions { engine, fallback_engine, settings, standalone: false };
        return build_tex_source(&project.canonicalize()?, &deck, &source, pdf, options, cancel, log).await;
    }
    if cfg.meta.imported_latex {
        let engine = fuzukue_cards::latex_book::prepare_build(deck, &cfg)?;
        let source = Path::new("build/paper.tex");
        let out = deck.join("build");
        let request = tools::Request {
            cwd: deck, source, out: &out, base: deck, mode: LatexMode::Imported(engine),
            settings, extra, standalone: false, retry_synctex: false, fallback_engine: None,
        };
        log.start(&Path::new(deck_rel).join(source), engine);
        let log_path = deck.join(source).with_extension("log");
        let run = request.run(log, cancel).await?;
        log.diagnose(&run, &log_path);
        let pdf = source.with_extension("pdf");
        return Ok(BuildOutputs {
            ok: log.produced_pdf(run.status, &deck.join(&pdf)),
            pdf,
            additional_pdfs: Vec::new(),
        });
    }
    if cfg.harness {
        let graph = Graph::load_deck(deck, &cfg, project)?;
        if uses_harness(&cfg, &graph) {
            return harness::build(project, deck, deck_rel, &cfg, &graph, cancel, log).await;
        }
    }
    let (name, tex) = deck_tex(project, deck_rel)?;
    let engine = settings.and_then(|build| build.engine)
        .or_else(|| tex_build::program_hint(&tex).as_deref().and_then(tex_build::engine_hint));
    let mode = LatexMode::Generated(engine);
    let out = deck.join("build");
    ensure!(!out.is_symlink(), "build/ には実ディレクトリが必要");
    let filename = format!("{name}.tex");
    let root = Path::new("build").join(&filename);
    log.start(&Path::new(deck_rel).join(&root), mode.engine());
    tokio::fs::create_dir_all(&out).await
        .with_context(|| format!("Create TeX output directory {}", out.display()))?;
    let source = out.join(&filename);
    tokio::fs::write(&source, tex).await
        .with_context(|| format!("Write generated TeX source {}", source.display()))?;
    let request = tools::Request {
        cwd: &out, source: Path::new(&filename), out: &out, base: deck, mode,
        settings, extra, standalone: false, retry_synctex: false, fallback_engine: None,
    };
    let log_path = out.join(&filename).with_extension("log");
    let previous = tempfile::tempdir_in(&out)?;
    let artifacts = [format!("{name}.pdf"), format!("{name}.synctex.gz")];
    for artifact in &artifacts {
        match tokio::fs::symlink_metadata(out.join(artifact)).await {
            Ok(info) => {
                ensure!(info.is_file(), "build artifact is not a regular file: {artifact}");
                let backup = previous.path().join(format!("{artifact}.previous"));
                tokio::fs::copy(out.join(artifact), &backup).await?;
                std::fs::File::open(backup)?.set_modified(info.modified()?)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let run = request.run(log, cancel).await;
    let ok = run.as_ref().is_ok_and(|run| log.produced_pdf(run.status, &out.join(&artifacts[0])));
    if !ok {
        for artifact in &artifacts {
            let path = out.join(artifact);
            let backup = previous.path().join(format!("{artifact}.previous"));
            if backup.is_file() {
                tokio::fs::rename(backup, path).await?;
            } else if let Err(error) = tokio::fs::remove_file(path).await {
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(error.into());
                }
            }
        }
    }
    let run = run?;
    log.diagnose(&run, &log_path);
    Ok(BuildOutputs {
        ok,
        pdf: root.with_extension("pdf"),
        additional_pdfs: Vec::new(),
    })
}

// latexmk also starts TeX and PDF converters. Stop the whole process group
// and wait for it to release its output before allowing the next build.
pub(crate) async fn run_latex(
    command: &mut Command,
    cancel: &Cancellation,
) -> Result<std::process::Output> {
    use std::process::Stdio;

    cancel.check()?;
    let path = command.as_std().get_envs()
        .find(|(key, _)| *key == "PATH")
        .map(|(_, value)| value.map(|v| v.to_owned()))
        .unwrap_or_else(|| std::env::var_os("PATH"));
    command.env("PATH", std::env::join_paths(tex_build::search_paths(path.as_deref()))?);
    let program = command.as_std().get_program().to_string_lossy().into_owned();
    let cwd = command.as_std().get_current_dir().map(Path::to_path_buf)
        .map_or_else(std::env::current_dir, Ok)
        .context("Determine TeX working directory")?;
    let error = |key| format!("{} (cwd: {})",
        crate::l10n::cli_format(key, &[("tool", program.clone())]), cwd.display());
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut child, job) = crate::job_process::Job::spawn(command, "latex", None)
        .map_err(tools::LaunchError)
        .with_context(|| error("tex-build-start-error"))?;
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let output = async {
        use tokio::io::AsyncReadExt;

        let mut out = Vec::new();
        let mut err = Vec::new();
        let wait = async { child.wait().await.with_context(|| error("tex-build-wait-error")) };
        let stdout = async { stdout.read_to_end(&mut out).await
            .with_context(|| error("tex-build-stdout-error")) };
        let stderr = async { stderr.read_to_end(&mut err).await
            .with_context(|| error("tex-build-stderr-error")) };
        let (status, _, _) = tokio::try_join!(wait, stdout, stderr)?;
        Ok(std::process::Output { status, stdout: out, stderr: err })
    };
    tokio::pin!(output);
    tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            job.stop().with_context(|| error("tex-build-stop-error"))?;
            output.await?;
            Err(crate::cancellation::Cancelled.into())
        }
        result = &mut output => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn tex_search_path_preserves_existing_order() {
        let original = std::env::join_paths(["/example/first", "/example/second"]).unwrap();
        let dirs = tex_build::search_paths(Some(&original));
        assert_eq!(&dirs[..2], &[PathBuf::from("/example/first"), PathBuf::from("/example/second")]);
    }

    #[tokio::test]
    async fn tex_runner_captures_both_pipes_and_exit_status() -> Result<()> {
        for code in [0, 7] {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", &format!("printf stdout; printf stderr >&2; exit {code}")]);
            let output = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                run_latex(&mut command, &Cancellation::default()),
            ).await??;
            assert_eq!(output.status.code(), Some(code));
            assert_eq!(output.stdout, b"stdout");
            assert_eq!(output.stderr, b"stderr");
        }
        Ok(())
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn tex_runner_closes_inherited_pipes_after_the_driver_exits() -> Result<()> {
        // A helper may still own both pipes when latexmk exits successfully.
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 30 & printf pdf; printf warning >&2; exit 0"]);
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            run_latex(&mut command, &Cancellation::default()),
        ).await??;
        assert!(output.status.success());
        assert_eq!(output.stdout, b"pdf");
        assert_eq!(output.stderr, b"warning");
        Ok(())
    }

    fn assert_command(command: &Command, cwd: &Path, args: &[&str]) {
        let command = command.as_std();
        assert_eq!(command.get_program(), "latexmk");
        assert_eq!(command.get_current_dir(), Some(cwd));
        assert_eq!(command.get_args().collect::<Vec<_>>(), args);
    }

    #[test]
    fn unchanged_default_latexmk_commands() -> Result<()> {
        let dir = TestDir::new();
        dir.write("deck.toml", "kind = 'paper'\n");
        let cfg = DeckConfig::read(dir.path())?;
        let build = cfg.meta.build.unwrap_or_default();
        assert!(build.tex_root.is_none());
        let cwd = Path::new("/deck/build");
        let source = Path::new("paper.tex");
        assert_command(
            &latexmk_command(
                cwd,
                source,
                &LatexMode::Generated(build.engine),
                &build.latexmk_extra,
            ),
            cwd,
            &[
                "-pdfdvi",
                "-latex=uplatex -synctex=1 -interaction=nonstopmode -halt-on-error %O %S",
                "-e",
                "$dvipdf = q/dvipdfmx %O -o %D %S/",
                "-file-line-error",
                "paper.tex",
            ],
        );
        assert_command(
            &latexmk_command(cwd, Path::new("cards.tex"), &LatexMode::Harness(Engine::UpLaTeX), &[]),
            cwd,
            &[
                "-pdfdvi",
                "-e",
                "$latex = 'uplatex %O %S'; $bibtex = 'upbibtex %O %B'; $dvipdf = 'dvipdfmx %O -o %D %S';",
                "-synctex=1",
                "-interaction=nonstopmode",
                "-halt-on-error",
                "cards.tex",
            ],
        );
        let cwd = Path::new("/deck");
        assert_command(
            &latexmk_command(
                cwd,
                Path::new("build/paper.tex"),
                &LatexMode::Imported(Engine::PdfLaTeX),
                &[],
            ),
            cwd,
            &[
                "-norc",
                "-no-shell-escape",
                "-interaction=nonstopmode",
                "-halt-on-error",
                "-synctex=1",
                "-pdf",
                "-outdir=build",
                "build/paper.tex",
            ],
        );
        Ok(())
    }

    #[test]
    fn configured_engines_and_root_select_latexmk_arguments() -> Result<()> {
        let dir = TestDir::new();
        dir.write("manuscript/draft.tex", "");
        let out = dir.path().join("build");
        let out_argument = format!("-outdir={}", out.display());
        for (name, flags) in [
            (
                "uplatex-dvipdfmx",
                &[
                    "-pdfdvi",
                    "-e",
                    "$latex = 'uplatex %O %S'; $bibtex = 'upbibtex %O %B'; $dvipdf = 'dvipdfmx %O -o %D %S';",
                ][..],
            ),
            ("lualatex", &["-lualatex"]),
            ("pdflatex", &["-pdf"]),
            ("xelatex", &["-xelatex"]),
        ] {
            dir.write("deck.toml", &format!(
                "[build]\ntex_root = 'manuscript/draft.tex'\nengine = '{name}'\nlatexmk_extra = ['-g', '-time']\n"
            ));
            let settings = DeckConfig::read(dir.path())?.meta.build.unwrap();
            let root = resolve_tex_root(dir.path(), settings.tex_root.as_deref().unwrap())?;
            assert_eq!(root, dir.path().join("manuscript/draft.tex"));
            let engine = settings.engine.unwrap();
            assert_eq!(engine.name(), name);
            let command = source_command(&root, &out, engine, &settings.latexmk_extra)?;
            let mut expected = flags.to_vec();
            expected.extend([
                "-synctex=1",
                "-interaction=nonstopmode",
                "-halt-on-error",
                "-file-line-error",
                &out_argument,
                "-g",
                "-time",
                "./draft.tex",
            ]);
            assert_command(&command, &dir.path().join("manuscript"), &expected);
        }
        for invalid in ["platex", "unknown"] {
            dir.write("deck.toml", &format!("[build]\nengine = '{invalid}'\n"));
            assert!(DeckConfig::read(dir.path()).is_err());
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_tex_roots_and_extra_flags() -> Result<()> {
        let dir = TestDir::new();
        dir.write("project/deck/inside.tex", "");
        dir.write("project/deck/not-tex.txt", "");
        dir.write("project/other.tex", "");
        let deck = dir.path().join("project/deck");
        std::os::unix::fs::symlink("../other.tex", deck.join("escaped.tex"))?;
        std::os::unix::fs::symlink("..", deck.join("escaped-dir"))?;
        let absolute = deck.join("inside.tex");
        for (path, message) in [
            (Path::new("missing.tex"), "ファイルを開けない"),
            (Path::new("../other.tex"), "相対パス"),
            (Path::new("../deck/inside.tex"), "相対パス"),
            (&absolute, "相対パス"),
            (Path::new("escaped.tex"), "デッキの外"),
            (Path::new("escaped-dir/other.tex"), "デッキの外"),
            (Path::new("."), "ファイルではない"),
            (Path::new("not-tex.txt"), ".tex ファイル"),
        ] {
            let err = resolve_tex_root(&deck, path).unwrap_err();
            assert!(err.to_string().contains(message), "{err:#}");
        }
        validate_extra_args(
            &ALLOWED_EXTRA_ARGS
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect::<Vec<_>>(),
        )?;
        for invalid in [
            "-g;true",
            "$(true)",
            "-g\n-time",
            "-e",
            "-r",
            "-shell-escape",
            "-outdir=elsewhere",
            "other.tex",
        ] {
            let err = validate_extra_args(&[invalid.into()]).unwrap_err();
            assert!(err.to_string().contains("latexmk_extra"), "{err:#}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn build_paper_fixture_reports_artifacts_failure_and_rollback() -> Result<()> {
        use std::sync::Arc;

        use axum::{
            body::to_bytes,
            extract::{Query, State},
            Json,
        };
        use serde_json::{json, Value};

        if !crate::test_support::tex::ready("uplatex", &["latexmk", "dvipdfmx"])? {
            return Ok(());
        }

        let dir = TestDir::new();
        let config = "title = 'PDF fixture'\nkind = 'paper'\n";
        dir.write("deck/deck.toml", config);
        dir.write(
            "deck/structure.yaml",
            "sections: [{title: 組版, items: []}]\n",
        );
        let app = Arc::new(crate::Workspace::new(
            dir.path().to_owned(),
            String::new(),
            dir.path().join(".fuzukue"),
            Arc::new(crate::hub::Hub::new()),
        ));
        let build_paper = async || -> Result<Value> {
            let response = crate::mcp::handler(
                State(app.clone()),
                Query(crate::mcp::McpQuery {
                    session: "test".into(),
                    backend: None,
                    workspace: None,
                    job: None,
                }),
                axum::http::HeaderMap::new(),
                Json(json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": "build_paper", "arguments": { "deck": "deck" } },
                })),
            )
            .await;
            let body: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await?)?;
            Ok(body["result"].clone())
        };
        let result = build_paper().await?;
        let built = &result["structuredContent"];
        assert_eq!(result["isError"], false, "{result}");
        assert_eq!(built["tex_root"], "deck/build/paper.tex");
        assert_eq!(built["engine"], "uplatex-dvipdfmx");
        assert_eq!(built["pdf"], "deck/build/paper.pdf");
        assert!(dir.path().join("deck/build/paper.pdf").metadata()?.len() > 0);
        assert!(
            dir.path()
                .join("deck/build/paper.synctex.gz")
                .metadata()?
                .len()
                > 0
        );

        dir.write("deck/deck.toml", &format!(
            "{config}[build]\ntex_root = 'manuscript/draft.tex'\nengine = 'uplatex-dvipdfmx'\nlatexmk_extra = ['-time']\n"
        ));
        let root = "deck/manuscript/draft.tex";
        dir.write(
            root,
            r"\documentclass[uplatex]{jsarticle}
\begin{document}
\input{body}
\end{document}
",
        );
        dir.write("deck/manuscript/body.tex", "原稿のテスト\n");
        dir.write(
            "deck/manuscript/.latexmkrc",
            "$pdf_mode = 1;\nprint \"fixture rc loaded\\n\";\n",
        );
        let result = build_paper().await?;
        let built = &result["structuredContent"];
        assert_eq!(result["isError"], false, "{result}");
        assert_eq!(built["tex_root"], root);
        assert_eq!(built["pdf"], "deck/build/draft.pdf");
        assert!(dir.path().join("deck/build/draft.pdf").metadata()?.len() > 0);
        assert!(
            dir.path()
                .join("deck/build/draft.synctex.gz")
                .metadata()?
                .len()
                > 0
        );

        dir.write("deck/manuscript/body.tex", "\\undefinedFixtureCommand\n");
        let failure = build_paper().await?;
        let failed = &failure["structuredContent"];
        assert_eq!(failure["isError"], true, "{failure}");
        assert_eq!(failed["ok"], false);
        assert_eq!(failed["tex_root"], root);
        assert_eq!(failed["engine"], "uplatex-dvipdfmx");
        let header = format!("tex_root: {root:?}\nengine: uplatex-dvipdfmx\n");
        let log_path = failed["log_path"].as_str().context("missing log_path")?;
        let full_log = std::fs::read_to_string(dir.path().join(log_path))?;
        assert!(full_log.starts_with(&header), "{full_log}");
        assert!(full_log.contains("fixture rc loaded"), "{full_log}");
        assert!(
            full_log.contains("Undefined control sequence"),
            "{full_log}"
        );
        assert!(failed["log"].as_str().unwrap().starts_with(&header));

        std::fs::remove_file(dir.path().join(root))?;
        let missing = build_paper().await?;
        assert_eq!(missing["isError"], true, "{missing}");
        assert!(missing["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("[build].tex_root"));

        dir.write("deck/deck.toml", config);
        let rollback = build_paper().await?;
        assert_eq!(rollback["isError"], false, "{rollback}");
        assert_eq!(
            rollback["structuredContent"]["tex_root"],
            "deck/build/paper.tex"
        );
        assert_eq!(rollback["structuredContent"]["engine"], "uplatex-dvipdfmx");
        Ok(())
    }
}

#[cfg(test)]
#[tokio::test]
async fn tolab_tex_input_renders_literal_unicode_path() -> Result<()> {
    if !crate::test_support::tex::ready("uplatex", &["latexmk", "dvipdfmx"])? {
        return Ok(());
    }
    let root = crate::test_support::TestDir::new();
    let deck = "papers/節 $シェル";
    let name = "節  (A) #%{/本文.tex";
    root.write(&format!("{deck}/{name}"), "Synthetic input.\n");
    root.write(&format!("{deck}/deck.toml"), "kind = 'paper'\n[build]\ntex_root = 'run/main.tex'\n");
    root.write(&format!("{deck}/run/main.tex"), &format!(
        "\\documentclass{{article}}\n\\begin{{document}}\n{}\\end{{document}}\n",
        input(Path::new(name))
    ));
    let result = build(root.path(), deck).await?;
    assert!(result.ok, "{}", result.log);
    assert!(root.path().join(result.pdf).is_file());
    Ok(())
}
