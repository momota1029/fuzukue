use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use fuzukue_cards::literature::{Classification, Harness};
use tempfile::{Builder, TempDir};

fn corpus() -> TempDir {
    let temp = Builder::new()
        .prefix("literature-fixture-")
        .tempdir_in(".")
        .unwrap();
    put(temp.path(), "harness.toml", "[schema]\n");
    temp
}

fn put(root: &Path, path: &str, content: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, content).unwrap();
}

fn source(root: &Path, id: &str) {
    put(
        root,
        &format!("src/{id}.md"),
        &format!("---\nid: {id}\n---\n# 月の目録\n"),
    );
}

fn claim(root: &Path, id: &str, fields: &str, body: &str) {
    put(
        root,
        &format!("pool/claims/{id}.md"),
        &format!("---\nid: {id}\n{fields}---\n{body}"),
    );
}

fn fixture(root: &Path) {
    source(root, "source-a");
    source(root, "source-b");
    put(
        root,
        "pool/records/moon.yaml",
        r#"
- id: record-a
  src: source-a
  about: {system: 北}
  value: 1.0e-07
  nested: {note: 保持}
  status: draft
  note: ignored
- id: record-b
  src: source-b
  about: {system: 南}
- id: record-c
  src: source-b
  same_data_as: record-a
  about: {system: 北}
- id: record-d
  src: source-b
  about: {system: 北}
  value: 9000
"#,
    );
    put(
        root,
        "search/query-a.yaml",
        "hits: 0\nquery: 月\nids_file: search/list.txt\nnote: ignored\n",
    );
    put(root, "search/query-b.yaml", "hits: 0\nquery: 月\n");
    put(root, "search/list.txt", "  doi:a\r\n\r\n\tdoi:b\u{3000}\n");
    claim(
        root,
        "common",
        r#"kind: claim
scope: {goal: "月🌙"}
supports: [record-a, {record: record-b, condition: 雨}]
null: [record-c]
searches: [query-a]
ext: [query-b]
"#,
        "前書き\n## 結果\n月\t record-d\n## 注\nIgnored\n## 補足\n続き\n",
    );
    claim(
        root,
        "conditional",
        "supports: [record-a, record-d]\ncontext: [record-c]\n",
        "",
    );
    claim(root, "single", "supports: [record-a, record-c]\n", "");
    claim(root, "conflict", "against: [record-b]\n", "");
    claim(
        root,
        "gap",
        "kind: gap\nsupports: [record-a, record-b]\nagainst: [record-b]\n",
        "",
    );
}

fn store_review(
    root: &Path,
    id: &str,
    result: &str,
    basis: &std::collections::BTreeMap<String, String>,
) {
    let mut review = format!("{id}:\n  result: {result}\n  basis:\n");
    for (dep, hash) in basis {
        writeln!(review, "    {dep}: '{hash}'").unwrap();
    }
    put(root, "pool/reviews.yaml", &review);
}

#[test]
fn fixed_parity_and_independent_review() {
    let temp = corpus();
    let root = Path::new(temp.path().file_name().unwrap());
    fixture(root);
    let initial = Harness::load(root).unwrap();
    assert_eq!(initial.schema.context, "system");
    assert_eq!(initial.schema.subject, "intervention");
    assert_eq!(initial.summary().sources, 2);
    assert_eq!(initial.summary().records, 4);
    assert_eq!(initial.summary().searches, 2);
    assert_eq!(initial.summary().claims, 5);
    assert!(initial.diagnostics.is_empty());
    let status = Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .args(["--root", root.to_str().unwrap(), "literature", "status"])
        .output()
        .unwrap();
    assert!(status.status.success());
    let status = String::from_utf8(status.stdout).unwrap();
    assert!(status.starts_with("2 sources, 4 records, 5 claims, 2 searches, 0 diagnostics\n"));
    assert_eq!(initial.fingerprints["record-a"], "7c06402e");
    assert_eq!(initial.fingerprints["query-a"], "891f63e8");
    assert_eq!(initial.fingerprints["query-b"], "85083c28");
    assert_eq!(initial.fingerprints["common"], "f61713ec");
    for (id, class) in [
        ("gap", Classification::Gap),
        ("conflict", Classification::Conflict),
        ("single", Classification::Single),
        ("common", Classification::Common),
        ("conditional", Classification::Conditional),
    ] {
        assert_eq!(initial.statuses[id].classification, class);
        assert_eq!(initial.statuses[id].review, "unread");
    }
    let common = &initial.statuses["common"];
    assert_eq!(common.groups.null, ["record-c"]);
    assert_eq!(initial.statuses["conditional"].groups.context, ["record-c"]);
    assert_eq!(
        common.basis.keys().map(String::as_str).collect::<Vec<_>>(),
        ["common", "query-a", "query-b", "record-a", "record-b", "record-c", "record-d"]
    );
    assert_eq!(initial.claims["common"].sections().count(), 3);
    store_review(root, "common", "findings", &common.basis);

    let file = "pool/records/moon.yaml";
    let edited = fs::read_to_string(root.join(file))
        .unwrap()
        .replace("status: draft", "status: done");
    put(root, file, &edited);
    let same = Harness::load(root).unwrap();
    assert_eq!(same.statuses["common"].review, "findings");
    put(root, file, &edited.replace("9000", "100"));
    let newer = Harness::load(root).unwrap();
    assert_eq!(newer.statuses["common"].review, "stale");
    assert_eq!(
        newer.statuses["common"].classification,
        Classification::Common
    );
    assert_eq!(
        newer.statuses["conditional"].classification,
        Classification::Conditional
    );

    put(
        root,
        "harness.toml",
        "[schema]\ncontext = ''\nsubject = 'measure'\n",
    );
    let no_context = Harness::load(root).unwrap();
    assert_eq!(no_context.schema.subject, "measure");
    assert_eq!(
        no_context.statuses["conditional"].classification,
        Classification::Common
    );
}

#[test]
fn incomplete_basis_is_visible_in_comparison() {
    let temp = corpus();
    let root = Path::new(temp.path().file_name().unwrap());
    claim(
        root,
        "moon",
        "against: [unknown-record]\next: [other:ledger]\n",
        "",
    );
    let initial = Harness::load(root).unwrap();
    let status = &initial.statuses["moon"];
    assert_eq!(status.classification, Classification::Single);
    assert_eq!(status.review, "unread");
    assert!(!status.basis_complete);
    store_review(root, "moon", "pass", &status.basis);
    let output = Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .args([
            "--root",
            root.to_str().unwrap(),
            "literature",
            "compare",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["claims"]["moon"]["review"], "stale");
    assert_eq!(json["claims"]["moon"]["basis_complete"], false);
    assert_eq!(json["diagnostics"][0]["code"], "missing");
    assert_eq!(json["diagnostics"][1]["code"], "unsupported");
    assert_eq!(json["summary"]["sources"], 0);
    assert_eq!(json["summary"]["records"], 0);
}

#[test]
fn local_aliases_preserve_fingerprints_classification_and_review() {
    let temp = corpus();
    let root = Path::new(temp.path().file_name().unwrap());
    fixture(root);
    let records_file = "pool/records/moon.yaml";
    let anchored = r#"
- id: record-a
  src: source-a
  about: &north
    system: 北
  values: &values [true, 42, &label "月", *label]
- id: record-b
  src: &source source-b
  about: {system: 南}
- id: record-c
  src: *source
  same_data_as: record-a
  about: *north
  values: *values
- id: record-d
  src: *source
  about: *north
  value: 9000
"#;
    let expanded = anchored
        .replace("about: &north\n    system: 北", "about: {system: 北}")
        .replace("*north", "{system: 北}")
        .replace("&values ", "")
        .replace("&label ", "")
        .replace("*label", "\"月\"")
        .replace("*values", "[true, 42, \"月\", \"月\"]")
        .replace("&source ", "")
        .replace("*source", "source-b");
    put(root, records_file, &expanded);
    claim(
        root,
        "shared",
        "evidence: [record-a, {record: record-b, condition: 雨}]\nsupports: [record-a, {record: record-b, condition: 雨}]\n",
        "",
    );
    let initial = Harness::load(root).unwrap();
    assert_eq!(
        initial.statuses["shared"].classification,
        Classification::Common
    );
    store_review(
        root,
        "shared",
        "findings",
        &initial.statuses["shared"].basis,
    );
    let expected = Harness::load(root).unwrap();
    put(root, records_file, anchored);
    claim(
        root,
        "shared",
        "evidence: &evidence [record-a, {record: record-b, condition: 雨}]\nsupports: *evidence\n",
        "",
    );
    let actual = Harness::load(root).unwrap();
    assert_eq!(actual.statuses["shared"].review, "findings");
    assert_eq!(
        serde_json::to_value(actual.comparison()).unwrap(),
        serde_json::to_value(expected.comparison()).unwrap()
    );
}

#[test]
#[ignore = "representative debug load across 300 synthetic record files"]
fn loads_corpus_beyond_the_old_cumulative_event_estimate() {
    let temp = corpus();
    let root = Path::new(temp.path().file_name().unwrap());
    source(root, "source-scale");
    const FILES: usize = 300;
    const RECORDS_PER_FILE: usize = 4;
    const NULLS: usize = 1_000;
    // Two document list delimiters, then two mapping delimiters, five
    // key/scalar events, two payload list delimiters and its scalar items.
    let events = FILES * (2 + RECORDS_PER_FILE * (2 + 5 + 2 + NULLS + 1));
    assert!(events * 512 > 512 * 1024 * 1024);
    let shared = format!("&shared [{}'共有']", "null, ".repeat(NULLS));
    for file in 0..FILES {
        let mut rows = String::new();
        for row in 0..RECORDS_PER_FILE {
            let value = if row == 0 { &shared } else { "*shared" };
            writeln!(
                rows,
                "- {{id: record-{file:03}-{row}, src: source-scale, data: {value}}}"
            )
            .unwrap();
        }
        put(root, &format!("pool/records/file-{file:03}.yaml"), &rows);
    }

    let loaded = Harness::load(root).unwrap();
    assert_eq!(loaded.records.len(), FILES * RECORDS_PER_FILE);
    assert_eq!(loaded.fingerprints.len(), loaded.records.len());
    assert!(loaded.diagnostics.is_empty());
    for file in 0..FILES {
        let data = &loaded.records[&format!("record-{file:03}-0")].fields["data"];
        assert_eq!(data.as_sequence().unwrap().len(), NULLS + 1);
        assert_eq!(data[NULLS].as_str(), Some("共有"));
        for row in 1..RECORDS_PER_FILE {
            assert_eq!(
                loaded.records[&format!("record-{file:03}-{row}")].fields["data"],
                *data
            );
        }
    }
}

#[test]
fn reject_malformed_duplicate_and_oversized_inputs() {
    let temp = corpus();
    let root = Path::new(temp.path().file_name().unwrap());
    source(root, "source-a");
    let file = "pool/records/moon.yaml";
    for (data, error) in [
        ("[", "invalid card YAML"),
        ("- {id: source-a, src: source-a}", "duplicate ID"),
        (
            "- {id: record-a, id: record-b, src: source-a}",
            "duplicate YAML key",
        ),
        (
            "- {id: record-a, src: source-a, date: 2030-01-01}",
            "unsupported YAML",
        ),
        (
            "- &row {id: record-a, src: source-a}\n- *row",
            "duplicate ID",
        ),
        ("[]\n---\n[]", "multiple YAML documents"),
    ] {
        put(root, file, data);
        let result = Harness::load(root).unwrap_err();
        assert!(format!("{result:#}").contains(error), "{result:#}");
    }
    put(root, file, &" ".repeat(4 * 1024 * 1024 + 1));
    assert!(format!("{:#}", Harness::load(root).unwrap_err()).contains("byte budget"));
    put(root, file, "[]");
    put(
        root,
        "search/query.yaml",
        "ids_file: ../inside-fixture.txt\n",
    );
    assert!(format!("{:#}", Harness::load(root).unwrap_err()).contains("scoped relative path"));
    put(root, "search/query.yaml", "{}");
    put(root, "src/mismatched.md", "---\nid: other-id\n---\n");
    assert!(format!("{:#}", Harness::load(root).unwrap_err()).contains("filename stem"));
}

#[test]
fn cli_reports_alias_errors_with_the_input_path() {
    let temp = corpus();
    let root = Path::new(temp.path().file_name().unwrap());
    let file = "pool/records/moon.yaml";
    put(root, file, "- &loop [*loop]");
    let output = Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .args(["--root", root.to_str().unwrap(), "literature", "status"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains(file), "{stderr}");
    assert!(stderr.contains("cyclic YAML alias *loop"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn reject_symlinked_root_directory_and_file() {
    use std::os::unix::fs::symlink;
    let temp = corpus();
    let root = Path::new(temp.path().file_name().unwrap());
    let link = root.join("link");
    symlink(".", &link).unwrap();
    assert!(format!("{:#}", Harness::load(&link).unwrap_err()).contains("symbolic links"));
    symlink(".", root.join("src")).unwrap();
    assert!(format!("{:#}", Harness::load(root).unwrap_err()).contains("symbolic links"));
    fs::remove_file(root.join("src")).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    symlink("../harness.toml", root.join("src/source-a.md")).unwrap();
    assert!(format!("{:#}", Harness::load(root).unwrap_err()).contains("symbolic links"));
}

#[test]
fn synthetic_timing() {
    let temp = corpus();
    let root = Path::new(temp.path().file_name().unwrap());
    source(root, "source-a");
    source(root, "source-b");
    let mut records = String::new();
    for i in 0..5000 {
        let (src, context) = if i % 2 == 0 {
            ("source-a", "北")
        } else {
            ("source-b", "南")
        };
        writeln!(
            records,
            "- {{id: record-{i}, src: {src}, about: {{system: {context}}}}}"
        )
        .unwrap();
    }
    put(root, "pool/records/moon.yaml", &records);
    for i in 0..500 {
        claim(
            root,
            &format!("claim-{i}"),
            &format!("supports: [record-{i}, record-{}]\n", i + 1),
            "## 結果\n目録\n",
        );
    }
    let start = Instant::now();
    let loaded = Harness::load(root).unwrap();
    let elapsed = start.elapsed();
    assert_eq!(loaded.summary().records, 5000);
    assert_eq!(
        loaded.summary().classifications[&Classification::Common],
        500
    );
    eprintln!("literature synthetic load: 5000 records, 500 claims, 2 sources in {elapsed:?}");
}

#[test]
fn synthetic_shared_sequence_timing() {
    const GROUPS: usize = 128;
    const REFERENCES: usize = 3200;
    let temp = corpus();
    let root = Path::new(temp.path().file_name().unwrap());
    source(root, "source-a");
    let mut records = String::new();
    for i in 0..GROUPS {
        let values = (0..32)
            .map(|n| (i * 32 + n).to_string())
            .collect::<Vec<_>>();
        writeln!(
            records,
            "- {{id: seed-{i}, src: source-a, values: &group-{i} [{}]}}",
            values.join(", ")
        )
        .unwrap();
    }
    for i in 0..REFERENCES {
        writeln!(
            records,
            "- {{id: record-{i}, src: source-a, values: *group-{}}}",
            i % GROUPS
        )
        .unwrap();
    }
    put(root, "pool/records/moon.yaml", &records);
    let start = Instant::now();
    let loaded = Harness::load(root).unwrap();
    let elapsed = start.elapsed();
    assert_eq!(loaded.summary().records, GROUPS + REFERENCES);
    assert!(loaded.diagnostics.is_empty());
    for i in 0..REFERENCES {
        assert_eq!(
            loaded.records[&format!("record-{i}")].fields["values"],
            loaded.records[&format!("seed-{}", i % GROUPS)].fields["values"]
        );
    }
    // Each row has 41 events including the sequence and mapping delimiters.
    let events = 2 + (GROUPS + REFERENCES) * 41;
    assert!(events <= 140_000);
    eprintln!(
        "literature synthetic load: {REFERENCES} references to {GROUPS} sequences, {events} expanded events in {elapsed:?}"
    );
}
