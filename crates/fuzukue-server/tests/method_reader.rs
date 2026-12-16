#![cfg(unix)]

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
    fn empty() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        Self { _temp: temp, root }
    }

    fn new() -> Self {
        let fixture = Self::empty();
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
        Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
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

    fn route_page(&self, name: &str) -> String {
        self.read(&format!("out/paper-route-only/{name}.html"))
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
fn legacy_figure_anchors_report_unverified_images_without_refreshing_the_map() {
    let fixture = Fixture::new();
    let config = fixture
        .read("harness.toml")
        .replace("translation = \"translation.yaml\"\n", "")
        .replace("appendices = true\n", "");
    fixture.write("harness.toml", &config);
    let path = "route/paper/map/map-toy.md";
    let current = fixture.read(path);
    let (front, body) = fuzukue_cards::split_frontmatter(&current).unwrap();
    let mut fields = fuzukue_cards::legacy_harness_yaml(front).unwrap();
    // Python's figure fingerprint had a blank variant and no image payload.
    let legacy = fingerprint("figure\0\0何を示すか\0Toy panel.\0Caption\0訳したキャプション\0");
    assert_ne!(fields["anchors"]["fig-toy"], legacy.as_str());
    fields["anchors"]["fig-toy"] = legacy.into();
    let old = format!(
        "---\n{}---\n{body}",
        serde_yaml::to_string(&fields).unwrap()
    );
    fixture.write(path, &old);

    let inspect = |case: &str, legacy: bool, expected: &str| {
        let check = fixture.method(&["check", "--route", "paper"]);
        let cli = String::from_utf8(check.stdout).unwrap();
        let out = fixture.root.join("out").join(case);
        assert_success(fixture.method(&["reader", "--route", "paper", "--out", out.to_str().unwrap()]));
        let index = fs::read_to_string(out.join("index.html")).unwrap();
        for diagnostics in [&cli, &index] {
            assert_eq!(
                diagnostics.contains("LEGACY-FIGURE map-toy:"),
                legacy,
                "{diagnostics}"
            );
            assert_eq!(
                diagnostics.contains("STALE map-toy: fig-toy"),
                !legacy,
                "{diagnostics}"
            );
        }
        let code = fs::read_to_string(out.join("code.html")).unwrap();
        let header = code
            .split_once("id=\"c-map-toy\"")
            .unwrap()
            .1
            .split_once("</div>")
            .unwrap()
            .0;
        assert_eq!(header.contains("旧形式・画像未確認"), legacy, "{header}");
        assert_eq!(header.contains("STALE: 読み直し"), !legacy, "{header}");
        assert_eq!(fixture.read(path), expected);
    };
    inspect("legacy", true, &old);
    let card = "pool/toy/fig-toy.md";
    let original = fixture.read(card);
    fixture.write(card, &original.replace("Toy panel.", "Changed panel."));
    inspect("changed-text", false, &old);

    // An old text-only stamp cannot establish whether the image changed.
    // The originally generated native stamp must still detect that edit.
    fixture.write(card, &original);
    image::RgbImage::new(3, 2)
        .save(fixture.root.join("pixels.png"))
        .unwrap();
    inspect("legacy-changed-image", true, &old);
    fixture.write(path, &current);
    inspect("native-changed-image", false, &current);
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

fn legacy_route() -> Fixture {
    let fixture = Fixture::empty();
    fixture.write("harness.toml", "title = 'Synthetic legacy project'\n");
    fixture.write(
        "route/paper/route.yaml",
        r#"
title: Synthetic legacy route
order: strict
sections:
- title: First declared section
  items: [intro, {card: result, show: full}]
"#,
    );
    fixture.write(
        "route/paper/card/intro.md",
        r#"---
id: intro
kind: entrance
title: Legacy entrance
---
## 説明
Read [[result]].
"#,
    );
    fixture.write(
        "pool/toy/result.md",
        r#"---
id: result
kind: claim
title: Legacy result
origin: reader
gist: A recorded result.
---
## 主張
The synthetic total is two.
## 証明
Add one and one.
"#,
    );
    fixture.write(
        "route/paper/map/source-map.md",
        r#"---
id: source-map
kind: map
title: Legacy map
---
## 対応
Map text & provenance.
"#,
    );
    fixture.write(
        "route/paper/finding/open-point.md",
        r#"---
id: open-point
kind: finding
title: Legacy finding
target: result
references: [result]
---
## 所見
An unresolved observation.
"#,
    );
    fixture
}

#[test]
fn method_reader_legacy_route_minimal() {
    let fixture = legacy_route();
    let input = fixture.read("pool/toy/result.md");
    assert_success(fixture.reader());
    let index = fixture.route_page("index");
    for text in [
        "Route-only reader",
        "First declared section",
        "Legacy entrance",
        "The synthetic total is two.",
        "Add one and one.",
        "Map text &amp; provenance.",
        "An unresolved observation.",
        "route/paper/finding/open-point.md",
        "origin: reader",
        "code.html#c-result",
    ] {
        assert!(index.contains(text), "missing {text}");
    }
    assert!(!index.contains("忠実訳"));
    assert!(!fixture
        .root
        .join("out/paper-route-only/faithful.html")
        .exists());
    assert!(!fixture.root.join("out/paper-reader").exists());
    assert_eq!(fixture.read("pool/toy/result.md"), input);
    assert!(!fixture.root.join(".cache").exists());
}

#[test]
fn method_reader_folds_only_on_request_and_preserves_evidence() {
    for route_only in [true, false] {
        let fixture = Fixture::new();
        let mut config = fixture.read("harness.toml");
        if route_only {
            config = config
                .replace("translation = \"translation.yaml\"\n", "")
                .replace("appendices = true\n", "");
        }
        let page = || {
            if route_only {
                fixture.route_page("index")
            } else {
                fixture.page("index")
            }
        };
        let render = |value: &str| {
            fixture.write(
                "harness.toml",
                &config.replace("[reader]", &format!("[reader]\nfold_evidence = {value}")),
            );
            fixture.reader()
        };
        assert_success(render("false"));
        assert!(!page().contains("<details class=\"evidence\">"));
        let result = render("true");
        assert!(!String::from_utf8_lossy(&result.stderr).contains("fold_evidence"));
        assert_success(result);
        let html = page();
        assert!(html.contains("<details class=\"evidence\"><summary>証明｜補足命題</summary>"));
        assert!(html.contains("</summary><figure class=\"passage-figure\""));
        assert!(html.contains("補足の証明。") && html.contains("本の証明。"));
        assert_failure(render("123"), "fold_evidence");
        assert_eq!(page(), html);
    }
}

#[test]
fn method_reader_legacy_route_passages_and_saved_evidence() {
    let fixture = Fixture::new();
    let config = fixture
        .read("harness.toml")
        .replace("translation = \"translation.yaml\"\n", "")
        .replace("appendices = true\n", "");
    fixture.write("harness.toml", &config);
    fixture.write("first.html", "<script>mustNeverBeRead()</script>");
    let binding = fixture
        .read("pool/toy/step-toy.md")
        .replace("id: step-toy", "id: step-binding");
    fixture.write("pool/toy/step-binding.md", &binding);
    let proof = fixture.read("writer/cards/prop/prop-local.md").replace(
        "title: 補足命題",
        "title: 補足命題\nreader_code: [{card: step-binding, line: 1}]",
    );
    fixture.write(
        "writer/cards/prop/prop-local.md",
        &format!("{proof}\n## In code\nBinding detail.\n"),
    );
    let map = fixture.read("route/paper/map/map-toy.md");
    let (front, body) = fuzukue_cards::split_frontmatter(&map).unwrap();
    let mut meta = fuzukue_cards::legacy_harness_yaml(front).unwrap();
    let passage = meta["passages"]
        .as_sequence_mut()
        .unwrap()
        .iter_mut()
        .find(|passage| passage["id"] == "equation")
        .unwrap();
    let reading = passage["reading"].as_sequence_mut().unwrap();
    let proof_index = reading
        .iter()
        .position(|item| item["ref"] == "writing-proof")
        .unwrap();
    reading.insert(
        proof_index + 1,
        serde_yaml::from_str("{ref: writing-proof, part: code}").unwrap(),
    );
    fixture.write(
        "route/paper/map/map-toy.md",
        &format!("---\n{}---\n{body}", serde_yaml::to_string(&meta).unwrap()),
    );
    fixture.write("route/other/route.yaml", "sections: []\n");
    fixture.write("route/other/map/not-selected.md",
        "---\nid: not-selected\nkind: map\ntitle: Unselected map\n---\n## 対応\nUnselected map content.\n");
    let before = fixture.read("runs/run-toy.json");
    let start = Instant::now();
    assert_success(fixture.reader());
    let elapsed = start.elapsed();
    let index = fixture.route_page("index");
    let code = fixture.route_page("code");
    eprintln!(
        "route-only reader, empty PATH: {:.2} ms, {} HTML bytes",
        elapsed.as_secs_f64() * 1000.0,
        index.len() + code.len()
    );
    for text in [
        "Route-only reader",
        "id=\"passage-procedure\"",
        "sample.pdf#page=1",
        "code.html#c-step-toy-L2",
        "code.html#c-step-binding-L1",
        "x + 1",
        "補足の証明。",
        "本の証明。",
        "順序を保つ。",
        "data-run-state=\"ok\"",
        "data-realization-kind=\"numerical\"",
    ] {
        assert!(index.contains(text), "missing {text}");
    }
    for text in [
        "mustNeverBeRead",
        "Unselected map",
        "忠実訳",
        "faithful.html",
    ] {
        assert!(
            !index.contains(text) && !code.contains(text),
            "found {text}"
        );
    }
    assert!(
        index.find("passage-later-section").unwrap() < index.find("passage-procedure").unwrap()
    );
    assert!(code.contains("保存済みの出力") && code.contains("保存記録は現行"));
    assert!(code.contains("id=\"c-step-binding-L1\""));
    assert!(fixture
        .root
        .join("out/paper-route-only/assets/route/fig-toy.png")
        .is_file());
    assert_eq!(fixture.read("runs/run-toy.json"), before);

    fixture.write("implementation/update.txt", "let x = 1;\n  x + 2\n");
    let out = fixture.root.join("out/stale");
    let result = fixture.method(&["reader", "--route", "paper", "--out", out.to_str().unwrap()]);
    assert!(String::from_utf8_lossy(&result.stderr).contains("STALE"));
    assert_success(result);
    assert!(fixture
        .read("out/stale/index.html")
        .contains("data-run-state=\"stale\""));
    fs::remove_file(fixture.root.join("runs/run-toy.json")).unwrap();
    let out = fixture.root.join("out/missing");
    assert_success(fixture.method(&["reader", "--route", "paper", "--out", out.to_str().unwrap()]));
    assert!(fixture
        .read("out/missing/index.html")
        .contains("data-run-state=\"missing\""));
}

#[test]
fn method_reader_legacy_route_declared_order_and_missing_links() {
    let fixture = legacy_route();
    fixture.write(
        "route/paper/route.yaml",
        r#"
includes: [z-first, a-second]
order: free
sections:
- title: Selected section
  items: [result, gone, result]
"#,
    );
    fixture.write(
        "route/z-first/route.yaml",
        "includes: [shared]\nsections:\n- title: Z section\n  items: [intro]\n",
    );
    fixture.write(
        "route/a-second/route.yaml",
        "includes: [shared]\nsections:\n- title: A section\n  items: []\n",
    );
    fixture.write(
        "route/shared/route.yaml",
        "sections:\n- title: Shared section\n  items: []\n",
    );
    fixture.write(
        "route/paper/map/source-map.md",
        r#"---
id: source-map
kind: map
title: Ambiguous reading
passages:
- id: unclear
  at: {section: '1', paragraph: 2}
  summary: Unclear passage
  links:
  - {role: claim, card: result, key: known, text: 'Do not guess where this goes.'}
  reading: [{ref: absent}]
---
## 対応
Map note.
"#,
    );
    let result = fixture.reader();
    let diagnostics = String::from_utf8_lossy(&result.stderr);
    assert!(diagnostics.contains("READER-LINK gone") && diagnostics.contains("PASSAGE-ORDER"));
    assert_success(result);
    let index = fixture.route_page("index");
    let order = [
        "Shared section",
        "Z section",
        "A section",
        "Selected section",
    ]
    .map(|title| index.find(title).unwrap());
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(index.matches("Shared section").count(), 1);
    assert_eq!(index.matches("The synthetic total is two.").count(), 2);
    assert!(!index.contains("Do not guess where this goes."));
    fixture.write(
        "route/shared/route.yaml",
        "includes: [paper]\nsections: []\n",
    );
    assert_failure(fixture.reader(), "inclusion cycle");
    fixture.write(
        "route/shared/route.yaml",
        "includes: [missing-route]\nsections: []\n",
    );
    assert_failure(fixture.reader(), "missing route missing-route");
    fixture.write("route/shared/route.yaml", "sections: {items: [result]}\n");
    assert_failure(fixture.reader(), "READER-ORDER");
    assert_eq!(fixture.route_page("index"), index);

    fixture.write("route/shared/route.yaml", "sections: []\n");
    let map = fixture
        .read("route/paper/map/source-map.md")
        .replace("card: result", "card: missing-claim")
        .replace("ref: absent", "ref: known");
    fixture.write("route/paper/map/source-map.md", &map);
    let out = fixture.root.join("out/missing-link");
    let result = fixture.method(&["reader", "--route", "paper", "--out", out.to_str().unwrap()]);
    assert!(String::from_utf8_lossy(&result.stderr).contains("READER-LINK missing-claim"));
    assert_success(result);
    let index = fixture.read("out/missing-link/index.html");
    assert!(index.contains("missing claim card"));
    assert!(!index.contains("code.html#c-missing-claim"));
}

#[test]
fn method_reader_legacy_route_escapes_and_refuses_invalid_inputs() {
    let fixture = legacy_route();
    fixture.write(
        "route/paper/finding/open-point.md",
        r#"---
id: open-point
kind: finding
title: '"><img src="//bad.invalid/pixel">'
---
## 内容
<script>alert(1)</script>
"#,
    );
    assert_success(fixture.reader());
    let index = fixture.route_page("index");
    assert!(index.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!index.contains("<img src=\"//bad.invalid/pixel\""));
    assert!(index.contains("Content-Security-Policy"));
    assert!(fixture
        .route_page("code")
        .contains("Content-Security-Policy"));
    fixture.write(
        "src/bad-source.md",
        "---\nid: bad-source\nkind: source\nfile: ../escape.pdf\n---\n",
    );
    assert_failure(fixture.reader(), "READER-PATH");
    fixture.write("src/bad-source.md", "---\nid: [\n---\n");
    assert_failure(fixture.reader(), "PARSE bad-source");
    assert_failure(
        fixture.method(&["reader", "--route", "../paper"]),
        "invalid route name",
    );
    assert_eq!(fixture.route_page("index"), index);
}

#[cfg(unix)]
#[test]
fn method_reader_legacy_route_rejects_symlinks() {
    use std::os::unix::fs::symlink;
    let fixture = legacy_route();
    let outside = Fixture::empty();
    outside.write("input.pdf", "%PDF-1.4\n%%EOF");
    symlink(
        outside.root.join("input.pdf"),
        fixture.root.join("input.pdf"),
    )
    .unwrap();
    fixture.write(
        "src/sample.md",
        "---\nid: sample\nkind: source\nfile: input.pdf\n---\n## 書誌\nSynthetic source.\n",
    );
    assert_failure(fixture.reader(), "symlink");
    fs::remove_file(fixture.root.join("input.pdf")).unwrap();
    symlink(&outside.root, fixture.root.join("out")).unwrap();
    assert_failure(fixture.reader(), "symlink");
    assert_eq!(fs::read_dir(&outside.root).unwrap().count(), 1);
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
#[test]
fn method_reader_legacy_route_managed_output_and_full_edition_protection() {
    let fixture = Fixture::new();
    assert_success(fixture.reader());
    let full = fixture.page("index");
    let config = fixture.read("harness.toml");
    fixture.write(
        "harness.toml",
        &config.replace("translation = \"translation.yaml\"\n", ""),
    );
    assert_success(fixture.reader());
    assert_eq!(fixture.page("index"), full);
    let explicit = |destination: &str| {
        let out = fixture.root.join(destination);
        fixture.method(&["reader", "--route", "paper", "--out", out.to_str().unwrap()])
    };
    assert_failure(explicit("out/paper-reader"), "unmanaged edition");
    assert_failure(
        explicit("out/paper-reader/nested"),
        "inside a managed edition",
    );
    assert_failure(explicit("pool"), "under the harness out directory");
    fixture.write("out/unmanaged/index.html", "Unmanaged work");
    assert_failure(explicit("out/unmanaged"), "unmanaged edition");
    assert_eq!(fixture.read("out/unmanaged/index.html"), "Unmanaged work");
    fs::create_dir(fixture.root.join("out/empty")).unwrap();
    assert_failure(explicit("out/empty"), "unmanaged edition");
    let before = fixture.route_page("index");
    fixture.write(
        "route/paper/route.yaml",
        "title: Revised route\nincludes: [core]\nsections: []\n",
    );
    assert_success(fixture.reader());
    assert_ne!(fixture.route_page("index"), before);
    fixture.write("out/paper-route-only/index.html", "User edit");
    assert_failure(fixture.reader(), "edited file");
    fixture.write("harness.toml", &config);
    assert_failure(explicit("out/paper-route-only"), "unmanaged edition");
    assert_eq!(fixture.route_page("index"), "User edit");
    assert_eq!(fixture.page("index"), full);
}

#[test]
fn method_reader_declared_translation_never_falls_back() {
    let fixture = Fixture::new();
    let config = fixture.read("harness.toml");
    let assignment = "translation = \"translation.yaml\"";
    for (replacement, diagnostic) in [
        ("translation = false", "READER-CONFIG"),
        ("translation = \"\"", "READER-PATH"),
        ("translation = \"missing.yaml\"", "missing.yaml"),
    ] {
        fixture.write("harness.toml", &config.replace(assignment, replacement));
        assert_failure(fixture.reader(), diagnostic);
        assert!(!fixture.root.join("out/paper-route-only").exists());
    }
}

fn nested_figure_route() -> (Fixture, PathBuf) {
    let mut fixture = Fixture::new();
    let entries = fs::read_dir(&fixture.root)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let workspace = fixture.root.join("workspace");
    let harness = workspace.join("projects/paper/method");
    fs::create_dir_all(&harness).unwrap();
    fs::create_dir(workspace.join(".git")).unwrap();
    for entry in entries {
        fs::rename(entry.path(), harness.join(entry.file_name())).unwrap();
    }
    fixture.root = harness;
    let config = fixture
        .read("harness.toml")
        .replace("translation = \"translation.yaml\"\n", "")
        .replace(
            "root = \"local-book\"",
            "root = \"projects/paper/method/local-book\"",
        );
    fixture.write("harness.toml", &config);
    for dir in ["../near", "../../../far"] {
        fs::create_dir(fixture.root.join(dir)).unwrap();
        fs::copy(
            fixture.root.join("pixels.png"),
            fixture.root.join(dir).join("pixels.png"),
        )
        .unwrap();
    }
    let card = fixture.read("pool/toy/fig-toy.md");
    fixture.write(
        "pool/toy/fig-toy.md",
        &card.replace("pixels.png", "../near/pixels.png"),
    );
    (fixture, workspace)
}

#[test]
fn method_reader_sibling_pngs_are_explicit_and_route_scoped() {
    let (fixture, workspace) = nested_figure_route();
    let card = fixture.read("pool/toy/fig-toy.md");
    fixture.write(
        "pool/toy/fig-far.md",
        &card
            .replace("fig-toy", "fig-far")
            .replace("../near/pixels.png", "../../../far/pixels.png"),
    );
    image::RgbImage::new(3, 4)
        .save(workspace.join("far/pixels.png"))
        .unwrap();
    let map = fixture.read("route/paper/map/map-toy.md");
    let (front, body) = fuzukue_cards::split_frontmatter(&map).unwrap();
    let mut meta = fuzukue_cards::legacy_harness_yaml(front).unwrap();
    let passage = meta["passages"]
        .as_sequence_mut()
        .unwrap()
        .iter_mut()
        .find(|passage| passage["id"] == "equation")
        .unwrap();
    let links = passage["links"].as_sequence_mut().unwrap();
    let mut link = links
        .iter()
        .find(|link| link["role"] == "figure")
        .unwrap()
        .clone();
    link["card"] = "fig-far".into();
    link["key"] = "far".into();
    links.push(link);
    passage["reading"]
        .as_sequence_mut()
        .unwrap()
        .push(serde_yaml::from_str("{ref: far}").unwrap());
    fixture.write(
        "route/paper/map/map-toy.md",
        &format!("---\n{}---\n{body}", serde_yaml::to_string(&meta).unwrap()),
    );
    assert_success(fixture.method(&["anchor", "map-toy", "--to", "fig-toy", "fig-far"]));

    fixture.write(
        "pool/toy/fig-unused.md",
        &card
            .replace("fig-toy", "fig-unused")
            .replace("../near/pixels.png", "../../../far/unused.png"),
    );
    fixture.write("../../../far/unused.png", "Malformed synthetic PNG");
    fixture.write(
        "route/other/route.yaml",
        "sections:\n- items: [fig-unused]\n",
    );
    fixture.write(
        "route/other/map/unused.md",
        "---\nid: unused\nkind: map\ntitle: Unused\nanchors: {fig-unused: '00000000'}\n---\n",
    );

    assert_failure(fixture.reader(), "READER-PATH");
    assert_failure(
        fixture.method(&["reader", "--route", "other"]),
        "READER-PATH",
    );
    assert_failure(
        fixture.method(&["reader", "--route", "paper", "--figure-root", "../near"]),
        "requires --figure-root",
    );
    #[cfg(unix)]
    let unused_permissions = {
        use std::os::unix::fs::PermissionsExt;
        let unused = workspace.join("far/unused.png");
        let permissions = fs::metadata(&unused).unwrap().permissions();
        fs::set_permissions(&unused, fs::Permissions::from_mode(0)).unwrap();
        permissions
    };
    let far = workspace.join("far");
    let args = [
        "reader",
        "--route",
        "paper",
        "--figure-root",
        "../near",
        "--figure-root",
        far.to_str().unwrap(),
    ];
    let start = Instant::now();
    let output = fixture.method(&args);
    let elapsed = start.elapsed();
    let diagnostics = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_success(output);
    let index = fixture.route_page("index");
    let code = fixture.route_page("code");
    eprintln!(
        "sibling PNG route-only reader, empty PATH: {:.2} ms, {} HTML bytes",
        elapsed.as_secs_f64() * 1000.0,
        index.len() + code.len()
    );
    assert!(
        !diagnostics
            .lines()
            .any(|line| line.starts_with("STALE map-toy:")),
        "{diagnostics}"
    );
    assert!(index.contains("width=\"3\" height=\"4\""));
    for (id, input) in [
        ("fig-toy", fixture.root.join("../near/pixels.png")),
        ("fig-far", far.join("pixels.png")),
    ] {
        let original = fs::read(input).unwrap();
        let copy = fixture
            .root
            .join(format!("out/paper-route-only/assets/route/{id}.png"));
        assert_eq!(fs::read(copy).unwrap(), original);
        use base64::{engine::general_purpose::STANDARD, Engine};
        assert!(code.contains(&format!(
            "data:image/png;base64,{}",
            STANDARD.encode(original)
        )));
    }
    assert!(!index.contains("unused") && !code.contains("fig-unused"));
    assert!(!fixture.root.join(".cache").exists());
    #[cfg(unix)]
    fs::set_permissions(workspace.join("far/unused.png"), unused_permissions).unwrap();
    assert_failure(
        fixture.method(&[
            "reader",
            "--route",
            "other",
            "--figure-root=../near",
            "--figure-root=../../../far",
        ]),
        "invalid PNG",
    );
    assert_eq!(fixture.route_page("index"), index);

    let source = fixture.read("src/src-toy.md");
    fixture.write(
        "src/src-toy.md",
        &source.replace("code_root: implementation", "code_root: ../../../../escape"),
    );
    assert_failure(fixture.method(&args), "READER-PATH");
    fixture.write("src/src-toy.md", &source);
    let map = fixture.read("route/paper/map/map-toy.md");
    let (front, body) = fuzukue_cards::split_frontmatter(&map).unwrap();
    let mut meta = fuzukue_cards::legacy_harness_yaml(front).unwrap();
    let passages = meta["passages"].as_sequence_mut().unwrap();
    passages[1]["id"] = passages[0]["id"].clone();
    fixture.write(
        "route/paper/map/map-toy.md",
        &format!("---\n{}---\n{body}", serde_yaml::to_string(&meta).unwrap()),
    );
    assert_failure(fixture.method(&args), "READER-PASSAGE");
    assert_eq!(fixture.route_page("index"), index);
}

#[test]
fn method_reader_validates_sibling_image_scope_and_png_contents() {
    let (fixture, workspace) = nested_figure_route();
    fs::copy(
        fixture.root.join("pixels.png"),
        fixture.root.join("../../../../outside.png"),
    )
    .unwrap();
    let args = ["reader", "--route", "paper", "--figure-root", "../near"];
    let card = fixture.read("pool/toy/fig-toy.md");
    let set_image = |path: &str| {
        fixture.write(
            "pool/toy/fig-toy.md",
            &card.replace("../near/pixels.png", path),
        )
    };
    for (path, diagnostic) in [
        ("../../../far/pixels.png", "requires --figure-root"),
        ("../../../../outside.png", "leaves"),
        ("../near/pixels.jpg", "must be PNG"),
        (
            "../../../far/../projects/paper/near/pixels.png",
            "unapproved directory",
        ),
        (
            workspace
                .join("projects/paper/near/pixels.png")
                .to_str()
                .unwrap(),
            "READER-PATH",
        ),
    ] {
        set_image(path);
        assert_failure(fixture.method(&args), diagnostic);
    }
    set_image("../near/pixels.png");
    for dir in [
        "",
        "../../../far/missing",
        "../near/pixels.png",
        "../../../../",
    ] {
        assert_failure(
            fixture.method(&["reader", "--route", "paper", "--figure-root", dir]),
            "READER-FIGURE-ROOT",
        );
    }
    // A nearer Fuzukue workspace takes precedence over the outer Git marker.
    fixture.write("../fuzukue.toml", "");
    assert_failure(
        fixture.method(&[
            "reader",
            "--route",
            "paper",
            "--figure-root",
            "../../../far",
        ]),
        "READER-FIGURE-ROOT",
    );

    let image = fixture.root.join("../near/pixels.png");
    let valid = fs::read(&image).unwrap();
    let mut corrupt = valid.clone();
    let idat = corrupt.windows(4).position(|chunk| chunk == b"IDAT").unwrap();
    corrupt[idat + 4] ^= 0xff;
    fs::write(&image, corrupt).unwrap();
    assert_failure(fixture.method(&args), "invalid PNG");
    fs::write(&image, &valid[..valid.len() - 12]).unwrap();
    assert_failure(fixture.method(&args), "invalid PNG");
    fs::write(&image, [&valid[..], b"trailing data"].concat()).unwrap();
    assert_failure(fixture.method(&args), "trailing data");
    fs::File::create(&image)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    assert_failure(fixture.method(&args), "image exceeds 16 MiB");
    image::GrayImage::new(8193, 1).save(&image).unwrap();
    assert_failure(fixture.method(&args), "image dimensions exceed");
    image::GrayImage::new(4097, 4096).save(&image).unwrap();
    assert_failure(fixture.method(&args), "image dimensions exceed");
    assert!(!fixture.root.join("out/paper-route-only").exists());

    fs::remove_file(&image).unwrap();
    assert_success(fixture.method(&args));
    assert!(fixture.route_page("index").contains("画像なし"));
    assert!(!fixture
        .root
        .join("out/paper-route-only/assets/route/fig-toy.png")
        .exists());

    let config = fixture.read("harness.toml");
    for translation in ["false", "\"\"", "\"missing.yaml\"", "\"translation.yaml\""] {
        fixture.write(
            "harness.toml",
            &config.replace(
                "[reader]",
                &format!("[reader]\ntranslation = {translation}"),
            ),
        );
        assert_failure(
            fixture.method(&args),
            "--figure-root requires the route-only edition",
        );
        assert!(!fixture.root.join("out/paper-reader").exists());
    }
}

#[cfg(unix)]
#[test]
fn method_reader_rejects_symlink_figure_roots_and_components() {
    use std::os::unix::fs::symlink;
    let (fixture, workspace) = nested_figure_route();
    let near = fixture.root.join("../near");
    symlink(workspace.join("far"), near.join("alias")).unwrap();
    symlink(workspace.join("far/pixels.png"), near.join("link.png")).unwrap();
    symlink(&near, fixture.root.join("../alias")).unwrap();
    assert_failure(
        fixture.method(&["reader", "--route", "paper", "--figure-root", "../alias"]),
        "symlink",
    );
    let card = fixture.read("pool/toy/fig-toy.md");
    for path in [
        "../near/link.png",
        "../near/alias/pixels.png",
        "../near/alias/../pixels.png",
    ] {
        fixture.write(
            "pool/toy/fig-toy.md",
            &card.replace("../near/pixels.png", path),
        );
        assert_failure(
            fixture.method(&["reader", "--route", "paper", "--figure-root", "../near"]),
            "symlink",
        );
    }
    assert!(!fixture.root.join("out/paper-route-only").exists());
}

#[cfg(unix)]
#[test]
fn selected_run_requires_the_previewed_files_and_round_trips_into_the_reader() {
    let fx = Fixture::new();
    let name = "pool/toy/run-toy.md";
    let original = fx.read(name).replace(
        r#"["fixture-command-must-never-run"]"#,
        r#"["/bin/sh", "-c", "printf selected >> called; printf result-42"]"#,
    );
    fx.write(name, &original);
    let record = "runs/run-toy.json";
    let before = fx.read(record);
    let fingerprints = fx.method(&["fingerprints"]).stdout;
    let preview = fx.method(&["run", "run-toy", "--preview"]);
    assert!(preview.status.success(), "{}", String::from_utf8_lossy(&preview.stderr));
    let plan: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(plan["id"], "run-toy");
    assert_eq!(plan["cwd"], fx.root.join("implementation").to_str().unwrap());
    let approved = ["run", "run-toy", "--approved-plan", plan["token"].as_str().unwrap()];
    let marker = fx.root.join("implementation/called");
    assert!(!marker.exists());
    assert_eq!(fx.read(record), before);
    let input = fx.read("implementation/update.txt");
    fx.write("implementation/update.txt", "changed");
    assert_failure(fx.method(&approved), "changed after confirmation");
    fx.write("implementation/update.txt", &input);
    fx.write(record, r#"{"stdout":"other run"}"#);
    assert_failure(fx.method(&approved), "changed after confirmation");
    assert!(!marker.exists());
    fx.write(record, &before);
    assert_success(fx.method(&approved));
    let saved = fx.read(record);
    let new: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(new["stdout"], "result-42");
    assert_eq!(new["files"]["update.txt"], fingerprint(&input));
    assert_ne!(fx.method(&["fingerprints"]).stdout, fingerprints);
    assert_failure(fx.method(&approved), "changed after confirmation");
    assert_success(fx.reader());
    assert!(fx.page("code").contains("result-42"));
    assert_eq!(fx.read("implementation/called"), "selected");
    assert_eq!(fx.read(record), saved);
    assert_eq!(fx.read(name), original);
}

#[cfg(unix)]
#[test]
fn selected_run_preserves_records_replaced_while_it_executes() {
    let fx = Fixture::new();
    let name = "pool/toy/run-toy.md";
    fx.write(name, &fx.read(name).replace(
        r#"["fixture-command-must-never-run"]"#,
        r#"["/bin/sh", "-c", "printf other > ../runs/run-toy.json"]"#,
    ));
    let preview = fx.method(&["run", "run-toy", "--preview"]);
    let plan: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_failure(fx.method(&["run", "run-toy", "--approved-plan", plan["token"].as_str().unwrap()]),
                   "record changed during execution");
    assert_eq!(fx.read("runs/run-toy.json"), "other");
    let record = fx.root.join("runs/run-toy.json");
    fs::remove_file(&record).unwrap();
    std::os::unix::fs::symlink(fx.root.join("not-created"), &record).unwrap();
    assert_failure(fx.method(&["run", "run-toy", "--preview"]), "Unsafe Method record target");
    assert!(record.is_symlink());
}
