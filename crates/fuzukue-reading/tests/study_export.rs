use fuzukue_reading::study::render;
use serde_json::{json, Value};
use std::{fs, process::Command};

const STUDY: &str = include_str!("../tests/fixtures/tide.study.md");
fn fixture() -> Value {
    serde_json::from_str(
        STUDY
            .trim()
            .trim_start_matches("```fuzukue-study")
            .trim_end_matches("```"),
    )
    .unwrap()
}
fn fenced(data: &Value) -> String {
    format!("```fuzukue-study\n{data}\n```")
}
#[test]
fn study_export_pure_reader() {
    let html = render(STUDY).unwrap();
    assert_eq!(render(&STUDY.replace('\n', "\r\n")).unwrap(), html);
    assert!(html.contains("潮の満ち引き"));
    assert!(html.contains("default-src 'none'"));
    assert!(!html.contains("<script src"));
    assert!(!html.contains("src=\"https:"));
    assert!(!html.contains("@@DATA@@"));
    assert_eq!(html.matches("</script>").count(), 3);
}

#[test]
fn study_export_strict_v1() {
    for invalid in [
        format!("extra\n{STUDY}"),
        format!("{STUDY}extra"),
        STUDY.repeat(2),
        "{}".into(),
    ] {
        assert!(render(&invalid).is_err());
    }
    for (field, bad) in [
        ("/version", json!(2)),
        ("/terms/0", json!(["ATP", "adenosine", []])),
        ("/sections/0/notes", json!("<img\nsrc=x>")),
        ("/id", json!("")),
        ("/sections/1/id", json!("pier")),
        ("/sections/0/lecture", json!("<script>alert(1)</script>")),
        ("/terms/0/aliases", json!([""])),
        ("/sections", json!([])),
        ("/sections/1/source/page", json!(0)),
        ("/sections/1/source/page", json!(null)),
        ("/sections/1/source/page", json!(1.5)),
        ("/sections/0/source/rights", json!("  ")),
    ] {
        let mut data = fixture();
        *data.pointer_mut(field).unwrap() = bad;
        assert!(render(&fenced(&data)).is_err(), "{field}");
    }
    let mut data = fixture();
    data["sections"][0]["source"]
        .as_object_mut()
        .unwrap()
        .remove("rights");
    assert!(render(&fenced(&data)).is_err());
}

#[test]
fn study_export_links() {
    let mut data = fixture();
    data["related"] = json!([{"title":"次","path":"次.study.md"}]);
    data["sections"][0]["source"]["pdf"] = json!("資料/海.pdf");
    assert!(render(&fenced(&data)).is_ok());
    for (pointer, values) in [
        (
            "/sections/0/source/pdf",
            vec![
                "../a.pdf",
                "/a.pdf",
                "a/../b.pdf",
                "a\\b.pdf",
                "a%2fb.pdf",
                "a.pdf#x",
                "file:a.pdf",
                "C:/a.pdf",
                "a.js",
            ],
        ),
        (
            "/sections/0/source/url",
            vec![
                "javascript:alert(1)",
                "file:///a",
                "data:text/html,x",
                "https://user@example.org",
            ],
        ),
        (
            "/related/0/path",
            vec!["../next.study.md", "sub/next.study.md", "a.html"],
        ),
    ] {
        for value in values {
            let mut bad = data.clone();
            *bad.pointer_mut(pointer).unwrap() = json!(value);
            assert!(render(&fenced(&bad)).is_err(), "{value}");
        }
    }
}

#[test]
fn study_export_plain_text_and_paths() {
    let mut data = fixture();
    data["sections"][0]["lecture"] = json!("1 < 2 & 4 > 3");
    let html = render(&fenced(&data)).unwrap();
    assert!(html.contains(r"1 \u003c 2 & 4 > 3"));
    assert!(!html.contains(r#""page":null"#));
    data["related"] = json!([{"title":"次","path":"next.study.md"}]);
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.study.md"), fenced(&data)).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_reading-companion"))
        .current_dir(dir.path())
        .args(["study", "main.study.md", "--out", "sub/copy.html"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let moved = fs::read_to_string(dir.path().join("sub/copy.html")).unwrap();
    assert!(moved.contains(r#"data-siblings="no""#));
}

#[test]
fn study_export_command() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lesson.study.md");
    fs::write(&file, STUDY).unwrap();
    let run = |out: &str| {
        Command::new(env!("CARGO_BIN_EXE_reading-companion"))
            .current_dir(dir.path())
            .args(["study", "lesson.study.md", "--out", out])
            .output()
            .unwrap()
    };
    assert!(run("lesson.html").status.success());
    assert_eq!(
        render(STUDY).unwrap(),
        fs::read_to_string(dir.path().join("lesson.html")).unwrap()
    );
    assert!(!run("lesson.study.md").status.success());
    assert_eq!(fs::read_to_string(file).unwrap(), STUDY);
}

fn validate_package(dir: &std::path::Path) {
    let validate = Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/study_export_package.py"
        ))
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        validate.status.success(),
        "{}",
        String::from_utf8_lossy(&validate.stderr)
    );
}

fn js_tools_available() -> bool {
    ["node", "python3"].iter().all(|tool| {
        Command::new(tool)
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
    })
}

#[test]
#[ignore = "requires a host that can launch Chrome, Node and Python 3"]
fn study_export_browser() {
    let Some(chrome) = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
    ]
    .into_iter()
    .find(|p| std::path::Path::new(p).is_file()) else {
        panic!("no local Chrome")
    };
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("lesson.html"), render(STUDY).unwrap()).unwrap();
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let browser = Command::new("node")
        .arg(tests.join("study_export_browser.mjs"))
        .arg(chrome)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        browser.status.success(),
        "{}",
        String::from_utf8_lossy(&browser.stderr)
    );
    let revised = fs::read_to_string(dir.join("private.study.md")).unwrap();
    render(&revised).unwrap();
    assert!(revised.contains("Draft < & text") && !revised.contains("PRIVATE_SENTINEL"));
    let handout = fs::read_to_string(dir.join("lecture.html")).unwrap();
    assert!(
        handout.contains("Native text")
            && !handout.contains("PRIVATE_SENTINEL")
            && !handout.contains("same post")
            && !handout.contains("内部演習")
            && !handout.contains("<script")
    );
    assert!(fs::read(dir.join("lecture.pdf"))
        .unwrap()
        .starts_with(b"%PDF-"));
    validate_package(dir);
}

#[test]
fn study_export_native_pptx() {
    if !js_tools_available() {
        eprintln!("skipped: requires Node and Python 3");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let script = include_str!("../src/assets/study-pptx.js").to_owned()
        + r#"
const box = {x:15,y:10,w:40,h:30,size:27,color:'#123abc',align:'center'};
const data = studySlides([{chapter:'第1講',title:'目標',lecture:'Draft < & text',credit:'©',
objects:[{...box,type:'text',text:'Native text'},{...box,type:'arrow'},
{...box,type:'image',src:'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='}]}]);
data.arrayBuffer().then(bytes=>require('node:fs').writeFileSync('lecture.pptx',new Uint8Array(bytes)));
"#;
    let node = Command::new("node")
        .args(["-e", &script])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        node.status.success(),
        "{}",
        String::from_utf8_lossy(&node.stderr)
    );
    validate_package(dir);
}

#[test]
fn study_export_offline_interactions() {
    if !js_tools_available() {
        eprintln!("skipped: requires Node and Python 3");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("lesson.html"), render(STUDY).unwrap()).unwrap();
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let result = Command::new("node")
        .arg(tests.join("study_export_interactions.mjs"))
        .current_dir(dir)
        .output()
        .expect("Node 18+");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let revised = fs::read_to_string(dir.join("private.study.md")).unwrap();
    render(&revised).unwrap();
    assert!(revised.contains("Draft < & text") && !revised.contains("PRIVATE_SENTINEL"));
    validate_package(dir);
}

#[cfg(unix)]
#[test]
fn study_export_preserves_linked_input() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let output = dir.join("existing.html");
    fs::write(&output, STUDY).unwrap();
    std::os::unix::fs::symlink(&output, dir.join("source.study.md")).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_reading-companion"))
        .current_dir(dir)
        .args(["study", "source.study.md", "--out", "existing.html"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read_to_string(output).unwrap(), STUDY);
}
