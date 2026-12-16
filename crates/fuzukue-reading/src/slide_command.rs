//! File and argument boundary for the in-memory slide APIs.
mod files;
mod patch;

use std::path::Path;

use anyhow::{bail, ensure, Context, Result};
use fuzukue_reading::{deck, deck::Deck, deck_export};

pub const USAGE: &str = r#"reading-companion slides import INPUT.tex [--images DIR] --out NEW.slides.json
reading-companion slides import INPUT.study.md --out NEW.slides.json
reading-companion slides edit DECK.slides.json --patch PATCH.json --out NEW.slides.json
reading-companion slides validate DECK.slides.json
reading-companion slides export DECK.slides.json --out NEW.pdf|NEW.pptx|NEW.tex

Private files only. No overwrite, network access or TeX execution.
Only --images enables local PNG/JPEG reads beneath DIR. TeX writes sibling images.
Patch v1 example (absolute points, top left, one edit per slide/item pair):
{"version":1,"edits":[{"slide":"s1","item":"i1","x":40,"y":80,"w":300,"h":200},{"slide":"s1","item":"i2","text":"説明"}]}
See docs/slides-cli.md for crop, group, rotate and format limits."#;

pub fn run(
    command: &str,
    input: &Path,
    out: Option<&Path>,
    patch: Option<&Path>,
    images: Option<&Path>,
) -> Result<bool> {
    ensure!(
        patch.is_none() || command == "edit",
        "--patch requires edit"
    );
    ensure!(
        images.is_none() || (command == "import" && suffix(input, ".tex")),
        "--images requires import INPUT.tex"
    );
    if command == "validate" {
        ensure!(out.is_none(), "validate takes no --out");
        let deck = load(input)?;
        warnings(&deck);
        println!("valid slides v1: {} slides", deck.slides.len());
        return Ok(true);
    }
    let out = out.context("--out is required")?;
    if matches!(command, "import" | "edit") {
        ensure!(
            suffix(out, ".slides.json"),
            "expected --out NEW.slides.json"
        );
    }
    let deck = match command {
        "import" => import(input, images)?,
        "edit" => {
            let path = patch.context("--patch is required")?;
            ensure!(suffix(path, ".json"), "expected PATCH.json");
            patch::apply(load(input)?, &files::text(path, 1024 * 1024)?)?
        }
        "export" => load(input)?,
        _ => bail!("unknown slides command {command:?}\n{USAGE}"),
    };
    warnings(&deck);
    if command == "export" {
        export(&deck, out)?;
    } else {
        files::write(out, deck::to_json(&deck)?.as_bytes())?;
    }
    println!("wrote private slides to {}", out.display());
    Ok(true)
}

fn export(deck: &Deck, out: &Path) -> Result<()> {
    let writer = match out.extension().and_then(|s| s.to_str()) {
        Some("tex") => return files::bundle(out, deck::to_beamer_with_assets(deck)?),
        Some("pdf") => deck_export::pdf,
        Some("pptx") => deck_export::pptx,
        _ => bail!("expected --out NEW.pdf, NEW.pptx or NEW.tex"),
    };
    let bytes = writer(&deck::to_json(deck)?)?;
    files::write(out, &bytes)
}

fn load(input: &Path) -> Result<Deck> {
    ensure!(suffix(input, ".slides.json"), "expected DECK.slides.json");
    deck::parse(&files::text(input, deck::MAX_JSON)?)
}

fn import(input: &Path, images: Option<&Path>) -> Result<Deck> {
    if suffix(input, ".study.md") {
        return deck::from_study(&files::text(input, 1024 * 1024)?);
    }
    ensure!(
        suffix(input, ".tex"),
        "expected INPUT.tex or INPUT.study.md"
    );
    let tex = files::text(input, 64 * 1024 * 1024)?;
    match images {
        Some(dir) => files::import_images(&tex, dir),
        None => deck::from_beamer(&tex),
    }
}

fn suffix(path: &Path, suffix: &str) -> bool {
    path.file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|name| name.ends_with(suffix) && name.len() > suffix.len())
}

fn warnings(deck: &Deck) {
    let (mut raw, mut missing, mut warnings) = (0, 0, 0);
    for slide in &deck.slides {
        if slide.extra.contains_key("warning") {
            warnings += 1;
        }
        for item in &slide.items {
            match item.kind.as_str() {
                "raw" => raw += 1,
                "image" if item.src.is_empty() => missing += 1,
                _ => (),
            }
        }
    }
    if raw + missing + warnings > 0 {
        eprintln!(
            "warning: unconverted items={raw}, missing images={missing}, slide warnings={warnings} (check rights and omissions in JSON)"
        );
    }
}
