use fuzukue_cards::literature::Harness;
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

fn put(root: &Path, path: &str, text: &str) {
    let dest = root.join(path);
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(dest, text).unwrap();
}

fn corpus() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    put(
        base,
        "Library/harness.toml",
        "[project]\ntitle = 'Library'\n",
    );
    put(base, "Library/src/db.md", "---\nid: db\ntitle: 月の目録\nlicense: Research only\nterms_url: https://example.invalid/db\n---\n");
    put(
        base,
        "Library/src/paper.md",
        "---\nid: paper\nlicense: CC-BY-4.0\nterms_url: https://example.invalid/paper\n---\n",
    );
    put(
        base,
        "Library/inbox/query.yaml",
        "date: '2026-01-01'\nquery: private search terms\nsrc: db\nids_file: inbox/hits.txt\n",
    );
    put(
        base,
        "Library/inbox/hits.txt",
        "doi:one\r\n\n{\"id\":\"doi:two\",\"title\":\"Local only\"}\n{\"id\":3}\n",
    );
    put(
        base,
        "Library/inbox/record.yaml",
        "id: moon-1\nsrc: paper\nloc: p. 12\nabout: 月\nconditions: clear skies\n",
    );
    temp
}

fn cli(base: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"));
    cmd.current_dir(base)
        .env("PATH", "")
        .args(["--root", "Library", "literature"]);
    cmd
}

fn run(base: &Path, args: &[&str]) -> Value {
    let output = cli(base).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn reject(base: &Path, args: &[&str]) {
    let output = cli(base).args(args).output().unwrap();
    assert!(!output.status.success(), "{args:?} should be rejected");
}

#[test]
fn local_import_screen_record_review_and_refresh() {
    let temp = corpus();
    let base = temp.path();
    let root = base.join("Library");
    let hits = fs::read(root.join("inbox/hits.txt")).unwrap();
    let import = ["import", "moon", "inbox/query.yaml"];
    run(base, &import);
    reject(base, &import);
    let ledger = run(base, &["ledger", "--json"]);
    assert_eq!(ledger["searches"][0]["remaining"], 3);
    assert!(!ledger.to_string().contains("private search terms"));

    let record = ["record", "moon", "doi:two", "inbox/record.yaml"];
    reject(base, &record);
    run(base, &["screen", "moon", "doi:one", "exclude", "対象外"]);
    reject(base, &["record", "moon", "doi:one", "inbox/record.yaml"]);
    run(base, &["screen", "moon", "doi:two", "include"]);
    run(base, &record);
    reject(base, &record);
    let ledger = run(base, &["ledger", "moon", "--json"]);
    let row = &ledger["searches"][0];
    assert_eq!(row["screened"], 2);
    assert_eq!(row["remaining"], 1);
    assert_eq!(row["results"][2]["id"], "3");
    assert!(row["results"][1].get("title").is_none());
    assert_eq!(row["decisions"]["doi:one"]["reason"], "対象外");
    assert_eq!(row["source_snapshot"]["license"], "Research only");
    assert_eq!(
        row["records"][0]["source_snapshot"]["terms_url"],
        "https://example.invalid/paper"
    );
    assert_eq!(row["records"][0]["loc"], "p. 12");
    assert_eq!(row["records"][0]["hit"], "doi:two");
    assert_eq!(fs::read(root.join("inbox/hits.txt")).unwrap(), hits);

    put(
        &root,
        "pool/claims/first.md",
        "---\nid: first\nsearches: [moon]\nsupports: [moon-1]\n---\n# Findings\n",
    );
    let before = run(base, &["compare", "--json"]);
    assert_eq!(before["claims"]["first"]["review"], "unread");
    put(
        &root,
        "pool/reviews.yaml",
        &json!({
            "first":{"result":"findings", "basis":before["claims"]["first"]["basis"]}
        })
        .to_string(),
    );
    let reviewed = run(base, &["ledger", "--json"]);
    assert_eq!(reviewed["reviews"]["findings"], 1);
    let original = run(base, &["export"]);
    run(base, &["screen", "moon", "3", "exclude"]);
    let updated = run(base, &["export"]);
    assert_ne!(updated["generation"], original["generation"]);
    let file = base.join("Library.fuzukue-literature.json");
    let manifest: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(manifest["entries"][0]["review"], "stale");
    let folder = base.join(format!(
        "Library.literature-{}",
        updated["generation"].as_str().unwrap()
    ));
    let detail: Value =
        serde_json::from_slice(&fs::read(folder.join("0/0.json")).unwrap()).unwrap();
    assert_eq!(detail["searches"][0]["screened"], "3");
    assert_eq!(
        detail["groups"]["supports"][0]["source_info"]["license"],
        "CC-BY-4.0"
    );
    assert!(!detail.to_string().contains("private search terms"));
    assert_eq!(
        Harness::load(&root.canonicalize().unwrap())
            .unwrap()
            .records
            .len(),
        1
    );
}

#[test]
fn screen_preserves_existing_yaml_and_rejects_ambiguous_input() {
    let temp = corpus();
    let base = temp.path();
    let root = base.join("Library");
    let path = "search/old.yml";
    let prior = "# authored locally\r\nquery: 月\r\nids_file: inbox/hits.txt\r\ndecisions:\r\n  'doi:one': exclude # keep this\r\n";
    put(&root, path, prior);
    run(base, &["screen", "old", "doi:two", "include", "先行研究"]);
    let saved = fs::read_to_string(root.join(path)).unwrap();
    assert!(saved.starts_with("# authored locally\r\nquery: 月\r\n"));
    assert!(saved.ends_with("  'doi:one': exclude # keep this\r\n"));
    reject(base, &["screen", "old", "doi:two", "exclude"]);
    reject(base, &["screen", "old", "unlisted", "include"]);
    reject(base, &["screen", "old", "3", "invalid"]);
    reject(base, &["import", "../oops", "inbox/query.yaml"]);
    reject(base, &["import", "other", "../secret.yaml"]);
    put(&root, "inbox/hits.txt", "doi:two\ndoi:two\n");
    reject(base, &["import", "other", "inbox/query.yaml"]);
    reject(base, &["record", "old", "doi:two", "inbox/record.yaml"]);
    assert_eq!(fs::read_to_string(root.join(path)).unwrap(), saved);
    assert!(!root.join("search/other.yaml").exists());
    assert!(!root.join("pool/records/moon-1.yaml").exists());
}

#[test]
fn explicit_local_import_preserves_inline_decisions_and_structured_links() {
    let temp = corpus();
    let base = temp.path();
    let root = base.join("Library");
    let import = ["import", "moon", "inbox/query.yaml"];
    let implicit = Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .current_dir(&root)
        .arg("literature")
        .args(import)
        .output()
        .unwrap();
    assert!(!implicit.status.success());
    assert!(!root.join("search/moon.yaml").exists());
    let query = fs::read_to_string(root.join("inbox/query.yaml")).unwrap();
    put(
        &root,
        "inbox/hits.txt",
        r#"{"id":"doi:two","decisions":"include"}"#,
    );
    put(&root, "inbox/query.yaml", &format!("{query}id: other\n"));
    reject(base, &import);
    put(
        &root,
        "inbox/query.yaml",
        &format!("{query}decisions: {{'doi:two': exclude}}\n"),
    );
    reject(base, &import);
    put(&root, "inbox/query.yaml", &query);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("query.yaml", root.join("inbox/link.yaml")).unwrap();
        reject(base, &["import", "moon", "inbox/link.yaml"]);
    }
    run(base, &import);
    reject(base, &["screen", "moon", "doi:two", "exclude"]);
    let ledger = run(base, &["ledger", "moon", "--json"]);
    assert_eq!(ledger["searches"][0]["results"][0]["decisions"], "include");
    let file = "inbox/record.yaml";
    let input = fs::read_to_string(root.join(file)).unwrap();
    put(
        &root,
        file,
        &format!("{input}ext: {{card: paper, note: preserve}}\n"),
    );
    run(base, &["record", "moon", "doi:two", file]);
    let harness = Harness::load(&root.canonicalize().unwrap()).unwrap();
    let ext = &harness.records["moon-1"].fields["ext"];
    assert_eq!(ext[0]["note"], "preserve");
    assert_eq!(ext[1], "moon");
}

#[test]
fn watcher_keeps_the_last_readable_edition_and_recovers() {
    use std::{
        io::{BufRead, BufReader},
        sync::mpsc,
        thread,
        time::Duration,
    };
    struct Watch(std::process::Child);
    impl Drop for Watch {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let temp = corpus();
    let base = temp.path();
    let source = base.join("Library/src/db.md");
    let original = fs::read_to_string(&source).unwrap();
    let mut watch = Watch(
        cli(base)
            .args(["export", "--watch"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let out = watch.0.stdout.take().unwrap();
    let err = watch.0.stderr.take().unwrap();
    let (notices, rx) = mpsc::channel();
    let errors = notices.clone();
    thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if notices.send(line).is_err() {
                break;
            }
        }
    });
    thread::spawn(move || {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            if errors.send(line).is_err() {
                break;
            }
        }
    });
    let next = || rx.recv_timeout(Duration::from_secs(15)).unwrap();
    let before: Value = serde_json::from_str(&next()).unwrap();
    let manifest = base.join("Library.fuzukue-literature.json");
    let previous = fs::read(&manifest).unwrap();
    fs::write(&source, "incomplete").unwrap();
    assert!(next().contains("Literature refresh failed"));
    assert_eq!(fs::read(&manifest).unwrap(), previous);
    fs::write(source, original.replace("月の目録", "New title")).unwrap();
    let refreshed: Value = serde_json::from_str(&next()).unwrap();
    assert_ne!(before["generation"], refreshed["generation"]);
    let current: Value = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
    assert_eq!(current["generation"], refreshed["generation"]);
    assert_eq!(current["entries"][0]["title"], "New title");
    let old = base.join(format!(
        "Library.literature-{}/0/0.json",
        before["generation"].as_str().unwrap()
    ));
    let prior: Value = serde_json::from_slice(&fs::read(old).unwrap()).unwrap();
    assert_eq!(prior["source_info"]["title"], "月の目録");
}

#[test]
fn freeze_check_and_apply_selected_reviews() {
    let tmp = corpus();
    let base = tmp.path();
    let root = base.join("Library");
    run(base, &["import", "moon", "inbox/query.yaml"]);
    run(base, &["screen", "moon", "doi:two", "include"]);
    assert_eq!(run(base, &["queue"])[0]["state"], "unread");
    run(base, &["record", "moon", "doi:two", "inbox/record.yaml"]);
    assert_eq!(run(base, &["queue"])[0]["state"], "recorded");
    put(&root, "inbox/latest.txt", "doi:two\nnew\n");
    assert_eq!(
        run(base, &["search-diff", "moon", "inbox/latest.txt"]),
        json!({"kept":1,"added":["new"],"removed":["3","doi:one"]})
    );
    for id in ["first", "second"] {
        put(
            &root,
            &format!("pool/claims/{id}.md"),
            &format!("---\nid: {id}\nsupports: [moon-1]\n---\n# Findings\n"),
        );
    }
    assert_eq!(run(base, &["check"])["summary"]["claims"], 2);
    assert_eq!(run(base, &["closure", "first"]), json!(["first", "moon-1"]));
    assert_eq!(
        run(base, &["impact", "moon-1"]),
        json!(["first", "moon-1", "second"])
    );
    assert_eq!(
        run(base, &["fingerprints"])["first"],
        run(base, &["show", "first"])["status"]["basis"]["first"]
    );
    let freeze = ["review-input", "--out", "inbox/frozen"];
    reject(base, &["review-input", "--out", "../escape"]);
    assert_eq!(run(base, &freeze)["frozen"], 2);
    reject(base, &freeze);
    let packet = fs::read_to_string(root.join("inbox/frozen/cards.md")).unwrap();
    assert!(packet.contains("<!-- CONTEXT moon-1 -->") && !packet.contains("private search terms"));
    let apply = [
        "record-review",
        "--manifest",
        "inbox/frozen/manifest.json",
        "--report",
        "inbox/report",
    ];
    let path = root.join("pool/reviews.yaml");
    put(
        &root,
        "inbox/report",
        "CLAIM first | ok\nCLAIM first | ok\n",
    );
    reject(base, &apply);
    assert!(!path.exists());
    put(
        &root,
        "inbox/report",
        "CLAIM first | major | unclear | clarify\nCLAIM second | ok\n",
    );
    assert_eq!(
        run(base, &[apply.as_slice(), &["--ids", "first"]].concat())["recorded"],
        1
    );
    assert_eq!(
        run(base, &["ledger", "--json"])["reviews"],
        json!({"findings":1,"unread":1})
    );
    let saved = format!("# keep this note\n{}", fs::read_to_string(&path).unwrap());
    fs::write(&path, &saved).unwrap();
    let second = root.join("pool/claims/second.md");
    let body = fs::read_to_string(&second).unwrap();
    fs::write(&second, format!("{body}\n## Claim\nRevised text\n")).unwrap();
    reject(base, &apply);
    assert_eq!(fs::read_to_string(&path).unwrap(), saved);
    fs::write(&second, body).unwrap();
    assert_eq!(run(base, &apply)["recorded"], 2);
    assert!(fs::read_to_string(&path)
        .unwrap()
        .starts_with("# keep this note\n"));
    assert_eq!(
        run(base, &["ledger", "--json"])["reviews"],
        json!({"findings":1,"pass":1})
    );
    put(
        &root,
        "inbox/report",
        "CLAIM first | ok\nCLAIM second | ok\n",
    );
    run(base, &apply);
    let review = run(base, &["show", "first"]);
    assert!(review["review"].get("severity").is_none());
    assert_eq!(review["review"]["result"], "pass");
}

#[test]
fn saved_metadata_imports_feed_the_existing_ledger_without_network() {
    let temp = corpus();
    let base = temp.path();
    let root = base.join("Library");
    put(
        &root,
        "inbox/request.yaml",
        "src: db\ndate: '2026-01-01'\nquery: private moonlight\n",
    );
    let example = json!({
        "meta":{"count":37}, "results":[
            {"id":"https://openalex.org/W100","display_name":"Moon study","publication_year":2024,
              "doi":"https://doi.org/10.5555/One","open_access":{"is_oa": true,"oa_status":"gold"},
              "best_oa_location":{"license":"cc-by"},"abstract_inverted_index":{"ignore": [1]}},
            {"id":"W200","title":"Night study"}
        ]
    });
    put(&root, "inbox/works.json", &example.to_string());
    let command = [
        "import",
        "night",
        "inbox/request.yaml",
        "--openalex",
        "inbox/works.json",
    ];
    let result = run(base, &command);
    assert_eq!(result["hits"], 2);
    assert!(!result.to_string().contains("private"));
    assert_eq!(
        fs::read_to_string(root.join("search/night-ids.txt")).unwrap(),
        "W100\nW200\n"
    );
    let ledger = run(base, &["show", "night"]);
    let fields = &ledger["fields"];
    assert_eq!(fields["reported_total"], 37);
    assert_eq!(fields["hits"]["W100"]["doi"], "10.5555/One");
    assert_eq!(fields["hits"]["W100"]["license"], "cc-by");
    assert!(fields["hits"]["W100"]
        .get("abstract_inverted_index")
        .is_none());
    assert_eq!(fields["source_snapshot"]["license"], "Research only");
    let original = fs::read(root.join("search/night.yaml")).unwrap();
    reject(base, &command);
    assert_eq!(fs::read(root.join("search/night.yaml")).unwrap(), original);
    put(
        &root,
        "inbox/cross.json",
        &json!({"message":{"total-results":1,"items":[
            {"DOI":"10.5555/One","title":["Moon study"],"issued":{"date-parts":[[2024]]}}
        ]}})
        .to_string(),
    );
    run(
        base,
        &[
            "import",
            "cross",
            "inbox/request.yaml",
            "--crossref",
            "inbox/cross.json",
        ],
    );
    let detail = run(base, &["show", "cross"]);
    assert_eq!(detail["fields"]["hits"]["10.5555/One"]["year"], 2024);
    run(base, &["screen", "cross", "10.5555/One", "include"]);
    put(
        &root,
        "inbox/batch.yaml",
        "W100: include\nW200: {decision: exclude, reason: 一致せず}\n",
    );
    let assessed = run(base, &["screen", "night", "--batch", "inbox/batch.yaml"]);
    assert_eq!(assessed["count"], 2);
    let ledger = run(base, &["ledger", "night", "--json"]);
    assert_eq!(ledger["searches"][0]["remaining"], 0);
    assert_eq!(
        ledger["searches"][0]["decisions"]["W200"]["reason"],
        "一致せず"
    );
    assert_eq!(run(base, &["queue"]).as_array().unwrap().len(), 2);
    assert_eq!(
        fs::read_to_string(root.join("inbox/works.json")).unwrap(),
        example.to_string()
    );
    assert_eq!(run(base, &["export"])["published"], true);
}

#[test]
fn saved_import_rejects_ambiguous_ids_escaping_paths_and_occupied_targets() {
    let temp = corpus();
    let base = temp.path();
    let root = base.join("Library");
    put(
        &root,
        "inbox/request.yaml",
        "src: db\ndate: '2026-01-01'\nquery: moonlight\n",
    );
    let cmd = |file| ["import", "night", "inbox/request.yaml", "--openalex", file];
    let file = "inbox/works.json";
    reject(base, &cmd("../outside.json"));
    for contents in [
        r#"{"results":[{"id":"W1"},{"id":"W1"}]}"#,
        r#"{"results":[{"id":"W2","id":"W3"}]}"#,
        r#"{"results":[{"id":"https://other.invalid/W1"}]}"#,
        r#"{"results":[{"id":"W1\nW2"}]}"#,
        r#"{"meta":{"count":0},"results":[{"id":"W1"}]}"#,
        r#"{"results":[]}"#,
    ] {
        put(&root, file, contents);
        reject(base, &cmd(file));
        assert!(!root.join("search/night-ids.txt").exists());
        assert!(!root.join("search/night.yaml").exists());
    }
    put(&root, file, r#"{"results":[{"id":"W1"}]}"#);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("works.json", root.join("inbox/alias.json")).unwrap();
        reject(base, &cmd("inbox/alias.json"));
    }
    put(&root, "search/night-ids.txt", "private\n");
    reject(base, &cmd(file));
    assert!(!root.join("search/night.yaml").exists());
    assert_eq!(
        fs::read_to_string(root.join("search/night-ids.txt")).unwrap(),
        "private\n"
    );
}

#[test]
fn batch_validates_all_choices_before_one_comment_preserving_update() {
    let temp = corpus();
    let base = temp.path();
    let root = base.join("Library");
    let original =
        "ids_file: inbox/hits.txt\r\ndecisions:\r\n  '3': include # Preserve this note\r\n";
    put(&root, "search/moon.yaml", original);
    let command = ["screen", "moon", "--batch", "inbox/choices.yaml"];
    for invalid in [
        "{}",
        "doi:one: include\nmissing: exclude\n",
        "doi:one: include\n'3': exclude\n",
        "doi:one: include\ndoi:one: exclude\n",
        "doi:one: include\ndoi:two: wrong\n",
        "doi:one: {decision: include, reason: []}\n",
        "doi:two: {decision: include, extra: 1}\n",
    ] {
        put(&root, "inbox/choices.yaml", invalid);
        reject(base, &command);
        assert_eq!(
            fs::read_to_string(root.join("search/moon.yaml")).unwrap(),
            original
        );
    }
    put(
        &root,
        "inbox/choices.yaml",
        "doi:one: include\ndoi:two: exclude\n",
    );
    run(base, &command);
    let result = fs::read_to_string(root.join("search/moon.yaml")).unwrap();
    assert!(result.contains("  '3': include # Preserve this note\r\n"));
    assert!(!result.replace("\r\n", "").contains('\n'));
    assert_eq!(
        run(base, &["ledger", "moon", "--json"])["searches"][0]["screened"],
        3
    );
    reject(base, &command);
    assert_eq!(
        fs::read_to_string(root.join("search/moon.yaml")).unwrap(),
        result
    );
}

#[test]
fn offline_map_audit_and_dot_share_declared_nodes_and_evidence() {
    let temp = corpus();
    let base = temp.path();
    let root = base.join("Library");
    put(
        &root,
        "pool/claims/one.md",
        "---\nid: one\nsupports: [absent]\n---\nprivate card body\n",
    );
    put(
        &root,
        "diagram/maps.yaml",
        r#"
overview:
  nodes:
    first: {label: 'A "quoted" label'}
    second: {label: Second}
    third: {label: Third, desc: private description}
  edges:
    - {from: first, to: second, claim: one, via_map: sub}
    - {from: second, to: first, evidence: [{record: absent}]}
    - {from: first, to: missing, claim: unknown}
    - {from: first, to: second}
  regions:
    - {id: zone, maps: [unknown-map]}
source_only:
  nodes:
    omitted: {label: Private}
"#,
    );
    put(&root, "pool/diagrams/sub.yaml", "region_of: overview\n");
    let audit = run(base, &["diagram", "--map", "overview", "--audit"]);
    assert_eq!(audit["isolated"], json!(["third"]));
    assert_eq!(audit["nodes"], 3);
    assert_eq!(audit["edges"], 4);
    assert_eq!(audit["unbound_edges"], json!([4]));
    assert_eq!(audit["bases"]["claim"], 2);
    assert_eq!(audit["incomplete_or_stale_claims"], json!(["one"]));
    assert_eq!(
        audit["missing"],
        json!([
            {"kind":"claim","id":"unknown"},{"kind":"map","id":"unknown-map"},
            {"kind":"node","id":"missing"},{"kind":"record","id":"absent"}
        ])
    );
    let dot = cli(base)
        .args(["diagram", "--map", "overview"])
        .output()
        .unwrap();
    assert!(dot.status.success());
    let text = String::from_utf8(dot.stdout).unwrap();
    assert!(text.contains("style=dashed") && text.contains(r#"A \"quoted\" label"#));
    assert!(!text.contains("private"));
    reject(base, &["diagram", "--map", "source_only"]);
    reject(base, &["diagram", "--map", "../outside"]);
    assert!(!base.join("Library.fuzukue-literature.json").exists());
}

#[test]
fn local_views_escape_inputs_and_suggest_only_matching_declared_links() {
    let temp = corpus();
    let base = temp.path();
    let root = base.join("Library");
    put(
        &root,
        "diagram/maps.yaml",
        r#"
demo:
  nodes:
    a: {label: '<script>alert(1)</script>'}
    b: {label: Second}
  edges:
    - {from: a, to: b, label: 'first </title><script>'}
    - {from: a, to: b, evidence: [rec]}
    - {from: b, to: a}
    - {from: a, to: a}
"#,
    );
    let view = |args: &[&str]| {
        let result = cli(base).args(args).output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    for format in ["--svg", "--html"] {
        let text = view(&["diagram", "--map", "demo", format]);
        assert!(!text.contains("<script>"));
        assert!(text.contains("&lt;script&gt;") && text.contains("<svg"));
        assert_eq!(text.contains("<details"), format == "--html");
    }
    let matches = run(base, &["diagram", "--map", "demo", "--search", "SECOND"]);
    assert_eq!(matches["count"], 3);
    let hints = run(base, &["diagram", "--map", "demo", "--suggest"]);
    assert_eq!(
        hints,
        json!({"candidates":[{"edge":1,"inspect":[{"map":"demo","edge":2}]}],"applied":false})
    );
    put(
        &root,
        "pool/claims/lamp.md",
        "---\nid: lamp\n---\n<iframe> 照度計。照度計。保留。",
    );
    let paper = view(&["paper", "lamp"]);
    assert!(paper.contains("&lt;iframe&gt;") && !paper.contains("<iframe>"));
    assert!(
        paper.contains("根拠の記載なし")
            && paper.contains("支持資料なし")
            && !paper.contains("参照先あり")
    );
    reject(base, &["paper", "lamp", "lamp"]);
    put(&root, "examples/r.txt", "# 照度計\n明るさを計測する。");
    put(
        &root,
        "pool/wording.yaml",
        "dir: examples\navoid: [{word: 保留, instead: 再読}]\ncorpus: [{title: Test}]\n",
    );
    let words = run(base, &["wording"]);
    assert_eq!(words["unknown"], json!([["照度計", 2]]));
    assert_eq!(words["theirs"], json!([["を計測する", 1]]));
    assert_eq!(words["warnings"][0]["instead"], "再読");
    assert_eq!(
        words["corpus_issues"][0]["missing"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    reject(base, &["wording", "--corpus", "../examples"]);
}

#[test]
fn term_sketch_expands_geometry_only_and_bounds_work() {
    let temp = corpus();
    let base = temp.path();
    put(base, "Library/harness.toml", "[terms]\nshared = 'shared'\n");
    put(
        base,
        "Library/shared/stencils.yaml",
        "box: [{kind: rect, w: 28, h: 16, at: [0, 4]}]\n",
    );
    put(
        base,
        "Library/pool/stencils.yaml",
        r#"lamp:
  label_at: [0, 26]
  parts:
    - {stencil: box, at: [2, 3]}
    - {kind: dot, at: [0, 4], fill: '#c68b33'}
"#,
    );
    let card = r#"---
id: lamp
title: 'Lamp & desk'
sketch:
  size: [460, 150]
  caption: '<script>unsafe()</script>'
  parts:
    - {stencil: lamp, at: [36, 50], scale: 1.5, label: 'A < B'}
    - {kind: arrow, at: [72, 50], to: [136, 50], dashed: true}
    - {kind: round, at: [180, 50], label: Desk}
    - {kind: ellipse, at: [300, 50], label: Chair}
    - {kind: text, at: [12, 20], label: 'Room', anchor: start}
    - {kind: line, at: [12, 98], to: [432, 98]}
    - {kind: wave, at: [144, 115], len: 86}
    - {kind: spiral, at: [265, 115], len: 96, turns: 4}
    - {kind: brace, at: [150, 133]}
---
body excluded
"#;
    let path = "Library/pool/terms/lamp.md";
    put(base, path, card);
    assert_eq!(
        run(base, &["sketch", "--check"]),
        json!({"sketches":1,"stencils":2})
    );
    let output = cli(base)
        .args(["sketch", "lamp", "--html"])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains("Lamp &amp; desk")
            && text.contains("scale(1.5)")
            && text.contains("A &lt; B")
    );
    assert!(
        text.contains("&lt;script&gt;")
            && !text.contains("<script>")
            && !text.contains("body excluded")
    );
    for bad in [
        "{kind: image}",
        "{kind: spiral, turns: 1000000}",
        "{kind: line}",
        "{kind: dot, fill: 'url(https://example.invalid/)'}",
        "{kind: text, anchor: 'end&quot;'}",
        "{kind: dot, at: [.inf, 0]}",
        "{stencil: unknown}",
    ] {
        put(
            base,
            path,
            &format!("---\nid: lamp\nsketch: {{parts: [{bad}]}}\n---\n"),
        );
        reject(base, &["sketch", "lamp"]);
    }
    put(base, path, card);
    put(
        base,
        "Library/shared/stencils.yaml",
        "box: [{stencil: lamp}]\n",
    );
    reject(base, &["sketch", "--check"]);
    put(
        base,
        "Library/harness.toml",
        "[terms]\nshared = '../other'\n",
    );
    reject(base, &["sketch", "lamp"]);
}

#[test]
fn classification_requires_exact_coverage_and_bound_detail_regions() {
    let temp = corpus();
    let base = temp.path();
    put(
        base,
        "Library/harness.toml",
        "[primary_classification]\nfile = 'pool/index.yaml'\n",
    );
    put(base, "Library/pool/items.yaml", "- id: lamp\n- id: chair\n");
    put(
        base,
        "Library/diagram/maps.yaml",
        r#"overview:
  title: Library
  nodes:
    furniture: {label: Furniture}
    lamps: {label: Lamps}
  edges: []
study:
  title: Reading room
  regions: [{id: room, kind_of: lamps}]
  nodes:
    desk: {label: Desk, region: room}
  edges: []
"#,
    );
    let registry = r#"label: Equipment
overview: overview
diagrams: [overview, study]
items:
  - {item: lamp, product: 'Lamp & bulb', category: Light, locator: 'p. 2', url: 'https://example.invalid/info?a=1&b=2', overview: lamps, detail: [study, desk]}
  - {item: chair, product: '<seat>', category: Furniture, locator: 'p. 3', url: 'https://example.invalid/2'}
"#;
    let path = "Library/pool/index.yaml";
    put(base, path, registry);
    assert_eq!(run(base, &["classification"])["count"], 2);
    // Neither local view needs to consume or validate unrelated search data.
    put(base, "Library/search/broken.yaml", "[");
    assert_eq!(
        run(base, &["classification", "--summary"]),
        json!({"items":2,"unplaced":1,"diagrams":2})
    );
    assert_eq!(run(base, &["sketch", "--check"])["sketches"], 0);
    reject(base, &["check"]);
    fs::remove_file(base.join("Library/search/broken.yaml")).unwrap();
    run(base, &["check"]);
    assert_eq!(
        run(base, &["classification", "--map", "study"])["marks"][0]["at"],
        "desk"
    );
    assert_eq!(
        run(base, &["classification", "--map", "overview"])["marks"][0]["at"],
        "lamps"
    );
    let out = cli(base)
        .args(["classification", "--map", "overview", "--html"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let html = String::from_utf8(out.stdout).unwrap();
    assert!(
        html.contains("href=\"#item0\"")
            && html.contains("&lt;seat&gt;")
            && html.contains("Lamp &amp; bulb")
            && html.contains("a=1&amp;b=2")
    );
    assert_eq!(fs::read_to_string(base.join(path)).unwrap(), registry);
    for (from, to) in [
        ("item: chair", "item: lamp"),
        ("overview: lamps", "overview: furniture"),
        ("study, desk", "study, absent"),
        ("https://", "javascript:"),
        ("https://", "https://bad@"),
        ("p. 2", ""),
        ("overview, study", "overview, other"),
    ] {
        put(base, path, &registry.replace(from, to));
        reject(base, &["classification"]);
        reject(base, &["check"]);
    }
    put(base, path, registry);
    put(
        base,
        "Library/pool/items.yaml",
        "- id: lamp\n- id: chair\n- id: missing\n",
    );
    reject(base, &["classification"]);
    put(
        base,
        "Library/harness.toml",
        "[primary_classification]\nfile = '../other.yaml'\n",
    );
    reject(base, &["classification"]);
}
