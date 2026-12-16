#![cfg(unix)]

//! Real PDF regions from a tiny, deterministic two-colour document. No converters on PATH.
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::process::{Command, Output};

fn sample_pdf() -> String {
    let data = "1 0 0 rg 0 20 60 20 re f\n0 0 0 rg 0 0 60 20 re f\n";
    let mut pdf = "%PDF-1.4\n".to_owned();
    let mut offsets = String::from("0000000000 65535 f \n");
    for (n, obj) in [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 60 40] /Contents 4 0 R /Resources << >> >>"
            .into(),
        format!("<< /Length {} >>\nstream\n{data}endstream", data.len()),
    ]
    .iter()
    .enumerate()
    {
        offsets.push_str(&format!("{:010} 00000 n \n", pdf.len()));
        pdf.push_str(&format!("{} 0 obj\n{obj}\nendobj\n", n + 1));
    }
    pdf.push_str(&format!(
        "xref\n0 5\n{offsets}trailer\n<< /Root 1 0 R /Size 5 >>\nstartxref\n{}\n%%EOF\n",
        pdf.len()
    ));
    pdf
}

struct Deck(tempfile::TempDir);

impl Deck {
    fn new() -> Self {
        let d = Self(tempfile::tempdir().unwrap());
        let pdf = sample_pdf();
        let digest = format!("{:x}", Sha256::digest(pdf.as_bytes()));
        d.put("source.pdf", &pdf);
        d.put(
            "src/paper.md",
            &format!(
                r#"---
id: paper
kind: source
title: 原著
file: source.pdf
sha256: {digest}
access: open
edition: v1
license: CC0
checked: '2026-01-01'
url: https://example.invalid/paper
license_url: https://example.invalid/terms
---
## 書誌
Original.
"#
            ),
        );
        d.put("route/toy/route.yaml", "title: 読本\nsections: []\n");
        d.put(
            "route/toy/map/first.md",
            r#"---
id: first
kind: map
title: 原著の位置
sources: [{src: paper, pdf_page: 1, loc: §1}]
passages:
- id: upper
  at: {section: "1", paragraph: 1}
  summary: 上段
  links:
  - {role: source, card: paper, key: original, text: 参照, loc: §1, pdf_page: 1}
  reading: [{ref: original}]
---
## 対応
Source.
"#,
        );
        d.put(
            "translation.yaml",
            "- {id: '1', title: 色, file: colours.html, pdf_page: 1}\n",
        );
        d.put("colours.html", "<p>上段</p><p>下段</p>");
        let fp = format!("{:x}", Sha256::digest("下段".as_bytes()));
        d.put(
            "ledger.yaml",
            &format!("'1':\n  2: {{fp: '{}', passage: upper}}\n", &fp[..8]),
        );
        d.settings(false);
        d.regions(json!([[1, 1.2, 0, 56.9, 18], [1, 2, 21, 55, 40]]));
        d
    }

    fn settings(&self, full: bool) {
        self.put(
            "harness.toml",
            &format!(
                "[reader]\nparagraph_ledger='ledger.yaml'\nsource_regions='regions.json'\n{}",
                if full {
                    "translation='translation.yaml'\nappendices=true\n"
                } else {
                    ""
                }
            ),
        );
    }

    fn regions(&self, rows: serde_json::Value) {
        let digest = format!("{:x}", Sha256::digest(sample_pdf().as_bytes()));
        self.put(
            "regions.json",
            &json!({"source":"paper","sha256":digest,"sections":{"1":rows}}).to_string(),
        );
    }

    fn put(&self, f: &str, text: &str) {
        let path = self.0.path().join(f);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.0.path().join(name)).unwrap()
    }
    fn run(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
            .args(["research-harness", "method", "--root"])
            .arg(self.0.path())
            .args(["reader", "--route", "toy"])
            .env("PATH", "")
            .output()
            .unwrap()
    }
    fn success(&self) {
        let out = self.run();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    fn rejects(&self, code: &str) {
        let out = self.run();
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && errors.contains(code), "{errors}");
    }
}

const OUT: &str = "out/toy-route-only/index.html";
const TOP: &str = "out/toy-route-only/assets/original-sections/1-1.png";

#[test]
fn method_regions_top_left_coordinates_ledger_and_atomic_refresh() {
    let d = Deck::new();
    d.success();
    let html = d.text(OUT);
    assert!(
        html.contains("source.pdf#page=1") && html.contains("assets/original-sections/1-1.png")
    );
    assert!(
        html.contains("data-paragraph=\"1:2\"")
            && html.contains("href=\"#passage-upper\"")
            && html.contains("未検証")
    );
    let top = image::open(d.0.path().join(TOP)).unwrap().to_rgba8();
    assert_eq!(top.dimensions(), (112, 36));
    assert_eq!(top.get_pixel(5, 5).0, [255, 0, 0, 255]);
    let bottom = image::open(d.0.path().join(TOP.replace("1-1", "1-2"))).unwrap();
    assert_eq!(bottom.color(), image::ColorType::L8);
    assert_eq!(bottom.to_rgba8().get_pixel(5, 5).0, [0, 0, 0, 255]);
    d.success();
    d.put(TOP, "hand-edited");
    d.rejects("READER-OUT");
    assert_eq!(d.text(TOP), "hand-edited");
    assert_eq!(d.text(OUT), html);
}

#[test]
fn method_regions_verify_full_outline_pages_and_fingerprints() {
    let d = Deck::new();
    d.settings(true);
    d.success();
    for page in ["faithful", "index"] {
        let html = d.text(&format!("out/toy-reader/{page}.html"));
        assert!(html.contains("assets/original-sections/1-2.png"));
    }
    d.put(
        "translation.yaml",
        "- {id: '1', title: 色, file: colours.html, pdf_page: 2}\n",
    );
    d.rejects("first page mismatch");
    d.put(
        "translation.yaml",
        "- {id: '1', title: 色, file: colours.html, pdf_page: 1}\n",
    );
    d.put("colours.html", "<p>上段</p><p>改訂</p>");
    d.rejects("READER-LEDGER");
}

#[test]
fn method_regions_reject_drift_invalid_areas_and_untrusted_paths() {
    let d = Deck::new();
    d.success();
    let initial = d.text(OUT);
    let original = d.text("regions.json");
    for rows in [
        json!([]),
        json!([[0, 0, 0, 1, 1]]),
        json!([[1, 0, 0, 61, 10]]),
        json!([[1, 1, 0, 1, 5]]),
        json!([[2, 0, 0, 1, 5]]),
        json!([[2, 0, 0, 1, 5], [1, 0, 0, 1, 5]]),
    ] {
        d.regions(rows);
        d.rejects("READER-REGION");
        assert_eq!(d.text(OUT), initial);
    }
    d.put(
        "regions.json",
        &original.replace("\"1\":", "\"../escape\":"),
    );
    d.rejects("READER-REGION");
    d.put("regions.json", &original);
    d.put("source.pdf", "%PDF-1.4\nnew edition\n");
    d.rejects("fingerprint mismatch");
    assert_eq!(d.text(OUT), initial);
    d.put(
        "harness.toml",
        "[reader]\nsource_regions='../outside.json'\n",
    );
    d.rejects("READER-PATH");
    assert_eq!(d.text(OUT), initial);
}

#[test]
fn textbook_scopes_external_figures_and_pins_exact_pixels() {
    let d = Deck(tempfile::tempdir().unwrap());
    d.put("fuzukue.toml", "");
    d.put("deck/harness.toml", "");
    d.put(
        "deck/route/lesson/route.yaml",
        "title: Lesson\nsections: [{title: Grid, items: [fig-sample]}]\n",
    );
    d.put(
        "deck/pool/toy/fig-sample.md",
        "---\nid: fig-sample\nkind: figure\ntitle: Example\npage: 1\nimage: ../figures/grid.png\n---\n## 何を示すか\nGrid.\n",
    );
    d.put("other/readme", "");
    let img = d.0.path().join("figures/grid.png");
    fs::create_dir(img.parent().unwrap()).unwrap();
    image::RgbImage::new(2, 2).save(&img).unwrap();
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
            .args(["research-harness", "method", "--root"])
            .arg(d.0.path().join("deck"))
            .args(["textbook", "--route", "lesson"])
            .args(extra)
            .env("PATH", "")
            .output()
            .unwrap()
    };
    for args in [
        &[][..],
        &["--figure-root", "../other"],
        &["--figure-root", "../figures", "--prerequisites"],
    ] {
        assert!(!run(args).status.success());
    }
    let plan = run(&[
        "--figure-root",
        "../other",
        "--figure-root",
        "../figures",
        "--plan-pins",
    ]);
    assert!(
        plan.status.success(),
        "{}",
        String::from_utf8_lossy(&plan.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&plan.stdout).unwrap();
    assert!(json["files"]["code.html"].is_string());
    image::RgbImage::new(3, 1).save(&img).unwrap();
    let changed = run(&[
        "--figure-root",
        "../figures",
        "--pin-new",
        json["pin_id"].as_str().unwrap(),
    ]);
    assert!(!changed.status.success());
    assert!(String::from_utf8_lossy(&changed.stderr).contains("edition changed"));
}
