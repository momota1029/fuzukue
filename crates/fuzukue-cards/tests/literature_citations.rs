use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn fixture() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("harness.toml"), "[project]\ntitle='Library'\n").unwrap();
    fs::write(root.join("src/db.md"),"---\nid: db\ntitle: Archive\nlicense: Fixture only\nterms_url: https://example.invalid/archive\n---\n").unwrap();
    fs::write(
        root.join("query.yaml"),
        "src: db\ndate: '2026-12-16'\nquery: Lunar geometry\n",
    )
    .unwrap();
    temp
}

fn call(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .current_dir(root)
        .env("PATH", "")
        .args(["--root", ".", "literature"])
        .args(args)
        .output()
        .unwrap()
}

fn run(root: &Path, args: &[&str]) -> Value {
    let out = call(root, args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn import(provider: &str) -> [&str; 5] {
    ["import", "moon", "query.yaml", provider, "saved.json"]
}

#[test]
fn pubmed_summary_keeps_order_and_only_citation_fields() {
    let temp = fixture();
    let root = temp.path();
    let data=json!({"result":{
        "uids":["78","31"],
        "31":{"uid":"31","title":"A new inequality","pubdate":"in press","fulljournalname":"Mathematics"},
        "78":{"uid":"78","title":"Moon shadows","source":"Geom","pubdate":"2024 Nov 20",
              "authors":[{"name":"Euler L","role":"discarded"},{"name":"Geometry Society"}],
              "articleids":[{"idtype":"pubmed","value":"78"},{"idtype":"pmc","value":"PMC125"},
                            {"idtype":"doi","value":"https://doi.org/10.5555/moon"}],
              "abstract":"discarded","body":"discarded","license":"discarded","extra":"discarded"}
    }}).to_string();
    fs::write(root.join("saved.json"), &data).unwrap();
    let result = run(root, &import("--pubmed"));
    assert_eq!(
        result,
        json!({"database":"PubMed","hits":2,"imported":true})
    );
    assert_eq!(
        fs::read_to_string(root.join("search/moon-ids.txt")).unwrap(),
        "PMID:78\nPMID:31\n"
    );
    let response = run(root, &["show", "moon"]);
    let fields = &response["fields"];
    assert_eq!(
        fields["hits"]["PMID:78"],
        json!({"title":"Moon shadows","journal":"Geom","year":2024,
            "authors":["Euler L","Geometry Society"],"doi":"10.5555/moon","pmid":"78","pmcid":"PMC125","pmc":"PMC125"})
    );
    assert_eq!(fields["hits"]["PMID:31"]["journal"], "Mathematics");
    assert!(fields["hits"]["PMID:31"]["year"].is_null());
    assert!(fields["reported_total"].is_null());
    assert_eq!(fields["decisions"], json!({}));
    let ledger = root.join("search/moon.yaml");
    let before = fs::read_to_string(&ledger).unwrap();
    assert!(!before.contains("discarded"));
    assert!(!call(root, &import("--pubmed")).status.success());
    assert_eq!(fs::read_to_string(ledger).unwrap(), before);
    assert_eq!(fs::read_to_string(root.join("saved.json")).unwrap(), data);
}

#[test]
fn pmc_uses_pmid_if_known_and_does_not_assume_a_licence() {
    let temp = fixture();
    let root = temp.path();
    fs::write(
        root.join("saved.json"),
        json!({"result":{
            "uids":["19","4"],
            "19":{"uid":"19","title":"Counting stars","authors":["Ptolemy"]},
            "4":{"uid":"4","title":"Orbital geometry","articleids":[
                {"idtype":"pmid","value":"61"},{"idtype":"pmcid","value":"PMC4"}]}
        }})
        .to_string(),
    )
    .unwrap();
    assert_eq!(run(root, &import("--pmc"))["database"], "PMC");
    assert_eq!(
        fs::read_to_string(root.join("search/moon-ids.txt")).unwrap(),
        "PMC:19\nPMID:61\n"
    );
    let response = run(root, &["show", "moon"]);
    let hits = &response["fields"]["hits"];
    assert_eq!(hits["PMC:19"]["pmcid"], "PMC19");
    assert_eq!(hits["PMID:61"]["pmcid"], "PMC4");
    for id in ["PMC:19", "PMID:61"] {
        for key in ["oa", "license", "decision"] {
            assert!(hits[id].get(key).is_none());
        }
    }
    let status = run(root, &["ledger", "moon", "--json"]);
    assert_eq!(status["searches"][0]["remaining"], 2);
}

#[test]
fn incomplete_or_ambiguous_citations_never_publish_a_partial_search() {
    let temp = fixture();
    let root = temp.path();
    for text in [
        r#"{"result":{"uids":[]}}"#,
        r#"{"result":{"uids":["2","3"],"2":{"title":"Moon"}}}"#,
        r#"{"result":{"uids":["1"],"1":{"uid":"2"}}}"#,
        r#"{"result":{"uids":["1"],"1":{"error":"missing"}}}"#,
        r#"{"result":{"uids":["1"],"1":{"title":"x","title":"y"}}}"#,
        r#"{"result":{"uids":["3","3"],"3":{"uid":"3"}}}"#,
        r#"{"result":{"uids":["4\n5"],"4\n5":{}}}"#,
        r#"{"result":{"uids":["1"],"1":{"articleids":[{"idtype":"pmcid","value":"PMC2"}]}}}"#,
        r#"{"result":{"uids":["1"],"1":{"articleids":[{"idtype":"doi","value":"wrong"}]}}}"#,
        r#"{"result":{"uids":["1","2"],"1":{"articleids":[{"idtype":"pmid","value":"7"}]},"2":{"articleids":[{"idtype":"pmid","value":"7"}]}}}"#,
    ] {
        fs::write(root.join("saved.json"), text).unwrap();
        assert!(!call(root, &import("--pmc")).status.success(), "{text}");
        assert!(!root.join("search/moon.yaml").exists());
        assert!(!root.join("search/moon-ids.txt").exists());
    }
}

#[test]
fn fetched_pmc_without_pmid_cannot_be_imported_as_pubmed() {
    let temp = fixture();
    let root = temp.path().canonicalize().unwrap();
    let data = json!({"result":{"uids":["19"],"19":{"uid":"19","title":"Geometry"}}});
    let file = fuzukue_cards::literature::project_summaries(
        &root, "--pmc", &data.to_string(), &["19".to_owned()],
    ).unwrap();
    fs::write(root.join("saved.json"), file).unwrap();
    let wrong = call(&root, &import("--pubmed"));
    assert!(!wrong.status.success());
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("provider mismatch"));
    assert!(!root.join("search/moon-ids.txt").exists());
    run(&root, &import("--pmc"));
    assert_eq!(fs::read_to_string(root.join("search/moon-ids.txt")).unwrap(), "PMC:19\n");
}
