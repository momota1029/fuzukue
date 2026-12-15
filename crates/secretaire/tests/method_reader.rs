use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::Instant;

use serde_json::json;
use sha2::{Digest, Sha256};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let fixture = Self { _temp: temp, root };
        fixture.write(
            "harness.toml",
            r#"
[reader]
translation = "translation.yaml"
appendices = true
inline_figures = true
claim_readings = "claims.yaml"
paragraph_ledger = "ledger.yaml"
[writing_harnesses]
proofs = "writer"
[book_harnesses.book]
root = "local-book"
"#,
        );
        fixture.write(
            "translation.yaml",
            r#"
- {id: "2", title: 最初の節, file: first.html}
- {id: "1.2", title: 次の節, file: second.html}
"#,
        );
        fixture.write(
            "first.html",
            r#"<p>最初の段落。</p>
<p><math xmlns="http://www.w3.org/1998/Math/MathML"><mtext>(原4)</mtext></math></p>
<p><strong>Algorithm 1：手順</strong></p>
<ol><li>更新する。</li></ol>
<p><a href="sample.pdf#page=1">原文</a></p>
"#,
        );
        fixture.write("second.html", "<p>次の節。</p>\n");
        fixture.write("sample.pdf", "%PDF-1.4\n%%EOF\n");
        fixture.write("writer/cards/prop/prop-local.md", "---\nid: prop-local\nkind: proposition\ntitle: 補足命題\n---\n## Statement\n補足の等式。\n## Proof\n補足の証明。\n");
        fixture.write("local-book/deck.toml", "kind = \"book\"\n");
        fixture.write(
            "local-book/cards/prop-book/card.md",
            "---\nid: prop-book\nkind: proposition\ntitle: 本の命題\nrequires: [def-book]\n---\n",
        );
        fixture.write("local-book/cards/prop-book/statement.tex", "本の等式。\n");
        fixture.write("local-book/cards/prop-book/proof.tex", "本の証明。\n");
        fixture.write(
            "local-book/cards/def-book/card.md",
            "---\nid: def-book\nkind: definition\n---\n## Statement\n本の前提。\n",
        );
        fixture.write("ledger.yaml", &format!(
            "\"2\":\n  3: {{none: algorithm heading, fp: \"{}\"}}\n  4: {{none: reference, fp: \"{}\"}}\n",
            fingerprint("Algorithm 1：手順"), fingerprint("原文")
        ));
        fixture.write(
            "route/paper/route.yaml",
            "title: 試験用の読本\nincludes: [core]\nsections: []\n",
        );
        fixture.write(
            "route/core/route.yaml",
            "title: 実装\nsections:\n- title: 実装\n  items: [step-toy, run-toy, fig-toy]\n",
        );
        fixture.write(
            "src/src-toy.md",
            r#"---
id: src-toy
kind: source
title: 試験用資料
edition: toy-v1
file: sample.pdf
code_root: implementation
access: open
url: https://example.invalid/toy
license: CC0
license_url: https://example.invalid/terms
checked: '2026-01-01'
---
## 書誌
Synthetic source.
"#,
        );
        fixture.write("implementation/update.txt", "let x = 1;\n  x + 1\n");
        fixture.write(
            "pool/toy/step-toy.md",
            r#"---
id: step-toy
kind: step
title: 更新
lang: rust
code: {src: src-toy, file: update.txt, lines: [1, 2]}
lineage:
  proposal: {src: src-toy, loc: §2, pdf_page: 1}
  intent: 値を更新する。
  code: ai
  differences: 試験用。
  status: checked
---
## 説明
Code fixture.
"#,
        );
        fixture.write(
            "pool/toy/run-toy.md",
            r#"---
id: run-toy
kind: run
title: 検算
src: src-toy
command: ["fixture-command-must-never-run"]
files: [update.txt]
---
## 内容
Recorded check.
"#,
        );
        let record = json!({
            "exit": 0, "cwd": ".", "command": ["fixture-command-must-never-run"],
            "stdout": "保存済みの出力", "stdout_fp": "01234567",
            "files": {"update.txt": fingerprint("let x = 1;\n  x + 1\n")}
        });
        fixture.write("runs/run-toy.json", &record.to_string());
        fixture.write(
            "pool/toy/fig-toy.md",
            r#"---
id: fig-toy
kind: figure
title: 試験図
page: 1
image: pixels.png
alt: 一画素
sources: [{src: src-toy, loc: Figure 1, pdf_page: 1}]
---
## 何を示すか
Toy panel.
## Caption
訳したキャプション
"#,
        );
        image::RgbImage::new(2, 2)
            .save(fixture.root.join("pixels.png"))
            .unwrap();
        fixture.write("route/paper/map/map-toy.md", r#"---
id: map-toy
kind: map
title: 対応表
anchors: {}
passages:
- id: later-section
  at: {section: "1.2", paragraph: 1}
  summary: 次の箇所
  links:
  - {role: source, card: src-toy, key: origin, text: 出典を参照, loc: §2, pdf_page: 1}
  reading: [{ref: origin}]
- id: procedure
  at: {section: "2", algorithm: 1, step: 1}
  summary: 手順と対応
  links:
  - role: code
    card: step-toy
    key: update
    line: 2
    text: 更新行
    walkthrough:
      claim: code-update
      math: [increase]
      bridge: 値を一つ増やす。
      realization:
      - {math: 実数の和, code: 'x + 1', kind: numerical, holds: 有限入力, outside: 丸め}
  reading:
  - text: 実装を読む。
  - ref: update
- id: equation
  at: {section: "2", equation: 4}
  summary: 式と図
  links:
  - {role: figure, card: fig-toy, key: panel, panel: A, text: 図の説明, crop: [0, 0, 1, 1]}
  - {role: run, card: run-toy, key: check, text: 保存済み検算}
  - {role: math, card: "proofs:prop-local", key: writing-proof, text: 補足数学, fingerprint: "00000000"}
  - {role: book, card: "book:prop-book", key: book-proof, text: 本の数学}
  reading: [{ref: panel}, {ref: check}, {ref: writing-proof}, {ref: book-proof}]
- id: opening
  at: {section: "2", paragraph: 1}
  summary: 冒頭の箇所
  links:
  - {role: source, card: src-toy, key: origin, text: 出典を参照, loc: §1}
  reading: [{ref: origin}]
---
## 対応
Keep this comment in the input.
"#);
        fixture.write(
            "claims.yaml",
            r#"
opening:
- id: start
  kind: math
  main: true
  title: 最初の命題
  point: 正数を足す。
  statement: '$x < x + 1$'
  reason: 一は正である。
  formula: 'x:\mathbb{R} :: @x<@x+1'
procedure:
- id: increase
  kind: math
  main: true
  title: 更新の命題
  point: 正数を足す。
  statement: '$x < x + 1$'
  reason: 順序を保つ。
  formula: 'x:\mathbb{R} :: @x<@x+1'
  origin: {src: src-toy, loc: §2, relation: agrees}
- id: code-update
  kind: code
  title: 更新行
  basis: [update]
  statement: 更新行は一を足す。
  reason: 加算を読む。
  formula: 'x:\mathbb{R} :: \op{ReturnedValue}(@x)=@x+1'
equation:
- id: panel-observation
  kind: observation
  title: 図の観察
  statement: 一つの画素がある。
  reason: パネル A に対応する。
  basis: [panel]
later-section:
- id: source-observation
  kind: cited
  title: 資料の主張
  statement: 数を使う。
  reason: 資料に記載されている。
  origin: {src: src-toy, loc: §2, relation: agrees}
"#,
        );
        assert_success(fixture.method(&[
            "anchor", "map-toy", "--to", "step-toy", "fig-toy", "run-toy",
        ]));
        fixture
    }

    fn write(&self, name: &str, value: &str) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value).unwrap();
    }

    fn method(&self, args: &[&str]) -> Output {
        // No Python, Pandoc, shell helpers or project executables on PATH.
        Command::new(env!("CARGO_BIN_EXE_secretaire"))
            .args(["research-harness", "method", "--root"])
            .arg(&self.root)
            .args(args)
            .env("PATH", "")
            .output()
            .unwrap()
    }

    fn reader(&self) -> Output {
        self.method(&["reader", "--route", "paper"])
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.root.join(name)).unwrap()
    }

    fn page(&self, name: &str) -> String {
        self.read(&format!("out/paper-reader/{name}.html"))
    }
}

fn assert_success(result: Output) {
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

fn assert_failure(result: Output, diagnostic: &str) {
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains(diagnostic), "{stderr}");
}

fn fingerprint(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))[..8].to_owned()
}

#[test]
fn method_reader_paper_order_and_evidence_without_python() {
    let fixture = Fixture::new();
    let input = fixture.read("route/paper/map/map-toy.md");
    let started = Instant::now();
    assert_success(fixture.reader());
    let elapsed = started.elapsed();
    let index = fixture.page("index");
    let faithful = fixture.page("faithful");
    let code = fixture.page("code");
    println!(
        "method_reader synthetic CLI run: {:.2} ms, {} HTML bytes",
        elapsed.as_secs_f64() * 1000.0,
        index.len() + faithful.len() + code.len()
    );
    for page in [&index, &faithful] {
        assert!(page.find("最初の節").unwrap() < page.find("次の節").unwrap());
        assert!(page.contains("<math xmlns="));
        assert!(page.contains("sample.pdf#page=1"));
    }
    assert!(index.find("命題 2.1").unwrap() < index.find("命題 2.2").unwrap());
    assert!(index.contains("▷"));
    assert!(index.contains("data-run-state=\"ok\""));
    assert!(index.contains("data-realization-kind=\"numerical\""));
    assert!(index.contains("理論の範囲外"));
    assert!(index.contains("href=\"#proof-procedure--claim--increase\""));
    assert!(index.contains("code.html#c-step-toy-L2"));
    assert!(index.contains("<pre><code>  x + 1</code>"));
    assert!(index.contains("toy-v1") && index.contains("CC0") && index.contains("2026-01-01"));
    assert!(
        index.contains("補足の証明。")
            && index.contains("本の証明。")
            && index.contains("本の前提。")
    );
    assert!(index.contains("data-book-version=\"sha256:"));
    assert!(faithful.contains("訳したキャプション"));
    assert!(!faithful.contains("更新の命題"));
    assert!(code.contains("保存済みの出力") && code.contains("id=\"c-step-toy-L2\""));
    assert!(fixture
        .root
        .join("out/paper-reader/assets/translation/fig-toy.png")
        .is_file());
    assert_eq!(fixture.read("route/paper/map/map-toy.md"), input);
    assert!(!fixture.root.join(".cache").exists());
}

#[test]
fn method_reader_changed_and_missing_evidence() {
    let fixture = Fixture::new();
    fixture.write("implementation/update.txt", "let x = 1;\n  x + 2\n");
    let result = fixture.reader();
    assert!(String::from_utf8_lossy(&result.stderr).contains("STALE"));
    assert_success(result);
    assert!(fixture.page("index").contains("data-run-state=\"stale\""));
    fs::remove_file(fixture.root.join("runs/run-toy.json")).unwrap();
    let out = fixture.root.join("missing-run-output");
    assert_success(fixture.method(&["reader", "--route", "paper", "--out", out.to_str().unwrap()]));
    assert!(fixture
        .read("missing-run-output/index.html")
        .contains("data-run-state=\"missing\""));
    let before = fixture.page("index");
    fs::remove_file(fixture.root.join("implementation/update.txt")).unwrap();
    assert_failure(fixture.reader(), "CODE-MISSING");
    assert_eq!(fixture.page("index"), before);
}

#[test]
fn method_reader_changed_proof_and_unavailable_features_are_reported() {
    let fixture = Fixture::new();
    let config = fixture.read("harness.toml").replace(
        "appendices = true",
        "appendices = true\nsource_regions = \"unread-facsimiles.json\"",
    );
    fixture.write("harness.toml", &config);
    fixture.write(
        "local-book/cards/prop-book/proof.tex",
        "本の改訂した証明。\n",
    );
    let result = fixture.reader();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("STALE-PASSAGE") && stderr.contains("READER-UNAVAILABLE source_regions"),
        "{stderr}"
    );
    assert_success(result);
    assert!(fixture.page("index").contains("本の改訂した証明。"));
}

#[test]
fn method_reader_stale_ledger_and_unsafe_html_preserve_output() {
    let fixture = Fixture::new();
    assert_success(fixture.reader());
    let before = fixture.page("index");
    let translation = fixture.read("first.html");
    fixture.write("first.html", &translation.replace("原文</a>", "変更</a>"));
    assert_failure(fixture.reader(), "READER-LEDGER");
    for unsafe_html in [
        "<a href=\"javascript:alert(1)\">原文</a>",
        "<img src=\"//example.invalid/pixel\"/>",
        "<p onclick=\"alert(1)\">原文</p>",
        "<![CDATA[><script>alert(1)</script>]]>",
    ] {
        fixture.write("first.html", &format!("{translation}{unsafe_html}"));
        assert_failure(fixture.reader(), "READER-HTML");
    }
    assert_eq!(fixture.page("index"), before);
    fixture.write("first.html", &translation);
    fixture.write("out/paper-reader/index.html", "<p>User edit</p>");
    assert_failure(fixture.reader(), "edited file");
    assert_eq!(fixture.page("index"), "<p>User edit</p>");
}

#[cfg(unix)]
#[test]
fn method_reader_rejects_escaping_paths_and_symlinks() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    let translation = fixture.read("translation.yaml");
    fixture.write(
        "translation.yaml",
        &translation.replace("first.html", "../first.html"),
    );
    assert_failure(fixture.reader(), "READER-PATH");
    fixture.write("translation.yaml", &translation);
    fs::rename(
        fixture.root.join("first.html"),
        fixture.root.join("real.html"),
    )
    .unwrap();
    symlink("real.html", fixture.root.join("first.html")).unwrap();
    assert_failure(fixture.reader(), "symlink");
    fs::remove_file(fixture.root.join("first.html")).unwrap();
    fs::rename(
        fixture.root.join("real.html"),
        fixture.root.join("first.html"),
    )
    .unwrap();
    let external = tempfile::tempdir().unwrap();
    symlink(external.path(), fixture.root.join("out")).unwrap();
    assert_failure(fixture.reader(), "symlink");
    assert!(fs::read_dir(external.path()).unwrap().next().is_none());
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
#[test]
fn method_reader_replaces_a_complete_managed_edition() {
    let fixture = Fixture::new();
    assert_success(fixture.reader());
    let previous = fixture.page("index");
    fixture.write(
        "route/paper/route.yaml",
        "title: 改訂版\nincludes: [core]\nsections: []\n",
    );
    assert_success(fixture.reader());
    assert_ne!(fixture.page("index"), previous);
    for page in ["index", "faithful", "code"] {
        assert!(fixture.page(page).contains("改訂版"));
    }
}
