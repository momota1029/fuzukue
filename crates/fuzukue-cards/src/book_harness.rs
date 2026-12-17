//! Local Book exports. Source decks and course ledgers are read-only inputs.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;
use serde_json::json;
use serde_yaml::Value;
use sha2::{Digest, Sha256};

use crate::{course, reading_sync, workspace_paths, Card, CardPart, DeckConfig, Graph};

pub const USAGE: &str = "fuzukue-cards [--root WORKSPACE] book structure <book>
fuzukue-cards [--root WORKSPACE] book sync <book>
fuzukue-cards [--root WORKSPACE] book excerpt <book> (--section KEY | --card ID) [--out FILE]
fuzukue-cards [--root WORKSPACE] book course-structure <lecture> [--out FILE]";

/// Returns false when a sync report contains outstanding findings.
pub fn run(workspace: &Path, args: &[String]) -> Result<bool> {
    if args.is_empty() || matches!(args, [help] if help == "--help") {
        println!("{USAGE}");
        return Ok(true);
    }
    let [command, deck, options @ ..] = args else {
        bail!("{USAGE}")
    };
    let workspace = workspace.canonicalize()?;
    let deck = workspace_paths::resolve(&workspace, &workspace, Path::new(deck))?;
    ensure!(
        deck.is_dir(),
        "expected a deck directory: {}",
        deck.display()
    );
    let cfg = DeckConfig::read_in_workspace(&deck, &workspace)?;
    match (command.as_str(), options) {
        ("structure", []) => {
            let (layout, sections) = layout(&workspace, &deck, &cfg)?;
            write_json(&json!({ "sections": sections, "layout": layout }))?;
        }
        ("sync", []) => {
            let report = reading_sync::check(&workspace, &deck)?;
            write_json(&report)?;
            return Ok(report.ok);
        }
        ("excerpt", [mode, selection, output @ ..])
            if matches!(mode.as_str(), "--section" | "--card") =>
        {
            let out = output_path(&workspace, output)?;
            let excerpt = excerpt(&workspace, &deck, &cfg, mode, selection)?;
            let mut data = serde_json::to_vec_pretty(&excerpt)?;
            data.push(b'\n');
            emit(out.as_deref(), &data)?;
        }
        ("course-structure", output) => {
            let out = output_path(&workspace, output)?;
            let outline = course_structure(&workspace, &deck, &cfg)?;
            emit(out.as_deref(), serde_yaml::to_string(&outline)?.as_bytes())?;
        }
        _ => bail!("{USAGE}"),
    }
    Ok(true)
}

fn layout(
    workspace: &Path,
    deck: &Path,
    cfg: &DeckConfig,
) -> Result<(Value, Vec<course::BookSection>)> {
    let path = workspace_paths::resolve(workspace, deck, &cfg.structure)?;
    let raw =
        fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
    let value =
        serde_yaml::from_str(&raw).with_context(|| format!("cannot parse {}", path.display()))?;
    let sections = course::sections_in(&value)?;
    Ok((value, sections))
}

fn write_json(value: &impl Serialize) -> Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, value)?;
    writeln!(out)?;
    Ok(())
}

fn output_path(workspace: &Path, args: &[String]) -> Result<Option<PathBuf>> {
    match args {
        [] => Ok(None),
        [flag, path] if flag == "--out" && !path.is_empty() => {
            let path = workspace_paths::resolve(workspace, workspace, Path::new(path))?;
            ensure!(!path.exists(), "output already exists: {}", path.display());
            Ok(Some(path))
        }
        _ => bail!("{USAGE}"),
    }
}

fn emit(out: Option<&Path>, data: &[u8]) -> Result<()> {
    let Some(out) = out else {
        return Ok(io::stdout().lock().write_all(data)?);
    };
    let parent = out.parent().context("output needs a parent directory")?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(data)?;
    staged.as_file().sync_all()?;
    staged
        .persist_noclobber(out)
        .with_context(|| format!("cannot create {}", out.display()))?;
    Ok(())
}

fn load_cards(workspace: &Path, deck: &Path, cfg: &DeckConfig) -> Result<Graph> {
    let graph = Graph::load_cards_scoped(deck, &cfg.dirs, Some(workspace))?;
    if let Some(problem) = graph.diagnostics.first() {
        bail!("{}: {}", problem.path.display(), problem.message);
    }
    Ok(graph)
}

#[derive(Serialize)]
struct Outline {
    title: String,
    sections: Vec<OutlineSection>,
}

#[derive(Serialize)]
struct OutlineSection {
    key: String,
    title: String,
    items: Vec<String>,
}

fn course_structure(workspace: &Path, lecture: &Path, cfg: &DeckConfig) -> Result<Outline> {
    let ledger = workspace_paths::resolve(workspace, lecture, Path::new(course::FILE))?;
    ensure!(ledger.is_file(), "{} is missing", ledger.display());
    let course = course::Course::read(lecture)?.context("course.toml is missing")?;
    let book = workspace_paths::resolve(workspace, workspace, Path::new(&course.book))?;
    ensure!(
        book.is_dir() && book != lecture,
        "course must use a separate source deck"
    );
    let graph = load_cards(workspace, lecture, cfg)?;
    let mut sections = Vec::new();
    let mut seen = BTreeSet::new();
    for section in course.sections {
        if !matches!(
            section.status,
            course::Status::Written | course::Status::Done
        ) {
            continue;
        }
        ensure!(
            !section.cards.is_empty(),
            "section {} has no recorded cards",
            section.key
        );
        let from = course::from_value(&course.book, &section.key);
        for id in &section.cards {
            let card = graph
                .cards
                .get(id)
                .with_context(|| format!("missing lecture card {id}"))?;
            ensure!(
                card.from.as_deref() == Some(from.as_str()),
                "lecture card {id} must have from: {from}"
            );
            ensure!(seen.insert(id.clone()), "duplicate lecture card {id}");
        }
        sections.push(OutlineSection {
            key: section.key,
            title: section.title,
            items: section.cards,
        });
    }
    ensure!(
        !sections.is_empty(),
        "course has no written or done sections"
    );
    Ok(Outline {
        title: cfg.meta.title.clone(),
        sections,
    })
}

#[derive(Serialize)]
struct Excerpt<'a> {
    schema: u32,
    deck: &'a Path,
    source_base: PathBuf,

    #[serde(skip_serializing_if = "Option::is_none")]
    section: Option<course::BookSection>,
    cards: Vec<ExcerptCard>,
}

#[derive(Serialize)]
struct ExcerptCard {
    id: String,
    title: String,
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    citation: Option<String>,
    manuscript_ranges: Vec<ManuscriptRange>,
    parts: Vec<ExcerptPart>,
}

#[derive(Serialize)]
struct ManuscriptRange {
    location: String,
    origin: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    status: &'static str,
}

#[derive(Serialize)]
struct ExcerptPart {
    part: &'static str,
    path: PathBuf,
    first_line: u64,
    last_line: u64,
    sha256: String,
    text: String,
}

fn excerpt<'a>(
    workspace: &Path,
    deck: &'a Path,
    cfg: &DeckConfig,
    mode: &str,
    selection: &str,
) -> Result<Excerpt<'a>> {
    let section = if mode == "--section" {
        let (_, sections) = layout(workspace, deck, cfg)?;
        Some(
            sections
                .into_iter()
                .find(|s| s.key == selection)
                .with_context(|| format!("unknown book section {selection}"))?,
        )
    } else {
        None
    };
    let ids = section
        .as_ref()
        .map_or_else(|| vec![selection.to_owned()], |s| s.cards.clone());
    ensure!(!ids.is_empty(), "empty book section {selection}");
    let mut graph = load_cards(workspace, deck, cfg)?;
    let main = reading_sync::manuscript_main(workspace, deck, cfg)?;
    let source_root = main.as_deref().and_then(Path::parent).unwrap_or(deck);
    let source_base = source_root.strip_prefix(workspace)?.to_owned();
    let deck_relative = deck.strip_prefix(workspace)?;
    let mut files = BTreeMap::new();
    let mut cards = Vec::new();
    for id in ids {
        let card = graph
            .cards
            .remove(&id)
            .with_context(|| format!("missing book card {id}"))?;
        let manuscript_ranges = reading_sync::range_locations(&card)
            .into_iter()
            .map(|location| {
                let sha256 = card.source_sha256.get(location);
                let status = match sha256 {
                    Some(expected) => reading_sync::compare_range(
                        workspace,
                        source_root,
                        location,
                        expected,
                        &mut files,
                    )
                    .err()
                    .unwrap_or("matched"),
                    None => "untracked",
                };
                let origin = if card.proof_sources.contains(location) {
                    if card.source.as_ref() == Some(location)
                        || card.additional_sources.contains(location)
                    {
                        "statement_and_proof"
                    } else {
                        "proof"
                    }
                } else if card.source.as_ref() == Some(location)
                    || card.additional_sources.contains(location)
                {
                    "statement"
                } else {
                    "unspecified"
                };
                ManuscriptRange {
                    location: location.clone(),
                    origin,
                    sha256: sha256.cloned(),
                    status,
                }
            })
            .collect();
        let parts = excerpt_parts(&card, deck_relative);
        ensure!(
            !parts.is_empty(),
            "book card {id} has no statement, proof or standalone Markdown body"
        );
        cards.push(ExcerptCard {
            id,
            title: card.title,
            kind: card.kind,
            citation: card.source,
            manuscript_ranges,
            parts,
        });
    }
    Ok(Excerpt {
        schema: 1,
        deck: deck_relative,
        source_base,
        section,
        cards,
    })
}

fn excerpt_parts(card: &Card, deck: &Path) -> Vec<ExcerptPart> {
    let mut parts = Vec::new();
    for (name, part) in [("statement", &card.statement), ("proof", &card.proof)] {
        if let Some(CardPart { text, line }) = part {
            let file = format!("{name}.tex");
            let path = card
                .tex
                .iter()
                .find(|path| path.ends_with(&file))
                .unwrap_or(&card.path);
            if let Some(part) = excerpt_part(name, deck.join(path), *line, text) {
                parts.push(part);
            }
        }
    }
    if card.statement.is_none() && card.proof.is_none() && card.tex.is_empty() {
        parts.extend(excerpt_part(
            "body",
            deck.join(&card.path),
            card.body_line,
            &card.body,
        ));
    }
    parts
}

fn excerpt_part(
    part: &'static str,
    path: PathBuf,
    first_line: u64,
    text: &str,
) -> Option<ExcerptPart> {
    let count = text.split_inclusive('\n').count() as u64;
    if count == 0 {
        return None;
    }
    Some(ExcerptPart {
        part,
        path,
        first_line,
        last_line: first_line + count - 1,
        sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
        text: text.to_owned(),
    })
}
