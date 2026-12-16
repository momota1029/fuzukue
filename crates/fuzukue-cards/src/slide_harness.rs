//! Ordered, source-aware slide exports. Inputs are never rewritten or executed.
pub(crate) mod plan;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    reading_sync::{self, SourceFile, SourceRange},
    workspace_paths, Card, DeckConfig, Graph,
};

pub const USAGE: &str = "fuzukue-cards [--root WORKSPACE] slide check <deck>
fuzukue-cards [--root WORKSPACE] slide check <slide-harness.toml> [--html] [--pdf FILE]
fuzukue-cards [--root WORKSPACE] slide anchor <slide-harness.toml> (--all | ID...) [--html]
fuzukue-cards [--root WORKSPACE] slide preview <slide-harness.toml> --out FILE.html [--with-comments]
fuzukue-cards [--root WORKSPACE] slide anchor <deck> (--all | ID...)
fuzukue-cards [--root WORKSPACE] slide export <deck> --out FILE
fuzukue-cards [--root WORKSPACE] slide map <deck> --tex FILE [--pdf FILE]";

#[derive(Deserialize)]
struct Layout {
    title: Option<String>,
    sections: Vec<Section>,
}
#[derive(Deserialize)]
struct Section {
    title: String,
    #[serde(alias = "items")]
    frames: Vec<Frame>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Frame {
    Card(String),
    Detail {
        frame: String,
        #[serde(default)]
        cards: Vec<String>,
        tex: Option<PathBuf>,
    },
}
#[derive(Default, Deserialize, Serialize)]
struct Anchors {
    revisions: BTreeMap<String, String>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Serialize)]
struct FrameMap {
    title: String,
    ids: Vec<String>,
    first_line: usize,
    synctex_line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pages: Option<Vec<usize>>,
}

struct Loaded {
    workspace: PathBuf,
    deck: PathBuf,
    cfg: DeckConfig,
    layout: Layout,
    graph: Graph,
    anchors: Anchors,
}

pub fn run(workspace: &Path, args: &[String]) -> Result<bool> {
    if args.is_empty() || matches!(args, [help] if help == "--help" || help == "-h") {
        println!("{USAGE}");
        return Ok(true);
    }
    let [command, deck, rest @ ..] = args else {
        bail!("{USAGE}")
    };
    let workspace = workspace.canonicalize()?;
    let deck = workspace_paths::resolve(&workspace, &workspace, Path::new(deck))?;
    if deck.is_file() && deck.extension().is_some_and(|ext| ext == "toml") {
        return plan::run(&workspace, &deck, command, rest);
    }
    ensure!(deck.is_dir(), "expected slide deck: {}", deck.display());
    let cfg = DeckConfig::read_in_workspace(&deck, &workspace)?;
    ensure!(cfg.meta.kind == "slides", "deck is not slides");
    for (_, root) in cfg.external_roots(&workspace, &deck) {
        let root = root?.canonicalize()?;
        workspace_paths::resolve(&workspace, &workspace, &root)?;
    }
    let layout_path = workspace_paths::resolve(&workspace, &deck, &cfg.structure)?;
    let layout: Layout = serde_yaml::from_str(&fs::read_to_string(&layout_path)?)?;
    let graph = Graph::load_deck(&deck, &cfg, &workspace)?;
    if let Some(problem) = graph.diagnostics.first() {
        bail!("{}: {}", problem.path.display(), problem.message);
    }
    let anchor_path = deck.join("slide-anchors.json");
    let original = read_anchors(&anchor_path)?;
    let anchors = original
        .as_deref()
        .map(serde_json::from_slice)
        .transpose()?
        .unwrap_or_default();
    let mut state = Loaded {
        workspace,
        deck,
        cfg,
        layout,
        graph,
        anchors,
    };
    let ids = state.ids()?;
    match command.as_str() {
        "check" if rest.is_empty() => {
            let mut ok = true;
            for removed in state
                .anchors
                .revisions
                .keys()
                .filter(|id| !ids.contains(id))
            {
                println!("removed {removed}");
                ok = false;
            }
            for id in ids {
                match state.revision(&id) {
                    Ok(revision) if state.anchors.revisions.get(&id) == Some(&revision) => {
                        println!("ok {id}")
                    }
                    Ok(_) => {
                        println!("stale or unanchored {id}");
                        ok = false;
                    }
                    Err(error) => {
                        println!("invalid {id}: {error:#}");
                        ok = false;
                    }
                }
            }
            Ok(ok)
        }
        "anchor" => {
            ensure!(!rest.is_empty(), "anchor requires --all or IDs");
            let selected: Vec<String> = if rest == ["--all"] {
                ids.clone()
            } else {
                rest.to_vec()
            };
            for id in &selected {
                ensure!(ids.contains(id), "slide ID not in structure: {id}");
            }
            if rest == ["--all"] {
                state.anchors.revisions.retain(|id, _| ids.contains(id));
            }
            for id in selected {
                let revision = state.revision(&id)?;
                state.anchors.revisions.insert(id, revision);
            }
            let data = serde_json::to_vec_pretty(&state.anchors)?;
            save_anchors(&anchor_path, &data, &original)?;
            Ok(true)
        }
        "export" | "map" => {
            for id in &ids {
                let revision = state.revision(id)?;
                ensure!(
                    state.anchors.revisions.get(id) == Some(&revision),
                    "stale or unanchored slide: {id}"
                );
            }
            let (tex, frames) = state.render()?;
            if command == "map" {
                show_map(&state.workspace, rest, &tex, frames)?;
                return Ok(true);
            }
            let [flag, output] = rest else {
                bail!("export requires --out FILE")
            };
            ensure!(flag == "--out", "export requires --out FILE");
            write_export(&state.workspace, output, tex.as_bytes())?;
            Ok(true)
        }
        _ => bail!("{USAGE}"),
    }
}

fn write_export(workspace: &Path, output: &str, content: &[u8]) -> Result<()> {
    let out = workspace_paths::resolve(workspace, workspace, Path::new(output))?;
    ensure!(!out.exists(), "output already exists: {}", out.display());
    let parent = out.parent().context("output needs parent")?;
    ensure!(parent.is_dir(), "output parent missing");
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(content)?;
    staged.persist_noclobber(&out)?;
    println!("{}", out.display());
    Ok(())
}

fn save_anchors(path: &Path, data: &[u8], original: &Option<Vec<u8>>) -> Result<()> {
    let mut staged =
        tempfile::NamedTempFile::new_in(path.parent().context("missing anchor directory")?)?;
    staged.write_all(data)?;
    staged.write_all(b"\n")?;
    staged.as_file().sync_all()?;
    ensure!(
        &read_anchors(path)? == original,
        "slide anchors changed during review"
    );
    if original.is_some() {
        staged.persist(path)?;
    } else {
        staged.persist_noclobber(path)?;
    }
    println!("{}", path.display());
    Ok(())
}

fn read_anchors(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
        Ok(meta) => {
            ensure!(meta.is_file(), "expected a regular slide-anchors.json");
            Ok(Some(fs::read(path)?))
        }
    }
}

fn show_map(
    workspace: &Path,
    args: &[String],
    rendered: &str,
    mut frames: Vec<FrameMap>,
) -> Result<()> {
    let (tex, pdf) = match args {
        [flag, tex] if flag == "--tex" => (tex, None),
        [flag, tex, option, pdf] if flag == "--tex" && option == "--pdf" => (tex, Some(pdf)),
        _ => bail!("{USAGE}"),
    };
    let source = workspace_paths::resolve(workspace, workspace, Path::new(tex))?;
    ensure!(
        source.is_file() && fs::read(&source)? == rendered.as_bytes(),
        "missing, edited or outdated slide export"
    );
    if let Some(pdf) = pdf {
        let pdf = workspace_paths::resolve(workspace, workspace, Path::new(pdf))?;
        ensure!(
            pdf.is_file()
                && pdf
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("pdf")),
            "expected a PDF"
        );
        for frame in &mut frames {
            let spec = format!("{}:1:{}", frame.synctex_line, source.display());
            let result = std::process::Command::new("synctex")
                .args(["view", "-i", &spec, "-o"])
                .arg(&pdf)
                .current_dir(workspace)
                .output()
                .context("cannot start synctex view")?;
            ensure!(
                result.status.success(),
                "SyncTeX failed at line {}",
                frame.synctex_line
            );
            let mut pages = BTreeSet::new();
            for value in std::str::from_utf8(&result.stdout)?
                .lines()
                .filter_map(|line| line.strip_prefix("Page:"))
            {
                let page = value
                    .trim()
                    .parse::<usize>()
                    .context("invalid SyncTeX page")?;
                ensure!(page > 0, "invalid SyncTeX page");
                pages.insert(page);
            }
            ensure!(
                !pages.is_empty(),
                "no SyncTeX hit at line {}",
                frame.synctex_line
            );
            frame.pages = Some(pages.into_iter().collect());
        }
    }
    println!("{}", serde_json::to_string_pretty(&frames)?);
    Ok(())
}

impl Loaded {
    fn ids(&self) -> Result<Vec<String>> {
        let mut seen = BTreeSet::new();
        let mut ids = Vec::new();
        for section in &self.layout.sections {
            ensure!(!section.title.trim().is_empty(), "empty section title");
            for frame in &section.frames {
                let mut members = BTreeSet::new();
                for id in frame.ids() {
                    ensure!(
                        !id.starts_with("tex:"),
                        "reserved slide fragment prefix: {id}"
                    );
                    ensure!(self.graph.cards.contains_key(id), "unknown slide ID: {id}");
                    ensure!(members.insert(id), "duplicate slide ID: {id}");
                    if seen.insert(id.to_owned()) {
                        ids.push(id.to_owned());
                    }
                }
                if let Frame::Detail { cards, tex, .. } = frame {
                    ensure!(!cards.is_empty() || tex.is_some(), "empty frame");
                    if let Some(tex) = tex {
                        self.fragment(tex)?;
                        let id = format!("tex:{}", tex.display());
                        if seen.insert(id.clone()) {
                            ids.push(id);
                        }
                    }
                }
            }
        }
        Ok(ids)
    }
    fn fragment(&self, path: &Path) -> Result<String> {
        let file = workspace_paths::resolve(&self.workspace, &self.deck, path)?;
        ensure!(file.is_file(), "missing TeX: {}", file.display());
        Ok(fs::read_to_string(file)?)
    }
    fn card_files(&self, card: &Card) -> Result<Vec<PathBuf>> {
        let mut paths = vec![card.path.clone()];
        paths.extend(card.tex.iter().cloned());
        paths
            .into_iter()
            .map(|path| workspace_paths::resolve(&self.workspace, &self.deck, &path))
            .collect()
    }
    fn revision(&self, id: &str) -> Result<String> {
        if let Some(fragment) = id.strip_prefix("tex:") {
            let path = workspace_paths::resolve(&self.workspace, &self.deck, Path::new(fragment))?;
            ensure!(path.is_file(), "missing TeX: {}", path.display());
            return Ok(format!("{:x}", Sha256::digest(fs::read(path)?)));
        }
        let card = &self.graph.cards[id];
        let mut hash = Sha256::new();
        for path in self.card_files(card)? {
            ensure!(path.is_file(), "missing card source: {}", path.display());
            hash.update(
                path.strip_prefix(&self.workspace)?
                    .to_string_lossy()
                    .as_bytes(),
            );
            hash.update(fs::read(path)?);
        }
        let origin = if let Some((ns, _)) = id.split_once(':') {
            let (_, root) = self
                .cfg
                .external_roots(&self.workspace, &self.deck)
                .find(|(name, _)| *name == ns)
                .context("unknown external namespace")?;
            root?.canonicalize()?
        } else {
            self.deck.clone()
        };
        let external_cfg = if origin == self.deck {
            None
        } else {
            Some(DeckConfig::read_in_workspace(&origin, &self.workspace)?)
        };
        let source_main = reading_sync::manuscript_main(
            &self.workspace,
            &origin,
            external_cfg.as_ref().unwrap_or(&self.cfg),
        )?;
        let source_root = source_main
            .as_deref()
            .and_then(Path::parent)
            .unwrap_or(&origin);
        for source in reading_sync::range_locations(card) {
            let range = SourceRange::parse(source).context("invalid source range")?;
            let file = workspace_paths::resolve(&self.workspace, source_root, &range.path)?;
            let content = SourceFile::read(&file)
                .with_context(|| format!("missing source: {}", file.display()))?;
            let actual = content.range_hash(&range).context("invalid source range")?;
            if let Some(expected) = card.source_sha256.get(source) {
                ensure!(
                    actual.eq_ignore_ascii_case(expected),
                    "changed source: {source}"
                );
            }
            hash.update(source.as_bytes());
            hash.update(actual.as_bytes());
        }
        Ok(format!("{:x}", hash.finalize()))
    }
    fn render(&self) -> Result<(String, Vec<FrameMap>)> {
        let options = self.cfg.meta.slides.as_ref();
        let ratio = options
            .and_then(|s| s.aspect_ratio.as_ref())
            .map(|r| match r {
                crate::AspectRatio::Code(n) => n.to_string(),
                crate::AspectRatio::Text(s) => s.replace(':', ""),
            })
            .unwrap_or_else(|| "169".into());
        ensure!(
            matches!(
                ratio.as_str(),
                "2013" | "1610" | "169" | "149" | "141" | "54" | "43" | "32"
            ),
            "invalid aspect ratio"
        );
        let mut out = format!("% Generated by fuzukue-cards slide export; edit source files instead.\n\\documentclass[dvipdfmx,uplatex,notheorems,aspectratio={ratio}]{{beamer}}\n\\usepackage{{bxdpx-beamer,pxjahyper,mathtools}}\n");
        if let Some(theme) = options.and_then(|s| s.theme.as_deref()) {
            ensure!(
                theme.bytes().all(|b| b.is_ascii_alphabetic()),
                "invalid theme"
            );
            out.push_str(&format!("\\usetheme{{{theme}}}\n"));
        }
        for (name, value) in &self.cfg.meta.macros {
            ensure!(
                name.bytes().all(|b| b.is_ascii_alphabetic()),
                "invalid macro name"
            );
            out.push_str(&format!("\\newcommand{{\\{name}}}{{{value}}}\n"));
        }
        for (name, (value, count)) in &self.cfg.meta.macros_with_args {
            ensure!(
                name.bytes().all(|b| b.is_ascii_alphabetic()),
                "invalid macro name"
            );
            out.push_str(&format!("\\newcommand{{\\{name}}}[{count}]{{{value}}}\n"));
        }
        let title = options
            .and_then(|s| s.title.as_deref())
            .or(self.layout.title.as_deref())
            .unwrap_or(&self.cfg.meta.title);
        out.push_str(&format!("\\title{{{title}}}\n"));
        if let Some(author) =
            options
                .and_then(|s| s.author.as_deref())
                .or(self.cfg.meta.author.as_deref())
        {
            out.push_str(&format!("\\author{{{author}}}\n"));
        }
        if let Some(date) =
            options
                .and_then(|s| s.date.as_deref())
                .or(self.cfg.meta.date.as_deref())
        {
            out.push_str(&format!("\\date{{{date}}}\n"));
        }
        out.push_str("\\begin{document}\n\\frame{\\titlepage}\n");
        let mut frames = Vec::new();
        let mut line = out.lines().count() + 1;
        for section in &self.layout.sections {
            let section_start = out.len();
            out.push_str(&format!("\\section{{{}}}\n", section.title));
            line += out[section_start..].lines().count();
            for frame in &section.frames {
                let mut ids = Vec::new();
                let start = out.len();
                let title = match frame {
                    Frame::Card(id) => &self.graph.cards[id].title,
                    Frame::Detail { frame, .. } => frame,
                };
                out.push_str(&format!("\\begin{{frame}}[fragile]{{{title}}}\n"));
                for id in frame.ids() {
                    ids.push(id.to_owned());
                    let card = &self.graph.cards[id];
                    out.push_str(&format!(
                        "% slide-id: {id}; revision: {}; card: {}\n",
                        self.anchors.revisions[id],
                        card.path.display()
                    ));
                    for source in reading_sync::range_locations(card) {
                        out.push_str(&format!("% source: {source}\n"));
                    }
                    let preferred = card
                        .tex
                        .iter()
                        .find(|p| p.file_name().is_some_and(|s| s == "slide.tex"))
                        .or_else(|| {
                            card.tex
                                .iter()
                                .find(|p| p.file_name().is_some_and(|s| s == "statement.tex"))
                        });
                    if let Some(path) = preferred {
                        let file = workspace_paths::resolve(&self.workspace, &self.deck, path)?;
                        out.push_str(&fs::read_to_string(file)?);
                    } else {
                        out.push_str(&card.body);
                    }
                    out.push('\n');
                }
                if let Frame::Detail {
                    tex: Some(path), ..
                } = frame
                {
                    let id = format!("tex:{}", path.display());
                    ids.push(id.clone());
                    out.push_str(&format!(
                        "% slide-id: {id}; revision: {}\n",
                        self.anchors.revisions[&id]
                    ));
                    out.push_str(&self.fragment(path)?);
                    out.push('\n');
                }
                // Beamer reads fragile content back at the closing delimiter.
                // The opening line can still point at the previous page.
                let synctex_line = line + out[start..].lines().count();
                frames.push(FrameMap {
                    title: title.clone(),
                    ids,
                    first_line: line,
                    synctex_line,
                    pages: None,
                });
                out.push_str("\\end{frame}\n");
                line = synctex_line + 1;
            }
        }
        out.push_str("\\end{document}\n");
        Ok((out, frames))
    }
}
impl Frame {
    fn ids(&self) -> Vec<&str> {
        match self {
            Self::Card(id) => vec![id],
            Self::Detail { cards, .. } => cards.iter().map(String::as_str).collect(),
        }
    }
}
