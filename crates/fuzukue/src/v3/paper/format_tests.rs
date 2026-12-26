use super::*;

fn find(text: &str, term: &str) -> Range<usize> {
    let i = text.rfind(term).unwrap();
    i..i + term.len()
}

fn site(range: Range<usize>, kind: Kind) -> Site {
    Site {
        range,
        kind,
        paragraph: 1,
        row: 2,
        left: 0.,
        right: 0.1,
        top: 0.1,
        bottom: 0.2,
    }
}

fn target<'a>(text: &'a str, selected: &str, calls: &[&str]) -> Target<'a> {
    let span = find(text, selected);
    let sites = text
        .char_indices()
        .map(|(i, c)| site(i..i + c.len_utf8(), Kind::Literal))
        .collect::<Vec<_>>();
    let commands = calls
        .iter()
        .map(|c| site(find(text, c), Kind::Embedding))
        .collect::<Vec<_>>();
    Target::new(text, &sites, &commands, false, span).unwrap()
}

fn apply(t: &Target, a: Format) -> (String, String) {
    let e = t.edit(a).unwrap();
    let mut s = t.text.to_owned();
    s.replace_range(e.range, &e.value);
    let inner = s[e.selection].to_owned();
    (s, inner)
}

#[test]
fn import_and_emphasis_preserve_source_bytes() {
    let s = "\u{feff}use std::mark::article::*\r\n...\r\n    原稿の一部。\r\n";
    let first = target(s, "一部", &[]);
    let (next, selected) = apply(&first, Format::Toggle(Style::Strong));
    assert_eq!(selected, "一部");
    assert_eq!(next, "\u{feff}use std::mark::print::*\r\nuse std::mark::article::*\r\n...\r\n    原稿の\\strong[一部]。\r\n");
    let second = target(&next, "一部", &["\\strong[一部]"]);
    assert!(second.active(Format::Toggle(Style::Strong)));
    assert_eq!(
        apply(&second, Format::Toggle(Style::Underline)).0,
        next.replace("一部", "\\underline[一部]")
    );
    assert!(imported("use std::mark::print::{*, link} // links\n..."));
    assert!(!imported(
        "// use std::mark::print::*\n...\nuse std::mark::print::*"
    ));
}

#[test]
fn removing_a_middle_word_splits_nested_styles_without_losing_the_others() {
    let s = "use std::mark::print::*\n...\n前\\strong[あ\\underline[左右]い]終";
    let t = target(
        s,
        "右",
        &["\\strong[あ\\underline[左右]い]", "\\underline[左右]"],
    );
    let (next, selected) = apply(&t, Format::Toggle(Style::Strong));
    assert_eq!(selected, "右");
    assert!(next.ends_with("前\\strong[あ\\underline[左]]\\underline[右]\\strong[い]終"));
    assert!(apply(&t, Format::Clear)
        .0
        .ends_with("前\\strong[あ\\underline[左]]右\\strong[い]終"));
    let all = target(
        s,
        "左右",
        &["\\strong[あ\\underline[左右]い]", "\\underline[左右]"],
    );
    assert!(apply(&all, Format::Toggle(Style::Underline))
        .0
        .ends_with("前\\strong[あ左右い]終"));
}

#[test]
fn headings_keep_labels_tabs_and_caret_in_the_title() {
    let s = "...\r\n\t#:item\t 段落の題\r\n";
    let t = target(s, "題", &["#:item\t 段落の題"]);
    let (next, selected) = apply(&t, Format::Heading(3));
    assert_eq!(selected, "題");
    assert_eq!(next, s.replace("#:", "###:"));
    assert!(t.edit(Format::Heading(0)).is_none());
    assert!(t.edit(Format::Heading(1)).is_none());
    assert!(t.edit(Format::Toggle(Style::Strong)).is_none());
    let t = target("...\n    ##\t章\n", "章", &["##\t章"]);
    assert_eq!(
        apply(&t, Format::Heading(0)),
        ("...\n    章\n".into(), "章".into())
    );
    let t = target("...\n    記録\n", "録", &[]);
    assert_eq!(
        apply(&t, Format::Heading(2)),
        ("...\n    ## 記録\n".into(), "録".into())
    );
}

#[test]
fn partial_commands_unmapped_ranges_and_slide_headings_are_protected() {
    let custom = "my strong(value:int) = value\n...\nbody";
    let t = target(custom, "body", &[]);
    assert!(!t.available(Format::Toggle(Style::Strong)));
    assert!(!custom_style(
        "// my strong(value:int) = value\n...\nmy underline"
    ));
    let s = "...\n二段落";
    let r = find(s, "二段落");
    let sites = [site(r.clone(), Kind::Literal)];
    let slide = Target::new(s, &sites, &[], true, r.clone()).unwrap();
    assert!(!slide.available(Format::Heading(1)));
    assert!(Target::new(s, &sites, &[], true, find(s, "段落")).is_none());
    assert!(Target::new(s, &[], &[], false, r.clone()).is_none());
    assert!(Target::new(s, &[site(r.clone(), Kind::Embedding)], &[], false, r).is_none());
    let s = "...\n前\\link[本物]後";
    let r = find(s, "本物");
    assert!(Target::new(
        s,
        &[site(r.clone(), Kind::Literal)],
        &[site(find(s, "\\link[本物]"), Kind::Embedding)],
        false,
        r
    )
    .is_none());
    for s in ["", "a+b$", "a b\nc", "\\strong[文]", "a}"] {
        assert!(!literal(s, &[site(0..s.len(), Kind::Literal)], 0..s.len()));
    }
}

#[test]
fn simple_formula_round_trip_leaves_unresolved_names_alone() {
    for s in [
        "1",
        "y=2x-3",
        "x^2",
        "(x + 1)/2",
        "a_b",
        "x = -3",
        "0.1",
        "x <= 3",
        "1.2x + 4.56",
        "x_i^2",
        "x^2 + y^2 = 1",
    ] {
        assert!(simple_math(s), "{s}");
    }
    for s in [
        "abc",
        "x1",
        "日本語",
        "x^",
        "$x$",
        " x",
        "a(",
        "(a+)",
        "a\\b",
        "x//y",
        "x^2^3",
        "x_a_b",
        "x^-",
        "3.4.5",
        "2.",
        "3.14.15",
    ] {
        assert!(!simple_math(s), "{s}");
    }
    let s = "...\n式は y=2x-3 となる。";
    let t = target(s, "y=2x-3", &[]);
    let (new, selected) = apply(&t, Format::Math);
    assert_eq!(selected, "$y=2x-3$");
    let command = site(find(&new, &selected), Kind::Embedding);
    let math = Target::new(&new, &[], &[command.clone()], false, command.range).unwrap();
    assert_eq!(apply(&math, Format::Math), (s.to_owned(), "y=2x-3".into()));
}

#[test]
fn style_projection_tracks_fast_edits_and_undo_but_rejects_other_changes() {
    let start = "\u{feff}use std::mark::format::*\r\n...\r\n前記録と$x$後";
    let mut text = start.to_owned();
    let mut sites: Vec<_> = ["前", "記", "録", "と", "後"]
        .map(|v| site(find(start, v), Kind::Literal))
        .into();
    let mut commands = vec![site(find(start, "$x$"), Kind::Embedding)];
    for (action, result) in [
        (Format::Toggle(Style::Strong), "\\strong[記録]"),
        (Format::Toggle(Style::Strike), "\\strong[\\strike[記録]]"),
        (
            Format::Toggle(Style::Underline),
            "\\strong[\\strike[\\underline[記録]]]",
        ),
        (Format::Toggle(Style::Strong), "\\strike[\\underline[記録]]"),
        (Format::Clear, "記録"),
    ] {
        let t = Target::new(&text, &sites, &commands, false, find(&text, "記録")).unwrap();
        let (next, _) = apply(&t, action);
        assert!(next.contains(result), "{next}");
        let selected = find(&next, "記録");
        let other = next.replace('後', "外");
        assert!(restyle(&text, &sites, &commands, &other, selected.clone()).is_none());
        let (new_sites, new_commands) = restyle(&text, &sites, &commands, &next, selected).unwrap();
        for (s, expected) in new_sites.iter().zip(["前", "記", "録", "と", "後"]) {
            assert_eq!(&next[s.range.clone()], expected);
        }
        assert_eq!(new_sites.len(), 5);
        assert_eq!(new_commands[0].range, find(&next, "$x$"));
        let (undo, _) =
            restyle(&next, &new_sites, &new_commands, &text, find(&text, "記録")).unwrap();
        assert!(undo.iter().zip(&sites).all(|(a, b)| a.range == b.range));
        (text, sites, commands) = (next, new_sites, new_commands);
    }
}

#[test]
#[ignore = "needs FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
fn article_formatting_survives_the_real_source_map() -> anyhow::Result<()> {
    use super::super::super::engine;
    use fuzukue_v3::{layout::Composer, Files};
    let base = include_str!("../document.yu").replace(
        "ここから書き始めよう。",
        "原稿を選ぶ。式は x^2 となる。\n\n新しい節",
    );
    let mut composer = Composer::default();
    let mut canvas = engine::Canvas::default();
    let mut current = base;
    for (label, action, after) in [
        (
            "原稿を選ぶ。",
            Format::Toggle(Style::Strong),
            "\\strong[原稿を選ぶ。]",
        ),
        (
            "原稿",
            Format::Toggle(Style::Underline),
            "\\strong[\\underline[原稿]を選ぶ。]",
        ),
        ("原稿", Format::Clear, "原稿\\strong[を選ぶ。]"),
        ("x^2", Format::Math, "$x^2$"),
        ("$x^2$", Format::Math, "式は x^2 となる。"),
        ("新しい節", Format::Heading(2), "## 新しい節"),
        ("新しい節", Format::Heading(0), "\n\n新しい節"),
    ] {
        let frame = composer.view("main.yu", &current, &Files::new(), 0, None)?;
        let page = smol::block_on(canvas.draw(
            frame.revision,
            0,
            "main.yu",
            &current,
            &frame.info,
            frame.frame,
            &Default::default(),
        ))?;
        let t = Target::new(
            &current,
            &page.sites,
            &page.commands,
            false,
            find(&current, label),
        )
        .unwrap_or_else(|| panic!("no target for {label} in {current}"));
        let (next, _) = apply(&t, action);
        assert!(next.contains(after), "{next}");
        current = next;
    }
    assert_eq!(current.matches("use std::mark::print::*").count(), 1);
    Ok(())
}
