use fuzukue_server_protocol::{negotiation::*, FileChunk, PdfRevision, Request, Response};
use serde_json::json;

#[test]
fn both_artifacts_determine_the_pdf_revision() {
    let build = PdfRevision::from_build(b"pdf", b"sync");
    assert_ne!(build, PdfRevision::from_build(b"pdf", b"new sync"));
    assert_ne!(build, PdfRevision::from_build(b"new pdf", b"sync"));
    let mut chunk = json!({"revision": build.pdf_sha256, "size": 3, "offset": 0,
        "media_type":"application/pdf", "data":"cGRm"});
    let legacy: FileChunk = serde_json::from_value(chunk.clone()).unwrap();
    assert_eq!(legacy.pdf_revision, None);
    assert_eq!(serde_json::to_value(legacy).unwrap(), chunk);
    chunk["pdf_revision"] = json!(build);
    let current: FileChunk = serde_json::from_value(chunk.clone()).unwrap();
    assert_eq!(current.pdf_revision, Some(build));
    assert_eq!(serde_json::to_value(current).unwrap(), chunk);
    chunk["pdf_revision"]["synctex_sha256"] = json!("invalid");
    assert!(serde_json::from_value::<FileChunk>(chunk).is_err());
}

#[test]
fn writing_requests_and_replies_round_trip() {
    let build = PdfRevision::from_build(b"pdf", b"sync");
    for (capability, frame) in [
        (
            SYNCTEX_NAVIGATION,
            json!({"op":"locate_pdf","document":"pdf","pdf_revision":build,
            "page":0,"x":0.25,"y":0.75}),
        ),
        (
            SYNCTEX_NAVIGATION,
            json!({"op":"locate_source_in_pdf","document":"pdf","pdf_revision":build,
            "file":"章.tex","line":1,"column":4}),
        ),
        (
            SYNCTEX_NAVIGATION,
            json!({"op":"locate_source_in_pdf","document":"pdf","pdf_revision":build,
            "file":"章.tex","line":2}),
        ),
        (
            CITATIONS,
            json!({"op":"search_citations","document":"root","query":"著者","limit":12}),
        ),
        (
            CITATION_LOCATIONS,
            json!({"op":"list_citation_locations","document":"root","key":"a","bib_file":"refs.bib","offset":0}),
        ),
        (
            CITATION_LITERATURE,
            json!({"op":"list_citation_literature","document":"root","key":"a","bib_file":"refs.bib","offset":0}),
        ),
        (CITATIONS, json!({"op":"check_citations","document":"root"})),
    ] {
        let request: Request = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(request.writing_capability(), Some(capability));
        assert_eq!(serde_json::to_value(request).unwrap(), frame);
    }
    for frame in [
        json!({"type":"pdf_source_location","file":"章.tex","line":1,"column":4,
            "card":{"id":"theorem","part":"proof"},"stale":false}),
        json!({"type":"pdf_source_location","file":"章.tex","line":2,"stale":true}),
        json!({"type":"source_pdf_location","page":0,"x":0.25,"y":0.5,
            "width":0.125,"height":0.25,"stale":false}),
        json!({"type":"source_pdf_location","page":2,"x":0.0,"y":1.0,"stale":true}),
        json!({"type":"citation_matches","matches":[{"key":"a","title":"題","authors":["A","B"],
            "year":"2026a","bib_file":"refs.bib","span":{"start":0,"end":44}}]}),
        json!({"type":"citation_literature","revision":"rev","items":[
            {"kind":"claim","id":"cl","statement":"Text","role":"null","record":"r","source":"s",
            "matched_by":"bibkey","location":null,"record_release":"1","source_release":"2",
            "review":{"reviewer":null,"date":"2026-05-01","result":"pass","report":"123456789abc"}},
            {"kind":"correspondence","group":"pair","members":["paper/p1","translation/p2"]}],
            "issues":[{"kind":"invalid_pool","path":"pool/claims/b.md"}],"next_offset":2}),
        json!({"type":"citation_literature","revision":"rev","items":[],"issues":[],
            "review_needed":[{"kind":"claim","id":"cl","classification":"conflict",
                "target":{"file":"pool/claims/cl.md","line":7,"column":1,"preview":"Text",
                    "listed":false,"range":{"start":34,"end":38},"revision":"source"}},
                {"kind":"search","id":"s","revision":"search","counts":{
                    "hits":2,"screened":2,"included":1,"excluded":1,
                    "duplicates":0,"outside":0,"stale":false}}]}),
        json!({"type":"citation_locations","root":"main.tex","definitions":["refs.bib"],
            "locations":[{"file":"part.tex","line":3,"column":4,"preview":"example","listed":false,
            "revision":"rev","range":{"start":8,"end":9}}]}),
        json!({"type":"citation_diagnostics",
            "undefined":[{"key":"b","file":"章.tex","range":{"start":3,"end":4}}],
            "unused":[{"key":"c","bib_file":"refs.bib","range":{"start":7,"end":8}}]}),
        json!({"type":"citation_diagnostics",
            "undefined":[{"key":"b","file":"章.tex","range":{"start":3,"end":4},"line":1,"column":2}],
            "unused":[{"key":"c","bib_file":"refs.bib","range":{"start":7,"end":8},"line":1}]}),
    ] {
        let response: Response = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(response).unwrap(), frame);
    }
}

#[test]
fn reject_invalid_page_fractions_and_pdf_only_revisions() {
    use fuzukue_server_protocol::PageFraction;
    assert!(PageFraction::try_from(f32::NAN).is_err());
    for fraction in [-0.01, 1.01] {
        assert!(serde_json::from_value::<PageFraction>(json!(fraction)).is_err());
    }
    let pdf = PdfRevision::from_build(b"pdf", b"sync").pdf_sha256;
    assert!(serde_json::from_value::<Request>(json!({
        "op":"locate_pdf","document":"pdf","pdf_revision":pdf,"page":0,"x":0.0,"y":0.0
    }))
    .is_err());
}

#[test]
fn writing_requires_v3_and_negotiates_each_feature_independently() {
    let both = Hello::local(&[
        SYNCTEX_NAVIGATION,
        CITATIONS,
        CITATION_LOCATIONS,
        CITATION_LITERATURE,
        FILE_STREAM,
    ]);
    for capability in [SYNCTEX_NAVIGATION, CITATIONS, CITATION_LOCATIONS, CITATION_LITERATURE] {
        let peer = Hello::local(&[capability]);
        let ack = both.negotiate(&peer).unwrap();
        assert!(peer.accepts(&ack));
        assert_eq!(ack.enabled_capabilities, [capability]);
        assert!(ack.writing().supports(capability));
    }
    let previous = Hello::local(&[CITATIONS]);
    let old = both.negotiate(&previous).unwrap().writing();
    assert!(old.citations && !old.citation_locations && !old.citation_literature);
    let ack = both.negotiate(&both).unwrap();
    assert!(ack.writing().synctex_navigation && ack.writing().citations);
    let v2 = Hello {
        protocol_current: 2,
        protocol_max: 2,
        ..both.clone()
    };
    let mut ack = both.negotiate(&v2).unwrap();
    assert_eq!(ack.enabled_capabilities, [FILE_STREAM]);
    assert!(v2.accepts(&ack));
    ack.enabled_capabilities.push(CITATIONS.into());
    assert!(!v2.accepts(&ack));

    let local = Hello::local(&[]).with_writing();
    assert_eq!(local.clone().with_writing(), local);
    let enabled = local.negotiate(&both).unwrap().writing();
    assert_eq!(
        enabled.synctex_navigation,
        fuzukue_server_protocol::synctex_navigation::IMPLEMENTED
    );
    assert_eq!(
        enabled.citations,
        fuzukue_server_protocol::citations::IMPLEMENTED
    );
    assert_eq!(
        both.negotiate(&Hello::local(&[])).unwrap().writing(),
        WritingCapabilities::default()
    );
}

#[test]
fn conflict_bytes_require_both_peers_and_legacy_receipts_round_trip() {
    use fuzukue_server_protocol::{DocumentSnapshot, DocumentWriteOutcome};

    let current = Hello::local(&[]).with_writing();
    let old = Hello::local(&[DOCUMENT_EVENTS]);
    let snapshot = DocumentSnapshot::new("external".into());
    let legacy = json!({"status":"revision_changed", "current_revision":snapshot.revision});
    let decoded: DocumentWriteOutcome = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), legacy);
    let conflict = DocumentWriteOutcome::RevisionChanged {
        current_revision: snapshot.revision,
        latest: Some(snapshot.text),
    };
    for ack in [current.negotiate(&old), old.negotiate(&current)] {
        let outcome = conflict.clone().for_peer(ack.unwrap().writing());
        assert_eq!(serde_json::to_value(outcome).unwrap(), legacy);
    }
    let both = current.negotiate(&current).unwrap();
    assert_eq!(conflict.clone().for_peer(both.writing()), conflict);
    assert_eq!(
        serde_json::to_value(conflict).unwrap()["latest"],
        "external"
    );
}
