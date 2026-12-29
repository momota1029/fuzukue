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
    assert_eq!(settings.len(), 29);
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
    assert_eq!((ams.len(), grid.len(), js.len()), (29, 23, 22));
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
    let narrow = r#"amsart(margin=80, paper="a4", manuscript::get())"#;
    assert!(update(narrow, &[("caption_indent", "72")]).is_none());
    assert!(update(narrow, &[("caption_indent", "72"), ("margin", "70.5")]).is_some());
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

#[test]
fn leading_depends_on_the_new_size_and_on_clearing_an_explicit_value() {
    let original = "amsart(size=10, leading=12.5, manuscript::get())";
    assert!(update(original, &[("size", "12")]).is_none());
    let valid = update(
        original,
        &[
            ("size", "１２"),
            ("leading", "１６．２５"),
            ("indent", "8"),
            ("margin", "22.5"),
            ("emergency_stretch", "1.5"),
        ],
    )
    .unwrap();
    for pair in [
        "size=12",
        "leading=16.25",
        "indent=8",
        "margin=22.5",
        "emergency_stretch=1.5",
    ] {
        assert!(valid.contains(pair), "{valid}");
    }
    let inherited = update(original, &[("size", "12"), ("leading", "")]).unwrap();
    assert_eq!(inherited, "amsart(size=12, manuscript::get())");
    let wide = "amsart(caption_indent=90, manuscript::get())";
    assert!(update(wide, &[("margin", "80")]).is_none());
    assert!(update(wide, &[("margin", "80"), ("caption_indent", "")]).is_some());
}

#[test]
fn the_two_a4_templates_do_not_share_an_indent_unit() {
    let native = "write_japanese(running=\"日英の組版\", manuscript::get())";
    let grid = "article(manuscript::get())";
    assert!(update(native, &[("em", "15")]).is_none());
    assert!(update(native, &[("em", "12"), ("leading", "13")]).is_none());
    assert!(update(native, &[("leading", "22"), ("lines", "39")]).is_none());
    assert!(update(native, &[("chars", "14"), ("indent", "14")]).is_none());
    let valid = update(
        native,
        &[
            ("em", "11"),
            ("chars", "35"),
            ("lines", "34"),
            ("leading", "19"),
            ("indent", "2"),
        ],
    )
    .unwrap();
    assert!(valid.contains("running=\"日英の組版\""));
    assert!(valid.contains("em=11"));
    assert!(valid.contains("indent=2"));
    assert!(update(grid, &[("chars", "14"), ("indent", "14")]).is_some());
    assert!(update(grid, &[("chars", "14"), ("indent", "140")]).is_none());
    assert!(update(grid, &[("chars", "60")]).is_none());
    assert!(update(grid, &[("size", "9")]).is_none());
}

#[test]
fn js_geometry_preserves_specific_margins_and_computed_lengths() {
    let original = r#"jsarticle(stock="a6", parindent=(-1.0), manuscript::get())"#;
    for bad in [
        ("size", "13"),
        ("columns", "3"),
        ("stretch", "0.01"),
        ("margin", "52.5"),
        ("parskip", "240.1"),
    ] {
        assert!(update(original, &[bad]).is_none(), "{bad:?}");
    }
    let valid = update(
        original,
        &[
            ("size", "11"),
            ("columns", "2"),
            ("stretch", "1.25"),
            ("margin", "15"),
            ("parskip", "4.5"),
        ],
    )
    .unwrap();
    assert!(valid.contains("parindent=(-1.0)"));
    assert!(valid.contains("stretch=1.25"));
    let automatic = update(&valid, &[("margin", "－１")]).unwrap();
    assert!(!automatic.contains("margin="));
    assert!(automatic.contains("parindent=(-1.0)"));
    let computed = "amsart(margin=book.pad, caption_indent=98, manuscript::get())";
    let result = update(computed, &[("broken_penalty", "0")]).unwrap();
    assert!(result.contains("margin=book.pad, caption_indent=98,"));
    assert!(result.contains("broken_penalty=0,"));
    let individual = "jsbook(left=15, right=21, stretch=style.pitch, manuscript::get())";
    let result = update(
        individual,
        &[("margin", "18"), ("stretch", "1.2"), ("parindent", "4.5")],
    )
    .unwrap();
    assert_eq!(
        result,
        individual.replace("manuscript::get()", "parindent=4.5, manuscript::get()")
    );
}
