use fuzukue_reading::study::{render, render_print};
use serde_json::{json, Value};
use std::{fs, process::Command};

fn fixture() -> Value {
    json!({
        "version": 1,
        "id": "demo",
        "title": "講義 < 2 & \"資料\"",
        "sections": [{
            "id": "evidence-figure", "chapter": "根拠資料", "title": "図の読み方",
            "source": {
                "title": "Source A & B",
                "location": "Figure 2（パネル B）／参照箇所 Supplement S1",
                "url": "https://example.org/p?q=\"x\"&y=2",
                "page": 5, "pdf": "private-source.pdf",
                "rights": "原文・訳文の収録可（教材の著者による明示）",
                "original": "Original A.\n \nOriginal B.",
                "quote": "Quoted phrase"
            },
            "figure": "Table S2",
            "lecture": "目的：図を読む。\n\n［source-a／figure］ 補足 < 5 & > 2",
            "translation": "対訳 A。\n\n対訳 B。",
            "notes": "論証ブロック 1\n訳注の本文。"
        }],
        "terms": [{"term": "locator", "aliases": ["位置"], "definition": "参照箇所を示す語。"}]
    })
}

fn fenced(data: &Value) -> String {
    format!("```fuzukue-study\n{data}\n```\n")
}

#[test]
fn study_print_escapes_and_keeps_evidence_and_pairs() {
    let html = render_print(&fenced(&fixture())).unwrap();
    for text in [
        "講義 &lt; 2 &amp; &quot;資料&quot;",
        "Source A &amp; B",
        "https://example.org/p?q=&quot;x&quot;&amp;y=2",
        "Figure 2（パネル B）／参照箇所 Supplement S1",
        "<dt>ページ</dt><dd>5</dd>",
        "Table S2",
        "根拠資料 · evidence-figure",
        "<strong>目的：</strong>図を読む。",
        "［source-a／figure］ 補足 &lt; 5 &amp; &gt; 2",
        "Quoted phrase",
        "論証ブロック 1\n訳注の本文。",
        "locator <span>（位置）",
        "参照箇所を示す語。",
        "非公開・配布不可",
    ] {
        assert!(html.contains(text), "{text}");
    }
    let pairs: Vec<_> = html.split("<div class=\"pair\">").skip(1).collect();
    assert_eq!(pairs.len(), 2);
    assert!(pairs[0].contains("Original A.") && pairs[0].contains("対訳 A。"));
    assert!(pairs[1].contains("Original B.") && pairs[1].contains("対訳 B。"));
    for text in [
        "<script",
        "src=",
        "href=",
        "<iframe",
        "private-source.pdf",
        "localStorage",
    ] {
        assert!(!html.contains(text), "{text}");
    }
    let mut invalid = fixture();
    invalid["sections"][0]["source"]["title"] = json!("<img src=x>");
    assert!(render_print(&fenced(&invalid)).is_err());
}

#[test]
fn study_print_rights_are_independent_of_reader_and_url() {
    for rights in [
        "閲覧のみ。配布不可。",
        "原文・訳文の収録制限あり（原文・訳文の収録可とは記載されていない）",
        "原文・訳文の収録権限未確認",
        "原文・訳文の収録可（）",
        "講義・図版は自由に再利用可。",
        "原文・訳文の収録可（教材の著者による明示）。取消済み。",
    ] {
        let mut data = fixture();
        data["sections"][0]["source"]["rights"] = json!(rights);
        let input = fenced(&data);
        let html = render_print(&input).unwrap();
        let reader = render(&input).unwrap();
        assert!(html.contains(rights));
        assert!(html.contains("https://example.org/"));
        assert!(html.contains("図を読む。"));
        for excerpt in ["Original A.", "Quoted phrase", "対訳 A。", "訳注の本文。"] {
            assert!(!html.contains(excerpt), "{rights}: {excerpt}");
            assert!(reader.contains(excerpt));
        }
    }
    let mut data = fixture();
    data["sections"][0]["source"]["rights"] = json!("架空の教材。転載・改変可。");
    assert!(render_print(&fenced(&data))
        .unwrap()
        .contains("Original A."));
}

#[test]
fn study_print_wraps_long_content_and_formats_comparison_rows() {
    let mut data = fixture();
    let text = format!("{}末尾", "long-paragraph-".repeat(1000));
    data["sections"][0]["translation"] = json!("対訳が一段落だけある。");
    let lecture = format!(
        "{text}\n\n比較例 ［source-a／ex-1］\n適用評価：保留。\n濃度：今回 2 & 3 ／ 文献 1 ［差あり］\n刺激との前後関係：今回 先 ／ 文献 後\n\n独自行：今回 2 ／ 文献 1 ［自由文］"
    );
    data["sections"][0]["lecture"] = json!(lecture);
    data["sections"][0]["id"] = json!("stage-05");
    let html = render_print(&fenced(&data)).unwrap();
    assert!(html.contains(&text));
    assert!(html.contains("size: A4 portrait"));
    assert!(html.contains("overflow-wrap: anywhere"));
    assert!(!html.contains("break-before: page"));
    assert!(html.contains("比較例 ［source-a／ex-1］</h3>"));
    assert!(html.contains("<th scope=\"row\">濃度</th><td>2 &amp; 3</td><td>1</td><td>差あり</td>"));
    assert!(html.contains("独自行：今回 2 ／ 文献 1 ［自由文］"));
    assert!(!html.contains("<div class=\"pair\">"));
    for text in ["Original A.", "Original B.", "対訳が一段落だけある。"] {
        assert!(html.contains(text));
    }
}

#[test]
fn study_print_cli_preserves_existing_paths() {
    let dir = tempfile::tempdir().unwrap();
    let input = fenced(&fixture());
    fs::write(dir.path().join("lesson.study.md"), &input).unwrap();
    let run = |out: &str| {
        Command::new(env!("CARGO_BIN_EXE_reading-companion"))
            .current_dir(dir.path())
            .args(["study-print", "lesson.study.md", "--out", out])
            .output()
            .unwrap()
    };
    let created = run("print.html");
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("print.html")).unwrap(),
        render_print(&input).unwrap()
    );
    fs::write(dir.path().join("existing.html"), "keep me").unwrap();
    assert!(!run("existing.html").status.success());
    assert_eq!(
        fs::read_to_string(dir.path().join("existing.html")).unwrap(),
        "keep me"
    );
    assert!(!run("lesson.study.md").status.success());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("lesson.study.md", dir.path().join("alias.html")).unwrap();
        assert!(!run("alias.html").status.success());
        std::os::unix::fs::symlink("absent", dir.path().join("symlink.html")).unwrap();
        assert!(!run("symlink.html").status.success());
        assert!(!dir.path().join("absent").exists());
    }
    assert_eq!(
        fs::read_to_string(dir.path().join("lesson.study.md")).unwrap(),
        input
    );
}
