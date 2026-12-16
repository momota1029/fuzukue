use super::*;

const STUDY: &str =
    include_str!("../../../../../tests/fixtures/reading-companion/synthetic/note/main.study.json");
const PDF: &[u8] =
    include_bytes!("../../../../../tests/fixtures/reading-companion/synthetic/note/main.pdf");
const SECTIONS: &str =
    include_str!("../../../../../tests/fixtures/reading-companion/synthetic/section.json");

fn source() -> Source {
    Source {
        locator: DocumentLocator {
            toryo_id: "desk".into(),
            root_id: "documents".into(),
            relative_path: "notes/main.pdf".into(),
        },
        sha256: format!("{:x}", Sha256::digest(PDF)),
    }
}

fn quote(occurrence: usize) -> Anchor {
    Anchor::Quote {
        page: 1,
        quote: "two".into(),
        occurrence,
    }
}

#[test]
fn marks_and_paragraph_notes_reopen_only_for_the_original_version() -> Result<()> {
    let profile = tempfile::tempdir()?;
    let root = profile.path();
    let original = source();
    let mut book = Notebook::load(root, &original)?;
    let paragraph = Study::parse(STUDY, &original.sha256)?.0[1].anchor();
    let area = Anchor::Area {
        page: 2,
        rect: [0.15, 0.2, 0.5, 0.1],
    };
    for (anchor, color, note) in [
        (quote(0), Color::Pink, "first"),
        (quote(1), Color::Blue, "second"),
        (paragraph.clone(), Color::Yellow, "check formula"),
        (area, Color::Green, "Example"),
    ] {
        book.edit(root, anchor, Some((color, note.into())))?;
    }
    let mut reopened = Notebook::load(root, &original)?;
    assert_eq!(reopened.entries, book.entries);
    let id = reopened.find(&quote(1)).unwrap().id;
    reopened.edit(root, quote(1), Some((Color::Green, "updated".into())))?;
    reopened.edit(root, paragraph, None)?;
    let saved = Notebook::load(root, &original)?;
    assert_eq!(saved.entries.len(), 3);
    assert_eq!(saved.find(&quote(1)).unwrap().id, id);
    assert_eq!(saved.find(&quote(1)).unwrap().color, Color::Green);
    for field in 0..4 {
        let mut different = original.clone();
        match field {
            0 => different.sha256 = "0".repeat(64),
            1 => different.locator.root_id.push('2'),
            2 => different.locator.toryo_id.push('2'),
            _ => different.locator.relative_path = "other/main.pdf".into(),
        }
        assert!(Notebook::load(root, &different)?.entries.is_empty());
    }
    assert_eq!(Notebook::load(root, &original)?.entries, saved.entries);
    Ok(())
}

#[test]
fn conflicting_or_damaged_notes_are_never_silently_replaced() -> Result<()> {
    let profile = tempfile::tempdir()?;
    let root = profile.path();
    let mut a = Notebook::load(root, &source())?;
    let mut b = Notebook::load(root, &source())?;
    a.edit(root, quote(0), Some((Color::Blue, "a".into())))?;
    assert!(b.edit(root, quote(0), None).is_err());
    b.edit(root, quote(1), Some((Color::Pink, "b".into())))?;
    assert_eq!(b.entries.len(), 2);
    let path = Notebook::path(root, &source())?;
    fs::write(&path, b"broken")?;
    assert!(a.edit(root, quote(0), None).is_err());
    assert_eq!(fs::read(path)?, b"broken");
    b.source.sha256 = "0".repeat(64);
    fs::write(Notebook::path(root, &source())?, serde_json::to_vec(&b)?)?;
    assert!(Notebook::load(root, &source()).is_err());
    Ok(())
}

#[test]
fn study_tracks_shared_pages_section_jumps_and_inline_terms() -> Result<()> {
    let study = Study::parse(STUDY, &source().sha256)?;
    assert_eq!(study.on_page(None, 1, None), Some(0));
    assert_eq!(study.on_page(Some(0), 2, None), Some(1));
    assert_eq!(study.on_page(Some(1), 2, Some(0.4)), Some(2));
    assert_eq!(study.on_page(Some(2), 2, None), Some(2));
    assert_eq!(study.on_page(Some(2), 3, None), None);
    let p = &study.0[0];
    let terms = p.terms(&p.translation);
    let term = &p.translation[terms[0].0.clone()];
    assert_eq!(term.chars().count(), 4);
    assert!(p.glossary[term].chars().count() > 10);
    assert_eq!(study.0[2].glossary.len(), 1);
    assert!(Study::parse(STUDY, &"0".repeat(64)).is_err());
    let legacy = Study::parse(SECTIONS, &source().sha256)?;
    assert_eq!(legacy.on_page(None, 2, None), Some(1));
    assert!(legacy.0[0].explanation.contains("inputs"));
    Ok(())
}

#[test]
fn original_text_and_invalid_studies_are_kept_separate() -> Result<()> {
    let study = Study::parse(
        r#"{"paragraphs":[{"original":"€","translation":"A"},{"original":"∑","translation":"B"}]}"#,
        "",
    )?;
    let original = "∞\n€\n\n∑\n";
    assert_eq!(study.text_ranges(original)?, [4..7, 9..12]);
    assert!(study.text_ranges("∑€").is_err());
    for bad in [
        r#"{}"#,
        r#"{"paragraphs":[{"translation":"x","page":0}]}"#,
        r#"{"paragraphs":[{"id":"a","translation":"x"},{"id":"a","translation":"y"}]}"#,
        r#"{"sections":[{"pages":[2,1],"translation":["x"]}]}"#,
    ] {
        assert!(Study::parse(bad, "").is_err());
    }
    Ok(())
}

#[test]
fn saved_occurrence_finds_the_same_glyphs_in_the_reopened_pdf() -> Result<()> {
    use gpui_pdf::{extract_page_text, NormPoint};
    let read = || {
        let pdf = gpui_pdf::parse(std::sync::Arc::new(PDF.to_vec())).unwrap();
        extract_page_text(&pdf, 0).unwrap()
    };
    let page = read();
    // Select "The" in the second sentence of the first body line.
    let at = |x: f32| NormPoint {
        x: x / 612.,
        y: 99. / 792.,
    };
    let selected = page
        .select(at(222.), at(237.))
        .expect("synthetic selection");
    assert_eq!(selected.quote, "The");
    assert_eq!(selected.occurrence, 1);
    let reopened = read();
    assert_eq!(
        reopened.locate(&selected.quote, selected.occurrence),
        selected.rects
    );
    assert_ne!(reopened.locate(&selected.quote, 0), selected.rects);
    Ok(())
}

#[test]
fn malformed_regions_and_ambiguous_glossary_terms() -> Result<()> {
    for rect in [[-0.1, 0., 1., 1.], [0., 0., 0., 0.5], [0.9, 0., 0.3, 0.1]] {
        assert!(!Anchor::Area { page: 1, rect }.valid());
    }
    let study = Study::parse(
        r#"{
        "glossary":{"∑∑":"global","∑∑∑":"longer"},
        "paragraphs":[{"translation":"∑∑∑→∑∑","glossary":[{"term":"∑∑","definition":"local"}]}]
    }"#,
        "",
    )?;
    let p = &study.0[0];
    assert_eq!(
        p.terms(&p.translation),
        [(0..9, "∑∑∑".into()), (12..18, "∑∑".into())]
    );
    assert_eq!(p.glossary["∑∑"], "local");
    Ok(())
}
