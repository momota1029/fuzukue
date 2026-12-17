//! Ordered, source-aware slide exports. Inputs are never rewritten or executed.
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

pub const USAGE: &str = "fuzukue-cards [--root WORKSPACE] slide (check | anchor | export) <deck> [--all | ID...] [--out FILE]";

#[derive(Deserialize)]
struct Layout {
    sections: Vec<Section>,
}
#[derive(Deserialize)]
struct Section {
    title: String,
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
    let [command, deck, rest @ ..] = args else {
        bail!("{USAGE}")
    };
    let workspace = workspace.canonicalize()?;
    let deck = workspace_paths::resolve(&workspace, &workspace, Path::new(deck))?;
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
    let anchor_path = deck.join("slide-anchors.json");
    let anchors = if anchor_path.exists() {
        serde_json::from_slice(&fs::read(&anchor_path)?)?
    } else {
        Anchors::default()
    };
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
            for id in selected {
                let revision = state.revision(&id)?;
                state.anchors.revisions.insert(id, revision);
            }
            let data = serde_json::to_vec_pretty(&state.anchors)?;
            let mut staged = tempfile::NamedTempFile::new_in(&state.deck)?;
            staged.write_all(&data)?;
            staged.write_all(b"\n")?;
            staged.persist(&anchor_path)?;
            println!("{}", anchor_path.display());
            Ok(true)
        }
        "export" => {
            let [flag, output] = rest else {
                bail!("export requires --out FILE")
            };
            ensure!(flag == "--out", "export requires --out FILE");
            let out =
                workspace_paths::resolve(&state.workspace, &state.workspace, Path::new(output))?;
            ensure!(!out.exists(), "output already exists: {}", out.display());
            for id in &ids {
                let revision = state.revision(id)?;
                ensure!(
                    state.anchors.revisions.get(id) == Some(&revision),
                    "stale or unanchored slide: {id}"
                );
            }
            let tex = state.render()?;
            let parent = out.parent().context("output needs parent")?;
            ensure!(parent.is_dir(), "output parent missing");
            let mut staged = tempfile::NamedTempFile::new_in(parent)?;
            staged.write_all(tex.as_bytes())?;
            staged.persist_noclobber(&out)?;
            println!("{}", out.display());
            Ok(true)
        }
        _ => bail!("{USAGE}"),
    }
}

impl Loaded {
    fn ids(&self) -> Result<Vec<String>> {
        let mut seen = BTreeSet::new();
        let mut ids = Vec::new();
        for section in &self.layout.sections {
            ensure!(!section.title.trim().is_empty(), "empty section title");
            for frame in &section.frames {
                for id in frame.ids() {
                    ensure!(self.graph.cards.contains_key(id), "unknown slide ID: {id}");
                    ensure!(seen.insert(id.to_owned()), "duplicate slide ID: {id}");
                    ids.push(id.to_owned());
                }
                if let Frame::Detail { cards, tex, .. } = frame {
                    ensure!(!cards.is_empty() || tex.is_some(), "empty frame");
                    if let Some(tex) = tex {
                        self.fragment(tex)?;
                        let id = format!("tex:{}", tex.display());
                        ensure!(seen.insert(id.clone()), "duplicate slide fragment: {id}");
                        ids.push(id);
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
    fn render(&self) -> Result<String> {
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
        for section in &self.layout.sections {
            out.push_str(&format!("\\section{{{}}}\n", section.title));
            for frame in &section.frames {
                let title = match frame {
                    Frame::Card(id) => &self.graph.cards[id].title,
                    Frame::Detail { frame, .. } => frame,
                };
                out.push_str(&format!("\\begin{{frame}}[fragile]{{{title}}}\n"));
                for id in frame.ids() {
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
                    out.push_str(&format!(
                        "% slide-id: {id}; revision: {}\n",
                        self.anchors.revisions[&id]
                    ));
                    out.push_str(&self.fragment(path)?);
                    out.push('\n');
                }
                out.push_str("\\end{frame}\n");
            }
        }
        out.push_str("\\end{document}\n");
        Ok(out)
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
