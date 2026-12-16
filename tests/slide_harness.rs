use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}
fn fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    write(
        tmp.path(),
        "slides/deck.toml",
        "kind = 'slides'\ntitle = 'Test'\n[slides]\ntheme = 'Madrid'\n",
    );
    write(tmp.path(), "slides/structure.yaml", "sections:\n- title: First\n  frames:\n  - b\n  - {frame: Mixed, cards: [a], tex: extra.tex}\n- title: Second\n  frames:\n  - c\n");
    write(tmp.path(), "slides/extra.tex", "Extra fragment.\n");
    for id in ["a", "b", "c"] {
        write(
            tmp.path(),
            &format!("slides/cards/def/{id}/card.md"),
            &format!("---\nid: {id}\nkind: definition\ntitle: {id}\n---\n"),
        );
        write(
            tmp.path(),
            &format!("slides/cards/def/{id}/statement.tex"),
            &format!("Content {id}.\n"),
        );
    }
    tmp
}
fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .env("PATH", "")
        .arg("--root")
        .arg(root)
        .arg("slide")
        .args(args)
        .output()
        .unwrap()
}
fn output(result: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    )
}
#[test]
fn anchors_order_and_overwrite() {
    let tmp = fixture();
    let root = tmp.path();
    assert!(!cli(root, &["check", "slides"]).status.success());
    assert!(cli(root, &["anchor", "slides", "--all"]).status.success());
    assert!(cli(root, &["check", "slides"]).status.success());
    let out = cli(root, &["export", "slides", "--out", "deck.tex"]);
    assert!(out.status.success(), "{}", output(&out));
    let tex = fs::read_to_string(root.join("deck.tex")).unwrap();
    let positions: Vec<_> = ["slide-id: b", "slide-id: a", "slide-id: c"]
        .iter()
        .map(|s| tex.find(s).unwrap())
        .collect();
    assert!(positions[0] < positions[1] && positions[1] < positions[2]);
    assert!(tex.contains("Extra fragment."));
    assert!(!cli(root, &["export", "slides", "--out", "deck.tex"])
        .status
        .success());
    assert_eq!(tex, fs::read_to_string(root.join("deck.tex")).unwrap());
}
#[test]
fn stale_and_invalid_paths() {
    let tmp = fixture();
    let root = tmp.path();
    assert!(!cli(root, &["anchor", "slides", "missing"]).status.success());
    assert!(cli(root, &["anchor", "slides", "--all"]).status.success());
    write(root, "slides/cards/def/a/statement.tex", "Changed.\n");
    let check = cli(root, &["check", "slides"]);
    assert!(!check.status.success());
    assert!(output(&check).contains("stale or unanchored a"));
    assert!(!cli(root, &["export", "slides", "--out", "stale.tex"])
        .status
        .success());
    assert!(cli(root, &["anchor", "slides", "a"]).status.success());
    assert!(!cli(root, &["export", "slides", "--out", "../escape.tex"])
        .status
        .success());
    write(
        root,
        "slides/structure.yaml",
        "sections:\n- title: Bad\n  frames:\n  - {frame: Bad, tex: ../../escape.tex}\n",
    );
    assert!(!cli(root, &["check", "slides"]).status.success());
}

#[test]
fn source_ranges_and_fragment_revisions() {
    let tmp = fixture();
    let root = tmp.path();
    write(root, "slides/source.txt", "Original source.\n");
    write(
        root,
        "slides/cards/def/b/card.md",
        "---\nid: b\nkind: definition\ntitle: b\nsource: source.txt:1-1\n---\n",
    );
    assert!(cli(root, &["anchor", "slides", "--all"]).status.success());
    write(root, "slides/source.txt", "Changed source.\n");
    let check = cli(root, &["check", "slides"]);
    assert!(!check.status.success());
    assert!(output(&check).contains("stale or unanchored b"));
    write(root, "slides/extra.tex", "Changed fragment.\n");
    let check = cli(root, &["check", "slides"]);
    assert!(output(&check).contains("stale or unanchored tex:extra.tex"));
    fs::remove_file(root.join("slides/source.txt")).unwrap();
    let check = cli(root, &["check", "slides"]);
    assert!(output(&check).contains("missing source"));
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let destination = to.join(entry.file_name());
        let source = entry.path();
        if source.is_dir() {
            copy_tree(&source, &destination);
        } else {
            fs::copy(&source, destination)
                .unwrap_or_else(|error| panic!("copy sample {}: {error}", source.display()));
        }
    }
}

#[test]
fn levy_sample_namespaced_cards() {
    let tmp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/lab");
    let root = tmp.path();
    for deck in ["slides/levy-talk", "papers/levy-families"] {
        copy_tree(&sample.join(deck), &root.join(deck));
    }
    let anchored = cli(root, &["anchor", "slides/levy-talk", "--all"]);
    assert!(anchored.status.success(), "{}", output(&anchored));
    let exported = cli(root, &["export", "slides/levy-talk", "--out", "slides.tex"]);
    assert!(exported.status.success(), "{}", output(&exported));
    let tex = fs::read_to_string(root.join("slides.tex")).unwrap();
    assert!(tex.contains("slide-id: lf:def-mm-space"));
    assert!(tex.contains("slide-id: tex:motivation.tex"));
    assert!(tex.contains("\\section{球面での例}"));
    assert!(tex.contains("\\end{document}"));
    let mapped = cli(root, &["map", "slides/levy-talk", "--tex", "slides.tex"]);
    assert!(mapped.status.success(), "{}", output(&mapped));
    let frames: Vec<serde_json::Value> = serde_json::from_slice(&mapped.stdout).unwrap();
    assert_eq!(frames.len(), 6);
    assert_eq!(frames[1]["ids"][0], "lf:def-mm-space");
    assert_eq!(frames[3]["ids"].as_array().unwrap().len(), 2);
}

#[test]
fn legacy_items_and_repeated_cards_map_by_occurrence_and_reject_stale_exports() {
    let tmp = fixture();
    let root = tmp.path();
    fs::rename(
        root.join("slides/deck.toml"),
        root.join("slides/harness.toml"),
    )
    .unwrap();
    let outline = "title: Legacy\nsections:\n- title: Start\n  items: [a, {frame: Together, cards: [a, b], tex: extra.tex}]\n- title: Next\n  items: [c]\n";
    write(root, "slides/structure.yaml", outline);
    let fragment = "More.\r\n% \\end{frame} in a comment\r\nLast.";
    write(root, "slides/extra.tex", fragment);
    write(
        root,
        "slides/slide-anchors.json",
        r#"{"revisions":{},"comments":[{"id":"a","note":"Keep"}]}"#,
    );
    assert!(cli(root, &["--help"]).status.success());
    let anchor = cli(root, &["anchor", "slides", "--all"]);
    assert!(anchor.status.success(), "{}", output(&anchor));
    let stored: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("slides/slide-anchors.json")).unwrap()).unwrap();
    assert_eq!(stored["comments"][0]["note"], "Keep");
    assert!(cli(root, &["export", "slides", "--out", "talk.tex"])
        .status
        .success());
    let tex = fs::read_to_string(root.join("talk.tex")).unwrap();
    assert!(tex.contains("\\title{Legacy}"));
    let args = ["map", "slides", "--tex", "talk.tex"];
    let result = cli(root, &args);
    assert!(result.status.success(), "{}", output(&result));
    let frames: Vec<serde_json::Value> = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0]["ids"], serde_json::json!(["a"]));
    assert_eq!(
        frames[1]["ids"],
        serde_json::json!(["a", "b", "tex:extra.tex"])
    );
    let lines: Vec<_> = tex.lines().collect();
    for frame in frames {
        let line = |key: &str| lines[frame[key].as_u64().unwrap() as usize - 1];
        assert!(line("first_line").starts_with("\\begin{frame}[fragile]"));
        assert_eq!(line("synctex_line"), "\\end{frame}");
        assert!(frame.get("pages").is_none());
    }
    assert_eq!(
        fs::read_to_string(root.join("slides/extra.tex")).unwrap(),
        fragment
    );
    assert_eq!(
        fs::read_to_string(root.join("slides/structure.yaml")).unwrap(),
        outline
    );
    write(root, "slides/extra.tex", "An edit.\n");
    assert!(output(&cli(root, &args)).contains("stale or unanchored"));
    assert!(cli(root, &["anchor", "slides", "tex:extra.tex"])
        .status
        .success());
    assert!(output(&cli(root, &args)).contains("outdated slide export"));
    assert_eq!(fs::read_to_string(root.join("talk.tex")).unwrap(), tex);
}

#[cfg(unix)]
#[test]
fn fragile_forward_search_uses_closing_hit_instead_of_previous_page() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = fixture();
    let root = tmp.path();
    assert!(cli(root, &["anchor", "slides", "--all"]).status.success());
    assert!(cli(root, &["export", "slides", "--out", "deck.tex"])
        .status
        .success());
    let tex = fs::read_to_string(root.join("deck.tex")).unwrap();
    let mut script = String::from("#!/bin/sh\ncase \"$3\" in\n");
    let mut page = 1;
    for (i, line) in tex.lines().enumerate() {
        if line == "\\end{frame}" {
            page += 1;
        } else if !line.starts_with("\\begin{frame}[fragile]") {
            continue;
        }
        script.push_str(&format!("{}:1:*) echo Page:{page} ;;\n", i + 1));
    }
    script.push_str("*) exit 1 ;;\nesac\n");
    write(root, "bin/synctex", &script);
    fs::set_permissions(root.join("bin/synctex"), fs::Permissions::from_mode(0o755)).unwrap();
    write(root, "deck.pdf", "synthetic");
    let lookup = || {
        Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
            .env("PATH", root.join("bin"))
            .arg("--root")
            .arg(root)
            .args([
                "slide", "map", "slides", "--tex", "deck.tex", "--pdf", "deck.pdf",
            ])
            .output()
            .unwrap()
    };
    let result = lookup();
    assert!(result.status.success(), "{}", output(&result));
    let frames: Vec<serde_json::Value> = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        frames
            .iter()
            .map(|frame| frame["pages"][0].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [2, 3, 4]
    );
    write(root, "bin/synctex", "#!/bin/sh\necho Page:0\n");
    assert!(!lookup().status.success());
    write(root, "bin/synctex", "#!/bin/sh\nexit 0\n");
    assert!(!lookup().status.success());
}

#[test]
fn preview_is_an_offline_snapshot_of_reviewed_frames_only() {
    let tmp = fixture();
    let root = tmp.path();
    let config = "talk/slide-harness.toml";
    write(root,config,"plan='PLAN.md'\n[sources.figure]\nkind='file'\npath='graph.svg'\n[html]\nslides='html'\nassets=['figure']\n");
    write(root,"talk/PLAN.md","- **1. Start**\n  - **Slide ID**: `z`\n  - **Structural**: Opening\n  - **Spoken**: private notes\n- **2. Result**\n  - **Slide ID**: `a`\n  - **Evidence**: `figure:a<b`\n");
    write(root, "talk/reviews/html-comments/a.json", "private comment");
    write(root, "talk/graph.svg", "<svg/>");
    write(
        root,
        "talk/html/z.html",
        r#"<h2 data-target="start" onclick="alert(1)">Opening</h2><a href="https://example.com">Label</a><!-- confidential -->"#,
    );
    write(
        root,
        "talk/html/a.html",
        r#"<p data-from="z#start">Second</p><img src="/html/asset/figure" alt='Graph "1"' onload="alert(2)">"#,
    );
    let preview = |out: &str| cli(root, &["preview", config, "--out", out]);
    assert!(!preview("bad.html").status.success());
    assert!(!root.join("bad.html").exists());
    let anchor = cli(root, &["anchor", config, "--all", "--html"]);
    assert!(anchor.status.success(), "{}", output(&anchor));
    let anchors = fs::read(root.join("talk/slide-anchors.json")).unwrap();
    let result = preview("review.html");
    assert!(result.status.success(), "{}", output(&result));
    let page = fs::read_to_string(root.join("review.html")).unwrap();
    assert!(page.find("Opening").unwrap() < page.find("Second").unwrap());
    assert!(page.contains("default-src 'none'"));
    assert!(page.contains("data:image/svg+xml,%3C%73%76%67%2F%3E"));
    assert!(page.contains("figure:a&lt;b"));
    assert!(page.contains("Graph &quot;1&quot;"));
    for forbidden in [
        "onload",
        "onclick",
        "https:",
        "private",
        "confidential",
        "<script",
    ] {
        assert!(!page.contains(forbidden), "{forbidden}");
    }
    assert!(!preview("review.html").status.success());
    assert!(!preview("../escape.html").status.success());
    write(root, "talk/graph.svg", "<svg id='edited'/>");
    assert!(!preview("stale.html").status.success());
    assert!(!root.join("stale.html").exists());
    assert_eq!(
        fs::read(root.join("talk/slide-anchors.json")).unwrap(),
        anchors
    );
    assert_eq!(
        fs::read_to_string(root.join("talk/reviews/html-comments/a.json")).unwrap(),
        "private comment"
    );
    write(
        root,
        "talk/html/a.html",
        r#"<img src="https://example.com/file">"#,
    );
    assert!(cli(root, &["anchor", config, "--all", "--html"])
        .status
        .success());
    assert!(!preview("network.html").status.success());
    assert!(!root.join("network.html").exists());
}

#[test]
fn book_and_method_share_proof_sensitive_pins() {
    let tmp = fixture();
    let root = tmp.path();
    let config = "talk/slide-harness.toml";
    write(root,config,"plan='PLAN.md'\n[sources.math]\nkind='book'\npath='../local/Book'\nroute='course'\n[sources.alg]\nkind='method'\npath='../Method'\n");
    write(
        root,
        "talk/PLAN.md",
        "- **1. Claim**\n  - **Slide ID**: `a`\n  - **Evidence**: `math:claim`, `alg:theorem`\n",
    );
    let base = "sha256:1a6eab17c2cbc35af69760543f81aa99f18479fb30104bbdeeaedb6b9ab4b7ac";
    let version = "sha256:85f643482d1a3e3953cb94d9c439350740cfcfac7ffd8ea5a91a3b329d6bf5d5";
    let put = |name: &str, text: &str| write(root, &format!("local/Book/{name}"), text);
    put("route/base/route.yaml", "sections: [{items: [datum]}]\n");
    put(
        "route/course/route.yaml",
        "includes: [opening]\nsections: [{items: [{card: claim, proof: demo}]}]\n",
    );
    put("route/opening/route.yaml", "sections: [{items: [intro]}]\n");
    put("route/opening/card/intro.md",&format!("---\nid: intro\nkind: B5\nborrows: [{{card: datum, owner: base, version: '{base}'}}]\n---\n"));
    put(
        "pool/x/datum.md",
        "---\nid: datum\nkind: A1\n---\n## 定義\na number\n",
    );
    put(
        "pool/x/claim.md",
        "---\nid: claim\nkind: A2\nrequires: [datum]\n---\n## Conclusion\nCorrect.\n",
    );
    let proof = "---\nid: demo\nkind: A3\nproves: claim\n---\n## 段階\nBy inspection.\n";
    put("pool/x/demo.md", proof);
    put(
        "pool/x/other.md",
        "---\nid: other\nkind: A3\nproves: claim\nowner: true\n---\n## Steps\nOther proof.\n",
    );
    write(
        root,
        "Method/harness.toml",
        "[book_harnesses.math]\nroot='local/Book'\nroute='course'\n",
    );
    write(root,"Method/pool/theorem.md",&format!("---\nid: theorem\nkind: claim\nbook_basis: {{ref: 'math:claim', mode: inline, reason: 確認, version: '{version}'}}\n---\n## 内容\nStatement.\n"));
    let anchor = || cli(root, &["anchor", config, "--all"]);
    let result = anchor();
    assert!(result.status.success(), "{}", output(&result));
    let path = root.join("talk/slide-anchors.json");
    let original = fs::read(&path).unwrap();
    let data: serde_json::Value = serde_json::from_slice(&original).unwrap();
    assert_eq!(data["a"]["sources"]["math:claim"][3], version);
    assert_eq!(data["a"]["sources"]["alg:theorem"][3], "997442b8");
    put(
        "pool/x/demo.md",
        &format!("{proof}## 証明の概略\nOnly notes.\n"),
    );
    assert!(cli(root, &["check", config]).status.success());
    put("pool/x/demo.md", &proof.replace("inspection", "induction"));
    assert!(output(&anchor()).contains("stale Method book_basis"));
    put("pool/x/demo.md", proof);
    put(
        "pool/x/datum.md",
        "---\nid: datum\nkind: A1\n---\n## 定義\nchanged premise\n",
    );
    assert!(output(&anchor()).contains("stale Book borrow"));
    put(
        "pool/x/datum.md",
        "---\nid: datum\nkind: A1\nwell_defined: [datum]\n---\n## 定義\na number\n",
    );
    assert!(output(&anchor()).contains("Book dependency cycle"));
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn method_run_requires_a_successful_current_record_without_executing_it() {
    let tmp = fixture();
    let root = tmp.path();
    let config = "talk/slide-harness.toml";
    write(
        root,
        config,
        "plan='PLAN.md'\n[sources.alg]\nkind='method'\npath='../Method'\n",
    );
    write(
        root,
        "talk/PLAN.md",
        "- **1. Test**\n  - **Slide ID**: `a`\n  - **Evidence**: `alg:verify`\n",
    );
    write(root, "Method/harness.toml", "[project]\nname='Synthetic'\n");
    write(
        root,
        "Method/src/impl.md",
        "---\nid: impl\nkind: source\ncode_root: impl\n---\n",
    );
    write(root, "Method/impl/input.txt", "abc");
    write(root,"Method/pool/verify.md","---\nid: verify\nkind: run\nsrc: impl\ncommand: 'echo unexpected > executed'\nfiles: [input.txt]\n---\n## 内容\nCheck.\n");
    let anchor = || cli(root, &["anchor", config, "--all"]);
    assert!(!anchor().status.success());
    let record = r#"{"id":"verify","command":"echo unexpected > executed","cwd":".","exit":0,"stdout_fp":"12345678","files":{"input.txt":"ba7816bf"}}"#;
    write(root, "Method/runs/verify.json", record);
    let result = anchor();
    assert!(result.status.success(), "{}", output(&result));
    let path = root.join("talk/slide-anchors.json");
    let original = fs::read(&path).unwrap();
    let data: serde_json::Value = serde_json::from_slice(&original).unwrap();
    assert_eq!(data["a"]["sources"]["alg:verify"][3], "2b7355be");
    write(
        root,
        "Method/runs/verify.json",
        &record.replace("12345678", "12345679"),
    );
    assert!(!cli(root, &["check", config]).status.success());
    write(
        root,
        "Method/runs/verify.json",
        &record.replace("\"exit\":0", "\"exit\":1"),
    );
    assert!(!anchor().status.success());
    write(root, "Method/runs/verify.json", record);
    write(root, "Method/impl/input.txt", "changed");
    assert!(!anchor().status.success());
    assert!(!root.join("Method/impl/executed").exists());
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn method_run_accepts_exact_argument_arrays_and_rejects_stale_or_invalid_records() {
    let tmp = fixture();
    let root = tmp.path();
    let config = "talk/slide-harness.toml";
    write(
        root,
        config,
        "plan='PLAN.md'\n[sources.alg]\nkind='method'\npath='../Method'\n",
    );
    write(
        root,
        "talk/PLAN.md",
        "- **1. Test**\n  - **Slide ID**: `a`\n  - **Evidence**: `alg:verify`\n",
    );
    write(root, "Method/harness.toml", "[project]\nname='Synthetic'\n");
    let card = |command: &str| {
        write(
            root,
            "Method/pool/verify.md",
            &format!("---\nid: verify\nkind: run\ncommand: {command}\n---\n## 内容\nCheck.\n"),
        )
    };
    let record = |command: &str| {
        write(
            root,
            "Method/runs/verify.json",
            &format!(
                r#"{{"id":"verify","command":{command},"cwd":".","exit":0,"stdout_fp":"12345678","files":{{}}}}"#
            ),
        )
    };
    let anchor = || cli(root, &["anchor", config, "--all"]);
    let command = r#"["never-run-this","two words",""]"#;
    card(command);
    record(command);
    let result = anchor();
    assert!(result.status.success(), "{}", output(&result));
    let path = root.join("talk/slide-anchors.json");
    let original = fs::read(&path).unwrap();
    record(r#"["never-run-this","two","words",""]"#);
    assert!(!anchor().status.success());
    for invalid in ["[]", r#"[""]"#, r#"["never-run-this", 42]"#] {
        card(invalid);
        record(invalid);
        assert!(!anchor().status.success());
    }
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn literature_uses_explicit_local_decks_for_external_references() {
    let tmp = fixture();
    let root = tmp.path();
    let config = "talk/slide-harness.toml";
    let sources="plan='PLAN.md'\n[sources.paper]\nkind='writing'\npath='../Writing'\n[sources.alg]\nkind='method'\npath='../Method'\n[sources.lit]\nkind='literature'\npath='../Corpus'\n";
    write(root, config, sources);
    write(
        root,
        "talk/PLAN.md",
        "- **1. Test**\n  - **Slide ID**: `a`\n  - **Evidence**: `lit:result`\n",
    );
    write(
        root,
        "Corpus/harness.toml",
        "[evidence.article]\ncommand=['never-run-this']\n",
    );
    write(root,"Corpus/pool/claims/result.md","---\nid: result\nkind: claim\next: ['article:lemma', 'code:step']\n---\n## Finding\nTest.\n");
    write(
        root,
        "Corpus/pool/anchors.yaml",
        "result: {'article:lemma': 'e206c3d0', 'code:step': '7d386101'}\n",
    );
    write(root, "Writing/harness.toml", "[project]\nname='Writing'\n");
    write(root,"Writing/cards/facts/lemma.md","---\nid: lemma\nkind: lemma\n---\n## Statement\nThe statement.\n## Proof\nBy inspection.\n");
    write(root, "Method/harness.toml", "[project]\nname='Method'\n");
    write(
        root,
        "Method/pool/step.md",
        "---\nid: step\nkind: claim\n---\n## 内容\nCurrent.\n",
    );
    let anchor = || cli(root, &["anchor", config, "--all"]);
    let missing = anchor();
    assert!(
        output(&missing).contains("bind Literature namespace"),
        "{}",
        output(&missing)
    );
    write(
        root,
        config,
        &format!("{sources}[sources.lit.evidence]\narticle='paper'\ncode='alg'\n"),
    );
    let result = anchor();
    assert!(result.status.success(), "{}", output(&result));
    let path = root.join("talk/slide-anchors.json");
    let original = fs::read(&path).unwrap();
    let data: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let hashes = &data["a"]["sources"]["lit:result"][2];
    assert_eq!(hashes["article:lemma"], "e206c3d0");
    assert_eq!(hashes["code:step"], "7d386101");
    for name in ["Method/pool/step.md", "Writing/cards/facts/lemma.md"] {
        let before = fs::read_to_string(root.join(name)).unwrap();
        write(root, name, &format!("{before}Change.\n"));
        let result = anchor();
        assert!(
            output(&result).contains("stale literature source"),
            "{}",
            output(&result)
        );
        write(root, name, &before);
    }
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn method_reading_versions_cover_the_selected_prerequisites_and_their_locators() {
    let tmp = fixture();
    let root = tmp.path();
    let config = "talk/slide-harness.toml";
    write(
        root,
        config,
        "plan='PLAN.md'\n[sources.alg]\nkind='method'\npath='../Method'\n",
    );
    write(
        root,
        "talk/PLAN.md",
        "- **1. Test**\n  - **Slide ID**: `a`\n  - **Evidence**: `alg:intro--claim--cost`\n",
    );
    write(
        root,
        "Method/harness.toml",
        "[reader]\nclaim_readings='claims.yaml'\n",
    );
    let map="---\nid: map\nkind: map\npassages:\n- id: intro\n  at: {section: '1.2', paragraph: 2}\n  reading: Example.\n  links: [{key: fig, role: figure, card: demo}, {key: other, role: figure, card: ignored}]\n---\n";
    write(root, "Method/route/one/map/map.md", map);
    let claims="intro:\n- {id: step, kind: observation, title: Choice, statement: Fact., reason: Figure., basis: [fig]}\n- {id: cost, kind: cost, title: Cost, statement: Small., reason: Single pass., model: RAM, requires: [step]}\n";
    write(root, "Method/claims.yaml", claims);
    let anchor = || cli(root, &["anchor", config, "--all"]);
    let result = anchor();
    assert!(result.status.success(), "{}", output(&result));
    let path = root.join("talk/slide-anchors.json");
    let original = fs::read(&path).unwrap();
    let data: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let record = &data["a"]["sources"]["alg:intro--claim--cost"];
    assert_eq!(record[2], "reading-claim");
    assert_eq!(
        record[3],
        "f702d37854b639d2dc308ffdfc8b151a60b3bdf5a4a606a1fd6ed3c191c96f0c"
    );
    let check = || cli(root, &["check", config]).status.success();
    write(
        root,
        "Method/route/one/map/map.md",
        &map.replace("ignored", "unused"),
    );
    assert!(check());
    write(
        root,
        "Method/route/one/map/map.md",
        &map.replace("demo", "replaced"),
    );
    assert!(!check());
    write(root, "Method/route/one/map/map.md", map);
    write(
        root,
        "Method/claims.yaml",
        &claims.replace("Fact.", "Changed."),
    );
    assert!(!check());
    write(
        root,
        "Method/claims.yaml",
        &claims.replace("[step]", "[missing]"),
    );
    assert!(!anchor().status.success());
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn reviewed_math_is_static_and_invalid_equations_preserve_escaped_source() {
    let tmp = fixture();
    let root = tmp.path();
    let config = "talk/slide-harness.toml";
    write(root, config, "plan='PLAN.md'\n[html]\nslides='html'\n");
    write(root,"talk/PLAN.md","- **1. Start**\n  - **Slide ID**: `z`\n  - **Structural**: Opening\n- **2. Result**\n  - **Slide ID**: `a`\n  - **Structural**: Discussion\n");
    let source = r#"<div data-target="eq" data-math>\begin{aligned} f_i^2&amp;=\frac{1}{\sqrt{x_i}}\\g&amp;=\sum_j\lambda_j<0\end{aligned}</div>"#;
    write(root, "talk/html/z.html", source);
    write(
        root,
        "talk/html/a.html",
        &format!(
            r#"<span data-from="z#eq" data-math>x\in\mathbb R</span>
        <span data-math>\unsupported{{&lt;script&gt;}}</span><span data-math>x^2^3</span>
        <span data-math>{}x{}</span><code>\frac12</code>"#,
            "{".repeat(200),
            "}".repeat(200)
        ),
    );
    let anchor = cli(root, &["anchor", config, "--all", "--html"]);
    assert!(anchor.status.success(), "{}", output(&anchor));
    let result = cli(root, &["preview", config, "--out", "review.html"]);
    assert!(result.status.success(), "{}", output(&result));
    let page = fs::read_to_string(root.join("review.html")).unwrap();
    for token in [
        "<mtable>",
        "<mfrac>",
        "<msqrt>",
        "<msubsup>",
        "<mi>λ</mi>",
        "<mo>&lt;</mo>",
        "<mi>ℝ</mi>",
        "id=\"z.eq\"",
        "href=\"#z.eq\"",
        r"\unsupported{&lt;script&gt;}",
        r"<code>\frac12</code>",
    ] {
        assert!(page.contains(token), "missing {token}");
    }
    assert_eq!(page.matches("<math ").count(), 2);
    assert_eq!(page.matches("class=\"tex-source\"").count(), 3);
    assert!(!page.contains("<script"));
    assert_eq!(
        fs::read_to_string(root.join("talk/html/z.html")).unwrap(),
        source
    );
    write(root, "talk/html/z.html", &source.replace("x_i", "x_k"));
    assert!(!cli(root, &["preview", config, "--out", "stale.html"])
        .status
        .success());
    assert!(!root.join("stale.html").exists());
}

#[test]
fn review_notes_are_explicit_local_and_mark_source_versions() {
    let tmp = fixture();
    let root = tmp.path();
    let config = "talk/slide-harness.toml";
    write(root, config, "plan='PLAN.md'\n[html]\nslides='html'\n");
    write(
        root,
        "talk/PLAN.md",
        "- **1. Start**\n  - **Slide ID**: `z`\n  - **Structural**: Opening\n",
    );
    write(root, "talk/html/z.html", r#"<p data-target="eq">Text</p>"#);
    assert!(cli(root, &["anchor", config, "--all", "--html"])
        .status
        .success());
    let saved: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("talk/slide-anchors.json")).unwrap()).unwrap();
    let note = serde_json::json!({"slide":"z","target":"eq","version":saved["z"]["html"]["frame"],"state":"open","created":"now","text":"<script>private</script>","quote":"quote","point":[0.1,0.25]});
    let record = "talk/reviews/html-comments/a.json";
    write(root, record, &note.to_string());
    let mut stale = note.clone();
    stale["version"] = "0000000000000000".into();
    stale["state"] = "resolved".into();
    stale.as_object_mut().unwrap().remove("created");
    stale["text"] = "undated review".into();
    write(
        root,
        "talk/reviews/html-comments/b.json",
        &stale.to_string(),
    );
    stale["state"] = "deleted".into();
    stale["text"] = "discarded".into();
    write(
        root,
        "talk/reviews/html-comments/c.json",
        &stale.to_string(),
    );
    assert!(cli(root, &["preview", config, "--out", "clean.html"])
        .status
        .success());
    assert!(!fs::read_to_string(root.join("clean.html"))
        .unwrap()
        .contains("private"));
    let result = cli(
        root,
        &[
            "preview",
            config,
            "--out",
            "private.html",
            "--with-comments",
        ],
    );
    assert!(result.status.success(), "{}", output(&result));
    let html = fs::read_to_string(root.join("private.html")).unwrap();
    for token in [
        "スライド同版",
        "別版のコメント",
        "undated review",
        "&lt;script&gt;private",
        "10.0%",
        "25.0%",
        "href=\"#z.eq\"",
    ] {
        assert!(html.contains(token), "{token}");
    }
    assert!(!html.contains("discarded") && !html.contains("<script"));
    assert_eq!(
        fs::read_to_string(root.join(record)).unwrap(),
        note.to_string()
    );
}
