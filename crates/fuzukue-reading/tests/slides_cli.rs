//! Exercise the built binary with synthetic, private inputs only.
use std::{fs, process::Command};

use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use tempfile::TempDir;

const DECK: &str = include_str!("fixtures/slides/growth.slides.json");
const PATCH: &str = include_str!("fixtures/slides/growth.patch.json");

struct Case(TempDir);

impl Case {
    fn new() -> Self {
        let case = Self(tempfile::tempdir().unwrap());
        case.write("base.slides.json", DECK);
        case.write("patch.json", PATCH);
        case
    }

    fn write(&self, name: &str, data: impl AsRef<[u8]>) {
        fs::write(self.0.path().join(name), data).unwrap();
    }

    fn bytes(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.path().join(name)).unwrap()
    }

    fn json(&self, name: &str) -> Value {
        serde_json::from_slice(&self.bytes(name)).unwrap()
    }

    fn run(&self, args: &[&str], success: bool) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_reading-companion"))
            .current_dir(self.0.path())
            .arg("slides")
            .args(args)
            .output()
            .unwrap();
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            output.status.code(),
            Some(if success { 0 } else { 1 }),
            "{args:?}: {log}"
        );
        log
    }

    fn ok(&self, args: &[&str]) -> String {
        self.run(args, true)
    }

    fn reject(&self, args: &[&str]) {
        assert!(!self.run(args, false).trim().is_empty());
    }

    fn absent(&self, file: &str) {
        assert!(
            self.0.path().join(file).symlink_metadata().is_err(),
            "{file}"
        );
    }
}

fn png() -> Vec<u8> {
    let deck: Value = serde_json::from_str(DECK).unwrap();
    let src = deck["slides"][0]["items"][2]["src"].as_str().unwrap();
    STANDARD.decode(src.split_once(',').unwrap().1).unwrap()
}

fn hex(s: &str) -> String {
    s.encode_utf16().map(|x| format!("{x:04X}")).collect()
}

#[test]
fn edit_reload_export_and_restore_two_slides() {
    let case = Case::new();
    for out in ["new.slides.json", "again.slides.json"] {
        case.ok(&[
            "edit",
            "base.slides.json",
            "--patch",
            "patch.json",
            "--out",
            out,
        ]);
    }
    assert_eq!(case.bytes("base.slides.json"), DECK.as_bytes());
    assert_eq!(case.bytes("patch.json"), PATCH.as_bytes());
    assert_eq!(
        case.bytes("new.slides.json"),
        case.bytes("again.slides.json")
    );
    assert!(case
        .ok(&["validate", "new.slides.json"])
        .contains("2 slides"));
    let deck = case.json("new.slides.json");
    let slide = &deck["slides"][0];
    let bars = &slide["items"][2];
    assert_eq!(bars["id"], "bars");
    assert_eq!(
        [&bars["x"], &bars["y"], &bars["w"], &bars["h"]].map(|v| v.as_f64().unwrap()),
        [48., 144., 432., 252.]
    );
    assert_eq!(bars["crop"], json!([0.05, 0.08, 0.05, 0.08]));
    assert_eq!(bars["series"], json!([16, 24]));
    assert_eq!(bars["source"], "架空の栽培日誌　図1");
    assert_eq!(slide["items"][6]["text"], "8 mm 伸びた");
    assert_eq!(
        deck["slides"][1]["items"][2]["text"],
        "二日間の記録だけでは決められない。"
    );
    assert_eq!(deck["rights"], case.json("base.slides.json")["rights"]);

    for out in ["show.pdf", "show.pptx", "show.tex"] {
        case.ok(&["export", "new.slides.json", "--out", out]);
        let original = case.bytes(out);
        case.reject(&["export", "base.slides.json", "--out", out]);
        assert_eq!(case.bytes(out), original);
    }
    let pdf = case.bytes("show.pdf");
    let pdf = String::from_utf8_lossy(&pdf);
    assert!(pdf.starts_with("%PDF-1.7") && pdf.ends_with("%%EOF\n"));
    assert!(pdf.contains("/Type /Pages /Count 2"));
    assert!(pdf.contains("/URI (https://example.org/growth)"));
    assert!(pdf.contains(&format!("/Title <FEFF{}>", hex("芽の長さを比べる"))));
    let content = pdf
        .split("\nstream\n")
        .skip(1)
        .map(|s| s.split_once("\nendstream").unwrap().0)
        .find(|s| s.contains("432.00000 252.00000 re W n 480.00000 0 0 300.00000"))
        .expect("slide content stream with the cropped chart");
    // Helvetica takes the ASCII prefix (including the space), then the CID font takes over.
    let result = slide["items"][6]["text"].as_str().unwrap();
    let (latin, japanese) = result.split_at(result.find(|c: char| !c.is_ascii()).unwrap());
    let latin: String = latin.bytes().map(|b| format!("{b:02X}")).collect();
    assert!(content.contains(&format!(
        "/F2 28.0000 Tf 0.00000 Ts\n1 0 0 1 0.00000 72.00000 Tm <{latin}> Tj\n\
         /F1 28.0000 Tf 0.00000 Ts\n<{}> Tj\nET",
        hex(japanese)
    )));
    assert!(!pdf.contains(&hex("発表メモ")));

    // The shared writer uses store-only ZIP, so XML and entry names are literal.
    let pptx = case.bytes("show.pptx");
    assert!(pptx.starts_with(b"PK\x03\x04"));
    let pptx = String::from_utf8_lossy(&pptx);
    for token in [
        "ppt/slides/slide2.xml",
        "ppt/media/image1.png",
        "8 mm 伸びた",
        "発表メモ",
        "架空の栽培日誌　図1",
        "https://example.org/growth",
        "rightArrow",
        r#"name="plot""#,
        r#"<a:srcRect l="5000" t="8000" r="5000" b="8000"/>"#,
        r#"<a:off x="609600" y="1828800"/><a:ext cx="5486400" cy="3200400"/>"#,
    ] {
        assert!(pptx.contains(token), "{token}");
    }

    let tex = String::from_utf8(case.bytes("show.tex")).unwrap();
    assert!(tex.contains(r"\title{芽の長さを比べる}"));
    assert_eq!(tex.matches(r"\begin{frame}").count(), 2);
    assert!(tex.contains("8 mm 伸びた") && tex.contains(r"\href{https://example.org/growth}"));
    assert!(tex.contains(r"\includegraphics[bb=0 0 80 50,width=80.00000mm,height=50.00000mm]"));
    let image = sidecar(&tex);
    assert_eq!(case.bytes(image), png());
    fs::remove_file(case.0.path().join(image)).unwrap();
    case.ok(&["import", "show.tex", "--out", "back.slides.json"]);
    assert_eq!(case.json("back.slides.json"), deck);
    case.write("tampered.tex", tex.replace("8 mm", "9 mm"));
    case.reject(&["import", "tampered.tex", "--out", "bad.slides.json"]);
    case.absent("bad.slides.json");
}

fn sidecar(tex: &str) -> &str {
    tex.split_once(r"\includegraphics[")
        .unwrap()
        .1
        .split_once("]{")
        .unwrap()
        .1
        .split_once('}')
        .unwrap()
        .0
}

#[test]
fn study_permissions_and_provenance_survive_edit_and_export() {
    let case = Case::new();
    let section = |id: &str, rights: &str| {
        json!({
            "id":id, "chapter":"第1講", "title":"観察", "lecture":"記録を比べる。",
            "figure":"図1", "notes":format!("{id}注記"), "translation":format!("{id}対訳"),
            "source":{"title":"架空の教材","location":"表1","page":2,"pdf":"never-open.pdf",
                "rights":rights, "url":"https://example.org/study",
                "quote":format!("{id}引用"), "original":format!("{id}原文")}
        })
    };
    let study = json!({"version":1,"id":"sample","title":"栽培",
        "sections":[section("allow","原文・訳文の収録可（自作教材）"), section("omit","閲覧のみ")]});
    let source = format!("\x60\x60\x60fuzukue-study\n{study}\n\x60\x60\x60\n");
    case.write("sample.study.md", &source);
    let log = case.ok(&["import", "sample.study.md", "--out", "study.slides.json"]);
    assert!(log.contains("slide warnings=1"));
    let input = case.json("study.slides.json");
    assert_eq!(input["private"], true);
    assert_eq!(input["study_id"], "sample");
    assert_eq!(input["slides"][0]["excerpts"]["translation"], "allow対訳");
    assert_eq!(input["slides"][0]["notes"], "allow注記");
    let slide = &input["slides"][1];
    assert_eq!(slide["study"]["rights"], "閲覧のみ");
    assert_eq!(slide["study"]["pdf"], "never-open.pdf");
    assert_eq!(slide["items"][0]["link"], "https://example.org/study");
    assert!(slide["warning"].as_str().unwrap().contains("除外"));
    assert!(slide.get("excerpts").is_none());
    assert_eq!(slide["notes"], "");
    for item in ["source", "rights", "locator", "explanation"] {
        let patch =
            json!({"version":1,"edits":[{"slide":"omit:1","item":item,"text":"差を見る。"}]});
        case.write("patch.json", patch.to_string());
        let args = [
            "edit",
            "study.slides.json",
            "--patch",
            "patch.json",
            "--out",
            "edited.slides.json",
        ];
        if item == "explanation" {
            case.ok(&args);
        } else {
            case.reject(&args);
            case.absent("edited.slides.json");
        }
    }
    let edited = case.json("edited.slides.json");
    let mut expected = input;
    let explanation = expected["slides"][1]["items"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|i| i["id"] == "explanation")
        .unwrap();
    assert!(explanation["source"]
        .as_str()
        .unwrap()
        .contains("表1 · p. 2"));
    explanation["text"] = json!("差を見る。");
    assert_eq!(edited, expected);
    for file in ["study.pdf", "study.pptx", "study.tex"] {
        case.ok(&["export", "edited.slides.json", "--out", file]);
        let bytes = case.bytes(file);
        let data = String::from_utf8_lossy(&bytes);
        for secret in ["omit注記", "omit原文", "omit対訳", "omit引用"] {
            assert!(!edited.to_string().contains(secret));
            assert!(!data.contains(secret) && !data.contains(&hex(secret)));
        }
    }
    case.ok(&["import", "study.tex", "--out", "reload.slides.json"]);
    assert_eq!(case.json("reload.slides.json"), edited);
    assert_eq!(case.bytes("sample.study.md"), source.as_bytes());
}

#[test]
fn beamer_reads_only_opted_in_images_and_never_runs_markup() {
    let case = Case::new();
    fs::create_dir(case.0.path().join("fig")).unwrap();
    case.write("fig/a.png", png());
    fs::create_dir_all(case.0.path().join("assets/fig")).unwrap();
    case.write("assets/fig/a.png", png());
    let tex = r"\title{芽の記録}
\begin{frame}{観測}
% source: journal.tex:5
\includegraphics{fig/a.png}
\href{https://example.org/growth}{記録}
\input{other.tex}
\write18{touch EXECUTED}
\end{frame}
\frame{まとめ}";
    case.write("other.tex", "HIDDEN");
    case.write("source.tex", tex);
    let log = case.ok(&["import", "source.tex", "--out", "no.slides.json"]);
    assert!(log.contains("missing images=1"));
    let unresolved = case.json("no.slides.json");
    assert!(unresolved["slides"][0]["items"][1].get("src").is_none());
    case.ok(&[
        "import",
        "source.tex",
        "--images",
        "assets",
        "--out",
        "yes.slides.json",
    ]);
    let deck = case.json("yes.slides.json");
    assert_eq!(deck["title"], "芽の記録");
    assert_eq!(deck["slides"].as_array().unwrap().len(), 2);
    let items = deck["slides"][0]["items"].as_array().unwrap();
    assert_eq!(items[1]["source"], "journal.tex:5");
    assert_eq!(
        items[1]["src"],
        case.json("base.slides.json")["slides"][0]["items"][2]["src"]
    );
    assert_eq!(items[2]["link"], "https://example.org/growth");
    assert!(items
        .iter()
        .any(|i| i["kind"] == "raw" && i["warning"].is_string()));
    assert!(!deck.to_string().contains("HIDDEN"));
    case.ok(&["export", "yes.slides.json", "--out", "safe.tex"]);
    let safe = String::from_utf8(case.bytes("safe.tex")).unwrap();
    assert!(safe.contains("未変換") && !safe.contains(r"\input{") && !safe.contains(r"\write18"));
    assert_eq!(case.bytes("source.tex"), tex.as_bytes());
    case.absent("EXECUTED");

    case.write("escape.tex", r"\frame{\includegraphics{../secret.png}\includegraphics{/hidden/a.png}\includegraphics{https://example.org/x.png}}");
    case.write("secret.png", png());
    case.ok(&[
        "import",
        "escape.tex",
        "--images",
        "assets",
        "--out",
        "escape.slides.json",
    ]);
    let blocked = case.json("escape.slides.json");
    assert!(blocked["slides"][0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["kind"] == "raw" && i.get("src").is_none()));
}

#[test]
fn explicit_image_resolution_fails_closed() {
    let case = Case::new();
    case.write("source.tex", r"\frame{\includegraphics{a.png}}");
    let args = [
        "import",
        "source.tex",
        "--images",
        ".",
        "--out",
        "bad.slides.json",
    ];
    case.reject(&args);
    case.write("a.png", b"not PNG");
    case.reject(&args);
    fs::File::create(case.0.path().join("a.png"))
        .unwrap()
        .set_len(8 * 1024 * 1024 + 1)
        .unwrap();
    assert!(case.run(&args, false).contains("exceeds"));
    case.absent("bad.slides.json");
}

#[test]
fn edit_imported_ids_and_round_trip_group_and_rotation() {
    let case = Case::new();
    case.write("a.png", png());
    case.write(
        "source.tex",
        r"\frame{\includegraphics{a.png}\textbf{旧見出し}}",
    );
    case.ok(&[
        "import",
        "source.tex",
        "--images=.",
        "--out",
        "import.slides.json",
    ]);
    let deck = case.json("import.slides.json");
    let items = &deck["slides"][0]["items"];
    assert_eq!(items[0]["id"], "i1");
    assert_eq!(items[1]["id"], "i2");
    let patch = json!({"version":1, "edits":[
        {"slide":"s1","item":"i2","text":"新見出し","group":"pair"},
        {"slide":"s1","item":"i1","x":60,"w":200,"rotate":15,"group":"pair"}
    ]});
    case.write("patch.json", patch.to_string());
    case.ok(&[
        "edit",
        "import.slides.json",
        "--patch",
        "patch.json",
        "--out",
        "edited.slides.json",
    ]);
    case.ok(&["export", "edited.slides.json", "--out", "edited.tex"]);
    case.ok(&["import", "edited.tex", "--out", "back.slides.json"]);
    let back = case.json("back.slides.json");
    assert_eq!(back, case.json("edited.slides.json"));
    let changed = &back["slides"][0]["items"];
    assert_eq!(changed[0]["group"], "pair");
    assert_eq!(changed[0]["rotate"], 15.0);
    assert_eq!(changed[0]["y"], items[0]["y"]);
    assert_eq!(changed[0]["src"], items[0]["src"]);
    assert_eq!(changed[1]["text"], "新見出し");
    assert_eq!(changed[1]["bold"], true);
}

#[test]
fn bad_edits_never_publish_partial_changes() {
    let case = Case::new();
    let args = [
        "edit",
        "base.slides.json",
        "--patch",
        "patch.json",
        "--out",
        "new.slides.json",
    ];
    let valid = json!({"slide":"measure","item":"result","text":"変更"});
    for bad in [
        json!({"slide":"absent","item":"bars","x":30}),
        json!({"slide":"measure","item":"missing","x":30}),
        json!({"slide":"measure","item":"result","x":30}),
        json!({"slide":"measure","item":"bars"}),
        json!({"slide":"measure","item":"bars","x":null}),
        json!({"slide":"measure","item":"bars","w":-1}),
        json!({"slide":"measure","item":"bars","x":99999}),
        json!({"slide":"measure","item":"bars","h":"10"}),
        json!({"slide":"measure","item":"bars","text":"no"}),
        json!({"slide":"measure","item":"bars","source":""}),
        json!({"slide":"measure","item":"bars","src":"other.png"}),
        json!({"slide":"measure","item":"bars","crop":[0.4,0,0.6,0]}),
        json!({"slide":"measure","item":"title","crop":[0,0,0,0]}),
    ] {
        case.write(
            "patch.json",
            json!({"version":1,"edits":[valid, bad]}).to_string(),
        );
        case.reject(&args);
        case.absent("new.slides.json");
    }
    for invalid in [
        "{",
        r#"{"version":1,"edits":[]}"#,
        r#"{"version":2,"edits":[]}"#,
        r#"{"version":1,"edits":[{"slide":"measure","item":"bars","h":0,"h":50}]}"#,
    ] {
        case.write("patch.json", invalid);
        case.reject(&args);
        case.absent("new.slides.json");
    }
    case.write("patch.json", PATCH);
    case.write("new.slides.json", "unchanged");
    case.reject(&args);
    assert_eq!(case.bytes("new.slides.json"), b"unchanged");
    assert_eq!(case.bytes("base.slides.json"), DECK.as_bytes());
}

#[test]
fn help_arguments_and_invalid_inputs() {
    let case = Case::new();
    for flag in ["--help", "-h"] {
        let help = case.ok(&[flag]);
        for word in [
            "import", "--images", "edit", "--patch", "validate", "export",
        ] {
            assert!(help.contains(word));
        }
    }
    for args in [
        &["edit", "base.slides.json", "--out", "bad.slides.json"][..],
        &["import", "base.slides.json", "--out", "bad.slides.json"],
        &[
            "import",
            "x.study.md",
            "--images",
            ".",
            "--out",
            "bad.slides.json",
        ],
        &["validate", "base.slides.json", "--out", "bad.slides.json"],
        &[
            "export",
            "base.slides.json",
            "--patch",
            "patch.json",
            "--out",
            "bad.pdf",
        ],
        &["export", "base.slides.json", "--out", "bad.zip"],
        &[
            "export",
            "base.slides.json",
            "--out",
            "bad.pdf",
            "--out",
            "bad.pdf",
        ],
        &["export", "base.slides.json"],
        &["validate", "base.slides.json", "--unknown"],
        &["other", "base.slides.json", "--out", "bad.pdf"],
    ] {
        case.reject(args);
    }
    case.write("bad.tex", b"\xff");
    case.reject(&["import", "bad.tex", "--out", "bad.slides.json"]);
    case.absent("bad.slides.json");
    case.absent("bad.zip");
    for invalid in [
        DECK.replace("\"version\": 1", "\"version\": 9"),
        DECK.replace("\"bars\"", "\"credit\""),
        DECK.replace("https://example.org/growth", "file:///secret"),
        DECK.replace("data:image/png;base64,", "other.png"),
    ] {
        case.write("invalid.slides.json", invalid);
        case.reject(&["validate", "invalid.slides.json"]);
        case.reject(&["export", "invalid.slides.json", "--out", "bad.pdf"]);
        case.absent("bad.pdf");
    }
}

#[test]
fn existing_sidecar_blocks_the_entire_bundle() {
    let case = Case::new();
    case.ok(&["export", "base.slides.json", "--out", "first.tex"]);
    let tex = String::from_utf8(case.bytes("first.tex")).unwrap();
    let name = sidecar(&tex);
    case.write(name, "keep");
    case.reject(&["export", "base.slides.json", "--out", "second.tex"]);
    case.absent("second.tex");
    assert_eq!(case.bytes(name), b"keep");
    fs::remove_file(case.0.path().join(name)).unwrap();
    case.reject(&["export", "base.slides.json", "--out", "first.tex"]);
    case.absent(name);
}

#[cfg(unix)]
#[test]
fn symlinks_cannot_redirect_figure_reads_or_outputs() {
    use std::os::unix::fs::symlink;
    let case = Case::new();
    let dir = case.0.path();
    fs::create_dir(dir.join("outside")).unwrap();
    fs::create_dir(dir.join("assets")).unwrap();
    case.write("outside/a.png", png());
    symlink("outside", dir.join("alias")).unwrap();
    symlink("../outside", dir.join("assets/sub")).unwrap();
    symlink("../outside/a.png", dir.join("assets/a.png")).unwrap();
    for (images, path) in [
        ("alias", "a.png"),
        ("assets", "sub/a.png"),
        ("assets", "a.png"),
    ] {
        case.write("link.tex", format!(r"\frame{{\includegraphics{{{path}}}}}"));
        case.reject(&[
            "import",
            "link.tex",
            "--images",
            images,
            "--out",
            "bad.slides.json",
        ]);
        case.absent("bad.slides.json");
    }
    case.reject(&["export", "base.slides.json", "--out", "alias/show.tex"]);
    assert_eq!(fs::read_dir(dir.join("outside")).unwrap().count(), 1);
    symlink("outside/show.pdf", dir.join("bad.pdf")).unwrap();
    case.reject(&["export", "base.slides.json", "--out", "bad.pdf"]);
    case.absent("outside/show.pdf");
    case.ok(&["export", "base.slides.json", "--out", "first.tex"]);
    let tex = String::from_utf8(case.bytes("first.tex")).unwrap();
    let name = sidecar(&tex);
    fs::remove_file(dir.join(name)).unwrap();
    symlink("outside/missing.png", dir.join(name)).unwrap();
    case.reject(&["export", "base.slides.json", "--out", "second.tex"]);
    case.absent("second.tex");
    case.absent("outside/missing.png");
    assert!(dir.join(name).is_symlink());
}
