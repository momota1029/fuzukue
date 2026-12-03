use sudare_core::{Snapshot, SourceEdit};
use sudare_math::*;

const SAMPLES: &[&str] = &[
    "a+b=c",
    "x^2+y_1",
    r"\frac{a+b}{c-d}",
    r"\frac{1}{1+\frac{1}{x}}",
    r"\sqrt{x^2+y^2}",
    r"\left(\frac{a}{b}\right)",
    r"\alpha+\beta=\gamma",
    r"\mathrm{sin}x+\mathbf{v}",
    r"\sum_{i=1}^{n}i^2",
    r"\int_0^1 x^2",
    r"\int\limits_{a}^{b}f(x)",
    r"a\leq b\neq c",
    "α_{β}^{γ}+1",
    r"x^{y_2}+z",
    r"\left[\sqrt{\frac{a}{b}}\right]",
    r"\dfrac{a}{b}+\tfrac{c}{d}+\binom{n}{k}+\dbinom{n}{k}+\tbinom{n}{k}",
    r"\overset{!}{=}x\underset{a}{b}\stackrel{def}{=}c",
    r"\sum_{\substack{i<n\\ j>m}}a_{ij}",
    r"{\rm ab}+{\it cd}+{\bf ef}+{\displaystyle\frac{a}{b}}",
    r"\left\{x\middle|y\right\}",
    r"a\xrightarrow[u]{v}b\xleftarrow{w}c",
    r"\overrightarrow{AB}+\overleftarrow{CD}+\underbrace{a+b}_{n}+\overbrace{x}^{m}",
    r"a\not=b\not\in c\mathrel{R}d\mathbin{*}e\mathop{T}\limits_a^b",
    r"\boxed{x^2}+n!+a\dots b\vdots\ddots\cdots",
    r"a\equiv b\pmod{n}\quad a\bmod b\quad a\mod n",
    r"\textstyle\sum_{i}^{n}+\scriptstyle x+\scriptscriptstyle y",
    r"\begin{array}{lcr}a&b&c\\dd&e&ff\end{array}",
    r"\begin{gathered}a\\b+c\end{gathered}+\begin{multlined}a\\b\end{multlined}",
    r"\text{if $x\in X$ then}+\operatorname{d_{\mathrm c}}+\operatorname P_x+{}^2+_0+a\hspace{1em}b",
];
fn partition(n: &Node, source: &str) {
    assert!(n.span.slice(source).is_some(), "{n:?}");
    if !n.children.is_empty() {
        let mut at = n.span.start;
        for c in &n.children {
            assert_eq!(c.span.start, at);
            partition(c, source);
            at = c.span.end;
        }
        assert_eq!(at, n.span.end);
    }
}
fn boxes(n: &Node, b: &BoxNode) {
    assert_eq!(n.span, b.span);
    assert_eq!(n.children.len(), b.children.len());
    for (n, b) in n.children.iter().zip(&b.children) {
        boxes(n, b);
    }
    for x in [b.rect.x, b.rect.y, b.rect.width, b.rect.height, b.width] {
        assert!(x.is_finite());
    }
}
#[test]
fn deterministic_layout_and_all_construct_ranges() {
    for s in SAMPLES {
        let n = parse(s).unwrap();
        partition(&n, s);
        assert_eq!(
            n.leaves()
                .iter()
                .map(|r| r.slice(s).unwrap())
                .collect::<String>(),
            *s
        );
        let b = layout(&n, true).unwrap();
        boxes(&n, &b);
        assert_eq!(b, layout(&parse(s).unwrap(), true).unwrap());
        assert!(b.width > 0.);
        boxes(&n, &layout(&n, false).unwrap());
    }
}
fn path_for(b: &BoxNode, s: SourceRange) -> Option<Vec<usize>> {
    for (i, c) in b.children.iter().enumerate() {
        if let Some(mut path) = path_for(c, s) {
            path.insert(0, i);
            return Some(path);
        }
    }
    (b.span == s && b.kind != Kind::Syntax).then(Vec::new)
}
#[test]
fn numerator_hit_and_growth_order() {
    let src = r"\frac{a+b}{c}";
    let b = layout(&parse(src).unwrap(), true).unwrap();
    let path = path_for(&b, SourceRange::new(6, 7)).unwrap();
    let target = b.at_path(&path).unwrap().rect;
    let mut selection = Selection::hit(
        &b,
        target.x + target.width / 2.,
        target.y + target.height / 2.,
    )
    .unwrap();
    let mut slices = vec![selection.range(&b).unwrap().slice(src).unwrap()];
    while selection.grow(&b) {
        slices.push(selection.range(&b).unwrap().slice(src).unwrap());
    }
    assert_eq!(slices, ["a", "a+b", "{a+b}", src]);
    assert!(!selection.grow(&b));
    assert!(Selection::hit(&b, -100., -100.).is_none());
}
#[test]
fn superscript_only_and_pre_edit_document_byte_range() {
    let src = "日本 $α^{β+1}$ end";
    let start = src.find('α').unwrap();
    let end = src.rfind('$').unwrap();
    let snapshot = Snapshot::parse(src.into());
    let n = parse_range(&snapshot, SourceRange::new(start, end)).unwrap();
    partition(&n, src);
    let b = layout(&n, true).unwrap();
    let start = src.find('β').unwrap();
    let selection = Selection::from_path(
        &b,
        path_for(&b, SourceRange::new(start, start + "β+1".len())).unwrap(),
    )
    .unwrap();
    assert_eq!(selection.rectangles(&b).len(), 1);
    let edit = selection.replacement(&b, "γ".into()).unwrap();
    let mut mirror = src.to_owned();
    edit.apply_to(&mut mirror).unwrap();
    assert_eq!(mirror, "日本 $α^{γ}$ end");
    assert_eq!(
        edit,
        SourceEdit {
            range: SourceRange::new(start, start + 4),
            replacement: "γ".into()
        }
    );
}
#[test]
fn unsupported_and_malformed_fall_back() {
    for s in [
        r"\unknown{x}",
        r"\begin{tabular}{cc}a&b\end{tabular}",
        r"\sqrt[3]{x}",
        r"\hat",
        r"\frac{a}",
        r"\left(x",
        r"x^^2",
        r"x^1^2",
        r"a}",
        r"\text{\unsupported}",
        r"\color{red}x",
        "日本",
        r"\newcommand{\a}{x}",
    ] {
        assert!(
            parse(s).and_then(|n| layout(&n, true)).is_err(),
            "accepted {s}"
        );
    }
    assert!(parse(&"{".repeat(100)).is_err());
}
#[test]
fn comments_spaces_and_empty_groups_are_lossless() {
    for s in [
        "",
        "  ",
        "a % ignored\n + b",
        r"\frac {}{ α }",
        "a_ {β} ^ 2",
    ] {
        let n = parse(s).unwrap();
        partition(&n, s);
        boxes(&n, &layout(&n, true).unwrap());
    }
}
fn random(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    *seed
}
fn formula(seed: &mut u64, depth: usize) -> String {
    if depth == 0 {
        return ["x", "α", "2", r"\beta"][(random(seed) % 4) as usize].into();
    }
    let op = random(seed) % 9;
    let a = formula(seed, depth - 1);
    let b = formula(seed, depth - 1);
    match op {
        0 => format!(r"\frac{{{a}}}{{{b}}}"),
        1 => format!(r"\sqrt{{{a}}}"),
        2 => format!("{{{a}}}^{{{b}}}"),
        3 => format!("{{{a}}}_{{{b}}}"),
        4 => format!(r"\left({a}+{b}\right)"),
        5 => format!(r"\mathbf{{{a}}}"),
        6 => format!(r"\sum_{{{a}}}^{{{b}}} x"),
        7 => format!("{a} % comment\n + {b}"),
        _ => format!("{{{a}}}={{{b}}}"),
    }
}
#[test]
fn randomized_lossless_round_trip() {
    let mut seed = 0x5eda_2026;
    for _ in 0..512 {
        let s = formula(&mut seed, 3);
        let n = parse(&s).unwrap();
        partition(&n, &s);
        let round = n
            .leaves()
            .iter()
            .map(|r| r.slice(&s).unwrap())
            .collect::<String>();
        assert_eq!(round, s);
        assert_eq!(parse(&round).unwrap(), n);
        boxes(&n, &layout(&n, true).unwrap());
    }
}
#[test]
fn binary_spacing_and_script_separation() {
    let width = |s| layout(&parse(s).unwrap(), false).unwrap().width;
    assert!(width("a+b") > width("a{+}b"));
    assert!(width("a=b") > width("a{=}b"));
    let b = layout(&parse("x^{a}_{b}").unwrap(), true).unwrap();
    let scripts = &b.children[0];
    let c: Vec<_> = scripts
        .children
        .iter()
        .filter(|b| matches!(b.kind, Kind::Scripts { .. }))
        .collect();
    assert!(c[0].rect.y + c[0].rect.height < c[1].rect.y);
}

#[test]
fn exact_semantic_ranges_for_each_construct() {
    for (src, needle, expected) in [
        (r"\frac{a+b}{c}", "a+b", Kind::Row),
        (r"\frac{a+b}{c}", r"\frac{a+b}{c}", Kind::Fraction),
        (r"x^{y+1}", "y+1", Kind::Row),
        (r"x_{i+1}", "i+1", Kind::Row),
        (r"\sqrt{α}", r"\sqrt{α}", Kind::Root),
        (r"\left(x+1\right)", r"\left(x+1\right)", Kind::Delimited),
        (r"\mathrm{ab}", r"\mathrm{ab}", Kind::Style(Variant::Roman)),
        (r"\mathbf{v}", r"\mathbf{v}", Kind::Style(Variant::Bold)),
        (r"\sum_{i=1}^{n}", r"\sum", Kind::Symbol('∑', Class::Op)),
        (r"\int\limits_a^b", "a", Kind::Symbol('a', Class::Ord)),
        (r"\alpha+\beta", r"\beta", Kind::Symbol('β', Class::Ord)),
        ("α+β", "β", Kind::Symbol('β', Class::Ord)),
        (r"a\leq b", r"\leq", Kind::Symbol('≤', Class::Rel)),
    ] {
        fn has(n: &Node, kind: &Kind, span: SourceRange) -> bool {
            (&n.kind == kind && n.span == span) || n.children.iter().any(|n| has(n, kind, span))
        }
        let start = src.find(needle).unwrap();
        assert!(
            has(
                &parse(src).unwrap(),
                &expected,
                SourceRange::new(start, start + needle.len())
            ),
            "{src}"
        );
    }
}
#[test]
fn limits_obey_display_style_and_explicit_override() {
    let height = |s, d| {
        let b = layout(&parse(s).unwrap(), d).unwrap();
        b.ascent + b.descent
    };
    assert!(height(r"\sum_a^b", true) > height(r"\sum_a^b", false));
    assert!(height(r"\sum\limits_a^b", false) > height(r"\sum\nolimits_a^b", false));
    assert!(height(r"\int\limits_a^b", true) > height(r"\int_a^b", true));
}

#[test]
fn stretchy_delimiters_enclose_content_and_preserve_selection() {
    for (left, right) in [
        ("(", ")"),
        ("[", "]"),
        (r"\{", r"\}"),
        ("|", "|"),
        (".", ")"),
    ] {
        for body in [
            r"\frac{a}{b}",
            r"\sqrt{\frac{a}{b}}",
            r"\frac{\frac{a}{b}}{\frac{c}{d}}",
            r"\sqrt{\sqrt{\sqrt{\frac{a}{b}}}}",
        ] {
            let src = format!(r"\left{left}{body}\right{right}");
            let n = parse(&src).unwrap();
            partition(&n, &src);
            let b = layout(&n, true).unwrap();
            boxes(&n, &b);
            let d = &b.children[0];
            let children: Vec<_> = d
                .children
                .iter()
                .filter(|x| x.kind != Kind::Syntax)
                .collect();
            let body_box = children[1];
            let distance = (body_box.ascent - 0.25).max(body_box.descent + 0.25);
            let required = (distance * 1.802).max(2. * distance - 0.5);
            for (index, visible) in [(0, left != "."), (2, true)] {
                if visible {
                    let delim = children[index];
                    assert!(delim.rect.height + 1e-8 >= required, "{src}");
                    assert!((delim.ascent - delim.descent - 0.5).abs() < 1e-8);
                    let mut selection = Selection::hit(
                        &b,
                        delim.rect.x + delim.width / 2.,
                        delim.rect.y + delim.rect.height / 2.,
                    )
                    .unwrap();
                    assert_eq!(selection.range(&b), Some(delim.span));
                    assert!(selection.grow(&b));
                    assert_eq!(selection.range(&b), Some(d.span));
                }
            }
        }
    }
}

#[test]
fn tall_radical_uses_extension_pieces_and_covers_body() {
    let src = r"\sqrt{\sqrt{\sqrt{\frac{\frac{a}{b}}{\frac{c}{d}}}}}";
    let n = parse(src).unwrap();
    partition(&n, src);
    let b = layout(&n, true).unwrap();
    let root = &b.children[0];
    assert!(root.primitives.iter().any(|p| matches!(
        p,
        Primitive::Glyph {
            character: '\u{e000}',
            ..
        }
    )));
    let body = root
        .children
        .iter()
        .find(|c| c.kind != Kind::Syntax)
        .unwrap();
    assert!(root.ascent > body.ascent);
    assert!(root.descent >= body.descent);
    boxes(&n, &b);
}

#[test]
fn accents_keep_byte_ranges_and_grow_from_body() {
    for command in [
        "hat",
        "bar",
        "vec",
        "dot",
        "ddot",
        "tilde",
        "widehat",
        "widetilde",
        "overline",
        "underline",
    ] {
        let src = format!("\\{command}{{α}}");
        let n = parse(&src).unwrap();
        partition(&n, &src);
        let b = layout(&n, true).unwrap();
        boxes(&n, &b);
        let start = src.find('α').unwrap();
        let range = SourceRange::new(start, start + 'α'.len_utf8());
        let target = b.at_path(&path_for(&b, range).unwrap()).unwrap().rect;
        let mut selection = Selection::hit(
            &b,
            target.x + target.width / 2.,
            target.y + target.height / 2.,
        )
        .unwrap();
        assert_eq!(selection.range(&b), Some(range));
        while selection.range(&b) != Some(n.span) {
            assert!(selection.grow(&b));
        }
        assert!(matches!(b.children[0].kind, Kind::Accent(_)));
    }
    let b = layout(&parse(r"\widehat{abcdefgh}").unwrap(), true).unwrap();
    let accent = &b.children[0];
    assert!(
        accent
            .primitives
            .iter()
            .any(|p| matches!(p, Primitive::Glyph { x_scale, .. } if *x_scale > 1.))
    );
}

#[test]
fn accent_uses_single_character_skew_and_rule_clearance() {
    let b = layout(&parse(r"\hat x").unwrap(), true).unwrap();
    let accent = &b.children[0];
    let base = accent
        .children
        .iter()
        .find(|c| c.kind != Kind::Syntax)
        .unwrap();
    let Primitive::Glyph { x, .. } = accent.primitives[0] else {
        panic!()
    };
    let body_m = ratex_font::get_char_metrics(ratex_font::FontId::MathItalic, 'x' as u32).unwrap();
    let hat_m = ratex_font::get_char_metrics(ratex_font::FontId::MainRegular, 'ˆ' as u32).unwrap();
    assert!((x - ((base.width - hat_m.width) / 2. + body_m.skew)).abs() < 1e-8);
    for src in [r"\overline{\frac{a}{b}}", r"\underline{x_g}"] {
        let b = layout(&parse(src).unwrap(), true).unwrap();
        let a = &b.children[0];
        let body = a.children.iter().find(|c| c.kind != Kind::Syntax).unwrap();
        let Primitive::Rule(r) = a.primitives[0] else {
            panic!()
        };
        assert!(r.y + r.height < body.rect.y || r.y > body.rect.y + body.rect.height);
    }
}

#[test]
fn symbols_operators_text_and_spacing() {
    let symbols = r"\to\rightarrow\leftarrow\Rightarrow\Leftarrow\leftrightarrow\Leftrightarrow\mapsto\uparrow\downarrow\infty\partial\nabla\forall\exists\in\notin\subset\subseteq\cup\cap\times\cdot\pm\ldots\cdots";
    for src in [
        symbols,
        r"\text{if }x\in A",
        r"\sin x+\cos x+\log x",
        r"\lim_{x\to0}x",
        r"\sin\limits_{a}^{b}x",
        r"\text{a {b} \% c}",
        r"x\,y\:z\;w\!t\quad u\qquad v",
    ] {
        let n = parse(src).unwrap();
        partition(&n, src);
        let b = layout(&n, true).unwrap();
        boxes(&n, &b);
    }
    let width = |src| layout(&parse(src).unwrap(), true).unwrap().width;
    assert!((width(r"a\quad b") - width("ab") - 1.).abs() < 1e-8);
    assert!((width(r"a\!b") - width("ab") + 1. / 6.).abs() < 1e-8);
    assert!((width(r"a\,+b") - width("a+b") - 1. / 6.).abs() < 1e-8);
    assert!(width(r"\text{a b}") > width(r"\text{ab}"));
    assert!(parse(r"\text{\unsupported}").is_err());
    let lim = layout(&parse(r"\lim_{x\to0}x").unwrap(), true).unwrap();
    let inline = layout(&parse(r"\lim_{x\to0}x").unwrap(), false).unwrap();
    assert!(lim.descent > inline.descent);
}

#[test]
fn text_and_limit_nodes_have_selection_ranges() {
    let src = r"\text{if }\lim_{x\to0}x";
    let n = parse(src).unwrap();
    let b = layout(&n, true).unwrap();
    let target = SourceRange::new(6, 7);
    let rect = b.at_path(&path_for(&b, target).unwrap()).unwrap().rect;
    let mut selection =
        Selection::hit(&b, rect.x + rect.width / 2., rect.y + rect.height / 2.).unwrap();
    assert_eq!(selection.range(&b), Some(target));
    assert!(selection.grow(&b));
    assert_eq!(selection.range(&b).unwrap().slice(src), Some(r"\text{if }"));
    let limit_start = src.find("x\\to").unwrap();
    let range = SourceRange::new(limit_start, limit_start + 1);
    let rect = b.at_path(&path_for(&b, range).unwrap()).unwrap().rect;
    assert_eq!(
        Selection::hit(&b, rect.x + rect.width / 2., rect.y + rect.height / 2.)
            .unwrap()
            .range(&b),
        Some(range)
    );
}

#[test]
fn matrix_cells_rows_and_environment_partition_source() {
    for env in [
        "matrix", "pmatrix", "bmatrix", "vmatrix", "cases", "aligned",
    ] {
        let src = format!(r"\begin{{{env}}}α+β&\frac{{a}}{{b}}\\c&d\end{{{env}}}");
        let n = parse(&src).unwrap();
        partition(&n, &src);
        assert_eq!(
            n.leaves()
                .iter()
                .map(|r| r.slice(&src).unwrap())
                .collect::<String>(),
            src
        );
        let b = layout(&n, true).unwrap();
        boxes(&n, &b);
        let matrix = &b.children[0];
        let rows: Vec<_> = matrix
            .children
            .iter()
            .filter(|c| c.kind == Kind::MatrixRow)
            .collect();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].rect.y + rows[0].rect.height <= rows[1].rect.y + 1e-8);
        let cells: Vec<_> = rows[0]
            .children
            .iter()
            .filter(|c| c.kind == Kind::MatrixCell)
            .collect();
        assert_eq!(cells.len(), 2);
        let mut sel = Selection::from_path(&b, path_for(&b, cells[0].span).unwrap()).unwrap();
        assert_eq!(sel.range(&b).unwrap().slice(&src), Some("α+β"));
        assert!(sel.grow(&b));
        assert_eq!(sel.range(&b), Some(rows[0].span));
        assert!(sel.grow(&b));
        assert_eq!(sel.range(&b), Some(matrix.span));
        assert_eq!(sel.range(&b).unwrap().slice(&src), Some(src.as_str()));
    }
    for src in [
        r"\begin{matrix}&a\\b&\end{matrix}",
        r"\begin{pmatrix}\begin{matrix}a\\b\end{matrix}&c\end{pmatrix}",
        r"\begin{matrix}a\\\end{matrix}",
    ] {
        let n = parse(src).unwrap();
        partition(&n, src);
        boxes(&n, &layout(&n, true).unwrap());
    }
    for src in [
        r"\begin{matrix}a\end{pmatrix}",
        r"\begin{matrix}a",
        r"\begin{tabular}{cc}a&b\end{tabular}",
        r"a&b",
    ] {
        assert!(parse(src).is_err(), "{src}");
    }
}

#[test]
fn aligned_columns_share_relation_positions_and_hit_cells() {
    let src = r"\begin{aligned}a&=b+c\\xyz&=d\end{aligned}";
    let b = layout(&parse(src).unwrap(), true).unwrap();
    let matrix = &b.children[0];
    let rows: Vec<_> = matrix
        .children
        .iter()
        .filter(|c| c.kind == Kind::MatrixRow)
        .collect();
    fn cells(row: &BoxNode) -> Vec<&BoxNode> {
        row.children
            .iter()
            .filter(|c| c.kind == Kind::MatrixCell)
            .collect()
    }
    let first = cells(rows[0]);
    let second = cells(rows[1]);
    assert!((first[0].rect.x + first[0].width - second[0].rect.x - second[0].width).abs() < 1e-8);
    assert!((first[1].rect.x - second[1].rect.x).abs() < 1e-8);
    for row in rows {
        for cell in row.children.iter().filter(|c| c.kind == Kind::MatrixCell) {
            let target = cell
                .children
                .iter()
                .find(|c| matches!(c.kind, Kind::Symbol(..)))
                .unwrap();
            let r = target.rect;
            let hit = Selection::hit(&b, r.x + r.width / 2., r.y + r.height / 2.).unwrap();
            assert_eq!(hit.range(&b), Some(target.span));
        }
    }
}

#[test]
fn display_blocks_reuse_core_ranges_and_force_display_style() {
    for formula in [
        r"\[\sum_{i=1}^n\frac{a}{b}\]",
        r"$$\sum_{i=1}^n\frac{a}{b}$$",
        r"\begin{equation}\sum_{i=1}^n\frac{a}{b}\end{equation}",
        r"\begin{equation*}a=b\end{equation*}",
        r"\begin{align}a&=b+c\\xyz&=d\end{align}",
        r"\begin{align*}a&=\frac{\frac{a}{b}}{c}\\b&=d\end{align*}",
        r"\begin{gather}a=b\\c=d\end{gather}",
        r"\begin{gather*}a=b\\c=d\end{gather*}",
        r"\begin{multline}a+b+c\\=d\\=e\end{multline}",
        r"\begin{multline*}a+b+c\\=d\end{multline*}",
        r"\begin{split}a&=b\\&=c\end{split}",
        r"\begin{aligned}a&=b\\xyz&=c\end{aligned}",
        r"\begin{alignedat}{2}a&=b&c&=d\\xy&=z&w&=v\end{alignedat}",
        r"\begin{align}f(x)&=\begin{cases}x&x>0\\0&x\le0\end{cases}\\&=g(x)\end{align}",
    ] {
        let src = format!("日本語\n{formula}\n終わり");
        let snapshot = Snapshot::parse(src.clone());
        let start = src.find(formula).unwrap();
        let range = SourceRange::new(start, start + formula.len());
        let block = document_node(&snapshot, range).expect(formula);
        let n = parse_document_node(&snapshot, block).unwrap();
        partition(&n, &src);
        assert_eq!(n.span, range);
        assert_eq!(
            n.leaves()
                .iter()
                .map(|r| r.slice(&src).unwrap())
                .collect::<String>(),
            formula
        );
        let b = layout(&n, false).unwrap();
        boxes(&n, &b);
        if formula.contains("\\sum") {
            fn size2(b: &BoxNode) -> bool {
                b.primitives.iter().any(|p| {
                    matches!(
                        p,
                        Primitive::Glyph {
                            character: '∑',
                            font: "Size2-Regular",
                            ..
                        }
                    )
                }) || b.children.iter().any(size2)
            }
            assert!(size2(&b), "{formula}");
        }
    }
}

#[test]
fn display_tags_metadata_alignment_and_selection() {
    let src = r"\begin{align}a+b&=c\tag{A}\label{eq:a}\\x&=d\nonumber\notag\end{align}";
    let n = parse(src).unwrap();
    partition(&n, src);
    let b = layout(&n, true).unwrap();
    let env = &b.children[0];
    let rows: Vec<_> = env
        .children
        .iter()
        .filter(|c| c.kind == Kind::MatrixRow)
        .collect();
    let cell = rows[0]
        .children
        .iter()
        .find(|c| c.kind == Kind::MatrixCell)
        .unwrap();
    let mut sel = Selection::from_path(&b, path_for(&b, cell.span).unwrap()).unwrap();
    assert!(sel.grow(&b));
    assert_eq!(sel.range(&b), Some(rows[0].span));
    assert!(sel.grow(&b));
    assert_eq!(sel.range(&b), Some(env.span));
    let tagged = rows[0]
        .children
        .iter()
        .find(|c| c.children.iter().any(|n| n.kind == Kind::Tag))
        .unwrap();
    let tag = tagged
        .children
        .iter()
        .find(|c| c.kind == Kind::Tag)
        .unwrap();
    assert!(tag.rect.x >= tagged.rect.x + tagged.width);
    assert!((tag.rect.x + tag.width - env.width).abs() < 1e-8);
    let plain = layout(
        &parse(r"\begin{align}a+b&=c\\x&=d\end{align}").unwrap(),
        true,
    )
    .unwrap();
    assert!(b.width > plain.width);
    for src in [
        r"\begin{equation}a\\b\end{equation}",
        r"\begin{gather}a&b\end{gather}",
        r"\begin{split}a&b&c\end{split}",
        r"\begin{alignedat}{1}a&b&c\end{alignedat}",
        r"\begin{align}x&=a\tag{1}\tag{2}\end{align}",
        r"\begin{align}x&=\unknown\end{align}",
        r"\begin{align}x&={a\tag{1}}\end{align}",
    ] {
        assert!(parse(src).and_then(|n| layout(&n, true)).is_err(), "{src}");
    }
}

fn laid_out(s: &str, display: bool) -> BoxNode {
    let n = parse(s).unwrap_or_else(|e| panic!("{s}: {}", e.reason));
    partition(&n, s);
    let b = layout(&n, display).unwrap_or_else(|e| panic!("{s}: {}", e.reason));
    boxes(&n, &b);
    b
}

fn glyph_fonts(b: &BoxNode, out: &mut Vec<&'static str>) {
    for p in &b.primitives {
        if let Primitive::Glyph { font, .. } = p {
            out.push(font);
        }
    }
    for c in &b.children {
        glyph_fonts(c, out);
    }
}

#[test]
fn font_commands_pick_their_bundled_fonts() {
    for (src, font) in [
        (r"\mathcal{A}", "Caligraphic-Regular"),
        (r"\mathbb{R}", "AMS-Regular"),
        (r"\mathfrak{g}", "Fraktur-Regular"),
        (r"\mathsf{P}", "SansSerif-Regular"),
        (r"\mathscr{F}", "Script-Regular"),
        (r"\mathit{a}", "Main-Italic"),
        (r"\boldsymbol{x}", "Math-BoldItalic"),
        (r"\bm{x}", "Math-BoldItalic"),
        (r"\mathtt{c}", "Typewriter-Regular"),
    ] {
        let mut fonts = vec![];
        glyph_fonts(&laid_out(src, false), &mut fonts);
        assert_eq!(fonts, [font], "{src}");
    }
}

#[test]
fn prime_is_a_superscript_that_keeps_source_ranges() {
    let src = "f'(x)+g''^2";
    let n = parse(src).unwrap();
    partition(&n, src);
    let b = laid_out(src, false);
    let plain = laid_out("f(x)+g", false);
    assert!(b.width > plain.width);
    // The prime owns exactly its own byte.
    let found = b.children.iter().any(|c| c.span.slice(src) == Some("f'"));
    assert!(found);
    assert!(parse("'").is_err());
    assert!(parse("x^2'").is_err());
}

#[test]
fn operators_and_symbols_from_the_katex_tables() {
    for src in [
        r"\operatorname{id}x",
        r"\operatorname*{argmax}_x f",
        r"\max_{i\le n}a_i+\min_j b+\sup_x c+\inf_y d",
        r"\limsup_n a_n+\liminf_n a_n+\sinh x+\tanh y+\exp z+\arctan w",
        r"a\mid b\ f\circ g\ f\colon X\to Y",
        r"a\coloneqq b\quad c\eqqcolon d",
        r"\Box\ \ell\ \otimes\ \preceq\ \prec\ \succ\ \sim\ \setminus\ \ast\ \varnothing",
        r"X\longrightarrow Y\longleftarrow Z\Longrightarrow W\Longleftrightarrow V\longmapsto U",
        r"a\implies b\iff c\impliedby d",
        r"\bigl(x\bigr)+\Bigl[y\Bigr]+\biggl\{z\biggr\}+\Biggl\langle w\Biggr\rangle",
        r"\langle x,y\rangle+\lfloor a\rfloor+\lceil b\rceil+\left\|x\right\|+\|x\|",
        r"\prod_i a_i+\bigcup_i A_i+\bigcap_j B_j+\oint f",
        r"\#\&\%",
    ] {
        let b = laid_out(src, true);
        assert!(b.width > 0.);
    }
}

#[test]
fn named_operators_take_limits_below_in_display_only() {
    let display = laid_out(r"\max_{i}a", true);
    let inline = laid_out(r"\max_{i}a", false);
    assert!(display.descent > inline.descent);
    let name = laid_out(r"\operatorname*{argmax}_{i}a", true);
    let plain = laid_out(r"\operatorname{argmax}_{i}a", true);
    assert!(name.ascent + name.descent > plain.ascent + plain.descent);
    // Integrals keep their scripts at the side in display style.
    let int = laid_out(r"\int_0^1 f", true);
    let sum = laid_out(r"\sum_0^1 f", true);
    assert!(sum.ascent + sum.descent > int.ascent + int.descent);
}

#[test]
fn big_delimiters_grow_with_size() {
    let heights: Vec<f64> = [
        r"\bigl(x\bigr)",
        r"\Bigl(x\Bigr)",
        r"\biggl(x\biggr)",
        r"\Biggl(x\Biggr)",
    ]
    .iter()
    .map(|s| {
        let b = laid_out(s, false);
        b.ascent + b.descent
    })
    .collect();
    assert!(heights.windows(2).all(|w| w[0] < w[1]), "{heights:?}");
}

fn with_preamble(preamble: &str, body: &str) -> (Snapshot, SourceRange) {
    let source = format!("{preamble}\n$ {body} $");
    let start = source.rfind("$ ").unwrap() + 2;
    (
        Snapshot::parse(source),
        SourceRange::new(start, start + body.len()),
    )
}

fn expanded(preamble: &str, body: &str) -> Result<Node, Error> {
    let (snapshot, range) = with_preamble(preamble, body);
    parse_range(&snapshot, range)
}

#[test]
fn user_macros_expand_inside_one_source_owned_atom() {
    let preamble = r"\newcommand{\R}{\mathbb{R}}\newcommand{\pair}[2]{(#1,#2)}\renewcommand{\eps}{\varepsilon}
\newcommand*{\sq}[1]{#1^2}\def\cube#1{#1^3}\DeclareMathOperator{\supp}{supp}\DeclareMathOperator*{\argmin}{arg\,min}
\newcommand{\opt}[2][a]{#1+#2}\DeclarePairedDelimiter{\abs}{\lvert}{\rvert}\newcommand{\twice}[1]{\sq{\sq{#1}}}";
    for (body, same_as) in [
        (r"x\in\R", r"x\in\mathbb{R}"),
        (r"\R^n", r"\mathbb{R}^n"),
        (r"\pair{a}{b}", "(a,b)"),
        (r"\pair a b", "(a,b)"),
        (r"\sq{x+1}", "x+1^2"),
        (r"\cube y", "y^3"),
        (r"\supp f", r"\operatorname{supp}f"),
        (r"\opt{b}", "a+b"),
        (r"\opt[c]{b}", "c+b"),
        (r"\abs{x}", r"\lvert x\rvert"),
        (r"\abs*{x}", r"\left\lvert x\right\rvert"),
        (r"\twice z", "z^2^2"),
    ] {
        let Ok(node) = expanded(preamble, body) else {
            // `x^2^2` is a double script: nested macro arguments must still fail cleanly.
            assert_eq!(body, r"\twice z");
            continue;
        };
        let (snapshot, range) = with_preamble(preamble, body);
        let laid = layout(&parse_range(&snapshot, range).unwrap(), true).unwrap();
        assert!(
            (laid.width - laid_out(same_as, true).width).abs() < 1e-9,
            "{body}"
        );
        // Every macro call is one leaf owning exactly its source bytes.
        let leaves = node.leaves();
        assert_eq!(
            leaves.iter().map(|r| r.end - r.start).sum::<usize>(),
            body.len(),
            "{body}"
        );
    }
    let node = expanded(preamble, r"x\in\R").unwrap();
    let call = node
        .semantic_children()
        .find(|c| matches!(c.kind, Kind::Expansion(_)))
        .unwrap();
    assert_eq!(call.span.end - call.span.start, 2);
}

#[test]
fn expanded_layout_matches_the_hand_written_formula() {
    let preamble = r"\newcommand{\R}{\mathbb{R}}\newcommand{\pair}[2]{(#1,#2)}\DeclareMathOperator*{\argmax}{argmax}";
    for (body, plain) in [
        (r"x\in\R", r"x\in\mathbb{R}"),
        (r"\R^n", r"\mathbb{R}^n"),
        (r"\pair{a}{b}", "(a,b)"),
        (r"\argmax_x f", r"\operatorname*{argmax}_x f"),
    ] {
        let (snapshot, range) = with_preamble(preamble, body);
        let n = parse_range(&snapshot, range).unwrap();
        let b = layout(&n, true).unwrap();
        let reference = laid_out(plain, true);
        assert!((b.width - reference.width).abs() < 1e-9, "{body}");
        assert!((b.ascent - reference.ascent).abs() < 1e-9, "{body}");
        assert!((b.descent - reference.descent).abs() < 1e-9, "{body}");
    }
}

#[test]
fn macro_selection_ranges_stay_on_original_bytes() {
    let (snapshot, range) = with_preamble(r"\newcommand{\R}{\mathbb{R}}", r"x\in\R");
    let n = parse_range(&snapshot, range).unwrap();
    let b = layout(&n, false).unwrap();
    let call = b
        .children
        .iter()
        .find(|c| matches!(c.kind, Kind::Expansion(_)))
        .unwrap();
    let mut selection = Selection::hit(&b, call.rect.x + call.rect.width / 2., 0.).unwrap();
    assert_eq!(
        selection.range(&b).unwrap().slice(snapshot.source()),
        Some(r"\R")
    );
    assert!(selection.grow(&b));
    assert_eq!(selection.range(&b).unwrap(), range);
}

#[test]
fn macro_expansion_is_bounded_and_fails_closed() {
    for preamble in [
        r"\def\a{\a}",
        r"\newcommand{\a}{\b}\newcommand{\b}{\a}",
        r"\newcommand{\a}[1]{\a{#1#1}}",
        r"\newcommand{\boom}[1]{#1#1#1#1#1#1#1#1}\newcommand{\bomb}[1]{\boom{\boom{\boom{\boom{\boom{#1}}}}}}",
    ] {
        let body = r"\a{x}";
        let body = if preamble.contains("bomb") {
            r"\bomb{x}"
        } else {
            body
        };
        assert!(expanded(preamble, body).is_err(), "{preamble}");
    }
    // Missing arguments, delimited parameters and later definitions are not expanded.
    assert!(expanded(r"\newcommand{\p}[2]{#1#2}", r"\p{a}").is_err());
    assert!(expanded(r"\def\p#1.{#1}", r"\p a.").is_err());
    let (snapshot, range) = with_preamble("", r"\R");
    assert!(parse_range(&snapshot, range).is_err());
    // A script after a multi-atom expansion lands on its last atom, as in TeX.
    assert!(expanded(r"\newcommand{\ab}{a+b}", r"\ab^2").is_ok());
    assert!(expanded(r"\newcommand{\ab}{a+b^2}", r"\ab^2").is_err());
    assert!(expanded(r"\newcommand{\ab}{a+b}", r"\ab").is_ok());
    // Definitions inside a group do not leak out.
    assert!(expanded(r"{\newcommand{\g}{x}}", r"\g").is_err());
}

fn grow_ranges(root: &BoxNode, source: &str, at: SourceRange) -> Vec<String> {
    fn find(b: &BoxNode, at: SourceRange, path: &mut Vec<usize>) -> bool {
        if b.span == at && b.children.is_empty() {
            return true;
        }
        for (i, c) in b.children.iter().enumerate() {
            path.push(i);
            if find(c, at, path) {
                return true;
            }
            path.pop();
        }
        false
    }
    let mut path = vec![];
    assert!(find(root, at, &mut path));
    let mut selection = Selection::from_path(root, path).unwrap();
    let mut out = vec![
        selection
            .range(root)
            .unwrap()
            .slice(source)
            .unwrap()
            .to_owned(),
    ];
    while selection.grow(root) {
        out.push(
            selection
                .range(root)
                .unwrap()
                .slice(source)
                .unwrap()
                .to_owned(),
        );
    }
    out
}

#[test]
fn paren_pairs_are_selection_units() {
    let src = "f(a+b)^2+[c]";
    let n = parse(src).unwrap();
    partition(&n, src);
    let b = layout(&n, false).unwrap();
    let a = SourceRange::new(2, 3);
    let chain = grow_ranges(&b, src, a);
    assert_eq!(chain, ["a", "a+b", "(a+b)^2", src]);
    let chain = grow_ranges(&b, src, SourceRange::new(10, 11));
    assert!(chain.contains(&"[c]".to_owned()), "{chain:?}");
    // Crossing or unmatched delimiters stay flat and lossless.
    for flat in ["[0,1)", "(a", "a)"] {
        let n = parse(flat).unwrap();
        partition(&n, flat);
        assert!(!format!("{n:?}").contains("Paren"), "{flat}");
    }
}

#[test]
fn growing_stops_at_the_formula_before_label_and_tag() {
    let source = "\\begin{equation}\\label{eq:r} r=2L+(a)\\end{equation}";
    let snapshot = Snapshot::parse(source.into());
    let range = SourceRange::new(0, source.len());
    let block = document_node(&snapshot, range).unwrap();
    let n = parse_document_node(&snapshot, block).unwrap();
    partition(&n, source);
    let b = layout(&n, true).unwrap();
    let at = source.rfind('r').unwrap();
    let r = SourceRange::new(at, at + 1);
    let chain = grow_ranges(&b, source, r);
    assert!(chain.contains(&"r=2L+(a)".to_owned()), "{chain:?}");
    let formula = chain.iter().position(|c| c == "r=2L+(a)").unwrap();
    assert!(
        chain[..=formula].iter().all(|c| !c.contains("label")),
        "{chain:?}"
    );
    assert!(chain.last().unwrap().contains("label"));

    let source = r"\[ x=1 \label{a} \tag{7} \]";
    let snapshot = Snapshot::parse(source.into());
    let block = document_node(&snapshot, SourceRange::new(0, source.len())).unwrap();
    let n = parse_document_node(&snapshot, block).unwrap();
    partition(&n, source);
    let b = layout(&n, true).unwrap();
    let one = source.find("1").unwrap();
    let chain = grow_ranges(&b, source, SourceRange::new(one, one + 1));
    let formula = chain.iter().position(|c| c == "x=1").unwrap();
    assert!(
        chain[..=formula]
            .iter()
            .all(|c| !c.contains("label") && !c.contains("tag")),
        "{chain:?}"
    );
}

#[test]
fn script_after_multi_atom_macro_lands_on_the_last_atom() {
    let preamble = r"\newcommand{\ab}{a+b}\newcommand{\dd}{\,\mathrm d}\newcommand{\fn}[1]{f(#1)}";
    for (body, plain) in [
        (r"\ab^2", "a+b^2"),
        (r"\ab_i^2", "a+b_i^2"),
        (r"\ab'", "a+b'"),
        (r"x\dd^2", r"x\,\mathrm d^2"),
        (r"\fn{x}_k", "f(x)_k"),
    ] {
        let (snapshot, range) = with_preamble(preamble, body);
        let n = parse_range(&snapshot, range).unwrap();
        let b = layout(&n, true).unwrap();
        let reference = laid_out(plain, true);
        assert!((b.width - reference.width).abs() < 1e-9, "{body}");
        assert!((b.ascent - reference.ascent).abs() < 1e-9, "{body}");
        assert!((b.descent - reference.descent).abs() < 1e-9, "{body}");
        // The call and its scripts stay one source-owned atom.
        let owned: usize = n.leaves().iter().map(|r| r.end - r.start).sum();
        assert_eq!(owned, body.len(), "{body}");
    }
}

#[test]
fn operator_definitions_may_contain_spacing_commands() {
    let preamble = r"\DeclareMathOperator*{\argmin}{arg\,min}\DeclareMathOperator{\sgn}{sgn\;}\DeclareMathOperator*{\essinf}{ess\!\,inf}";
    for (body, plain) in [
        (r"\argmin_x f", r"\operatorname*{arg\,min}_x f"),
        (r"\sgn x", r"\operatorname{sgn\;}x"),
        (r"\essinf_x", r"\operatorname*{ess\!\,inf}_x"),
    ] {
        let (snapshot, range) = with_preamble(preamble, body);
        let b = layout(&parse_range(&snapshot, range).unwrap(), true).unwrap();
        assert!(
            (b.width - laid_out(plain, true).width).abs() < 1e-9,
            "{body}"
        );
    }
    // The thin space is wider than the same name without it.
    assert!(
        laid_out(r"\operatorname{arg\,min}", true).width
            > laid_out(r"\operatorname{argmin}", true).width
    );
    assert!(laid_out(r"\text{a\,b\;c}", true).width > laid_out(r"\text{abc}", true).width);
}

fn dims(s: &str, display: bool) -> (f64, f64, f64) {
    let b = laid_out(s, display);
    (b.width, b.ascent, b.descent)
}
fn same(a: &str, b: &str, display: bool) {
    let (x, y) = (dims(a, display), dims(b, display));
    assert!(
        (x.0 - y.0).abs() < 1e-9 && (x.1 - y.1).abs() < 1e-9 && (x.2 - y.2).abs() < 1e-9,
        "{a} vs {b}: {x:?} {y:?}"
    );
}
fn rules(b: &BoxNode) -> usize {
    b.primitives
        .iter()
        .filter(|p| matches!(p, Primitive::Rule(_)))
        .count()
        + b.children.iter().map(rules).sum::<usize>()
}
fn glyphs(b: &BoxNode) -> usize {
    b.primitives
        .iter()
        .filter(|p| matches!(p, Primitive::Glyph { .. }))
        .count()
        + b.children.iter().map(glyphs).sum::<usize>()
}

#[test]
fn forced_style_fractions_and_binomials() {
    same(r"\dfrac{a}{b}", r"{\displaystyle\frac{a}{b}}", false);
    same(r"\tfrac{a}{b}", r"\frac{a}{b}", false);
    assert_eq!(dims(r"\tfrac{a}{b}", true), dims(r"\frac{a}{b}", false));
    assert!(dims(r"\dfrac{a}{b}", false).1 > dims(r"\tfrac{a}{b}", false).1);
    let frac = laid_out(r"\frac{n}{k}", false);
    let binom = laid_out(r"\binom{n}{k}", false);
    assert!(binom.width > frac.width);
    assert_eq!(rules(&binom), 0);
    assert_eq!(rules(&frac), 1);
    assert!(binom.ascent >= frac.ascent && binom.descent >= frac.descent);
    assert!(dims(r"\dbinom{n}{k}", false).1 > dims(r"\tbinom{n}{k}", false).1);
    // Numerator and denominator keep their own source ranges.
    let n = parse(r"\binom{n}{k}").unwrap();
    assert_eq!(
        n.semantic_children()
            .next()
            .unwrap()
            .semantic_children()
            .count(),
        2
    );
}

#[test]
fn stacked_annotations_and_arrows() {
    let base = dims("=", true);
    let over = dims(r"\overset{a}{=}", true);
    let under = dims(r"\underset{a}{=}", true);
    assert!(over.1 > base.1 && (over.2 - base.2).abs() < 1e-9);
    assert!(under.2 > base.2 && (under.1 - base.1).abs() < 1e-9);
    assert!(dims(r"\stackrel{def}{=}", true).0 > base.0);
    // `\overset` keeps the relation spacing of its base, braced or not.
    assert!(dims(r"a\overset{!}{=}b", true).0 > dims(r"a\overset{!}{x}b", true).0);
    assert!((dims(r"a\overset{!}{=}b", true).0 - dims(r"a\overset{!}=b", true).0).abs() < 1e-9);
    let short = dims(r"\xrightarrow{a}", true);
    let long = dims(r"\xrightarrow{abcdef}", true);
    assert!(long.0 > short.0 && short.1 > dims(r"\to", true).1);
    assert!(dims(r"\xrightarrow[b]{a}", true).2 > short.2);
    assert!(dims(r"\xleftarrow{a}", true).0 > 0.);
    // Two spaced arrows keep a relation's spacing.
    assert!(
        dims(r"a\xrightarrow{x}b", true).0 > dims(r"a\xrightarrow{x}", true).0 + dims("b", true).0
    );
    let wide = dims(r"\overrightarrow{ABCD}", true);
    assert!(wide.1 > dims("ABCD", true).1 && (wide.0 - dims("ABCD", true).0).abs() < 1e-9);
    assert!(dims(r"\overleftarrow{x}", true).1 > dims("x", true).1);
}

#[test]
fn braces_take_labels_above_and_below() {
    let plain = dims("a+b", false);
    assert!(dims(r"\overbrace{a+b}", false).1 > plain.1);
    assert!(dims(r"\underbrace{a+b}", false).2 > plain.2);
    // Even in text style the label goes under the brace, not beside it.
    let labelled = dims(r"\underbrace{a+b}_{n}", false);
    let braced = dims(r"\underbrace{a+b}", false);
    assert!((labelled.0 - braced.0).abs() < 1e-9 && labelled.2 > braced.2);
    let above = dims(r"\overbrace{a+b}^{n}", false);
    assert!((above.0 - dims(r"\overbrace{a+b}", false).0).abs() < 1e-9);
    assert!(above.1 > dims(r"\overbrace{a+b}", false).1);
}

#[test]
fn font_and_style_switches_own_the_rest_of_their_group() {
    same(r"{\rm ab}", r"{\mathrm{a}\mathrm{b}}", true);
    same(r"x{\bf ab}y", r"x\mathbf{a}\mathbf{b}y", true);
    same(r"{\it ab}", r"\mathit{a}\mathit{b}", true);
    same(r"a{\rm b}c", r"a\mathrm{b}c", true);
    same(r"{\textstyle\sum_a^b}", r"{\textstyle\sum_a^b}", true);
    // Text style puts the limits beside the sum even in a display.
    assert!(dims(r"{\textstyle\sum_a^b}", true).1 < dims(r"\sum_a^b", true).1);
    assert!(dims(r"{\displaystyle\sum_a^b}", false).1 > dims(r"\sum_a^b", false).1);
    assert!(dims(r"{\scriptstyle x}", true).0 < dims("x", true).0);
    assert!(dims(r"{\scriptscriptstyle x}", true).0 < dims(r"{\scriptstyle x}", true).0);
    // A switch inside a matrix cell stays in its cell.
    assert!(parse(r"\begin{aligned}\rm a&b\\c&\bf d\end{aligned}").is_ok());
    assert!(parse(r"\rm a}").is_err());
}

#[test]
fn middle_delimiters_match_the_enclosing_pair() {
    let b = laid_out(r"\left\{\frac{a}{b}\middle|c\right\}", true);
    let mut heights = vec![];
    fn walk(b: &BoxNode, out: &mut Vec<f64>) {
        if matches!(b.kind, Kind::BigDelimiter(_, 4)) {
            out.push(b.ascent + b.descent);
        }
        for c in &b.children {
            walk(c, out);
        }
    }
    walk(&b, &mut heights);
    assert_eq!(heights.len(), 1);
    assert!(heights[0] > 1.5, "{heights:?}");
    let delimited = b
        .children
        .iter()
        .find(|c| c.kind == Kind::Delimited)
        .unwrap_or(&b);
    assert!(delimited.ascent + delimited.descent >= heights[0] - 1e-9);
    assert!(parse(r"a\middle|b").is_err());
    assert!(parse(r"\left(a\middle|b\middle|c\right)").is_ok());
    // Through a macro: the delimiter still sees the enclosing pair.
    let preamble = r"\newcommand{\mmid}{\mathrel{}\middle\vert\mathrel{}}";
    let (snapshot, range) = with_preamble(preamble, r"\left\{ x\mmid y\right\}");
    assert!(layout(&parse_range(&snapshot, range).unwrap(), true).is_ok());
    let (snapshot, range) = with_preamble(preamble, r"x\mmid y");
    assert!(parse_range(&snapshot, range).is_err());
}

#[test]
fn not_class_overrides_and_boxes() {
    let eq = dims("=", true);
    assert!((dims(r"\not=", true).0 - eq.0).abs() < 1e-9);
    assert!(glyphs(&laid_out(r"\not=", true)) == glyphs(&laid_out("=", true)) + 1);
    assert!(glyphs(&laid_out(r"a\not\in b", true)) > glyphs(&laid_out(r"a\in b", true)));
    // The class decides spacing: a relation is spaced like `=`, an ordinary atom is not.
    assert!((dims(r"a\mathrel{+}b", true).0 - dims("a=b", true).0).abs() < 1e-9);
    assert!((dims(r"a\mathbin{=}b", true).0 - dims("a+b", true).0).abs() < 1e-9);
    assert!(dims(r"a\mathrel{R}b", true).0 > dims(r"a\mathord{R}b", true).0);
    assert!(dims(r"a\mathpunct{R}b", true).0 > dims(r"a\mathord{R}b", true).0);
    // `\mathop` takes limits like a large operator.
    assert!(dims(r"\mathop{T}\limits_a^b", false).1 > dims(r"\mathop{T}\nolimits_a^b", false).1);
    assert!(dims(r"\mathop{T}_a", true).2 > dims(r"\mathop{T}\nolimits_a", true).2);
    let boxed = laid_out(r"\boxed{x}", true);
    let plain = laid_out("x", true);
    assert_eq!(rules(&boxed), 4);
    assert!(boxed.width > plain.width + 0.5 && boxed.ascent > plain.ascent);
}

#[test]
fn substack_dots_factorial_and_modulus() {
    let one = dims(r"\sum_{\substack{i}}a", true);
    let two = dims(r"\sum_{\substack{i<n\\j>m}}a", true);
    assert!(two.2 > one.2 + 0.2);
    assert!(parse(r"\substack{a\\b}").is_ok());
    assert!(parse(r"\substack{a").is_err());
    same(r"\dots", r"\ldots", true);
    same(r"\dotsb", r"\cdots", true);
    assert!(dims(r"\vdots", true).1 > dims(r"\ldots", true).1);
    assert!(dims(r"\ddots", true).0 > 0.);
    assert!(dims("n!", true).0 > dims("n", true).0);
    same(r"a\bmod b", r"a\mathbin{\mathrm{mod}}b", true);
    same(r"a\pmod n", r"a\quad(\mathrm{mod}\ n)", true);
    same(r"a\mod n", r"a\quad\mathrm{mod}\ n", true);
    // A user definition replaces the built-in one.
    let (snapshot, range) = with_preamble(r"\newcommand{\bmod}{M}", r"a\bmod b");
    let b = layout(&parse_range(&snapshot, range).unwrap(), true).unwrap();
    assert!((b.width - dims("aMb", true).0).abs() < 1e-9);
    // Text variants.
    same(r"\textrm{ab}", r"\text{ab}", true);
    same(r"\mbox{ab}", r"\text{ab}", true);
}

#[test]
fn arrays_text_math_operator_bodies_and_spaces() {
    // Column alignment of `array` follows its specification.
    let left = laid_out(r"\begin{array}{ll}a&b\\ccc&d\end{array}", true);
    let right = laid_out(r"\begin{array}{rl}a&b\\ccc&d\end{array}", true);
    let first_x = |b: &BoxNode| {
        let mut xs = vec![];
        fn walk(b: &BoxNode, xs: &mut Vec<f64>) {
            if b.kind == Kind::MatrixCell {
                xs.push(b.rect.x);
            }
            for c in &b.children {
                walk(c, xs);
            }
        }
        walk(b, &mut xs);
        xs[0]
    };
    assert!(first_x(&right) > first_x(&left) + 0.1);
    assert!(parse(r"\begin{array}{c|c}a&b\end{array}").is_err());
    assert!(parse(r"\begin{array}{lcr}a&b&c\end{array}").is_ok());
    assert!(dims(r"\begin{gathered}a\\bbb\end{gathered}", true).2 > 0.);
    // Dollar signs inside \text open and close math, instead of being printed.
    fn has_dollar(b: &BoxNode) -> bool {
        b.primitives
            .iter()
            .any(|p| matches!(p, Primitive::Glyph { character: '$', .. }))
            || b.children.iter().any(has_dollar)
    }
    assert!(!has_dollar(&laid_out(r"\text{a $x$ b}", true)));
    assert!(has_dollar(&laid_out(r"\text{a \$ b}", true)));
    assert_eq!(
        glyphs(&laid_out(r"\text{a $x$ b}", true)),
        glyphs(&laid_out(r"\text{a x b}", true))
    );
    assert!(parse(r"\text{a $x\in X$ b}").is_ok());
    assert!(parse(r"\text{a $x b}").is_err());
    // Operator names set in math mode are upright.
    same(
        r"\operatorname{d_{\mathrm c}}",
        r"\mathrm{d_{\mathrm c}}",
        true,
    );
    same(r"\operatorname P", r"\mathrm P", true);
    // Scripts with no base script an empty nucleus.
    assert!(parse("_0").is_ok() && parse("^*x").is_ok());
    assert!(dims("{}^2", true).1 > 0.5);
    assert!(dims("^2", true).0 > 0.);
    // Explicit lengths and control spaces.
    same(r"a\hspace{1em}b", r"a\quad b", true);
    same(r"a\hspace*{-3mu}b", r"a\!b", true);
    same(r"a\hspace{10pt}b", r"a\quad b", true);
    assert!(parse(r"a\hspace{1foo}b").is_err());
    same("a\\\nb", r"a\ b", true);
}

#[test]
fn row_spacing_and_infix_fractions() {
    let plain = dims(r"\begin{matrix}a\\b\end{matrix}", true);
    let spaced = dims(r"\begin{matrix}a\\[10pt]b\end{matrix}", true);
    assert!((spaced.1 + spaced.2 - plain.1 - plain.2 - 1.).abs() < 1e-9);
    // Space after the last row separator changes nothing.
    assert!(parse(r"\begin{matrix}a\\[2pt]\end{matrix}").is_ok());
    assert!(parse(r"\begin{matrix}a\\[2foo]b\end{matrix}").is_err());
    let n = parse(r"\begin{aligned}a&=b\\[3pt]c&=d\end{aligned}").unwrap();
    partition(&n, r"\begin{aligned}a&=b\\[3pt]c&=d\end{aligned}");
    same(r"{a\over b}", r"\frac{a}{b}", true);
    same(r"x{p+1\over q}y", r"x{\frac{p+1}{q}}y", false);
    same(r"{n\choose k}", r"\binom{n}{k}", true);
    assert!(parse(r"{a\over b\over c}").is_err());
    for s in [
        r"{a\over b}",
        r"a{n\choose k}+{1\over2}",
        r"\left({a\over b}\right)",
    ] {
        let n = parse(s).unwrap();
        partition(&n, s);
        boxes(&n, &layout(&n, true).unwrap());
    }
}

#[test]
fn package_delimiters_render_with_native_sizing_and_spacing() {
    same(
        r"\set{x|x>0}",
        r"\mathinner{\lbrace\,x\mid x>0\,\rbrace}",
        false,
    );
    same(r"\Set{x|x>0}", r"\left\{\:x\middle|x>0\:\right\}", false);
    same(
        r"\set{\left|x\right||x>0}",
        r"\mathinner{\lbrace\,\left|x\right|\mid x>0\,\rbrace}",
        false,
    );
    same(
        r"\bra{x}\ket{y}",
        r"\mathinner{\langle x|}\mathinner{|y\rangle}",
        false,
    );
    same(r"\braket{x}", r"\mathinner{\langle x\rangle}", false);
    same(
        r"\abs{\frac{a}{b}}",
        r"\left\lvert\frac{a}{b}\right\rvert",
        true,
    );
    same(r"\norm\Big{x}", r"\Bigl\lVert x\Bigr\rVert", false);
    same(r"\norm*{x}", r"\lVert x\rVert", false);
    assert!(parse(r"\set").is_err());
}

#[test]
fn paired_delimiter_accepts_an_explicit_size() {
    let defs = r"\DeclarePairedDelimiter{\norm}{(}{)}";
    for (formula, expected) in [
        (r"\norm{x}", "(x)"),
        (r"\norm*{\frac{a}{b}}", r"\left(\frac{a}{b}\right)"),
        (r"\norm[\Big]{x}", r"\Bigl(x\Bigr)"),
    ] {
        let src = format!("{defs}\x24{formula}\x24");
        let snapshot = Snapshot::parse(src);
        let start = defs.len() + 1;
        let span = SourceRange::new(start, start + formula.len());
        let node = parse_range(&snapshot, span).unwrap();
        let laid = layout(&node, true).unwrap();
        assert_eq!(
            (laid.width, laid.ascent, laid.descent),
            dims(expected, true)
        );
        assert_eq!(node.leaves(), vec![span]);
    }
}

#[test]
fn standalone_package_commands_expand_in_math() {
    same(r"\dd x", r"\mathrm{d} x", false);
    same(r"\dd[2] x", r"\mathrm{d}^{2}x", false);
    same(r"\ensuremath{\alpha+\beta}\xspace", r"\alpha+\beta", false);
    same(r"\text{if \ensuremath{x>0}}", r"\text{if $x>0$}", false);
    same(
        r"\varprojlim_{n} X",
        r"\operatorname*{\underset{\leftarrow}{\mathrm{lim}}}_{n} X",
        true,
    );
    for corner in [r"\llcorner", r"\lrcorner", r"\ulcorner", r"\urcorner"] {
        assert!(laid_out(corner, false).width > 0.);
    }
}
