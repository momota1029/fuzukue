use super::model::*;
use serde_json::json;

#[test]
fn method_workspace_traces_card_and_manuscript_to_literature_and_back() {
    let generation = "a".repeat(32);
    let index = Index::parse(&json!({
        "format": "fuzukue-literature", "version": 1, "generation": generation,
        "evidence": [
            {"id": "lit:lantern", "kind": "claim", "entry": 0},
            {"id": "method:measure", "kind": "method", "path": "Method/pool/toy/measure.md"},
            {"id": "writing:chapter", "kind": "writing", "path": "Method/Paper/cards/draft/chapter.md"}
        ]
    }).to_string()).unwrap();
    let base = "/synthetic/collection";
    let manifest = format!("{base}/Literature.fuzukue-literature.json");
    assert_eq!(
        index.sidecar(&manifest, 0).unwrap(),
        format!("{base}/Literature.literature-{generation}/evidence-0.json")
    );

    for (path, id, node, status) in [
        (
            "Method/pool/toy/measure.md",
            "measure",
            "method:measure",
            "changed",
        ),
        (
            "Method/Paper/cards/draft/chapter.md",
            "chapter",
            "writing:chapter",
            "current",
        ),
    ] {
        let path = join(base, path);
        let source = Source::of(&path).unwrap();
        assert!(source.evidence_bases(true).contains(&base));
        let origin = index.by_path(base, &path, id).unwrap();
        assert!(index.by_path(base, &path, "other-id").is_none());
        let outbound = Links::parse(&json!({
            "id": node, "generation": generation, "incoming": [],
            "links": [{"id": "lit:lantern", "status": status}, {"id": "lit:missing-record", "status": "missing"}]
        }).to_string(), &index, origin).unwrap();
        assert_eq!(outbound.links[1].status, Status::Missing);
        assert_eq!(index.by_id(&outbound.links[1].id), None);
        let target = index.by_id(&outbound.links[0].id).unwrap();
        let inbound = Links::parse(&json!({
            "id": "lit:lantern", "generation": generation, "links": [],
            "incoming": [{"id": "method:measure", "status": "changed"}, {"id": "writing:chapter", "status": "current"}]
        }).to_string(), &index, target).unwrap();
        let reverse = inbound
            .incoming
            .iter()
            .find(|link| link.id == node)
            .unwrap();
        assert_eq!(reverse.status, outbound.links[0].status);
        let back = index.by_id(&reverse.id).unwrap();
        assert_eq!(back, origin);
        assert_eq!(
            index.evidence[back].imported_path(base).as_deref(),
            Some(path.as_str())
        );
    }
}

#[test]
fn method_workspace_rejects_stale_sidecars_and_unscoped_links() {
    let generation = "a".repeat(32);
    let index = Index::parse(&json!({
        "format": "fuzukue-literature", "version": 1, "generation": generation,
        "evidence": [
            {"id": "method:measure", "kind": "method", "path": "../Method/pool/toy/measure.md"},
            {"id": "writing:chapter", "kind": "writing", "path": "/Paper/cards/draft/chapter.md"}
        ]
    }).to_string()).unwrap();
    assert!(index
        .evidence
        .iter()
        .all(|node| node.imported_path("/synthetic").is_none()));
    for (id, epoch) in [
        ("method:measure", "b".repeat(32)),
        ("writing:chapter", generation),
    ] {
        assert!(Links::parse(
            &json!({
                "id": id, "generation": epoch, "links": [], "incoming": []
            })
            .to_string(),
            &index,
            0
        )
        .is_err());
    }
}

#[test]
fn method_workspace_selects_the_same_edition_paths_as_the_native_reader() {
    assert_eq!(
        Edition::configured("language = 'ja'")
            .unwrap()
            .directory("toy"),
        "out/toy-route-only"
    );
    assert_eq!(
        Edition::configured("[reader]\ntranslation = 'paper.yaml'")
            .unwrap()
            .directory("toy"),
        "out/toy-reader"
    );
    assert_eq!(
        Edition::configured("[reader]\ntranslation = false").unwrap(),
        Edition::Full
    );
    assert!(Edition::configured("reader = false").is_err());
    assert!(matches!(
        Source::of("route/toy/route.yaml"),
        Some(Source::Route("", "toy"))
    ));
    assert!(matches!(
        Source::of("/route/toy/route.yaml"),
        Some(Source::Route("/", "toy"))
    ));
    assert!(matches!(
        Source::of("C:/route/toy/route.yaml"),
        Some(Source::Route("C:/", "toy"))
    ));
}

#[test]
fn method_workspace_requires_saved_execution_record_with_matching_id() {
    let text = r#"{"id":"toy-run","exit":1,"date":"2026-01-01T00:00:00Z"}"#;
    let run = RecordedRun::parse(text, "toy-run").unwrap();
    assert_eq!(run.exit, 1);
    assert_eq!(run.date, "2026-01-01T00:00:00Z");
    assert!(RecordedRun::parse(text, "other-run").is_err());
    assert!(RecordedRun::parse(r#"{"id":"toy-run","status":"checked"}"#, "toy-run").is_err());
}
