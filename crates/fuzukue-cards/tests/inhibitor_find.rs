use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn put(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

fn corpus() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "Library/harness.toml", "[schema]\n");
    dir
}

fn cli(base: &Path, explicit: bool) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"));
    command.current_dir(base);
    if explicit {
        command.args(["--root", "Library"]);
    }
    command.args(["literature", "inhibitor-find"]);
    command
}

fn run(base: &Path, args: &[&str]) -> Value {
    let output = cli(base, true).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn ids(result: &Value, route: usize) -> Vec<&str> {
    result["routes"][route]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect()
}

#[test]
fn inhibitor_find_four_routes_preserve_experiment_provenance() {
    let dir = corpus();
    let root = dir.path().join("Library");
    put(
        &root,
        "src/paper.md",
        "---\nid: paper\ntitle: Synthetic study\npmid: 999999991\ndoi: 10.0000/synthetic\n---\n",
    );
    put(
        &root,
        "pool/items.yaml",
        "synthetic-item: {name: Demo-41, aliases: ['Fixture Agent']}\n",
    );
    put(
        &root,
        "pool/records/sample.yaml",
        r#"
- id: experiment-a
  src: paper
  about: {intervention: fixture-agent, system: myoblasts, process: differentiation}
  loc: {figure: '2', panel: A, file: local/private.pdf}
- id: experiment-b
  src: paper
  about: {item: synthetic-item, process: 筋分化}
  figure: 2B
- id: experiment-c
  src: paper
  about: {intervention: Extra—Agentを使用, system: synthetic epithelial model}
- id: experiment-d
  src: paper
  about: {target: Demo Kinase, process: differentiation}
- id: experiment-e
  src: paper
  about: {target: Demo-Kinase, gene: FixtureG2}
- id: boundary
  src: paper
  about: {intervention: Demo410, target: Demo KinaseX, gene: FixtureG20, process: myogenesis}
"#,
    );
    put(
        &root,
        "src/indirect.md",
        "---\nid: indirect\n---\nDemo Kinase in skeletal muscle differentiation.\n",
    );
    put(
        &root,
        "pool/claims/context.md",
        "---\nid: context\ncontext: [experiment-d]\n---\nDemo Kinase and FixtureG-2.\n",
    );

    let args = [
        "--drug",
        "DEMO 41",
        "--alias",
        "Extra Agent",
        "--alias",
        "extra-agent",
        "--target",
        "demo-kinase",
        "--gene",
        "FixtureG2",
    ];
    let result = run(dir.path(), &args);
    assert_eq!(ids(&result, 0), ["experiment-a", "experiment-b"]);
    assert_eq!(ids(&result, 1), ["experiment-c"]);
    assert_eq!(ids(&result, 2), ["experiment-d", "indirect"]);
    assert_eq!(ids(&result, 3), ["experiment-e", "context"]);
    let first = &result["routes"][0]["candidates"][0];
    assert_eq!(first["source_ids"], json!(["paper"]));
    assert_eq!(first["citation"]["pmid"], 999999991);
    assert_eq!(first["citation"]["doi"], "10.0000/synthetic");
    assert_eq!(first["locations"]["loc"], json!({"figure":"2","panel":"A"}));
    assert_eq!(first["matched"]["compound"], json!(["Fixture Agent"]));
    assert_eq!(first["candidate_only"], true);
    assert_eq!(
        result["routes"][0]["candidates"][1]["item_ids"],
        json!(["synthetic-item"])
    );
    assert_eq!(
        result["routes"][3]["candidates"][1]["record_ids"],
        json!(["experiment-d"])
    );
    let limited = run(dir.path(), &[args.as_slice(), &["--limit", "1"]].concat());
    assert_eq!(ids(&limited, 0), ["experiment-a"]);
    assert_eq!(limited["routes"][0]["total"], 2);
    assert_eq!(limited["routes"][0]["returned"], 1);
    assert_eq!(limited["routes"][0]["truncated"], true);
}

#[test]
fn inhibitor_find_reads_hit_metadata_without_inheriting_the_search_query() {
    let dir = corpus();
    let root = dir.path().join("Library");
    let ledger = r#"
query: unrelated words about clocks
hits:
  "PMID:999999992": {title: Demo41 in an epithelial model}
  "PMID:999999993": {title: An unrelated result}
ids_file: search/inline.txt
decisions:
  "PMID:999999994": {decision: include}
"#;
    let inline = concat!(
        "PMID:999999992\n",
        "{\"id\":\"PMID:999999994\",\"title\":\"Demo-41 in another assay\",\"doi\":\"10.0000/inline\"}\n",
        "{\"id\":\"PMID:999999994\",\"title\":\"Demo-41 in another assay\",\"doi\":\"10.0000/inline\"}\n",
        "{\"id\":\"doi:10.0000/excluded\",\"title\":\"Demo 41 in a cell model\",\"decisions\":\"exclude\"}\n"
    );
    put(&root, "search/unrelated.yaml", ledger);
    put(&root, "search/inline.txt", inline);
    put(
        &root,
        "search/query-only.yaml",
        r#"
query: Demo 41 in myoblast differentiation with Demo Kinase
hits:
  "PMID:999999995": {title: A completely unrelated result}
"#,
    );
    let result = run(
        dir.path(),
        &["--drug", "Demo-41", "--target", "Demo Kinase"],
    );
    assert!(ids(&result, 0).is_empty());
    assert_eq!(
        ids(&result, 1),
        ["PMID:999999994", "doi:10.0000/excluded", "PMID:999999992"]
    );
    assert!(ids(&result, 2).is_empty());
    let rows = result["routes"][1]["candidates"].as_array().unwrap();
    assert_eq!(rows[0]["screening"], "included");
    assert_eq!(rows[0]["citation"]["doi"], "10.0000/inline");
    assert_eq!(rows[1]["screening"], "excluded");
    assert_eq!(rows[2]["screening"], "unscreened");
    assert_eq!(rows[2]["citation"]["pmid"], "999999992");
    assert!(rows
        .iter()
        .all(|row| row["kind"] == "ledger_hit" && row["candidate_only"] == true));
    assert_eq!(
        fs::read_to_string(root.join("search/unrelated.yaml")).unwrap(),
        ledger
    );
    assert_eq!(
        fs::read_to_string(root.join("search/inline.txt")).unwrap(),
        inline
    );
    assert!(!root.join("pool").exists());
}

#[test]
fn inhibitor_find_ignores_derived_description_keys_and_file_paths() {
    let dir = corpus();
    let root = dir.path().join("Library");
    put(&root, "src/catalogue.md", "---\nid: catalogue\n---\n");
    put(
        &root,
        "pool/records/vendor.yaml",
        r#"
- id: description
  src: catalogue
  provenance: primary
  value:
    text: Demo 41 is listed in the manufacturer catalogue.
    keys: [Demo-Kinase, differentiation, myoblasts, FixtureG2]
    file: originals/private-source.txt
  loc: {file: /private/source.txt, section: Product description}
"#,
    );
    let result = run(
        dir.path(),
        &[
            "--drug",
            "Demo41",
            "--target",
            "Demo Kinase",
            "--gene",
            "FixtureG2",
        ],
    );
    for route in [0, 2, 3] {
        assert!(ids(&result, route).is_empty());
    }
    assert_eq!(ids(&result, 1), ["description"]);
    let row = &result["routes"][1]["candidates"][0];
    assert_eq!(row["candidate_only"], true);
    assert_eq!(
        row["locations"]["loc"],
        json!({"section":"Product description"})
    );
    assert!(!result.to_string().contains("private"));
    assert!(!result.to_string().contains("primary"));
}

#[test]
fn inhibitor_find_empty_routes_and_invalid_arguments() {
    let dir = corpus();
    let args = ["--drug", "Demo41", "--target", "Demo Kinase"];
    let result = run(dir.path(), &args);
    assert_eq!(result["version"], 1);
    assert_eq!(result["limit_per_route"], 20);
    for route in result["routes"].as_array().unwrap() {
        assert_eq!(route["total"], 0);
        assert_eq!(route["candidates"], json!([]));
        assert!(route["next_search_hint"].as_str().is_some());
    }
    assert!(result["routes"][3]["next_search_hint"]
        .as_str()
        .unwrap()
        .contains("--gene"));
    assert!(!cli(dir.path(), false)
        .args(args)
        .output()
        .unwrap()
        .status
        .success());
    for invalid in [
        vec!["--drug", "Demo41"],
        vec!["--drug", " ", "--target", "Demo Kinase"],
        [args.as_slice(), &["--limit", "0"]].concat(),
        [args.as_slice(), &["--limit", "201"]].concat(),
        [args.as_slice(), &["--out", "somewhere"]].concat(),
    ] {
        assert!(!cli(dir.path(), true)
            .args(invalid)
            .output()
            .unwrap()
            .status
            .success());
    }
}

const QUERY: &[&str] = &["--drug", "Demo41", "--target", "Demo Kinase"];

#[test]
fn inhibitor_find_ranks_exact_listings_before_route_limits() {
    let dir = corpus();
    let root = dir.path().join("Library");
    put(&root, "src/source.md", "---\nid: source\n---\n");
    put(
        &root,
        "pool/records/sample.yaml",
        r#"
- id: a
  src: source
  drug: Demo41
  pmid: 1234
  doi: 10.0000/a-b.extra
- id: b
  src: source
  drug: Demo41
  doi: 10.0000/ab
- id: c
  src: source
  drug: Demo41
  pmid: 123
  doi: https://doi.org/10.0000/A-B
  target: Demo Kinase
  process: differentiation
  assay: RNA-seq
  observation: Differentially expressed genes
  loc: {table: S1, file: private.txt}
- id: d
  src: source
  drug: Demo41
  pubmed: 'PMID:456'
"#,
    );
    let flags = [
        "--background",
        "PMID:123",
        "--background",
        "pmid:123",
        "--citation",
        "PMID:123",
        "--citation",
        "DOI:10.0000/a-B",
        "--citation",
        "PMID:456",
    ];
    let result = run(dir.path(), &[QUERY, &flags].concat());
    assert_eq!(ids(&result, 1), ["c", "d", "a", "b"]);
    let rows = &result["routes"][1]["candidates"];
    assert_eq!(
        rows[0]["tocris_matches"],
        json!({
            "PMID:123":["background","citations"], "DOI:10.0000/a-b":["citations"]
        })
    );
    assert_eq!(
        rows[0]["leads"],
        json!({"expression":["assay"],"deg":["observation"],"supplement":["locations"]})
    );
    assert_eq!(rows[2]["tocris_matches"], json!({}));
    assert_eq!(rows[3]["tocris_matches"], json!({}));
    assert_eq!(result["tocris_missing"], json!([]));
    assert!(!result.to_string().contains("private"));
    let limited = run(dir.path(), &[QUERY, &flags, &["--limit", "1"]].concat());
    assert_eq!(ids(&limited, 1), ["c"]);
    assert_eq!(ids(&limited, 2), ["c"]);
    assert_eq!(limited["routes"][1]["total"], 4);
    assert_eq!(
        limited["tocris_references"]["PMID:123"]["keyword_candidates"],
        1
    );
    assert_eq!(limited["tocris_references"]["PMID:123"]["capped"], 0);
    assert_eq!(limited["tocris_references"]["PMID:456"]["capped"], 1);
    assert_eq!(limited["tocris_missing"], json!([]));
}

#[test]
fn inhibitor_find_bibliography_outside_routes_includes_bare_ids_and_tracks_absence() {
    let dir = corpus();
    let root = dir.path().join("Library");
    put(&root,"src/overview.md","---\nid: overview\npmid: 333\ntitle: Broad kinase survey\n---\nTranscriptomics in Supplementary Table 2.\n");
    put(
        &root,
        "search/list.yaml",
        r#"
query: Demo41 Demo Kinase differentiation DEG Supplement PMID:666
ids_file: search/hits.txt
hits:
  'PMID:111': {title: Broad kinase study}
  'PMID:222': {title: Other study, query: Demo41 RNA-seq}
  'PMID:777': {title: "Review citing PMID:666"}
decisions:
  'PMID:111': exclude
"#,
    );
    put(
        &root,
        "search/hits.txt",
        "DOI:10.0000/Bare\nDOI:10.0000/Bare\nPMID:111\nPMID:222\n",
    );
    let flags = [
        "--background",
        "PMID:111",
        "--citation",
        "PMID:222",
        "--background",
        "PMID:333",
        "--citation",
        "DOI:10.0000/bare",
        "--citation",
        "PMID:666",
    ];
    let result = run(dir.path(), &[QUERY, &flags].concat());
    assert_eq!(result["routes"].as_array().unwrap().len(), 4);
    for i in 0..4 {
        assert!(ids(&result, i).is_empty());
    }
    assert_eq!(result["tocris_missing"], json!(["PMID:666"]));
    let leads = &result["bibliographic_leads"];
    assert_eq!(leads["total"], 4);
    let rows = leads["candidates"].as_array().unwrap();
    assert!(rows
        .iter()
        .all(|r| r["candidate_only"] == true && r["matched"] == json!({})));
    assert_eq!(
        rows[0]["leads"],
        json!({"expression":["body"],"supplement":["body"]})
    );
    assert_eq!(rows[1]["id"], "PMID:222");
    assert_eq!(rows[1]["leads"], json!({}));
    assert_eq!(rows[2]["id"], "DOI:10.0000/Bare");
    assert_eq!(rows[3]["screening"], "excluded");
    let limited = run(dir.path(), &[QUERY, &flags, &["--limit", "1"]].concat());
    assert_eq!(limited["bibliographic_leads"]["returned"], 1);
    assert_eq!(limited["bibliographic_leads"]["truncated"], true);
    let refs = &limited["tocris_references"];
    assert_eq!(refs["PMID:111"]["excluded"], 1);
    assert_eq!(refs["PMID:111"]["capped"], 1);
    assert_eq!(refs["PMID:222"]["keyword_candidates"], 0);
    assert_eq!(refs["PMID:222"]["bibliographic_only"], 1);
    assert_eq!(refs["PMID:222"]["capped"], 1);
    assert_eq!(refs["PMID:333"]["capped"], 0);
    assert_eq!(limited["tocris_missing"], json!(["PMID:666"]));
}

#[test]
fn inhibitor_find_keeps_screening_and_leads_local_to_each_hit() {
    let dir = corpus();
    let root = dir.path().join("Library");
    put(
        &root,
        "search/a.yaml",
        r#"
query: Demo41 DEGs transcriptome Supplementary
hits:
  "PMID:11": {title: Demo41}
  "PMID:12": {title: Demo41}
  "PMID:13": {title: Demo41}
decisions:
  "PMID:11": exclude
  "PMID:12": include
ids_file: search/inline.txt
"#,
    );
    put(
        &root,
        "search/inline.txt",
        r#"{"id":"PMID:12","decisions":"exclude","title":"Demo41"}
"#,
    );
    put(
        &root,
        "search/b.yaml",
        r#"
hits:
  "PMID:11": {title: Demo41, abstract: "発現変動遺伝子と補足表"}
decisions:
  "PMID:11": include
"#,
    );
    let flags = ["--citation", "PMID:11", "--background", "PMID:12"];
    let result = run(dir.path(), &[QUERY, &flags].concat());
    assert_eq!(
        ids(&result, 1),
        ["PMID:11", "PMID:13", "PMID:12", "PMID:11"]
    );
    let rows = &result["routes"][1]["candidates"];
    assert_eq!(rows[0]["screening"], "included");
    assert_eq!(rows[0]["search_id"], "b");
    assert_eq!(
        rows[0]["leads"],
        json!({"deg":["abstract"],"supplement":["abstract"]})
    );
    assert_eq!(rows[1]["leads"], json!({}));
    assert_eq!(rows[2]["screening"], "conflicting");
    assert_eq!(rows[3]["screening"], "excluded");
    assert_eq!(rows[3]["search_id"], "a");
    assert_eq!(rows[3]["leads"], json!({}));
    assert_eq!(result["tocris_references"]["PMID:11"]["excluded"], 1);
    let limited = run(dir.path(), &[QUERY, &flags, &["--limit", "2"]].concat());
    assert_eq!(ids(&limited, 1), ["PMID:11", "PMID:13"]);
    assert_eq!(limited["tocris_references"]["PMID:12"]["conflicting"], 1);
}

#[test]
fn inhibitor_find_does_not_splice_record_evidence() {
    let dir = corpus();
    let root = dir.path().join("Library");
    put(
        &root,
        "src/paper.md",
        "---\nid: paper\ndoi: 10.0000/listed\n---\nRNA-seq DEGs Supplementary Table 1.\n",
    );
    put(&root, "src/other.md", "---\nid: other\npmid: 55\n---\n");
    put(&root, "src/catalogue.md", "---\nid: catalogue\n---\n");
    put(
        &root,
        "pool/claims/mixed.md",
        "---\nid: mixed\ncontext: [experiment, separate]\n---\nDemo41 Demo Kinase Gene2.\n",
    );
    put(
        &root,
        "pool/records/demo.yaml",
        r#"
- id: experiment
  src: paper
  drug: Demo41
  assay: mRNA
- id: separate
  src: other
- id: own
  src: paper
  pmid: 99
  drug: Demo41
- id: vendor
  src: catalogue
  value: {text: "Demo41 gene expression DEGs", keys: [RNA-seq, Supplementary]}
  description: "Demo41 DEGs"
  loc: {file: "private/DEGs.txt"}
"#,
    );
    let result = run(
        dir.path(),
        &[
            QUERY,
            &[
                "--gene",
                "Gene2",
                "--citation",
                "DOI:10.0000/listed",
                "--background",
                "PMID:55",
            ],
        ]
        .concat(),
    );
    assert_eq!(ids(&result, 1), ["experiment", "own", "vendor", "mixed"]);
    assert_eq!(ids(&result, 3), ["mixed"]);
    let rows = result["routes"][1]["candidates"].as_array().unwrap();
    assert_eq!(rows[0]["leads"], json!({"expression":["assay"]}));
    assert_eq!(
        rows[0]["tocris_matches"],
        json!({"DOI:10.0000/listed":["citations"]})
    );
    for row in &rows[1..] {
        assert_eq!(row["tocris_matches"], json!({}));
        assert_eq!(row["leads"], json!({}));
        assert_eq!(row["candidate_only"], true);
    }
}

#[test]
fn inhibitor_find_rejects_malformed_and_bounds_product_references() {
    let dir = corpus();
    let empty = run(dir.path(), &[QUERY, &["--background", "PMID:123"]].concat());
    assert_eq!(empty["tocris_missing"], json!(["PMID:123"]));
    assert_eq!(empty["bibliographic_leads"]["total"], 0);
    for bad in [
        "",
        "123",
        "PMID:0",
        "PMID:001",
        "PMID:12a",
        "PMID:12 3",
        "PMID:123:4",
        "DOI:123",
        "DOI:10.xxxx/y",
        "DOI:10.0000/",
        "DOI:10.0000/a b",
        "DOI:10.0000/a?query",
        "DOI:https://doi.org/10.0000/test",
        "PMC:321",
    ] {
        assert!(
            !cli(dir.path(), true)
                .args(QUERY)
                .args(["--citation", bad])
                .output()
                .unwrap()
                .status
                .success(),
            "{bad}"
        );
    }
    assert!(!cli(dir.path(), true)
        .args(QUERY)
        .args(["--background", "PMID:12"].repeat(129))
        .output()
        .unwrap()
        .status
        .success());
}

#[test]
fn inhibitor_find_does_not_promote_malformed_local_ids_or_vendor_claims() {
    let dir = corpus();
    let root = dir.path().join("Library");
    put(&root, "src/vendor.md", "---\nid: vendor\nkind: manufacturer\ntitle: Demo41\n---\nDEGs and RNA-seq in Supplementary Table S2.\n");
    put(
        &root,
        "search/mixed.yaml",
        r#"
hits:
  'PMID:PMID:42': {title: Demo41}
  'PMID:420': {title: Demo41, doi: '10.0000/a?foo'}
  'unrelated': {title: 'Demo41 DOI:10.0000/a PMID:42', pmid: 'PMID:42x'}
  'doi:10.0000/Other': {title: 'Demo41', abstract: 'gene expression', loc: {table: S1}}
  'PMID:77': {title: 'Demo41', target: 'Gene2', gene: 'Gene2'}
"#,
    );
    let flags = [
        "--background",
        "PMID:42",
        "--citation",
        "DOI:10.0000/a",
        "--citation",
        "DOI:10.0000/other",
    ];
    let result = run(dir.path(), &[QUERY, &flags].concat());
    assert_eq!(
        result["tocris_missing"],
        json!(["DOI:10.0000/a", "PMID:42"])
    );
    let rows = result["routes"][1]["candidates"].as_array().unwrap();
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0]["id"], "doi:10.0000/Other");
    assert_eq!(
        rows[0]["leads"],
        json!({"expression":["abstract"],"supplement":["locations"]})
    );
    assert!(rows[1..]
        .iter()
        .all(|r| r["leads"] == json!({}) && r["tocris_matches"] == json!({})));
}
