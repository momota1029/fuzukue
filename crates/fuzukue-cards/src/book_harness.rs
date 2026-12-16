//! Local Book exports and revision-checked updates of imported Markdown pool cards.

mod audit;
mod distribute;
mod fitch;
mod legacy;
mod pool;
mod progress;
mod reader;
mod tex;
mod truth;

// Use the same proof-sensitive versions for slides and Method reader links.
pub use crate::slide_harness::plan::sources::book::RouteEvidence;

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

pub const USAGE: &str = "fuzukue-cards [--root WORKSPACE] book structure <book> [--route SLUG] [--out FILE]
fuzukue-cards [--root WORKSPACE] book sync <book> [--route SLUG]
fuzukue-cards [--root WORKSPACE] book save <book> --route SLUG --out FILE
fuzukue-cards [--root WORKSPACE] book save <book> --route SLUG --card ID --revision SHA256 --from FILE
fuzukue-cards [--root WORKSPACE] book set-owner <book> --route SLUG --card ID --revision SHA256 --owner ROUTE
fuzukue-cards [--root WORKSPACE] book excerpt <book> [--route SLUG] (--section KEY | --card ID) [--out FILE]
fuzukue-cards [--root WORKSPACE] book plan-lesson <book> [--route SLUG] --goal ID... [--include ID]... [--decisions FILE] [--verify FILE] [--out FILE]
fuzukue-cards [--root WORKSPACE] book preflight <book> [--route SLUG] [--out FILE]
fuzukue-cards [--root WORKSPACE] book compare-readers <book> [--route SLUG] --prior FILE [--out FILE]
fuzukue-cards [--root WORKSPACE] book split-reader <book> [--route SLUG] --out DIR
fuzukue-cards [--root WORKSPACE] book check-truth-tables <book> [--route SLUG] --card ID --count N [--aliases FILE] [--witness N=T|F]...
fuzukue-cards [--root WORKSPACE] book check-fitch <book> [--route SLUG] --card ID [--card ID]... [--additional] [--fol] [--partial ID]... [--candidate ID]...
fuzukue-cards [--root WORKSPACE] book check-fitch <cards-dir> --ids FILE [--additional] [--fol] [--partial ID]... [--candidate ID]...
fuzukue-cards [--root WORKSPACE] book fitch-labels <freeze|expand> FILE [--out FILE]
fuzukue-cards [--root WORKSPACE] book split-html FILE --expected SHA256 --out DIR
fuzukue-cards [--root WORKSPACE] book import-tex FILE --route SLUG --area AREA [--lines START-END]... [--owner ROUTE] [--map FILE] [--out NEW_BOOK]
fuzukue-cards [--root WORKSPACE] book verify-import BOOK --route SLUG --tex FILE [--lines START-END]...
fuzukue-cards [--root WORKSPACE] book view-truth-rows PACKET
fuzukue-cards [--root WORKSPACE] book review-exposure INPUT [--changed ID...]
fuzukue-cards [--root WORKSPACE] book omission-evidence PACKET --share DIR --pairs FILE --plan JSON --out NEW_DIR
fuzukue-cards [--root WORKSPACE] book review-ledger BOOK --route SLUG --input INPUT [--cards-file FILE]
fuzukue-cards [--root WORKSPACE] book plan-review-batches BOOK --route SLUG --cards-file FILE --role math|source --limits N... [--dispatch-limit N] [--out NEW_DIR]
fuzukue-cards [--root WORKSPACE] book trial-check BOOK --route SLUG --source-id ID --source-text PATH [--source-text PATH]... [--review-input DIR]
fuzukue-cards [--root WORKSPACE] book audit-density BOOK --route SLUG --edition DIR --aux FILE
fuzukue-cards [--root WORKSPACE] book locator-audit BOOK --route SLUG [--source-plan JSON] [--out FILE]
fuzukue-cards [--root WORKSPACE] book estimate-walk PREVIEW.json CHECKED.json CHECKED.json... [--deadline RFC3339]
fuzukue-cards [--root WORKSPACE] book check-lesson-links LESSON PARENT PROOF.json TARGETS.json
fuzukue-cards [--root WORKSPACE] book extract-reader PARENT --bundle DIR --expected SHA256 [--origin CHECKED BUNDLE SHA256]... [--verify-edition] (--catalog | --section ID | --plan JSON) [--out NEW_DIR]
fuzukue-cards [--root WORKSPACE] book reader-progress <book> --route SLUG --expected SHA256 --works FILE [--prior REPORT SHA256]... [--out FILE]
fuzukue-cards [--root WORKSPACE] book course-structure <lecture> [--out FILE]";

/// Returns false when a sync or preflight report contains outstanding findings.
pub fn run(workspace: &Path, args: &[String]) -> Result<bool> {
    if args.is_empty() || matches!(args, [help] if help == "--help") {
        println!("{USAGE}");
        return Ok(true);
    }
    let [command, deck, options @ ..] = args else {
        bail!("{USAGE}")
    };
    let workspace = workspace.canonicalize()?;
    if let Some(result) = audit::standalone(&workspace, command, deck, options) {
        return result;
    }
    if command == "import-tex" {
        tex::import(&workspace, deck, options)?;
        return Ok(true);
    }
    if command == "split-html" {
        distribute::split(&workspace, deck, options)?;
        return Ok(true);
    }
    if command == "fitch-labels" {
        fitch::rewrite(&workspace, deck, options)?;
        return Ok(true);
    }
    let requested = workspace.join(deck);
    let deck = workspace_paths::resolve(&workspace, &workspace, Path::new(deck))?;
    if matches!(command.as_str(), "save" | "set-owner") {
        ensure!(deck == requested, "use the original book path for edits");
    }
    ensure!(
        deck.is_dir(),
        "expected a deck directory: {}",
        deck.display()
    );
    let mut cfg = DeckConfig::read_in_workspace(&deck, &workspace)?;
    let (route, options) = match options {
        [flag, slug, rest @ ..]
            if flag == "--route"
                && matches!(
                    command.as_str(),
                    "structure"
                        | "excerpt"
                        | "sync"
                        | "save"
                        | "set-owner"
                        | "plan-lesson"
                        | "preflight"
                        | "compare-readers"
                        | "split-reader"
                        | "reader-progress"
                        | "verify-import"
                        | "review-ledger"
                        | "trial-check"
                        | "plan-review-batches"
                        | "audit-density"
                        | "locator-audit"
                        | "check-fitch"
                        | "check-truth-tables"
                ) =>
        {
            (
                Some(legacy::Route::load(&workspace, &deck, &mut cfg, slug)?),
                rest,
            )
        }
        _ => (None, options),
    };
    match (command.as_str(), options) {
        (
            "review-ledger"
            | "trial-check"
            | "plan-review-batches"
            | "audit-density"
            | "locator-audit",
            _,
        ) => {
            return audit::route_check(
                &workspace,
                &deck,
                route.as_ref().context("expected --route SLUG")?,
                command,
                options,
            );
        }
        ("verify-import", [flag, file, rest @ ..]) if flag == "--tex" => {
            return tex::verify(
                &workspace,
                route.as_ref().context("verify-import requires --route")?,
                file,
                rest,
            );
        }
        (
            "plan-lesson" | "preflight" | "compare-readers" | "split-reader" | "reader-progress",
            _,
        ) => {
            return reader::run(&workspace, &deck, &cfg, route, command, options);
        }
        ("check-fitch", _) => fitch::check(&workspace, &deck, &cfg, route, options)?,
        ("check-truth-tables", [flag, id, rest @ ..]) if flag == "--card" => {
            let excerpt = excerpt(&workspace, &deck, &cfg, flag, id, route)?;
            truth::check(&workspace, &excerpt.cards[0], rest)?;
        }
        ("structure", output) => {
            let out = output_path(&workspace, output)?;
            let result = if let Some(route) = route {
                json!({ "sections": route.sections, "layout": route.layout, "route_order": route.order, "route_revision": route.revision })
            } else {
                let (layout, sections) = layout(&workspace, &deck, &cfg)?;
                json!({ "sections": sections, "layout": layout })
            };
            emit_json(out.as_deref(), &result)?;
        }
        ("save", [flag, _]) if flag == "--out" => {
            let route = route.context("save requires --route")?;
            let path = deck.join("route").join(route.slug).join("route.yaml");
            let data = fs::read(path)?;
            ensure!(
                pool::digest(&data) == route.revision,
                "outline changed while copying"
            );
            emit(output_path(&workspace, options)?.as_deref(), &data)?;
        }
        ("save" | "set-owner", _) => {
            let route = route.context("pool updates require --route")?;
            pool::update(&workspace, &deck, &route, command, options)?;
        }
        ("sync", []) if route.is_some() => {
            return pool::sync(&workspace, &deck, &cfg, route.as_ref().unwrap());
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
            let excerpt = excerpt(&workspace, &deck, &cfg, mode, selection, route)?;
            emit_json(out.as_deref(), &excerpt)?;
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

fn emit_json(out: Option<&Path>, value: &impl Serialize) -> Result<()> {
    if out.is_none() {
        return write_json(value);
    }
    let mut data = serde_json::to_vec_pretty(value)?;
    data.push(b'\n');
    emit(out, &data)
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
    #[serde(skip_serializing_if = "Option::is_none")]
    route: Option<String>,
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
    #[serde(skip_serializing_if = "Value::is_null")]
    sources: Value,
    #[serde(skip_serializing_if = "Value::is_null")]
    proves: Value,
    #[serde(skip_serializing_if = "Value::is_null")]
    aliases: Value,
    #[serde(skip_serializing_if = "Value::is_null")]
    owner_route: Value,
    #[serde(skip_serializing_if = "Value::is_null")]
    owner: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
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
    mut route: Option<legacy::Route>,
) -> Result<Excerpt<'a>> {
    let section = if mode == "--section" {
        let sections = match &mut route {
            Some(route) => std::mem::take(&mut route.sections),
            None => layout(workspace, deck, cfg)?.1,
        };
        Some(
            sections
                .into_iter()
                .find(|s| s.key == selection)
                .with_context(|| format!("unknown book section {selection}"))?,
        )
    } else {
        None
    };
    let ids = section.as_ref().map_or_else(
        || {
            vec![route
                .as_ref()
                .map_or(selection, |route| route.canonical(selection))
                .to_owned()]
        },
        |s| s.cards.clone(),
    );
    ensure!(!ids.is_empty(), "empty book section {selection}");
    let graph = match &mut route {
        Some(route) => std::mem::take(&mut route.graph),
        None => load_cards(workspace, deck, cfg)?,
    };
    let main = reading_sync::manuscript_main(workspace, deck, cfg)?;
    let source_root = main.as_deref().and_then(Path::parent).unwrap_or(deck);
    export_cards(
        workspace,
        deck,
        source_root,
        &graph,
        route.as_ref(),
        section,
        &ids,
    )
}

fn export_cards<'a>(
    workspace: &Path,
    deck: &'a Path,
    source_root: &Path,
    graph: &Graph,
    route: Option<&legacy::Route>,
    section: Option<course::BookSection>,
    ids: &[String],
) -> Result<Excerpt<'a>> {
    let source_base = source_root.strip_prefix(workspace)?.to_owned();
    let deck_relative = deck.strip_prefix(workspace)?;
    let mut files = BTreeMap::new();
    let mut cards = Vec::new();
    for id in ids {
        let card = graph
            .cards
            .get(id)
            .with_context(|| format!("missing book card {id}"))?;
        let manuscript_ranges = reading_sync::range_locations(card)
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
        // Preserve references and recorded ownership independently of the
        // manuscript's verified source ranges.
        let metadata = route
            .and_then(|route| route.metadata.get(id))
            .unwrap_or(&Value::Null);
        let parts = excerpt_parts(card, deck_relative);
        ensure!(
            !parts.is_empty(),
            "book card {id} has no statement, proof or standalone Markdown body"
        );
        cards.push(ExcerptCard {
            revision: route.and_then(|r| r.revisions.get(id).cloned()),
            owner: metadata["owner"].clone(),
            id: id.clone(),
            title: card.title.clone(),
            kind: card.kind.clone(),
            citation: card.source.clone(),
            sources: metadata["sources"].clone(),
            proves: metadata["proves"].clone(),
            aliases: metadata["aliases"].clone(),
            owner_route: metadata["owner_route"].clone(),
            manuscript_ranges,
            parts,
        });
    }
    Ok(Excerpt {
        schema: 1,
        route: route.map(|route| route.slug.clone()),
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
        if let Some(parts) = legacy::structured_parts(card, deck) {
            return parts;
        }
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
