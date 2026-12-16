use super::*;
use crate::study_reader::parse;
use gpui_kit::px;
use serde_json::Value;
use std::fs;

const TIDE: &str = include_str!("../../../../../fuzukue-reading/tests/fixtures/tide.study.md");
const GARDEN: &str =
    include_str!("../../../../../../tests/fixtures/study-reader/garden-pdf.study.md");

// The editor spreads the embedded book and original section, then replaces
// the editable fields. Start with #47's serialized data, including defaults.
fn embedded(html: &str) -> Value {
    let (_, script) = html.split_once("id=\"data\" data-key=\"").unwrap();
    let (_, json) = script.split_once("\">").unwrap();
    serde_json::from_str(json.split_once("</script>").unwrap().0).unwrap()
}

fn markdown(book: &Value) -> String {
    format!(
        "```fuzukue-study\n{}\n```\n",
        serde_json::to_string_pretty(book).unwrap()
    )
}

#[test]
fn study_bridge_editor_saved_copy_crlf() {
    let mut book = embedded(&private_editor(TIDE).unwrap());
    assert_eq!(book["sections"][0]["source"]["pdf"], "");
    assert_eq!(book["sections"][1]["source"]["url"], "");
    assert_eq!(book["sections"][1]["translation"], "");
    // An additional text-only section with neither reference nor optional text.
    let mut section = book["sections"][1].clone();
    section["id"] = json!("copy-3");
    for key in ["pdf", "original"] {
        section["source"][key] = json!("");
    }
    section["source"].as_object_mut().unwrap().remove("page");
    section["notes"] = json!("");
    book["sections"].as_array_mut().unwrap().push(section);
    book["sections"][0]["lecture"] = json!("新版の講義");
    let copy = markdown(&book).replace('\n', "\r\n");
    let viewer = Viewer::from_source("private.study.md".into(), px(0.), copy.clone());
    assert!(viewer.study.is_some());
    let reopened = parse(&copy).unwrap();
    let original = parse(TIDE).unwrap();
    let first = &reopened.sections[0];
    assert_eq!(first.lecture, "新版の講義");
    assert_eq!(first.translation, original.sections[0].translation);
    assert_eq!(first.source.url, original.sections[0].source.url);
    assert!(first.source.pdf.is_none());
    assert_eq!(reopened.terms[0].aliases, original.terms[0].aliases);
    let second = &reopened.sections[1].source;
    assert_eq!(second.pdf.as_deref(), Some("field.pdf"));
    assert_eq!(second.page, Some(2));
    assert_eq!(second.rights, "閲覧のみ。配布不可。");
    assert!(second.url.is_none());
    let empty = &reopened.sections[2];
    assert!(empty.source.pdf.is_none() && empty.source.url.is_none());
    assert!(empty.notes.is_none() && empty.translation.is_none() && empty.figure.is_none());
    assert!(empty.source.quote.is_none() && empty.source.original.is_none());
    assert_eq!(embedded(&private_editor(&copy).unwrap()), book);
}

#[test]
fn study_bridge_shared_garden_round_trip() {
    let original = parse(GARDEN).unwrap();
    let html = private_editor(GARDEN).unwrap();
    assert!(html.contains("data-siblings=\"no\""));
    assert!(!html.contains("<script src") && !html.contains("data:application/pdf;base64,"));
    let mut book = embedded(&html);
    book["sections"].as_array_mut().unwrap().swap(0, 1);
    book["sections"][1]["title"] = json!("編集した見出し");
    let copy = parse(&markdown(&book)).unwrap();
    let dawn = &copy.sections[1];
    assert_eq!(dawn.id, "dawn");
    assert_eq!(dawn.title, "編集した見出し");
    assert_eq!(dawn.source.pdf.as_deref(), Some("source.pdf"));
    assert_eq!(dawn.source.quote, original.sections[0].source.quote);
    assert_eq!(dawn.source.original, original.sections[0].source.original);
    assert_eq!(dawn.figure, original.sections[0].figure);
    assert_eq!(dawn.notes, original.sections[0].notes);
    assert_eq!(copy.terms[0].definition, original.terms[0].definition);
}

#[test]
fn study_bridge_pdf_consent_and_host_paths() {
    for path in [
        "/remote/course/source.pdf",
        "C:/course/source.pdf",
        "course/source.pdf",
    ] {
        let lesson = PdfLesson::new(path, 1, Some("The roof tiles had dried.".into())).unwrap();
        for include in [false, true] {
            let text = lesson.manuscript(include, Locale::JAPANESE);
            assert!(!text.contains("course"));
            assert_eq!(text.contains("roof tiles"), include);
            let book = embedded(&private_editor(&text).unwrap());
            let copy = parse(&markdown(&book)).unwrap();
            let section = &copy.sections[0];
            assert_eq!(section.source.pdf.as_deref(), Some("source.pdf"));
            assert_eq!(section.source.page, Some(2));
            assert_eq!(section.source.original.is_some(), include);
            assert_eq!(section.source.quote.is_some(), include);
            assert!(!section.lecture.contains("roof tiles"));
        }
    }
    assert!(PdfLesson::new("unsafe\\source.pdf", 1, None).is_none());
    assert!(PdfLesson::new("source.pdf", usize::MAX, None).is_none());
}

#[test]
fn study_bridge_source_safety() {
    let mut book = embedded(&private_editor(TIDE).unwrap());
    for (key, value) in [
        ("pdf", "../secret.pdf"),
        ("pdf", "%2e%2e/secret.pdf"),
        ("pdf", "C:/secret.pdf"),
        ("pdf", "x\\secret.pdf"),
        ("pdf", " "),
        ("url", "file:///secret"),
        ("url", "javascript:alert(1)"),
        ("url", "https://user@example.org/"),
        ("url", " "),
    ] {
        book["sections"][0]["source"][key] = json!(value);
        let copy = markdown(&book);
        assert!(parse(&copy).is_err(), "{value}");
        assert!(private_editor(&copy).is_err(), "{value}");
        book["sections"][0]["source"][key] = json!("");
    }
}

#[test]
fn study_bridge_new_file_only() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original.study.md");
    fs::write(&original, TIDE).unwrap();
    let editor = dir.path().join("private.study.html");
    let html = private_editor(TIDE).unwrap();
    save_new(&editor, &html).unwrap();
    assert_eq!(fs::read_to_string(&editor).unwrap(), html);
    for path in [
        original.as_path(),
        editor.as_path(),
        &dir.path().join("test.html.cmd"),
        Path::new("relative.html"),
    ] {
        assert!(save_new(path, "replacement").is_err());
    }
    #[cfg(unix)]
    {
        let link = dir.path().join("link.html");
        std::os::unix::fs::symlink(&original, &link).unwrap();
        assert!(save_new(&link, "replacement").is_err());
    }
    assert_eq!(fs::read_to_string(&original).unwrap(), TIDE);
    assert_eq!(fs::read_to_string(&editor).unwrap(), html);
}
