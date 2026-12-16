//! Bundled research skills and the native card data used by method readers.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::Path;

use anyhow::{bail, ensure, Context, Result};
use fuzukue_cards::{workspace_paths, Graph, Severity};
use serde::Serialize;

// List public assets explicitly so local corpus files never enter a binary.
macro_rules! assets {
    ($($path:literal),+ $(,)?) => {
        &[$(($path, include_bytes!(concat!("../../../skills/", $path)).as_slice())),+]
    };
}

const ASSETS: &[(&str, &[u8])] = assets![
    "book-harness/SKILL.md",
    "literature-harness/SKILL.md",
    "slide-harness/SKILL.md",
    "method-harness/SKILL.md",
    "method-harness/assets/native-check.toml",
    "method-harness/assets/native-preview-scripts.html",
    "method-harness/assets/native-preview.css",
    "method-harness/assets/native-reader.html",
    "method-harness/assets/native.toml",
    "method-harness/agents/openai.yaml",
    "method-harness/references/harness.md",
    "paper-structure/SKILL.md",
    "paper-structure/agents/openai.yaml",
    "paper-writing/SKILL.md",
    "paper-writing/references/manuscript-conventions.md",
    "paper-writing/references/style-corpus.md",
    "writing-harness/SKILL.md",
    "writing-harness/agents/openai.yaml",
    "writing-harness/assets/card-templates/en/definition.md",
    "writing-harness/assets/card-templates/en/explanation.md",
    "writing-harness/assets/card-templates/en/proposition.md",
    "writing-harness/assets/card-templates/ja/definition.md",
    "writing-harness/assets/card-templates/ja/explanation.md",
    "writing-harness/assets/card-templates/ja/proposition.md",
    "writing-harness/assets/comment-layer.js",
    "writing-harness/assets/native-reader.html",
    "writing-harness/assets/native-viewer.html",
    "writing-harness/assets/native.toml",
    "writing-harness/assets/review-README.md",
    "writing-harness/assets/template/harness.toml",
    "writing-harness/assets/template/story.md",
    "writing-harness/assets/template/structure.yaml",
    "writing-harness/assets/template/style.toml",
    "writing-harness/assets/template/vocab.toml",
    "writing-harness/references/cards.md",
    "writing-harness/references/harnesses.md",
    "writing-harness/references/outputs-and-editor.md",
    "writing-harness/references/review-loop.md",
];

const FAMILIES: &[&str] = &["book", "literature", "method", "slide", "writing"];
mod worker;
mod audit;

pub(crate) fn stage(dir: &Path) -> Result<()> {
    for (name, bytes) in ASSETS {
        let destination = dir.join(name);
        fs::create_dir_all(destination.parent().unwrap())?;
        fs::write(destination, bytes)?;
    }
    let executable = std::env::current_exe()?;
    let executable = executable.to_str().context("Server executable path is not UTF-8")?;
    for family in FAMILIES {
        fs::write(dir.join(format!("{family}-harness")).join("fuzukue-server-path.txt"), executable)?;
    }
    Ok(())
}

#[derive(Serialize)]
struct BookFact<'a> {
    title: &'a str,
    path: &'a Path,
    statement: &'a str,
    proof_id: &'a str,
    proof: &'a str,
    requires: Vec<&'a str>,
}

fn book_facts(graph: &Graph) -> Result<BTreeMap<&str, BookFact<'_>>> {
    let local = || graph.cards.values().filter(|card| !card.external);
    let mut author_proofs = BTreeMap::new();
    for proof in local().filter(|card| {
        matches!(card.kind.as_str(), "explanation" | "expl") && card.role.as_deref() == Some("proof")
    }) {
        for id in &proof.explains {
            ensure!(author_proofs.insert(id.as_str(), proof).is_none(), "multiple author proofs for {id}");
        }
    }
    let mut facts = BTreeMap::new();
    for card in local() {
        let Some(statement) = card.statement.as_ref().filter(|part| !part.text.trim().is_empty()) else {
            continue;
        };
        let author = author_proofs.get(card.id.as_str()).copied();
        let proof = author
            .and_then(|card| card.prose.as_ref().map(|part| (card.id.as_str(), part.text.as_str())))
            .or_else(|| card.proof.as_ref().map(|part| (card.id.as_str(), part.text.as_str())));
        let (proof_id, proof) = proof.unwrap_or_default();
        let requires = card.links.iter().chain(author.into_iter().flat_map(|proof| &proof.links))
            .filter(|link| link.rel == "requires").map(|link| link.to.as_str()).collect();
        facts.insert(card.id.as_str(), BookFact {
            title: &card.title,
            path: &card.path,
            statement: &statement.text,
            proof_id,
            proof,
            requires,
        });
    }
    Ok(facts)
}

fn load_book_graph(workspace: &Path, deck: &Path) -> Result<Graph> {
    let workspace = workspace.canonicalize()?;
    let deck = workspace_paths::resolve(&workspace, &workspace, deck)?;
    ensure!(deck.is_dir(), "deck is not a directory: {}", deck.display());
    let graph = Graph::open_local_in_workspace(&deck, &workspace)?;
    if let Some(issue) = graph.diagnostics.iter().find(|issue| issue.severity == Severity::Error) {
        bail!("{}: {}", issue.path.display(), issue.message);
    }
    Ok(graph)
}

fn load_book_facts(workspace: &Path, deck: &Path) -> Result<serde_json::Value> {
    Ok(serde_json::to_value(book_facts(&load_book_graph(workspace, deck)?)?)?)
}

mod native;

pub fn cli(args: impl Iterator<Item = OsString>) -> Result<()> {
    let args: Vec<_> = args.collect();
    if matches!(args.first().and_then(|value| value.to_str()), Some("studio" | "read-batch" | "book" | "literature" | "method" | "slide" | "writing" | "comment-layer")) {
        let status = native::dispatch(&args);
        if status != 0 {
            std::process::exit(status);
        }
        return Ok(());
    }
    let usage = native::USAGE;
    match args.as_slice() {
        [flag] if flag == OsStr::new("--help") => println!("{usage}"),
        [command, options @ ..] if command == OsStr::new("audit-skills") => audit::check(options)?,
        [command, family, rest @ ..] if command == OsStr::new("guide") && rest.len() <= 1 => {
            worker::guide(family, rest.first().map(OsString::as_os_str))?;
        }
        [command, dir] if command == OsStr::new("export-worker-skills") => worker::export(Path::new(dir), None)?,
        [command, dir, flag, launcher] if command == OsStr::new("export-worker-skills") && flag == OsStr::new("--launcher") => {
            worker::export(Path::new(dir), Some(Path::new(launcher)))?;
        }
        [command, dir] if command == OsStr::new("export-skills") => {
            let dir = Path::new(dir);
            fs::create_dir(dir).with_context(|| format!("create {}", dir.display()))?;
            stage(dir)?;
        }
        [command, workspace, deck] if command == OsStr::new("cards") => {
            let graph = load_book_graph(Path::new(workspace), Path::new(deck))?;
            serde_json::to_writer(std::io::stdout().lock(), &book_facts(&graph)?)?;
        }
        _ => bail!("{usage}"),
    }
    Ok(())
}
