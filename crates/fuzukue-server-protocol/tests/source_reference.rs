use fuzukue_server_protocol::source_reference::{
    SourceKind, SourceLocator, SourceReference, SourceRevision,
};
use serde_json::json;

#[test]
fn reference_wire_round_trip_and_version_bounds() {
    let reference = SourceReference::new(
        "harbor".into(),
        "reading".into(),
        SourceKind::Text,
        SourceRevision::from_bytes(b"abc"),
        SourceLocator::Utf8Span { start: 0, end: 3 },
        Some("abc".into()),
    )
    .unwrap();
    let value = serde_json::to_value(&reference).unwrap();
    assert_eq!(value["version"], 1);
    assert_eq!(
        value["revision"],
        SourceRevision::from_bytes(b"abc").as_str()
    );
    assert_eq!(
        serde_json::from_value::<SourceReference>(value.clone()).unwrap(),
        reference
    );
    for (key, invalid) in [
        ("version", json!(2)),
        ("scope", json!("a/b")),
        ("source", json!("x".repeat(257))),
        ("revision", json!("bad")),
        ("excerpt", json!("x".repeat(1025))),
        ("locator", json!({"type":"utf8_span","start":3,"end":1})),
        (
            "locator",
            json!({"type":"utf8_span","start":0,"end":1,"private_path":"dummy"}),
        ),
        ("kind", json!("pdf")),
        ("path", json!("unexpected")),
    ] {
        let mut invalid_reference = value.clone();
        invalid_reference[key] = invalid;
        assert!(
            serde_json::from_value::<SourceReference>(invalid_reference).is_err(),
            "{key}"
        );
    }
}

#[test]
fn utf8_selection_in_the_guide() {
    let saved = "A図B";
    let selection = SourceReference::new(
        "harbor".into(),
        "note".into(),
        SourceKind::Text,
        SourceRevision::from_bytes(saved.as_bytes()),
        SourceLocator::Utf8Span { start: 1, end: 4 },
        None,
    )
    .unwrap();
    assert_eq!(selection.locator().utf8_selection(saved), Some("図"));
    assert_ne!(
        selection.revision(),
        &SourceRevision::from_bytes("A図C".as_bytes())
    );
    assert_eq!(
        SourceLocator::Utf8Span { start: 1, end: 2 }.utf8_selection(saved),
        None
    );
}

#[test]
fn pdf_location_requires_a_real_rectangle_and_one_based_page() {
    let mut value = json!({
        "version": 1, "scope": "harbor", "source": "map", "kind": "pdf",
        "revision": SourceRevision::from_bytes(b"map"),
        "locator": {"type":"pdf_page", "page":1,
            "region":{"left":0.1, "top":0.2, "right":0.8, "bottom":1.0}}
    });
    let reference: SourceReference = serde_json::from_value(value.clone()).unwrap();
    let encoded = serde_json::to_vec(&reference).unwrap();
    assert_eq!(
        serde_json::from_slice::<SourceReference>(&encoded).unwrap(),
        reference
    );
    for (field, wrong) in [
        ("left", 0.8),
        ("top", 1.0),
        ("bottom", 1.1),
        ("right", -0.1),
    ] {
        let mut invalid = value.clone();
        invalid["locator"]["region"][field] = json!(wrong);
        assert!(serde_json::from_value::<SourceReference>(invalid).is_err());
    }
    value["locator"]["page"] = json!(0);
    assert!(serde_json::from_value::<SourceReference>(value).is_err());
}

#[test]
fn slide_excerpt_needs_an_item_and_a_matching_source_kind() {
    let mut value = json!({
        "version": 1, "scope": "harbor", "source": "lesson", "kind": "slide",
        "revision": SourceRevision::from_bytes(b"lesson"),
        "locator": {"type":"slide","id":"one"}, "excerpt": "tide"
    });
    assert!(serde_json::from_value::<SourceReference>(value.clone()).is_err());
    value["locator"]["item"] = json!("title");
    let reference: SourceReference = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(reference.excerpt(), Some("tide"));
    value["kind"] = json!("study");
    assert!(serde_json::from_value::<SourceReference>(value).is_err());
}
