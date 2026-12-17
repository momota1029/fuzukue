use fuzukue_server_protocol::{
    source_reference::{
        PdfRegion, SourceId, SourceLocation, SourceReference, Utf8Span,
        MAX_SOURCE_REFERENCE_JSON_BYTES,
    },
    PageFraction,
};
use serde_json::{json, Value};

const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn frame(location: Value) -> Value {
    json!({
        "version": 1, "scope": "project_A", "source": "doc-2",
        "sha256": ABC_SHA256, "location": location
    })
}

fn assert_rejected(value: Value) {
    let json = serde_json::to_vec(&value).unwrap();
    assert!(SourceReference::decode(&json).is_err(), "{value}");
    assert!(
        serde_json::from_value::<SourceReference>(value.clone()).is_err(),
        "{value}"
    );
}

fn text(start: u32, end: u32) -> SourceLocation {
    SourceLocation::Utf8Span {
        bytes: [start, end].try_into().unwrap(),
    }
}

#[test]
fn wire_format_pins_one_selection_without_content_or_authority() {
    let page = 1.try_into().unwrap();
    let slide = SourceId::try_from("slide_A".to_owned()).unwrap();
    let item = SourceId::try_from("item-2".to_owned()).unwrap();
    for (location, expected) in [
        (
            SourceLocation::PdfPage { page },
            json!({"kind":"pdf_page","page":1}),
        ),
        (
            SourceLocation::PdfRegion {
                page,
                bounds: PdfRegion::from_pdf_rect([0., 0., 4., 8.], 0, [1., 0., 4., 4.]).unwrap(),
            },
            json!({"kind":"pdf_region","page":1,"bounds":[0.25,0.5,1.0,1.0]}),
        ),
        (text(0, 2), json!({"kind":"utf8_span","bytes":[0,2]})),
        (
            SourceLocation::StudySection {
                section: SourceId::try_from("sec_A".to_owned()).unwrap(),
            },
            json!({"kind":"study_section","section":"sec_A"}),
        ),
        (
            SourceLocation::Slide {
                slide: slide.clone(),
            },
            json!({"kind":"slide","slide":"slide_A"}),
        ),
        (
            SourceLocation::SlideItem { slide, item },
            json!({"kind":"slide_item","slide":"slide_A","item":"item-2"}),
        ),
    ] {
        let reference =
            SourceReference::new("project_A", "doc-2", b"abc", location.clone()).unwrap();
        assert_eq!(serde_json::to_value(&reference).unwrap(), frame(expected));
        let bytes = serde_json::to_vec(&reference).unwrap();
        let decoded = SourceReference::decode(&bytes).unwrap();
        assert_eq!(decoded, reference);
        assert_eq!(decoded.scope(), "project_A");
        assert_eq!(decoded.source(), "doc-2");
        assert_eq!(decoded.sha256(), ABC_SHA256);
        assert_eq!(decoded.location(), &location);
        assert!(decoded.matches_revision(b"abc"));
        assert!(!decoded.matches_revision(b"abd"));
    }
}

#[test]
fn opaque_tokens_are_bounded_and_scoped_on_both_paths() {
    let at_limit = "r".repeat(128);
    let first = SourceReference::new(&at_limit, "key", b"abc", text(0, 1)).unwrap();
    let other = SourceReference::new("other", "key", b"abc", text(0, 1)).unwrap();
    assert_ne!(first, other);
    assert_eq!(first.sha256(), other.sha256());
    assert_eq!(
        SourceReference::decode(&serde_json::to_vec(&first).unwrap()).unwrap(),
        first
    );

    for bad in [
        "",
        ".",
        "..",
        "/etc",
        "../a",
        r"C:\a",
        "a:b",
        "file://a",
        "a b",
        "a\0b",
        "a\nb",
        "％",
        "名",
        &"x".repeat(129),
    ] {
        assert!(SourceId::try_from(bad.to_owned()).is_err());
        assert!(SourceReference::new(bad, "key", b"abc", text(0, 1)).is_err());
        assert!(SourceReference::new("scope", bad, b"abc", text(0, 1)).is_err());
        for key in ["scope", "source"] {
            let mut value = serde_json::to_value(&first).unwrap();
            value[key] = json!(bad);
            assert_rejected(value);
        }
        assert_rejected(frame(json!({"kind":"study_section","section":bad})));
        assert_rejected(frame(json!({"kind":"slide","slide":bad})));
        assert_rejected(frame(json!({"kind":"slide_item","slide":"s","item":bad})));
    }
}

#[test]
fn utf8_requires_whole_scalars_and_the_same_unmodified_saved_bytes() {
    let saved = "x本🦀\r\ny".as_bytes();
    let reference = SourceReference::new("scope", "source", saved, text(1, 8)).unwrap();
    let encoded = serde_json::to_vec(&reference).unwrap();
    let decoded = SourceReference::decode(&encoded).unwrap();
    assert_eq!(decoded.utf8_selection(saved), Some("本🦀"));
    assert_eq!(decoded.utf8_selection("x本🦀\ny".as_bytes()), None);
    assert_eq!(decoded.utf8_selection("x本🦀\r\nz".as_bytes()), None);
    assert_eq!(
        SourceReference::new("s", "d", saved, text(8, 11))
            .unwrap()
            .utf8_selection(saved),
        Some("\r\ny")
    );
    assert!(SourceReference::new("s", "d", b"x\xff", text(0, 1)).is_err());
    // A sender can claim a text location for a binary artifact whose digest matches.
    let binary = b"x\xff";
    let mut wire = frame(json!({"kind":"utf8_span","bytes":[0,1]}));
    wire["sha256"] =
        json!(fuzukue_server_protocol::PdfRevision::from_build(binary, b"").pdf_sha256);
    let received = SourceReference::decode(&serde_json::to_vec(&wire).unwrap()).unwrap();
    assert!(received.matches_revision(binary));
    assert_eq!(received.utf8_selection(binary), None);

    for (start, end) in [(2, 8), (1, 3), (1, 7), (5, 8), (0, 12), (11, u32::MAX)] {
        assert!(SourceReference::new("s", "d", saved, text(start, end)).is_err());
        // Deserialization can only validate shape. Recheck against the very same bytes.
        let mut wire = serde_json::to_value(&reference).unwrap();
        wire["location"]["bytes"] = json!([start, end]);
        let received = SourceReference::decode(&serde_json::to_vec(&wire).unwrap()).unwrap();
        assert!(received.matches_revision(saved));
        assert_eq!(received.utf8_selection(saved), None);
    }
    for pair in [[1, 1], [7, 2]] {
        assert!(Utf8Span::try_from(pair).is_err());
        assert_rejected(frame(json!({"kind":"utf8_span","bytes":pair})));
    }
}

#[test]
fn rotated_offset_crop_box_uses_its_own_axes_and_origin() {
    // 400 × 200 points, lower left at (20, -10). The selection occupies
    // x = 1/8 .. 1/2 and y = 1/4 .. 1 measured upwards before page rotation.
    let crop = [20., -10., 420., 190.];
    let selection = [70., 40., 220., 190.];
    for (rotation, expected) in [
        (0, [0.125, 0., 0.5, 0.75]),
        (90, [0.25, 0.125, 1., 0.5]),
        (180, [0.5, 0.25, 0.875, 1.]),
        (270, [0., 0.5, 0.75, 0.875]),
        (-90, [0., 0.5, 0.75, 0.875]),
    ] {
        let bounds = PdfRegion::from_pdf_rect(crop, rotation, selection).unwrap();
        let location = SourceLocation::PdfRegion {
            page: 3.try_into().unwrap(),
            bounds,
        };
        let source = SourceReference::new("s", "d", b"pdf", location).unwrap();
        let parsed = SourceReference::decode(&serde_json::to_vec(&source).unwrap()).unwrap();
        let SourceLocation::PdfRegion { bounds, .. } = parsed.location() else {
            panic!()
        };
        assert_eq!(bounds.edges().map(f32::from), expected);
        assert_eq!(parsed.utf8_selection(b"pdf"), None);
    }
    let full = PdfRegion::from_pdf_rect(crop, 90, crop).unwrap();
    assert_eq!(full.edges().map(f32::from), [0., 0., 1., 1.]);
    assert!(PdfRegion::from_pdf_rect(crop, 45, selection).is_err());
    assert!(PdfRegion::from_pdf_rect(crop, 0, [19., 0., 40., 20.]).is_err());
    assert!(PdfRegion::from_pdf_rect(crop, 0, [20., 0., 40., f64::NAN]).is_err());
    assert!(PdfRegion::from_pdf_rect([0.; 4], 0, selection).is_err());
    assert!(PdfRegion::from_pdf_rect([0., 0., f64::INFINITY, 300.], 0, selection).is_err());
}

#[test]
fn rejects_empty_inverted_and_out_of_page_rectangles() {
    for edges in [
        [0.5, 0., 0.5, 1.],
        [0., 0.4, 1., 0.4],
        [1., 0., 0., 1.],
        [0., 0.9, 1., 0.1],
    ] {
        let fractions = edges.map(|v| PageFraction::try_from(v).unwrap());
        assert!(PdfRegion::try_from(fractions).is_err());
        assert_rejected(frame(json!({"kind":"pdf_region","page":1,"bounds":edges})));
    }
    for bounds in [
        json!([-0.1, 0, 1, 1]),
        json!([0, 0, 1.1, 1]),
        // Narrowing to f32 first would round these to valid endpoints.
        json!([0, 0, 1.00000001, 1]),
        json!([-1e-50, 0, 1, 1]),
        // These distinct edges collapse to zero width at PageFraction precision.
        json!([0.5, 0, 0.500000001, 1]),
        json!([0, 0, 1]),
        json!([0, 0, 1, 1, 2]),
        json!([0, 0, null, 1]),
        json!(null),
    ] {
        assert_rejected(frame(json!({"kind":"pdf_region","page":1,"bounds":bounds})));
    }
}

#[test]
fn requires_named_reference_fields() {
    let location = json!({"kind":"pdf_page","page":1});
    assert_rejected(json!([1, "project_A", "doc-2", ABC_SHA256, location]));
}

#[test]
fn rejects_malformed_or_unknown_wire_data() {
    let valid = frame(json!({"kind":"pdf_page","page":1}));
    for field in ["version", "scope", "source", "sha256", "location"] {
        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert_rejected(missing);
    }
    for (field, invalid) in [
        ("version", json!(0)),
        ("version", json!(2)),
        ("version", json!("1")),
        ("sha256", json!(ABC_SHA256.to_uppercase())),
        ("sha256", json!("0".repeat(63))),
        ("sha256", json!("0".repeat(65))),
        ("sha256", json!("g".repeat(64))),
        ("path", json!("local")),
        ("grant", json!(true)),
        ("excerpt", json!("secret")),
    ] {
        let mut wire = valid.clone();
        wire[field] = invalid;
        assert_rejected(wire);
    }
    for invalid in [
        json!({}),
        json!(["pdf_page", 1]),
        json!({"kind":0,"page":1}),
        json!({"kind":"future"}),
        json!({"kind":"pdf_page","page":0}),
        json!({"kind":"pdf_page","page":4294967296_u64}),
        json!({"kind":"pdf_page","page":1,"bounds":[0,0,1,1]}),
        json!({"kind":"pdf_region","page":2}),
        json!({"kind":"utf8_span","bytes":[-1,2]}),
        json!({"kind":"utf8_span","bytes":[0,1,2]}),
        json!({"kind":"utf8_span","bytes":[0,1],"excerpt":"a"}),
        json!({"kind":"slide_item","item":"item"}),
        json!({"kind":"slide_item","slide":"s"}),
        json!({"kind":"slide","slide":1}),
        json!({"kind":"slide","slide":"s","item":null}),
        json!({"kind":"study_section","section":"s","page":1}),
    ] {
        assert_rejected(frame(invalid));
    }
    let wire = valid.to_string();
    for bad in [
        wire.replace("\"version\":1", "\"version\":1,\"version\":1"),
        wire.replace("\"kind\":", "\"kind\":\"pdf_page\",\"kind\":"),
        wire.replace("\"page\":1", "\"page\":1,\"page\":2"),
        format!("{wire}{wire}"),
    ] {
        assert!(SourceReference::decode(bad.as_bytes()).is_err());
    }
}

#[test]
fn enforces_the_byte_limit_before_parsing_including_whitespace() {
    assert_eq!(MAX_SOURCE_REFERENCE_JSON_BYTES, 16 * 1024);
    let mut buf = serde_json::to_vec(&frame(json!({"kind":"slide","slide":"s"}))).unwrap();
    buf.resize(MAX_SOURCE_REFERENCE_JSON_BYTES, b' ');
    assert!(SourceReference::decode(&buf).is_ok());
    buf.push(b' ');
    assert!(SourceReference::decode(&buf).is_err());
    buf[0] = 0xff;
    assert!(SourceReference::decode(&buf)
        .unwrap_err()
        .to_string()
        .contains("16 KiB"));
    assert!(SourceReference::decode(&buf[..50]).is_err());
}
