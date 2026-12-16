use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use fuzukue_cards::literature::index::{CorpusKind, Exporter, Options};
use serde_json::{json, Value};
use tempfile::TempDir;

fn put(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn read(path: impl AsRef<Path>) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn payload(root: &Path) -> (Value, PathBuf) {
    let manifest = read(root.join("Lantern.fuzukue-literature.json"));
    let shards = root.join(format!(
        "Lantern.literature-{}",
        manifest["generation"].as_str().unwrap()
    ));
    (manifest, shards)
}

fn detail(manifest: &Value, shards: &Path, kind: &str, id: &str) -> Value {
    let ordinal = manifest["entries"]
        .as_array()
        .unwrap()
        .iter()
        .position(|entry| entry["kind"] == kind && entry["id"] == id)
        .unwrap();
    read(shards.join(format!("{}/{ordinal}.json", ordinal / 100)))
}

fn evidence(manifest: &Value, shards: &Path, id: &str) -> (Value, Value) {
    let (ordinal, summary) = manifest["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .find(|(_, entry)| entry["id"] == id)
        .unwrap();
    let data = read(shards.join(format!("evidence-{ordinal}.json")));
    assert_eq!(data["id"], id);
    assert_eq!(data["generation"], manifest["generation"]);
    (summary.clone(), data)
}

fn link_ids(value: &Value, field: &str) -> Vec<String> {
    value[field]
        .as_array()
        .unwrap()
        .iter()
        .map(|link| link["id"].as_str().unwrap().to_owned())
        .collect()
}

#[cfg(unix)]
fn same_directory_hardlinks_work(base: &Path) -> bool {
    let probe = tempfile::NamedTempFile::new_in(base).unwrap();
    let link = base.join("link-capability-probe");
    let result = fs::hard_link(probe.path(), &link).is_ok();
    if result {
        fs::remove_file(link).unwrap();
    }
    result
}

fn shard_file_count(folder: &Path) -> usize {
    fs::read_dir(folder).unwrap().map(|entry| {
        let path = entry.unwrap().path();
        if path.is_dir() { shard_file_count(&path) } else { 1 }
    }).sum()
}

#[test]
fn point_resolves_section_claims_and_refreshes_on_section_edits() {
    let (_temp, base, _) = synthetic();
    let root = base.join("Lantern");
    put(&root, "pool/sections.yaml", "first: {main: reader, also: [waiting, reader]}\nsecond: {main: waiting, also: [absent, reader]}\n");
    put(&root, "pool/points.yaml", "observation: {sections: [first, second, first, missing], claims: {main: reader}, records: [survey]}\n");
    let mut exporter = Exporter::new(&root, Options::default()).unwrap();
    exporter.refresh().unwrap();
    let (index, shards) = payload(&base);
    let point = evidence(&index, &shards, "lit:observation").1;
    assert_eq!(
        link_ids(&point, "links"),
        [
            "lit:reader",
            "lit:waiting",
            "lit:absent",
            "lit:first",
            "lit:second",
            "lit:missing",
            "lit:survey"
        ]
    );
    assert_eq!(point["links"][5]["status"], "missing");
    let incoming = link_ids(&evidence(&index, &shards, "lit:waiting").1, "incoming");
    assert!(incoming.contains(&"lit:observation".to_owned()));
    assert_eq!(
        incoming
            .iter()
            .filter(|id| id.as_str() == "lit:observation")
            .count(),
        1
    );

    put(
        &root,
        "pool/sections.yaml",
        "first: {main: reader}\nsecond: {main: absent}\n",
    );
    assert!(exporter.refresh().unwrap().published);
    let (updated, shards) = payload(&base);
    assert_eq!(
        link_ids(&evidence(&updated, &shards, "lit:observation").1, "links"),
        [
            "lit:reader",
            "lit:absent",
            "lit:first",
            "lit:second",
            "lit:missing",
            "lit:survey"
        ]
    );
    assert!(
        !link_ids(&evidence(&updated, &shards, "lit:waiting").1, "incoming")
            .contains(&"lit:observation".to_owned())
    );

    put(&root, "pool/sections.yaml", "first: {main: [invalid}\n");
    assert!(exporter.refresh().is_err());
    assert_eq!(payload(&base).0, updated);
    fs::remove_file(root.join("pool/sections.yaml")).unwrap();
    assert!(exporter.refresh().unwrap().published);
    let (removed, shards) = payload(&base);
    assert_eq!(
        link_ids(&evidence(&removed, &shards, "lit:observation").1, "links"),
        [
            "lit:reader",
            "lit:first",
            "lit:second",
            "lit:missing",
            "lit:survey"
        ]
    );
}

#[test]
fn source_depth_search_counts_and_evidence_order_refresh() {
    let (_temp, base, _) = synthetic();
    let root = base.join("Lantern");
    put(&root, "src/ledger.md", "---\nid: ledger\ntitle: Ledger\ntype: database\n---\n");
    put(&root, "src/bibliography.md", "---\nid: bibliography\ntitle: Bibliography\n---\n");
    put(&root, "src/covered.md", "---\nid: covered\ntitle: Covered\ncoverage: 2020-2025\n---\n");
    put(&root, "search/screening.txt", " {\"id\":1,\"decisions\":[]} \n\n {\"id\":2} \n {\"id\":3,\"decisions\":null} \n");
    put(&root, "pool/points.yaml", "observation: {claims: {main: reader}, sections: [summary], records: [survey]}\n");
    let mut exporter = Exporter::new(&root, Options::default()).unwrap();
    assert!(exporter.refresh().unwrap().published);
    let (index, shards) = payload(&base);
    for (id, expected) in [("ledger", "records"), ("bibliography", "bib"), ("covered", "records")] {
        assert_eq!(detail(&index, &shards, "source", id)["source_info"]["depth"], expected);
    }
    assert_eq!(detail(&index, &shards, "record", "survey")["record"]["source_info"]["depth"], "records");
    assert_eq!(detail(&index, &shards, "claim", "reader")["searches"][0]["hits"], "3");
    assert_eq!(detail(&index, &shards, "claim", "reader")["searches"][0]["screened"], "2");
    let incoming = link_ids(&evidence(&index, &shards, "lit:reader").1, "incoming");
    assert!(incoming.iter().position(|id| id == "lit:summary").unwrap()
        < incoming.iter().position(|id| id == "lit:observation").unwrap());
    assert_eq!(link_ids(&evidence(&index, &shards, "lit:observation").1, "links"),
        ["lit:reader", "lit:summary", "lit:survey"]);

    put(&root, "src/ledger.md", "---\nid: ledger\ntitle: Ledger\ntype: list\ndepth: primary\n---\n");
    put(&root, "search/screening.txt", " {\"id\":1} \n");
    assert!(exporter.refresh().unwrap().published);
    let (updated, shards) = payload(&base);
    assert_ne!(index["generation"], updated["generation"]);
    assert_eq!(detail(&updated, &shards, "record", "survey")["record"]["source_info"]["depth"], "primary");
    assert_eq!(detail(&updated, &shards, "claim", "reader")["searches"][0]["hits"], "1");

    put(&root, "search/screening.yaml", "date: '2025-03-10'\nhits: 12\nscreened: 8\n");
    assert!(exporter.refresh().unwrap().published);
    let (without_ids, shards) = payload(&base);
    let search = &detail(&without_ids, &shards, "claim", "reader")["searches"][0];
    assert_eq!(search["hits"], "12");
    assert_eq!(search["screened"], "8");
}

#[test]
fn plain_ids_match_search_yaml_decisions_and_share_counts() {
    let (_temp, base, _) = synthetic();
    let root = base.join("Lantern");
    put(&root, "pool/claims/waiting.md", "---\nid: waiting\nsearches: [screening]\n---\nWaiting\n");
    let ids = (0..133).map(|n| format!("doi:item-{n}\n")).collect::<String>();
    let decisions = (0..133).map(|n| format!("  doi:item-{n}: include\n")).collect::<String>();
    put(&root, "search/screening.txt", &ids);
    put(&root, "search/screening.yaml", &format!("ids_file: search/screening.txt\ndecisions:\n{decisions}"));
    let mut exporter = Exporter::new(&root, Options::default()).unwrap();
    exporter.refresh().unwrap();
    let (index, shards) = payload(&base);
    for id in ["reader", "waiting"] {
        let search = &detail(&index, &shards, "claim", id)["searches"][0];
        assert_eq!(search["hits"], "133");
        assert_eq!(search["screened"], "133");
    }
    let fewer = (0..132).map(|n| format!("  doi:item-{n}: include\n")).collect::<String>();
    put(&root, "search/screening.yaml", &format!(
        "ids_file: search/screening.txt\ndecisions:\n{fewer}  doi:outside: include\n"
    ));
    assert!(exporter.refresh().unwrap().published);
    let (index, shards) = payload(&base);
    for id in ["reader", "waiting"] {
        let search = &detail(&index, &shards, "claim", id)["searches"][0];
        assert_eq!(search["hits"], "133");
        assert_eq!(search["screened"], "132");
    }
}

#[test]
fn bare_search_ids_resolve_before_authored_and_inline_evidence() {
    let (_temp, base, _) = synthetic();
    let root = base.join("Lantern");
    put(
        &root,
        "pool/claims/reader.md",
        "---\nid: reader\next: [screening]\nsupports: [counter, survey]\n---\n## Results\nSee survey.\n",
    );
    put(
        &root,
        "pool/records/linked.yaml",
        "- id: linked\n  src: ledger\n  ext: [screening]\n",
    );
    Exporter::new(&root, Options::default())
        .unwrap()
        .refresh()
        .unwrap();
    let (manifest, shards) = payload(&base);
    let links = |id| link_ids(&evidence(&manifest, &shards, id).1, "links");
    assert_eq!(
        links("lit:reader"),
        ["lit:screening", "lit:counter", "lit:survey"]
    );
    assert_eq!(links("lit:linked"), ["lit:screening", "lit:ledger"]);
    let incoming = link_ids(&evidence(&manifest, &shards, "lit:screening").1, "incoming");
    assert_eq!(incoming, ["lit:reader", "lit:linked"]);
}

#[test]
fn body_mentions_keep_authored_record_order_and_add_only_new_references() {
    let (_temp, base, _) = synthetic();
    let root = base.join("Lantern");
    put(
        &root,
        "pool/records/extra.yaml",
        "- id: inline-only\n  src: ledger\n",
    );
    put(
        &root,
        "pool/claims/reader.md",
        "---\nid: reader\nsupports: [survey]\nagainst: [{record: counter}]\n---\n## Findings\nSee counter, inline-only, survey, counter.\n",
    );
    Exporter::new(&root, Options::default())
        .unwrap()
        .refresh()
        .unwrap();
    let (manifest, shards) = payload(&base);
    assert_eq!(
        link_ids(&evidence(&manifest, &shards, "lit:reader").1, "links"),
        ["lit:survey", "lit:counter", "lit:inline-only"],
    );
    for id in ["lit:counter", "lit:inline-only"] {
        let back = link_ids(&evidence(&manifest, &shards, id).1, "incoming");
        assert_eq!(back.iter().filter(|link| *link == "lit:reader").count(), 1);
    }
}

#[test]
#[cfg(unix)]
fn unchanged_export_replaces_symlinked_shards_and_subdirectories() {
    let (_temp, base, _) = synthetic();
    let root = base.join("Lantern");
    let refresh = || {
        Exporter::new(&root, Options::default())
            .unwrap()
            .refresh()
            .unwrap()
    };
    refresh();
    let (_, shards) = payload(&base);
    for name in ["0", "evidence-0.json"] {
        let path = shards.join(name);
        let saved = base.join(name);
        fs::rename(&path, &saved).unwrap();
        std::os::unix::fs::symlink(&saved, &path).unwrap();
    }
    assert!(refresh().published);
    let (_, new) = payload(&base);
    assert!(fs::symlink_metadata(new.join("0")).unwrap().is_dir());
    assert!(fs::symlink_metadata(new.join("evidence-0.json"))
        .unwrap()
        .is_file());
}

#[test]
fn nested_writing_keeps_method_incoming_before_writing() {
    let (_temp, base, options) = synthetic();
    for id in ["alpha", "beta"] {
        put(
            &base,
            &format!("Books/Demo/pool/local/{id}.md"),
            &format!("---\nid: {id}\nevidence: [method:estimate]\n---\n"),
        );
        put(
            &base,
            &format!("Books/Demo/Manuscript/cards/chapter/{id}.md"),
            &format!("---\nid: {id}\nevidence: [method:estimate]\n---\n"),
        );
    }
    let root = base.join("Lantern");
    let mut exporter = Exporter::new(&root, options).unwrap();
    exporter.refresh().unwrap();
    let (index, shards) = payload(&base);
    let incoming = link_ids(&evidence(&index, &shards, "method:estimate").1, "incoming");
    let imports: Vec<_> = incoming
        .iter()
        .filter(|id| id.starts_with("method:") || id.starts_with("writing:"))
        .map(String::as_str)
        .collect();
    assert_eq!(
        imports,
        [
            "method:alpha",
            "method:beta",
            "writing:alpha",
            "writing:beta",
            "writing:chapter"
        ]
    );
}

fn synthetic() -> (TempDir, PathBuf, Options) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    put(
        &base,
        "Lantern/harness.toml",
        "[project]\ntitle = '灯台図書館'\n[schema]\nsubject = 'intervention'\n",
    );
    put(&base, "Lantern/src/ledger.md", "---\nid: ledger\ntitle: 巡回図書館の記録\nkeywords: bookmobile\nauthor: Ito\nyear: 2025\ndepth: primary\nlicense: CC0\nterms_url: https://example.invalid/terms\noriginals: [originals/reading.txt, ../outside.txt, originals/escape.txt]\n---\nCard body\n");
    put(
        &base,
        "Lantern/originals/reading.txt",
        "A public synthetic passage.\n",
    );
    put(&base, "outside.txt", "Synthetic boundary sentinel.\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        base.join("outside.txt"),
        base.join("Lantern/originals/escape.txt"),
    )
    .unwrap();
    put(&base, "Lantern/pool/records/reading.yml", "- id: survey\n  src: ledger\n  loc: {page: 4}\n  about: {intervention: bookmobile, system: weekend}\n  comparisons: {control: fixed library}\n  direction: supports\n  condition: 週末\n- id: counter\n  src: ledger\n  about: No increase\n");
    put(&base, "Lantern/pool/claims/reader.md", "---\nid: reader\nscope: {system: 週末}\nkeywords: lending\nsupports: [survey]\nagainst: [{record: counter, condition: 平日}]\nnull: [counter]\ncontext: [absent]\nsearches: [screening]\next: [method:estimate]\n---\n## 主\n巡回図書館の利用。\n");
    put(
        &base,
        "Lantern/pool/claims/waiting.md",
        "---\nid: waiting\nkind: gap\ntags: {medium: catalogue}\n---\n## 予約資料不足\n",
    );
    put(&base, "Lantern/search/screening.yaml", "date: '2025-03-10'\nhits: 12\nscreened: 8\nquery: Do not export this query\nids_file: search/screening.txt\n");
    put(&base, "Lantern/search/screening.txt", "{\"id\":1,\"decisions\":[]}\n{\"id\":2,\"decisions\":[]}\n{\"id\":3,\"decisions\":[]}\n{\"id\":4,\"decisions\":[]}\n{\"id\":5,\"decisions\":[]}\n{\"id\":6,\"decisions\":[]}\n{\"id\":7,\"decisions\":[]}\n{\"id\":8,\"decisions\":[]}\n{\"id\":9}\n{\"id\":10}\n{\"id\":11}\n{\"id\":12}\n");
    put(
        &base,
        "Lantern/pool/items.yaml",
        "- id: bookmobile\n  src: ledger\n",
    );
    put(
        &base,
        "Lantern/pool/sections.yaml",
        "summary:\n  title: Loan summary\n  claims: [reader]\n",
    );
    put(
        &base,
        "Lantern/pool/points.yaml",
        "observation:\n  records: [survey]\n",
    );
    put(&base, "Lantern/pool/tags.yaml", "medium:\n  label: 媒体\n  values: {ledger: 記録簿}\n  items: {bookmobile: ledger}\n  untagged: タグなし\n");
    put(&base, "Lantern/diagram/maps.yaml", "regional:\n  region_of: overview\nsource_only:\n  title: Omitted\natlas:\n  source_only: true\noverview:\n  nodes:\n    library: {xy: [20, 30]}\n    desk: {xy: [unknown, 10]}\n  edges:\n  - {id: study, from: library, to: desk, claim: reader, evidence: [{record: survey}], via_map: regional}\n  regions:\n  - {id: desk, label: 貸出, xy: [0, 10], size: [160, 100], maps: [regional]}\n");
    put(&base, "Lantern/route/loan/route.yaml", "title: Reading order\nsections:\n- id: z\n  items: [reader, {card: waiting}]\n  after: Next section\n- id: a\n  items: [reader]\n");
    put(
        &base,
        "Lantern/pool/anchors.yaml",
        "reader: {method:estimate: abcdef01}\nloan/z: {reader: old}\n",
    );
    put(&base, "Books/Demo/pool/local/estimate.md", "---\nid: estimate\nevidence: [lit:survey, writing:chapter]\nrequires: [unknown, duplicate, unverified, listed]\nanchors: {lit:survey: old, unverified: old, listed: old}\n---\nMethod body only.\n");
    put(
        &base,
        "Books/Demo/pool/local/duplicate.md",
        "---\nid: duplicate\n---\n",
    );
    put(
        &base,
        "Books/Demo/route/demo/map/duplicate.md",
        "---\nid: duplicate\n---\n",
    );
    put(
        &base,
        "Books/Demo/src/unverified.md",
        "---\nid: unverified\n---\n",
    );
    put(&base, "Books/Demo/Manuscript/cards/chapter/first.md", "---\nid: chapter\nevidence: [method:estimate, lit:reader, other:absent, reader]\nevidence_anchors: {method:estimate: old}\n---\nManuscript body only.\n");
    put(
        &base,
        "Books/Demo/unselected/cards/chapter/private.md",
        "---\nid: not-imported\n---\n",
    );
    put(
        &base,
        "Books/Demo/fingerprints.json",
        r#"{"estimate":"abcdef02","listed":"new"}"#,
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        base.join("Books/Demo/src/unverified.md"),
        base.join("Books/Demo/src/escape.md"),
    )
    .unwrap();
    let options = Options {
        corpora: vec![
            (CorpusKind::Method, "method".into(), "Books/Demo".into()),
            (
                CorpusKind::Writing,
                "writing".into(),
                "Books/Demo/Manuscript".into(),
            ),
        ],
        fingerprints: vec![("method".into(), "Books/Demo/fingerprints.json".into())],
        ..Options::default()
    };
    (temp, base, options)
}

#[test]
fn split_layout_refresh_and_reverse_evidence() {
    let (_temp, base, _) = synthetic();
    let root = base.join("Lantern");
    put(
        &root,
        "pool/diagrams/topic.yaml",
        "title: Topic\nregion_of: regional\nnodes: {shelf: {label: Shelf}}\n",
    );
    put(&root, "pool/diagrams/skip.yaml", "source_only: true\n");
    put(
        &root,
        "pool/sections/summary.md",
        "---\nid: summary\nmain: reader\nalso: [waiting]\n---\nBody\n",
    );
    put(&root, "pool/points/observation.md", "---\nid: observation\nsections: [summary]\nclaims: {main: reader, also: [waiting]}\nsays: [survey]\nagainst: [counter]\n---\nBody\n");
    let mut exporter = Exporter::new(&root, Options::default()).unwrap();
    assert!(exporter.refresh().unwrap().published);
    let (manifest, shards) = payload(&base);
    assert_eq!(
        manifest["maps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["overview", "regional", "topic"]
    );
    assert_eq!(
        evidence(&manifest, &shards, "lit:summary").0["kind"],
        "ambiguous"
    );
    assert_eq!(
        evidence(&manifest, &shards, "lit:observation").0["kind"],
        "ambiguous"
    );
    fs::remove_file(root.join("pool/sections.yaml")).unwrap();
    fs::remove_file(root.join("pool/points.yaml")).unwrap();
    assert!(exporter.refresh().unwrap().published);
    let (manifest, shards) = payload(&base);
    let (_, summary) = evidence(&manifest, &shards, "lit:summary");
    let links = summary["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(links, ["lit:reader", "lit:waiting"]);
    let (_, observation) = evidence(&manifest, &shards, "lit:observation");
    let links = observation["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        links,
        [
            "lit:reader",
            "lit:waiting",
            "lit:summary",
            "lit:survey",
            "lit:counter"
        ]
    );
    assert!(evidence(&manifest, &shards, "lit:reader").1["incoming"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["id"] == "lit:summary"));
    let good = manifest;
    put(&root, "pool/points/observation.md", "---\nid: [bad]\n---\n");
    assert!(exporter.refresh().is_err());
    assert_eq!(payload(&base).0, good);
    fs::remove_file(root.join("pool/points/observation.md")).unwrap();
    assert!(exporter.refresh().unwrap().published);
    assert!(payload(&base).0["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["id"] != "lit:observation"));
    put(
        &root,
        "pool/diagrams/topic.yaml",
        "title: Revised topic\nregion_of: regional\n",
    );
    assert!(exporter.refresh().unwrap().published);
    let changed = payload(&base).0;
    assert_eq!(changed["maps"][2]["title"], "Revised topic");
    put(&root, "pool/diagrams/overview.yaml", "title: Duplicate\n");
    assert!(exporter.refresh().is_err());
    assert_eq!(payload(&base).0, changed);
    fs::remove_file(root.join("pool/diagrams/overview.yaml")).unwrap();
    fs::remove_file(root.join("pool/diagrams/topic.yaml")).unwrap();
    assert!(exporter.refresh().unwrap().published);
    assert_eq!(payload(&base).0["maps"].as_array().unwrap().len(), 2);
}

#[test]
fn aggregate_and_split_evidence_have_matching_links() {
    let (_temp, base, _) = synthetic();
    let root = base.join("Lantern");
    put(
        &root,
        "pool/sections.yaml",
        "summary: {title: Loan summary, main: reader, also: [waiting, reader]}\n",
    );
    put(
        &root,
        "pool/points.yaml",
        "observation: {sections: [summary], records: [survey]}\n",
    );
    let mut exporter = Exporter::new(&root, Options::default()).unwrap();
    exporter.refresh().unwrap();
    let (aggregate, shards) = payload(&base);
    let summary = evidence(&aggregate, &shards, "lit:summary").1["links"].clone();
    let point = evidence(&aggregate, &shards, "lit:observation").1["links"].clone();
    fs::remove_file(root.join("pool/sections.yaml")).unwrap();
    fs::remove_file(root.join("pool/points.yaml")).unwrap();
    put(
        &root,
        "pool/sections/summary.md",
        "---\nid: summary\ntitle: Loan summary\nmain: reader\nalso: [waiting, reader]\n---\n",
    );
    put(
        &root,
        "pool/points/observation.md",
        "---\nid: observation\nsections: [summary]\nrecords: [survey]\n---\n",
    );
    let unchanged = exporter.refresh().unwrap();
    assert!(!unchanged.published);
    assert_eq!(unchanged.written_files, 0);
    assert_eq!(payload(&base).0, aggregate);

    // Build from split inputs alone so a cached edition cannot mask missing links.
    let fresh = tempfile::tempdir().unwrap();
    let fresh_base = fresh.path().canonicalize().unwrap();
    let fresh_root = fresh_base.join("Lantern");
    fs::rename(&root, &fresh_root).unwrap();
    let mut fresh_exporter = Exporter::new(&fresh_root, Options::default()).unwrap();
    assert!(fresh_exporter.refresh().unwrap().published);
    let (split, shards) = payload(&fresh_base);
    assert_eq!(evidence(&split, &shards, "lit:summary").1["links"], summary);
    assert_eq!(
        evidence(&split, &shards, "lit:observation").1["links"],
        point
    );
}

#[test]
fn fresh_repeat_one_change_and_invalid_refresh() {
    let (_temp, base, _) = synthetic();
    #[cfg(unix)]
    let hardlinks_work = same_directory_hardlinks_work(&base);
    let root = base.join("Lantern");
    let records = (0..1000)
        .map(|i| format!("- id: atlas-{i:04}\n  src: ledger\n  about: Loan {i}\n"))
        .collect::<String>();
    put(&root, "pool/records/atlas.yaml", &records);
    let mut exporter = Exporter::new(&root, Options::default()).unwrap();
    let fresh = exporter.refresh().unwrap();
    assert!(fresh.published);
    assert_eq!(fresh.changed_files, fresh.written_files);
    let (manifest, old_shards) = payload(&base);
    let repeat = exporter.refresh().unwrap();
    let repeated_process = Exporter::new(&root, Options::default())
        .unwrap()
        .refresh()
        .unwrap();
    for result in [&repeat, &repeated_process] {
        assert!(!result.published);
        assert_eq!(result.generation, fresh.generation);
        assert_eq!(result.written_files, 0);
        assert_eq!(result.changed_files, 0);
    }
    put(
        &root,
        "pool/records/atlas.yaml",
        &records.replace("Loan 123\n", "Updated loan 123\n"),
    );
    let changed = exporter.refresh().unwrap();
    assert!(changed.published);
    assert_ne!(changed.generation, fresh.generation);
    assert_eq!(changed.changed_files, 2);
    #[cfg(unix)]
    if hardlinks_work {
        assert_eq!(changed.reused_details, 1004);
    } else {
        assert_eq!(changed.reused_details, 0);
        assert_eq!(changed.written_files, shard_file_count(&old_shards) + 1);
    }
    let (current, new_shards) = payload(&base);
    #[cfg(unix)]
    if !hardlinks_work {
        assert!(old_shards.is_dir());
        for (ordinal, entry) in manifest["entries"].as_array().unwrap().iter().enumerate() {
            if entry["id"] == "atlas-0123" { continue; }
            let name = format!("{}/{ordinal}.json", ordinal / 100);
            assert_eq!(fs::read(old_shards.join(&name)).unwrap(), fs::read(new_shards.join(name)).unwrap());
        }
    }
    assert_eq!(
        detail(&manifest, &old_shards, "record", "atlas-0123")["record"]["about"],
        "Loan 123"
    );
    assert_eq!(
        detail(&current, &new_shards, "record", "atlas-0123")["record"]["about"],
        "Updated loan 123"
    );

    put(&root, "pool/records/atlas.yaml", "- id: [invalid]\n");
    assert!(exporter.refresh().is_err());
    assert_eq!(payload(&base).0, current);
    assert_eq!(
        fs::read_dir(&base)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|dir| dir
                .file_name()
                .to_string_lossy()
                .starts_with("Lantern.literature-"))
            .count(),
        2
    );
    put(&root, "pool/records/atlas.yaml", &records);
    assert!(exporter.refresh().unwrap().published);
    for (phase, report) in [
        ("fresh", fresh),
        ("watch-repeat", repeat),
        ("fresh-process-repeat", repeated_process),
        ("one-change", changed),
    ] {
        println!(
            "{phase}: {} ms, {} changed, {} written, {} reused",
            report.elapsed_ms, report.changed_files, report.written_files, report.reused_details
        );
    }
}

#[test]
fn manifest_overflow_preserves_the_published_edition() {
    let (_temp, base, _) = synthetic();
    let root = base.join("Lantern");
    let mut exporter = Exporter::new(&root, Options::default()).unwrap();
    exporter.refresh().unwrap();
    let (before, shards) = payload(&base);
    let previous_record = detail(&before, &shards, "record", "survey");
    let config = format!(
        "[project]\ntitle = '{}'\n",
        "x".repeat(4 * 1024 * 1024 - 32)
    );
    put(&root, "harness.toml", &config);

    let error = exporter.refresh().unwrap_err();
    assert!(
        error
            .to_string()
            .contains("literature v1 manifest exceeds the 4 MiB size limit"),
        "{error:#}"
    );
    assert_eq!(payload(&base), (before.clone(), shards.clone()));
    assert_eq!(
        detail(&before, &shards, "record", "survey"),
        previous_record
    );
}

#[test]
fn compatibility_fields_order_review_and_reverse_evidence() {
    let (_temp, base, options) = synthetic();
    let root = base.join("Lantern");
    let first = Exporter::new(&root, options).unwrap().refresh().unwrap();
    assert!(first.published);
    let (index, shards) = payload(&base);
    assert_eq!(index["title"], "灯台図書館");
    assert_eq!(
        index["facets"][0]["values"],
        json!(["記録簿", "catalogue", "タグなし"])
    );
    assert_eq!(index["entries"][0]["title"], "巡回図書館の利用。");
    assert_eq!(index["entries"][0]["class"], "conflict");
    assert_eq!(index["entries"][0]["review"], Value::Null);
    assert_eq!(index["entries"][0]["tags"], json!([[0, 0]]));
    assert_eq!(index["entries"][1]["class"], "gap");
    let entries = index["entries"].as_array().unwrap();
    assert_eq!(
        entries[0]["search"],
        "system: 週末 lending survey counter absent ledger"
    );
    assert_eq!(entries[1]["search"], "medium: catalogue");
    assert_eq!(entries[2]["search"], "bookmobile");
    assert_eq!(entries[3]["search"], "ledger");
    assert_eq!(entries[4]["search"], "ledger page: 4 supports 週末");
    let claim = detail(&index, &shards, "claim", "reader");
    assert_eq!(claim["groups"]["against"][0]["group_conditions"], "平日");
    assert_eq!(claim["groups"]["context"][0]["missing"], true);
    assert_eq!(
        claim["searches"][0],
        json!({"id": "screening", "date": "2025-03-10", "hits": "12", "screened": "8"})
    );
    let survey = detail(&index, &shards, "record", "survey");
    assert_eq!(survey["record"]["comparisons"], "control: fixed library");
    assert_eq!(survey["record"]["file"], "pool/records/reading.yml");
    assert_eq!(
        survey["record"]["source_info"]["originals"],
        json!(["originals/reading.txt"])
    );
    assert_eq!(survey["record"]["source_info"]["license"], "CC0");
    assert_eq!(index["maps"].as_array().unwrap().len(), 2);
    assert_eq!(index["maps"][0]["id"], "overview");
    let map = read(shards.join("maps-0.json"));
    assert_eq!(map["nodes"][1]["xy"], Value::Null);
    assert_eq!(map["edges"][0]["evidence"], json!(["survey"]));
    let route = read(shards.join("routes-0.json"));
    assert_eq!(route["generation"], index["generation"]);
    assert_eq!(route["sections"][0]["id"], "z");
    assert_eq!(route["sections"][1]["id"], "a");
    assert_eq!(route["sections"][0]["claims"], json!(["reader", "waiting"]));
    let (chapter, links) = evidence(&index, &shards, "writing:chapter");
    assert_eq!(
        chapter["path"],
        "Books/Demo/Manuscript/cards/chapter/first.md"
    );
    assert_eq!(chapter["impacted"], true);
    assert_eq!(
        links["links"],
        json!([
            {"id": "method:estimate", "status": "changed"},
            {"id": "lit:reader", "status": "unanchored"},
            {"id": "other:absent", "status": "unsupported"},
            {"id": "reader", "status": "unsupported"},
        ])
    );
    assert_eq!(
        evidence(&index, &shards, "method:estimate").1["links"],
        json!([
            {"id": "method:unknown", "status": "missing"},
            {"id": "method:duplicate", "status": "ambiguous"},
            {"id": "method:unverified", "status": "unknown"},
            {"id": "method:listed", "status": "changed"},
            {"id": "lit:survey", "status": "changed"},
            {"id": "writing:chapter", "status": "unanchored"},
        ])
    );
    assert_eq!(
        evidence(&index, &shards, "lit:loan.z").1["links"][0]["status"],
        "changed"
    );
    assert_eq!(
        evidence(&index, &shards, "lit:screening").1["incoming"][0]["id"],
        "lit:reader"
    );
    assert!(evidence(&index, &shards, "lit:survey").1["incoming"]
        .as_array()
        .unwrap()
        .iter()
        .any(|link| link["id"] == "method:estimate" && link["status"] == "changed"));
    assert!(!index.to_string().contains("not-imported"));
    assert!(!index.to_string().contains("method:escape"));
    for value in [index, claim, survey, route] {
        assert!(!value.to_string().contains("Do not export this query"));
        assert!(!value.to_string().contains("Manuscript body only"));
    }
}

#[test]
fn source_record_atlas_via_cli_with_empty_path() {
    let (_temp, base, _) = synthetic();
    let root = base.join("Lantern");
    fs::remove_dir_all(root.join("pool/claims")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .env("PATH", "")
        .current_dir(&base)
        .args(["--root", "Lantern", "literature", "export"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let (index, _) = payload(&base);
    assert_eq!(
        index["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["source", "record", "record"]
    );
}

#[test]
fn approved_fingerprint_changes_review_basis_independently_of_class() {
    let (_temp, base, options) = synthetic();
    let root = base.join("Lantern");
    let path = "pool/claims/reader.md";
    let text = fs::read_to_string(root.join(path))
        .unwrap()
        .replace("context: [absent]\n", "");
    put(&root, path, &text);
    let comparison = Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .current_dir(&base)
        .env("PATH", "")
        .args(["--root", "Lantern", "literature", "compare", "--json"])
        .output()
        .unwrap();
    let comparison: Value = serde_json::from_slice(&comparison.stdout).unwrap();
    let mut basis = comparison["claims"]["reader"]["basis"].clone();
    basis["method:estimate"] = json!("abcdef02");
    put(
        &root,
        "pool/reviews.yaml",
        &json!({"reader": {"result": "findings", "basis": basis}}).to_string(),
    );

    let mut exporter = Exporter::new(&root, options).unwrap();
    exporter.refresh().unwrap();
    let (index, _) = payload(&base);
    assert_eq!(index["entries"][0]["review"], "findings");
    assert_eq!(index["entries"][0]["class"], "conflict");
    put(
        &base,
        "Books/Demo/fingerprints.json",
        r#"{"estimate":"abcdef03","listed":"new"}"#,
    );
    exporter.refresh().unwrap();
    let (updated, _) = payload(&base);
    assert_eq!(updated["entries"][0]["review"], "stale");
    assert_eq!(updated["entries"][0]["class"], "conflict");
    put(
        &base,
        "Books/Demo/fingerprints.json",
        r#"{"estimate":"abcdef03","estimate":"abcdef04"}"#,
    );
    assert!(exporter.refresh().is_err());
    assert_eq!(payload(&base).0, updated);
}

#[test]
fn unmanaged_destination_and_out_of_scope_inputs_are_preserved() {
    let (_temp, base, _) = synthetic();
    let root = base.join("Lantern");
    put(&base, "Lantern.fuzukue-literature.json", "User document");
    let mut exporter = Exporter::new(&root, Options::default()).unwrap();
    assert!(exporter.refresh().is_err());
    assert_eq!(
        fs::read_to_string(base.join("Lantern.fuzukue-literature.json")).unwrap(),
        "User document"
    );
    fs::remove_file(base.join("Lantern.fuzukue-literature.json")).unwrap();
    for path in [
        "../Books",
        "Lantern",
        "Books/Demo/pool/local",
        "Books/Demo/pool",
    ] {
        let options = Options {
            corpora: vec![
                (CorpusKind::Method, "method".into(), "Books/Demo".into()),
                (CorpusKind::Writing, "writing".into(), path.into()),
            ],
            ..Options::default()
        };
        assert!(
            Exporter::new(&root, options).unwrap().refresh().is_err(),
            "{path}"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(base.join("Books/Demo"), base.join("Alias")).unwrap();
        let options = Options {
            corpora: vec![(CorpusKind::Method, "method".into(), "Alias".into())],
            ..Options::default()
        };
        assert!(Exporter::new(&root, options).unwrap().refresh().is_err());
        symlink(
            base.join("outside.txt"),
            base.join("Lantern.fuzukue-literature.json"),
        )
        .unwrap();
        assert!(exporter.refresh().is_err());
        assert_eq!(
            fs::read_to_string(base.join("outside.txt")).unwrap(),
            "Synthetic boundary sentinel.\n"
        );
    }
}
