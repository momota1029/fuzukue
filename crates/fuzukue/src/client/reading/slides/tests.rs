use super::*;
use crate::reading::{Color, Notebook, Study};
use std::io::Read as _;

const PDF: &[u8] =
    include_bytes!("../../../../../../tests/fixtures/reading-companion/synthetic/note/main.pdf");
const STUDY: &str = include_str!(
    "../../../../../../tests/fixtures/reading-companion/synthetic/note/main.study.json"
);
const TEX: &str = include_str!("../../../../../../tests/shots/fixtures/beamer-editor.tex");

fn source() -> Source {
    Source {
        locator: fuzukue_server_protocol::DocumentLocator {
            toryo_id: "private-desk".into(),
            root_id: "private-root".into(),
            relative_path: "private/path.pdf".into(),
        },
        sha256: format!("{:x}", Sha256::digest(PDF)),
    }
}

#[test]
fn selected_excerpt_survives_edit_undo_and_reopen_without_private_data() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let study = Study::parse(STUDY, &source().sha256)?;
    let p = &study.0[0];
    let mut book = Notebook::load(dir.path(), &source())?;
    book.edit(
        dir.path(),
        p.anchor(),
        Some((Color::Pink, "PRIVATE NOTE".into())),
    )?;
    let mut copy = Deck::load(dir.path(), &source())?;
    copy.slides
        .push(Slide::study(p, Field::Translation, &study.1)?);
    copy.slides[0].cite("p. 1".into());
    copy.save(dir.path())?;
    let first = Deck::load(dir.path(), &source())?;
    let Origin::Study {
        anchor,
        field,
        study_sha256,
        ..
    } = &first.slides[0].origin
    else {
        panic!()
    };
    assert_eq!(anchor, &p.anchor());
    assert_eq!(*field, Field::Translation);
    assert_eq!(*study_sha256, format!("{:x}", Sha256::digest(STUDY)));
    let json = serde_json::to_string(&first)?;
    for secret in [
        p.original.as_str(),
        &p.explanation,
        &p.notes,
        &study.0[1].translation,
        "PRIVATE NOTE",
    ] {
        assert!(!json.contains(secret));
    }
    copy.slides[0].items[0].content = Content::Text("rewrite".into());
    copy.slides[0].items[1].content = Content::Citation("new".into());
    copy.save(dir.path())?;
    assert!(first.clone().save(dir.path()).is_err());
    copy.restore(&first);
    copy.save(dir.path())?;
    let reopened = Deck::load(dir.path(), &source())?;
    assert_eq!(
        reopened.slides[0].items[0].text(),
        Some(p.translation.as_str())
    );
    assert_eq!(reopened.slides[0].items[1].text(), Some("p. 1"));
    // The Linux capture environment provides this font. Exercise Japanese
    // rendering there without requiring a specific font on developers' PCs.
    if Path::new("/usr/share/fonts/opentype/ipaexfont-gothic/ipaexg.ttf").exists() {
        let pdf = gpui_pdf::parse(Arc::new(reopened.publication(false).pdf()?)).unwrap();
        let page = gpui_pdf::render_page(&pdf, 0, 1.).unwrap();
        assert!(page.as_bytes(0).unwrap()[..960 * 300 * 4]
            .iter()
            .any(|v| *v < 100));
    }
    let mut changed = source();
    changed.sha256 = "0".repeat(64);
    assert!(Deck::load(dir.path(), &changed)?.slides.is_empty());
    assert_eq!(Notebook::load(dir.path(), &source())?.entries, book.entries);
    let path = Deck::path(dir.path(), &source())?;
    fs::write(&path, b"broken")?;
    assert!(copy.save(dir.path()).is_err());
    assert_eq!(fs::read(path)?, b"broken");
    Ok(())
}

#[test]
fn fixed_background_is_opt_in_and_crop_does_not_embed_the_whole_page() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let doc = gpui_pdf::parse(Arc::new(PDF.to_vec())).unwrap();
    let page = Picture::page(&doc, 1, None)?;
    let area = Picture::page(&doc, 1, Some([0.25, 0.25, 0.25, 0.25]))?;
    assert!(area.width <= page.width / 4 && area.height <= page.height / 4);
    let mut deck = Deck::load(dir.path(), &source())?;
    let a = Anchor::Quote {
        page: 1,
        quote: "Visible".into(),
        occurrence: 1,
    };
    let mut slide = Slide::quote(a.clone(), Some(42))?;
    slide.background = Some(page);
    deck.slides.push(slide);
    deck.save(dir.path())?;
    let deck = Deck::load(dir.path(), &source())?;
    assert!(
        matches!(&deck.slides[0].origin,Origin::Selection{anchor,annotation_id:Some(42)} if anchor==&a)
    );
    for include in [false, true] {
        let out = deck.publication(include);
        let pdf = out.pdf()?;
        assert_eq!(
            String::from_utf8_lossy(&pdf).contains("/Subtype /Image"),
            include
        );
        let reopened = gpui_pdf::parse(Arc::new(pdf)).unwrap();
        assert_eq!(gpui_pdf::page_dims(&reopened), [(960., 540.)]);
        let image = gpui_pdf::render_page(&reopened, 0, 0.5).unwrap();
        assert!(image.as_bytes(0).unwrap().iter().any(|v| *v < 100));
        assert_eq!(out.beamer()?.1.len(), usize::from(include));
        let mut zip = zip::ZipArchive::new(Cursor::new(out.pptx()?))?;
        assert_eq!(zip.file_names().any(|s| s.ends_with(".png")), include);
        let mut xml = String::new();
        zip.by_name("ppt/slides/slide1.xml")?
            .read_to_string(&mut xml)?;
        assert_eq!(xml.contains("noMove"), include);
    }
    let input = dir.path().join("input.pdf");
    fs::write(&input, PDF)?;
    for format in [Format::Pdf, Format::Pptx, Format::Beamer] {
        assert!(deck.publication(false).write(format, &input).is_err());
        assert_eq!(fs::read(&input)?, PDF);
    }
    Ok(())
}

#[test]
fn pptx_reopens_as_editable_shapes_and_embedded_picture() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut deck = Deck::load(dir.path(), &source())?;
    let mut slide = Slide::blank();
    let pic = Picture::encode(image::RgbImage::new(8, 6))?;
    let study = Study::parse(STUDY, &source().sha256)?;
    let label = format!("A & <B> {}", study.0[0].translation.chars().next().unwrap());
    let mut bytes = pic.bytes()?;
    bytes.extend_from_slice(b"SECRET");
    for content in [
        Content::Text(label.clone()),
        Content::Box { filled: false },
        Content::Image(Picture::paste(&bytes)?),
        Content::Citation("p. 2".into()),
    ] {
        let mut item = Element::new(content);
        item.rect.adjust(20, 10, 10, -10);
        assert!(item.rect.valid());
        slide.items.push(item);
    }
    deck.slides.push(slide);
    deck.slides.push(Slide::blank());
    let pptx = deck.publication(false).pptx()?;
    let raw = String::from_utf8_lossy(&pptx);
    for private in ["SECRET", "private", "notesSlides", "TargetMode", "script"] {
        assert!(!raw.contains(private));
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(pptx))?;
    for i in 0..zip.len() {
        let mut part = zip.by_index(i)?;
        if part.name().ends_with(".png") {
            continue;
        }
        let mut xml = String::new();
        part.read_to_string(&mut xml)?;
        let doc = roxmltree::Document::parse(&xml)?;
        if part.name() == "ppt/slides/slide1.xml" {
            let count = |tag: &str| {
                doc.descendants()
                    .filter(|n| n.tag_name().name() == tag)
                    .count()
            };
            assert_eq!(count("sp"), 3);
            assert_eq!(count("txBody"), 2);
            assert_eq!(count("pic"), 1);
            assert!(doc.descendants().any(|n| n.text() == Some(label.as_str())));
            assert!(xml.contains("Citation") && xml.contains("1016000"));
        }
    }
    Ok(())
}

#[test]
fn beamer_keeps_unknown_source_private_and_escapes_edited_text() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut deck = Deck::load(dir.path(), &source())?;
    let original = TEX.replace(
        "Bravo",
        r"Bravo
\input{private-path}
\includegraphics{private-photo}
\note{hidden
speaker}
\cite{reference}",
    );
    deck.import_beamer(&original)?;
    deck.save(dir.path())?;
    let mut deck = Deck::load(dir.path(), &source())?;
    assert_eq!(deck.manuscript.as_deref(), Some(original.as_str()));
    assert_eq!(deck.slides.len(), 2);
    let body = deck.slides[0].items.last_mut().unwrap();
    assert!(body.text().unwrap().contains("Bravo"));
    body.content = Content::Text(r"Edited \input{unsafe} ^^ % & $ # _ ~".into());
    let edited = body.text().unwrap().to_string();
    let path = dir.path().join("beamer");
    deck.publication(false).write(Format::Beamer, &path)?;
    let tex = fs::read_to_string(path.join("slides.tex"))?;
    assert!(tex.contains("Edited") && tex.contains("reference"));
    for token in [
        "private",
        "speaker",
        "hidden",
        "keep formula",
        r"\input",
        "^^",
        r"\note",
    ] {
        assert!(!tex.contains(token));
    }
    let mut roundtrip = Deck::load(dir.path(), &source())?;
    roundtrip.slides.clear();
    roundtrip.import_beamer(&tex)?;
    assert_eq!(roundtrip.slides.len(), 2);
    assert!(roundtrip.slides[0]
        .items
        .iter()
        .any(|el| el.text().unwrap().contains(&edited)));
    Ok(())
}

#[test]
fn only_applied_content_enters_each_format() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut deck = Deck::load(dir.path(), &source())?;
    let raw = r"\documentclass{beamer}
\begin{document}
\begin{frame}{Title}
% DO-NOT-EXPORT
Public
\note<1>{
DO-NOT-EXPORT
}
\begin{comment}
DO-NOT-EXPORT
\end{comment}
\includegraphics{DO-NOT-EXPORT.jpg}
\end{frame}
\end{document}";
    deck.import_beamer(raw)?;
    let mut slide = Slide::quote(
        Anchor::Quote {
            page: 2,
            quote: "DO-NOT-EXPORT".into(),
            occurrence: 0,
        },
        None,
    )?;
    slide.items[0].content = Content::Text("edited".into());
    deck.slides.push(slide);
    let output = deck.publication(false);
    let (tex, assets) = output.beamer()?;
    assert!(assets.is_empty());
    for doc in [tex.into_bytes(), output.pptx()?] {
        let data = String::from_utf8_lossy(&doc);
        assert!(data.contains("edited") && data.contains("Public"));
        assert!(!data.contains("DO-NOT-EXPORT") && !data.contains("private"));
    }
    let pdf = gpui_pdf::parse(Arc::new(output.pdf()?)).unwrap();
    assert_eq!(gpui_pdf::page_dims(&pdf).len(), 2);
    for (i, expected) in ["Public", "edited"].iter().enumerate() {
        let page = gpui_pdf::extract_page_text(&pdf, i).unwrap();
        assert!(!page.locate(expected, 0).is_empty());
        assert!(page.locate("DO-NOT-EXPORT", 0).is_empty());
    }
    Ok(())
}
