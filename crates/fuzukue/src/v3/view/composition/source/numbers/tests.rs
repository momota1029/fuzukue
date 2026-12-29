use super::*;

fn update(source: &str, patch: &[(&str, &str)]) -> Option<String> {
    let doc = Document::read(source)?;
    let numbers = doc.numbers();
    let edit = doc.advanced_edit(
        &[],
        numbers.iter().map(|n| {
            let update = patch.iter().find(|(key, _)| *key == n.key);
            (
                n,
                update
                    .map(|(_, value)| value.to_string())
                    .unwrap_or_else(|| n.raw.clone().unwrap_or_default()),
            )
        }),
    )?;
    let mut text = source.to_owned();
    let end = source.len() + 22;
    let selection = edit.relocate(end..end + 6);
    text.replace_range(edit.bytes, &edit.text);
    assert_eq!(selection, text.len() + 22..text.len() + 28);
    assert!(Document::read(&text).is_some());
    Some(text)
}

#[test]
fn batch_moves_only_literal_arguments_and_keeps_spelling_and_crlf() {
    let raw="\u{feff}-- 余白の実験\r\namsart(\r\n    in_text_sep = 12,\r\n    text_float_sep=12.500,\r\n    size=11,\r\n    running=custom(\"記録, ①\"),\r\n    manuscript::get()\r\n)\r\n";
    let new = update(
        raw,
        &[
            ("in_text_sep", ""),
            ("above_caption_skip", " ０ "),
            ("caption_indent", "１８．５０"),
            ("line_penalty", "−１２"),
        ],
    )
    .unwrap();
    assert_eq!(new,raw.replace("    in_text_sep = 12,\r\n","")
      .replace("    manuscript","    line_penalty=-12,\r\n    caption_indent=18.5,\r\n    above_caption_skip=0,\r\n    manuscript"));
    let one = "amsart(in_text_sep = 12 , float_sep=0, manuscript::get())";
    assert_eq!(
        update(one, &[("in_text_sep", ""), ("float_sep", "")]).unwrap(),
        "amsart(manuscript::get())"
    );
    let expanded = update(
        "amsart(manuscript::get())",
        &[("in_text_sep", "12"), ("float_sep", "0.001")],
    )
    .unwrap();
    assert_eq!(
        expanded,
        "amsart(in_text_sep=12, float_sep=0.001, manuscript::get())"
    );
    assert!(update(&expanded, &[]).is_none());
    let inherited = "amsart(in_text_sep = (-1.0), manuscript::get())";
    assert!(update(inherited, &[("in_text_sep", "")]).is_none());
    assert_eq!(
        update(inherited, &[("in_text_sep", "12")]).unwrap(),
        inherited.replace("(-1.0)", "12")
    );
}

#[test]
fn never_replace_functions_or_legacy_fallbacks() {
    let src =
        "amsart(hyphen_pages=true, balance=custom(1, 2), float_sep=config.gap, manuscript::get())";
    let settings = Document::read(src).unwrap().numbers();
    assert_eq!(settings.len(), 24);
    assert!(settings
        .iter()
        .filter(|n| n.group == Group::Native || n.key == "float_sep")
        .all(|n| n.raw.is_none()));
    assert_eq!(
        settings
            .iter()
            .find(|n| n.key == "broken_penalty")
            .unwrap()
            .default,
        "0"
    );
    let out = update(
        src,
        &[("float_sep", "3"), ("line", "2"), ("broken_penalty", "123")],
    )
    .unwrap();
    assert!(out.contains("hyphen_pages=true, balance=custom(1, 2), float_sep=config.gap,"));
    assert!(out.contains("broken_penalty=123,"));
    let back = update(&out, &[("broken_penalty", "")]).unwrap();
    assert_eq!(
        Document::read(&back).unwrap().setting("broken_penalty"),
        Some("0")
    );
}

#[test]
fn line_costs_live_in_their_own_argument() {
    let src = "article(balance=line_balance(hyphen=12, consecutive=54), manuscript::get())";
    let out = update(src, &[("hyphen", ""), ("line", "０")]).unwrap();
    assert_eq!(
        out,
        "article(balance=line_balance(line=0, consecutive=54), manuscript::get())"
    );
    assert_eq!(
        update(&out, &[("line", ""), ("consecutive", "")]).unwrap(),
        "article(manuscript::get())"
    );
    for expr in [
        "line_balance(hyphen=cost)",
        "line_balance(x=1)",
        "line_balance(line=1,line=2)",
    ] {
        assert!(update(
            &format!("article(balance={expr}, manuscript::get())"),
            &[("line", "100")]
        )
        .is_none());
    }
}

#[test]
fn field_bounds_and_defaults_are_specific_to_the_document() {
    let num = |s: &str| Document::read(s).unwrap().numbers();
    let ams = num("amsart(margin=80, paper=\"a4\", manuscript::get())");
    let grid = num("write_japanese(manuscript::get())");
    let js = num("jsbook(manuscript::get())");
    assert_eq!((ams.len(), grid.len(), js.len()), (24, 18, 15));
    for (fields, club, display) in [
        (&ams, "10000", "50"),
        (&grid, "10000", "10000"),
        (&js, "150", "50"),
    ] {
        for (key, expected) in [("club_penalty", club), ("display_widow_penalty", display)] {
            assert_eq!(
                fields.iter().find(|n| n.key == key).unwrap().default,
                expected
            );
        }
    }
    let field = |key| ams.iter().find(|n| n.key == key).unwrap();
    let gap = field("in_text_sep");
    for bad in [
        "120.001",
        "1e1",
        "-1",
        "1.",
        "1.0001",
        "12pt",
        "NaN",
        "０～１",
        "3, other=5",
    ] {
        assert_eq!(gap.normalized(bad), Err(Problem::Points));
    }
    assert_eq!(
        field("caption_indent").normalized("72"),
        Err(Problem::Measure)
    );
    assert_eq!(field("caption_indent").normalized("71").unwrap(), "71");
    assert_eq!(
        field("broken_penalty").normalized("-10000"),
        Err(Problem::Integer)
    );
    assert_eq!(field("line").normalized("100000001"), Err(Problem::Integer));
    assert_eq!(field("hyphen_limit").normalized("－１").unwrap(), "-1");
    assert_eq!(field("pretolerance").normalized("-1").unwrap(), "-1");
    assert_eq!(field("tolerance").normalized("-1"), Err(Problem::Integer));
}
