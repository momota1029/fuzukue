use super::super::geometry::Drawing;
use super::*;

fn graph(s: &str) -> Graph {
    Graph::new(s, DEFAULT_LIMITS, DEFAULT_PARAMS, true, true).unwrap()
}
fn scene(text: &str) -> Drawing {
    let g = graph(text);
    Drawing {
        size: Pt(20_000, 10_000),
        objects: vec![g.object(Pt(750, 900), Pt(19_990, 9850), Graph::default_style(0))],
    }
}

#[test]
fn math_keys_wrap_the_selection_keep_the_lhs_and_place_the_caret() {
    for (key, selected, expected, before) in [
        ("π", "", "π", "π"),
        ("sin", "x+1", "sin(x+1)", "sin(x+1)"),
        ("²", "x = y+1", "x = (y+1)²", "x = (y+1)²"),
        ("√", "ｙ＝ ", "ｙ＝ sqrt()", "ｙ＝ sqrt("),
        ("cos", "f(x) = π", "f(x) = cos(π)", "f(x) = cos(π)"),
    ] {
        let (s, cursor) = math_key(key, selected).unwrap();
        assert_eq!(s, expected);
        assert_eq!(&s[..cursor], before);
    }
    assert_eq!(math_key("sin", "x\nx^2"), None);
}

#[test]
fn examples_reopen_and_edit_just_one_equation_or_field() {
    use super::super::source::Fragment;
    let article = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/tex-layout/graph-example.yu"
    ));
    let mut count = 0;
    for body in article
        .split("\n\n")
        .filter(|s| s.starts_with(r"\drawing("))
    {
        let source = body
            .trim()
            .replace("my b = ", "my b   =   ")
            .replace("width=90", "width = 90");
        let (d, map) = Drawing::mapped(&source).unwrap();
        assert_eq!(Drawing::parse(&d.code("\n")), Some(d.clone()));
        let row = Fragment::series(source.clone(), &d, &map, 0, 1).unwrap();
        let input = row.text();
        assert!(row.splice(&format!("{input}\n        {input}")).is_err());
        assert!(row.splice(&format!("{input}; my invalid = 2.0")).is_err());
        assert!(row.splice("pt(0, 0)").is_err());
        let edit = input.replace("width = 90", "width  =  75");
        let (result, mut scene, _) = row.splice(&edit).unwrap();
        assert_eq!(result, source.replace(input, &edit));
        let g = scene.objects[0].graph.as_mut().unwrap();
        assert_eq!(g.extra[0].width, 75);
        g.params[2] = -3.25;
        assert_eq!(
            scene.rewrite(&result, "\n"),
            result.replace("my c = 0.0", "my c = -3.25")
        );
        count += 1;
    }
    assert_eq!(count, 2);
}

#[test]
fn familiar_notation_and_precedence() {
    for (s, expected) in [
        ("y=−x²", -4.),
        ("(-x)^2", 4.),
        ("-x^2^3", -256.),
        ("x⁻²", 0.25),
        ("x**-2", 0.25),
        ("f(x) = ２ｘ＋３", 7.),
        ("a sin(π x / 4) + c", 1.5),
        ("x(x+1)", 6.),
        ("2(x+1)(x-1)", 6.),
        ("abx", 3.),
        ("ln(e) + log(100)", 3.),
        ("exp(ln(x))", 2.),
        ("cos(π) + √x²", 1.),
        ("0.5×x − .25÷x", 0.875),
        ("|-2x|", 4.),
        ("2|x - 3|", 2.),
        ("|x-4||2x|", 8.),
        ("--x", 2.),
        ("x - -x", 4.),
        ("x * --x", 4.),
        ("3e-3*x", 0.006),
        ("x + (1 - (2 - 3))", 4.),
    ] {
        let row = Equation::parse(s).unwrap();
        let Equation::Y(ref expr) = row else { panic!() };
        let y = expr.eval(2., DEFAULT_PARAMS);
        assert!((y - expected).abs() < 1e-9, "{s} gave {y}");
        assert_eq!(Equation::parse(&row.text()).unwrap(), row, "{s}");
        assert_eq!(
            Expr::read_yu(&expr.code(), 'x').as_ref(),
            Some(expr),
            "{s} -> {}",
            expr.code()
        );
    }
}

#[test]
fn source_reopens_real_functions_and_preserves_surroundings() {
    let text =
        "y = a sin(b x) + c\nx = y² / (3 + y^2)\n(2cos(t), sin(2t)) [-π,π]\n(1, t)\n1e-9 - x / -x";
    let mut s = scene(text);
    let mut second = s.objects[0].clone();
    second.graph.as_mut().unwrap().params[0] = 3.5;
    second.points[0] = Pt(0, 0);
    s.objects.push(second);
    let raw = s.code("\r\n");
    assert!(!raw.replace("\r\n", "").contains('\n'));
    assert!(raw.contains("my a = 1.5"));
    assert!(raw.contains("my a = 3.5"));
    assert!(raw.contains(r"\x -> a * plot_sin(b * x) + c"));
    assert_eq!(Drawing::parse(&raw), Some(s.clone()), "{raw}");
    let edited = raw.replacen("a * plot_sin", "a    *    plot_sin", 1);
    s.objects[1].graph.as_mut().unwrap().params[1] = -2.;
    let changed = s.rewrite(&edited, "\r\n");
    assert!(changed.contains("a    *    plot_sin"));
    assert_eq!(Drawing::parse(&changed), Some(s.clone()));
    let a = s.objects[0].graph.as_ref().unwrap();
    assert_eq!(graph(&a.text()), **a);
    for bad in [
        raw.replace("plot_sin", "unknown"),
        raw.replace("plot_sin", "sin"),
        raw.replace("b * x", "b x"),
        raw.replace("b * x", "b * y"),
        raw.replace("plot_sin(b * x)", "plot_sin(b * x) + builtin::abort \"!\""),
        raw.replace("my a", "my d"),
        raw.replace("my c", "my b"),
        raw.replace("plot_x(", "draw(circle(pt(0,0),100))\n        plot_x("),
        raw.replace("-6.0, -3.0", "6.0, -3.0"),
        raw.replace("pt(19240, 8950)", "pt(19500, 8950)"),
        raw.replace("my a = 1.5", "my a = 1e20"),
        raw.replace("1.5\r\n        my b", "1.5 my b"),
        raw.replace("b * x", "b * --x"),
    ] {
        assert!(Drawing::parse(&bad).is_none(), "{bad}");
    }
}

#[test]
fn inserting_or_removing_a_row_preserves_other_statements_and_indentation() {
    for separator in ["\r\n            ", "\n        ", "; "] {
        for at in 0..=3 {
            let original = scene("sin(x)\nx = 2y\n(cos(t), sin(t))");
            let raw = original
                .code("\n")
                .replace("\n        plot", &format!("{separator}plot"))
                .replace("width=80", "width   =  80")
                .replace("* y", "*    y");
            assert_eq!(Drawing::parse(&raw), Some(original.clone()), "{raw}");
            let mut added = original.clone();
            let obj = &mut added.objects[0];
            let g = obj.graph.as_mut().unwrap();
            g.rows.insert(at, Equation::parse("x+2").unwrap());
            if at == 0 {
                g.extra.insert(0, obj.style);
                obj.style = Graph::default_style(3);
            } else {
                g.extra.insert(at - 1, Graph::default_style(3));
            }
            let text = added.rewrite(&raw, "\n");
            assert_eq!(Drawing::parse(&text), Some(added), "{text}");
            assert_eq!(text.matches("width   =  80").count(), 3);
            assert!(text.contains("*    y"));
            assert_eq!(original.rewrite(&text, "\n"), raw);
        }
    }
}

#[test]
fn every_accepted_row_can_be_edited_again() {
    for text in [
        "x - -x",
        "a|x|²",
        "((x+2)^-2)^-3",
        "6x⁻³",
        &format!("{}x", "-".repeat(32)),
        &("x^-".repeat(16) + "x"),
        &("-x^".repeat(16) + "x"),
        &("x + ".repeat(63) + "x"),
        &format!("{}x{}", "pow(".repeat(30), ",2)".repeat(30)),
    ] {
        let d = scene(text);
        let code = d.code("\n");
        assert!(!code.contains("--"));
        assert_eq!(Drawing::parse(&code), Some(d), "{text}");
    }
    let mut d = scene("1/0");
    let g = d.objects[0].graph.as_mut().unwrap();
    g.axes = false;
    g.grid = false;
    assert!(Drawing::parse(&d.code("\n")).is_none());
}

#[test]
fn incomplete_equations_do_not_freeze_other_fields_or_rows() {
    let g = graph("a sin(x)\nx = y²\n(2 cos(t), 2 sin(t))");
    let fields = [0.5, f64::NAN, -1.];
    let next = g.while_typing(
        "a cos(x)\nx = y² +\n(3 cos(t), 2 sin(t))",
        Limits([-1., 1., 5., -5.]),
        fields,
    );
    assert_eq!(next.params, [0.5, 1., -1.]);
    assert_eq!(next.limits, g.limits);
    assert_ne!(next.rows[0], g.rows[0]);
    assert_eq!(next.rows[1], g.rows[1]);
    assert_ne!(next.rows[2], g.rows[2]);
    assert_eq!(next.trace(0, [0.5, 0.5]), Some([0., 0.5]));
    let pasted = next.while_typing("x +\ny = x", DEFAULT_LIMITS, DEFAULT_PARAMS);
    assert_eq!(pasted.rows, next.rows);
}

#[test]
fn bounded_grammar_reports_the_row_and_column() {
    let mut bad = vec![
        "y=x+",
        "a *",
        "()",
        "sin(",
        "x=y+z",
        "y=y^2",
        "y=2 3",
        "sqrt()",
        "x+y=3",
        "unknown(1)",
        "sin(x); draw(x)",
        "3.5.6",
        "1e200",
        "((t,t),x)",
        "x=t^2",
        "y=x=0",
        "(t,t)[0,0]",
        "(t,t)[0,a]",
        "(t,t)[sin(π),1]",
        "x^-",
        ".",
        "pt(x,1)",
        "plot_sin(x)",
        "3//x",
        "1,2",
    ];
    let deep = format!("{}x{}", "(".repeat(200), ")".repeat(200));
    let many = "x+".repeat(200) + "x";
    let powers = "pow(".repeat(20) + "x" + &",2)^2".repeat(20);
    bad.extend([deep.as_str(), many.as_str(), powers.as_str()]);
    for s in bad {
        assert!(Equation::parse(s).is_err(), "{s}");
    }
    let err = Graph::new("y=x\n\nx= y+?", DEFAULT_LIMITS, DEFAULT_PARAMS, true, true).unwrap_err();
    assert_eq!((err.line, err.column), (3, 6));
    for (s, why) in [
        (" \n", Problem::Empty),
        ("x\nx\nx\nx\nx\nx\nx", Problem::TooMany),
    ] {
        assert_eq!(
            Graph::new(s, DEFAULT_LIMITS, DEFAULT_PARAMS, true, true)
                .unwrap_err()
                .problem,
            why
        );
    }
}

#[test]
fn breaks_at_poles_clips_and_keeps_steep_straight_lines() {
    let dim = Pt(20000, 10000);
    let style = Graph::default_style(0);
    for s in [
        "1/x",
        "1/(x-0.013)",
        "tan(x)",
        "sqrt(x)",
        "ln(x)",
        "(-x)^0.5",
        "1/0",
        "0^0",
        "sin(1/0)",
        "exp(1000)",
    ] {
        let layout = graph(s).geometry(dim, style);
        let path = &layout.strokes.last().unwrap().points;
        for (_, p) in path {
            assert!(
                (1999.99..=18000.01).contains(&p[0]) && (999.99..=9000.01).contains(&p[1]),
                "{s} {p:?}"
            );
        }
        for segment in path.windows(2) {
            assert!(
                segment[1].0 || (segment[0].1[1] - segment[1].1[1]).abs() < 4000.,
                "{s} {segment:?}"
            );
        }
        if s.contains("/0") || s == "0^0" || s == "exp(1000)" {
            assert!(!layout.visible, "{s}");
        } else {
            assert!(layout.visible, "{s}");
        }
    }
    let g = graph("3000*(x-0.017)");
    let layout = g.geometry(dim, style);
    let points = &layout.strokes.last().unwrap().points;
    assert!(layout.visible && points.len() == 2);
    assert!((points[0].1[1] - points[1].1[1]).abs() > 7999.);
}

#[test]
fn readings_for_crossings_follow_visible_strokes_and_ignore_pen_lifts() {
    let mut g = graph("y = x\nx = -y");
    assert_eq!(g.crossings(), vec![[0.5, 0.5]]);
    g.axes = false;
    assert_eq!(g.crossings(), vec![[0.5, 0.5]]);
    let circle = graph("(2cos(t),2sin(t))");
    let hits = circle.crossings();
    assert_eq!(hits.len(), 4, "{hits:?}");
    for p in hits {
        let [x, y] = circle.limits.world(p);
        assert!((x.hypot(y) - 2.).abs() < 1e-5);
    }
    assert!(graph("1/x").crossings().is_empty());
    assert!(graph("x = 20").crossings().is_empty());
    let mut same = graph("sin(x)\nsin(x)");
    same.axes = false;
    assert!(same.crossings().is_empty());
    let mut two = graph("(cos(t),sin(t))\n(1+cos(t),sin(t))");
    two.axes = false;
    let hits = two.crossings();
    assert_eq!(hits.len(), 2);
    for p in hits {
        let [x, y] = two.limits.world(p);
        assert!((x - 0.5).abs() < 1e-4 && (y.abs() - 3f64.sqrt() / 2.).abs() < 1e-4);
    }
}

#[test]
fn resize_has_a_fixed_anchor_and_crossing_the_anchor_reopens_the_same_frame() {
    let mut object = graph("x").object(Pt(500, 500), Pt(16500, 8500), Graph::default_style(0));
    object.reshape(0, Pt(6500, 1000), true);
    let (a, b) = object.corners();
    assert_eq!(b, Pt(16500, 8500));
    assert_eq!(b.0 - a.0, 2 * (b.1 - a.1));
    object.reshape(0, Pt(19000, 5000), false);
    assert_eq!(object.points, [Pt(16500, 5000), Pt(19000, 8500)]);
    let d = Drawing {
        size: Pt(20000, 10000),
        objects: vec![object],
    };
    assert_eq!(Drawing::parse(&d.code("\n")), Some(d));
}

#[test]
fn fit_recovers_offscreen_curves_and_respects_independent_coordinates() {
    let size = Pt(20000, 10000);
    assert_eq!(graph("y=100").fit(size), Limits([-6., 6., 99., 101.]));
    assert_eq!(graph("x=-80").fit(size), Limits([-81., -79., -3., 3.]));
    assert_eq!(graph("1/0").fit(size), DEFAULT_LIMITS);
    let circle = graph("(50+2cos(t),10+2sin(t))");
    assert_eq!(circle.fit(size), Limits([45.2, 54.8, 7.6, 12.4]));
    assert_eq!(
        DEFAULT_LIMITS.equal_scale(Pt(5000, 5000)),
        Limits([-6., 6., -6., 6.])
    );
    let g = graph("y = sqrt(x)\nx=y^2");
    let [x0, x1, y0, y1] = g.fit(size).0;
    assert!(x0 <= -6. && x1 > 9. && y0 <= -3. && y1 >= 3.);
}

#[test]
fn pick_the_nearest_visible_stroke_in_screen_pixels() {
    let px = [600., 300.];
    let g = graph("y = 1\nx = 3\n(2 cos(t), 2 sin(t))\n1000*x");
    assert_eq!(g.hit([0.2, 0.38], px, 6.), Some(0));
    assert_eq!(g.hit([0.707, 0.6], px, 6.), Some(1));
    assert_eq!(g.hit([0.367, 0.5], px, 6.), Some(2));
    assert_eq!(g.hit([0.508, 0.5], px, 6.), Some(3));
    assert_eq!(g.hit([0.04, 0.5], px, 6.), None);
    assert_eq!(graph("1/x").hit([0.5, 0.5], px, 6.), None);
}

#[test]
fn tracing_and_pointer_anchored_navigation() {
    let g = graph("x²\nx=2y\n(2cos(t),2sin(t))");
    assert_eq!(g.trace(0, [0.5, 0.5]), Some([0., 0.]));
    let p = g.trace(1, [0.5, 0.3]).unwrap();
    assert!((p[0] - 3.).abs() < 1e-9 && (p[1] - 1.5).abs() < 1e-9);
    let q = g.trace(2, [0.5, 0.24]).unwrap();
    assert!(q[0].abs() < 1e-5 && (q[1] - 2.).abs() < 1e-5);
    let cursor = [0.3, 0.7];
    let pos = g.limits.world(cursor);
    let pos2 = g.limits.zoom(0.8, cursor).world(cursor);
    for k in 0..2 {
        assert!((pos[k] - pos2[k]).abs() < 1e-7);
    }
    assert_eq!(g.limits.pan([0.4, 0.4]), Limits([-12., 0., 0., 6.]));
    assert_eq!(g.limits.zoom(0., cursor), g.limits);
    assert_eq!(g.limits.zoom(f64::INFINITY, cursor), g.limits);
}

#[test]
fn promote_only_a_complete_number_and_keep_other_rows_untouched() {
    for (line, selection, expected, value) in [
        ("y = ２sin(３x)", "２", "y = b sin(３x)", 2.),
        ("y= -2.5x", "2.5", "y= -b x", 2.5),
        ("y=−２²", "−２", "y=−b²", 2.),
        ("x=y - 2.5", "- 2.5", "x=y - b", 2.5),
        ("y=x＋ １e-３", "＋ １e-３", "y=x＋ b", 0.001),
        ("x=4y+5", "4", "x=b y+5", 4.),
        ("y=x*2+2", "2", "y=x*b+2", 2.),
        ("(2cos(t), 3sin(t))", "3", "(2cos(t), b sin(t))", 3.),
        ("π + 3e-3 x", "3e-3", "π + b x", 0.003),
        ("y=0", "0", "y=b", 0.),
        ("y=x^3", "3", "y=x^b", 3.),
    ] {
        let mut g = graph(&format!("a x + c\n{line}"));
        let start = line.find(selection).unwrap();
        let end = start + selection.len();
        for range in [end..end, start..end] {
            let b = g.bind_number(line, range).unwrap();
            assert_eq!(b.field, 1);
            let mut updated = line.to_owned();
            updated.replace_range(b.range, &b.replacement);
            assert_eq!(updated, expected);
            assert_eq!(b.value, value);
            let new = Equation::parse(&updated).unwrap();
            let mut params = g.params;
            params[b.field] = value;
            for t in [-1.5, 0., 1., 2.] {
                assert_eq!(new.point(t, params), g.rows[1].point(t, g.params));
            }
            g.params[b.field] = 2.;
        }
    }
    for (s, part) in [
        ("y=12x", "1"),
        ("y=3.14", "14"),
        ("y=1e-4", "4"),
        ("x-2+3", "-2+3"),
        ("y=1e-4", "-4"),
        ("x²", "²"),
        ("sin(x)+2", "sin(x)"),
        ("y=10001", "10001"),
        ("(t,t) [0,3]", "3"),
        ("y=a+b+c+2", "2"),
    ] {
        let start = s.find(part).unwrap();
        assert!(
            graph(s).bind_number(s, start..start + part.len()).is_none(),
            "{s}"
        );
    }
}

fn handle(g: &Graph, point: [f64; 2], field: usize) -> Grip {
    g.grip(field, 0, g.position(point).unwrap(), [600., 300.], 7.)
        .unwrap()
}

#[test]
fn pulling_a_wave_vertex_or_asymptote_preserves_the_phase() {
    use std::f64::consts::FRAC_PI_2;
    for (text, start, field, end, expected) in [
        (DEFAULT_FORMULA, [FRAC_PI_2, 1.5], 0, [FRAC_PI_2, 2.5], 2.5),
        (
            DEFAULT_FORMULA,
            [FRAC_PI_2, 1.5],
            1,
            [FRAC_PI_2 * 2., 1.5],
            0.5,
        ),
        (DEFAULT_FORMULA, [0., 0.], 2, [0., -2.], -2.),
        ("y = a (x - b)^2 + c", [1., 0.], 1, [3., 0.], 3.),
        ("x = (y - b)^2", [0., 1.], 1, [0., -1.], -1.),
        ("x = a y + c", [1.5, 1.], 0, [3., 1.], 3.),
        ("a/(x-b)+c", [2., 1.5], 1, [0., 1.5], -1.),
        ("sin(2π x/b)", [0.25, 1.], 1, [0.75, 1.], 3.),
        ("x = y/(b+1)", [1., 2.], 1, [1., 1.], 0.),
        ("(x-b)/(b+1)", [3., 1.], 1, [1., 1.], 0.),
        ("(a cos(t)+b, a sin(t)+c)", [1., 1.5], 0, [1., 2.], 2.),
        ("(a cos(t)+b, a sin(t)+c)", [1., 1.5], 1, [3., 1.5], 3.),
        ("(a cos(t)+b, a sin(t)+c)", [1., 1.5], 2, [1., 1.], -0.5),
    ] {
        let mut g = graph(text);
        let h = handle(&g, start, field);
        let v = g.position(end).unwrap();
        let u = g.position(start).unwrap();
        let p = h.pull([v[0] - u[0], v[1] - u[1]], false).unwrap();
        assert!((p - expected).abs() <= 0.001, "{text}: {h:?} -> {p}");
        g.params[field] = p;
        let q = h.position(p);
        assert_eq!(g.hit(q, [600., 300.], 0.2), Some(0), "{text} : {q:?}");
        let world = g.limits.world(q);
        assert!(
            (world[0] - end[0]).hypot(world[1] - end[1]) < 0.001,
            "{text}: {world:?}"
        );
        assert_eq!(h.pull([0., 0.], false), Some(h.origin));
    }
}

#[test]
fn pull_rounds_inside_the_frame_and_never_crosses_a_zero_period() {
    let h = handle(&graph("a x"), [0.73, 0.73 * 1.5], 0);
    for sign in [-1., 1.] {
        assert_eq!(h.pull([0., -sign], true), Some(sign * 4.1));
        assert_eq!(h.pull([0., -sign], false), Some(sign * 4.109));
    }
    let h = handle(&graph("x / b"), [1., 1.], 1);
    assert_eq!(h.pull([-0.2, 0.], false), None);
    assert_eq!(h.pull([-0.064, 0.], true), Some(0.1));
    let h = handle(&graph("x / (b-2)"), [1., -1.], 1);
    assert_eq!(h.pull([-0.2, 0.], false), None);
    assert_eq!(h.pull([-0.064, 0.], true), Some(1.9));
    assert_eq!(h.pull([1. / 15., 0.], true), Some(0.));
}

#[test]
fn grip_stays_local_and_ignores_unstable_directions() {
    let g = graph(DEFAULT_FORMULA);
    let h = handle(&g, [0., 0.], 0);
    assert!(h.used);
    assert_eq!(h.direction(), None);
    let h = handle(&g, [1., 1.5 * 1f64.sin()], 1);
    assert!(h.pull([-0.2, 0.], false).is_none());
    let h = handle(&g, [0., 0.], 2);
    assert_eq!(h.pull([0.1, 0.], false), Some(0.));
    assert_eq!(h.pull([0., 0.123], true), Some(-0.9));
    assert_eq!(h.pull([0., 0.123], false), Some(-0.923));
    assert_eq!(h.pull([0., 1.], false), Some(-3.));
    let g = graph("x\na x + c");
    assert_eq!(handle(&g, [0., 0.], 2).row, 0);
    assert!(!handle(&g, [0., 0.], 2).used);
    assert_eq!(g.grip(2, 1, [0.5; 2], [800., 400.], 8.).unwrap().row, 1);
    assert!(g.grip(4, 1, [0.5; 2], [800., 400.], 8.).is_none());
    assert!(graph("a/(x-c)")
        .grip(2, 0, [0.5; 2], [800., 400.], 8.)
        .is_none());
    assert!(handle(&graph("a² x"), [2. / 3., 1.5], 0)
        .direction()
        .is_none());
    assert!(handle(&graph("sin(b x)+x"), [0., 0.], 1)
        .direction()
        .is_none());
}

#[test]
fn comparison_has_its_own_color_and_tracks_the_other_parameters() {
    let mut g = graph(DEFAULT_FORMULA);
    let fixed = g.fix_field(DEFAULT_FORMULA, 0, "1.5").unwrap();
    assert_eq!(g.comparison_ink(COLORS[0], &fixed), Some(COLORS[1]));
    assert_eq!(g.comparison_ink(COLORS[1], &fixed), Some(COLORS[0]));
    g = graph(&format!("{DEFAULT_FORMULA}\n{fixed}"));
    assert_eq!(g.comparison_ink(COLORS[0], "1.50*sin(b*x)+c"), None);
    g.params[0] = 2.5;
    g.params[2] = 0.5;
    let t = std::f64::consts::FRAC_PI_2;
    assert_eq!(g.rows[0].point(t, g.params)[1], 3.);
    assert_eq!(g.rows[1].point(t, g.params)[1], 2.);
    let another = g.fix_field(DEFAULT_FORMULA, 0, "2.5").unwrap();
    assert_eq!(g.comparison_ink(COLORS[0], &another), Some(COLORS[2]));
    assert_eq!(
        graph("a\nx\n2\n3\n4\n5").comparison_ink(COLORS[0], "1"),
        None
    );
}

#[test]
fn fixing_a_coefficient_is_local_and_preserves_sign_spacing_and_implicit_products() {
    for (before, value, after) in [
        ("y = a x + 1", "2", "y = 2 x + 1"),
        ("2a + abx", "3", "2(3) + 3bx"),
        (
            "y =  sin(a x) + a",
            "π / 2",
            "y =  sin((π / 2) x) + (π / 2)",
        ),
        ("y = Ａ² + ax", "-2", "y = (-2)² + (-2)x"),
        ("tan(a x) + abs(a)", "3", "tan(3 x) + abs(3)"),
        (
            "(a cos(t), a sin(t)) [0,6π]",
            "2",
            "(2 cos(t), 2 sin(t)) [0,6π]",
        ),
        ("x = ya + a", "1/3", "x = y(1/3) + (1/3)"),
    ] {
        let mut g = graph(&format!("{before}\ny=a x"));
        g.params[0] = scalar(value).unwrap();
        assert_eq!(g.fix_field(before, 0, value).unwrap(), after);
        let new = Equation::parse(after).unwrap();
        let mut params = g.params;
        params[0] += 1.;
        for t in [-0.5, 0., 0.75] {
            assert_eq!(g.rows[0].point(t, g.params), new.point(t, params));
        }
        g.rows[0] = new;
        assert!(!g.uses_field(0, 0));
        assert!(g.uses_field(1, 0));
        assert_eq!(
            g.unused_parameter(),
            Some(if before.contains("abx") { 2 } else { 1 })
        );
        assert_eq!(g.fix_field(after, 0, value), None);
        assert_eq!(g.fix_field(before, 0, "4"), None);
    }
}
