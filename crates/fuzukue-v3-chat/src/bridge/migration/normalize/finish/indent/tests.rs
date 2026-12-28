use super::*;
use crate::bridge::migration::normalize::Document;
use serde_json::json;

fn format(source: &str, map: &Value) -> String {
    let mut edits = manuscript(source, map).unwrap();
    edits.sort_by_key(|c| (c.start, c.end));
    let mut out = String::new();
    let mut last = 0;
    for c in edits {
        out.push_str(&source[last..c.start]);
        out.push_str(&c.insert);
        last = c.end;
    }
    out.push_str(&source[last..]);
    out
}

#[test]
fn label_options_caption_and_nested_blocks_do_not_consume_the_next_paragraph() {
    let input = r#"my sample = "{x}"
...
\frame(ref="a)b")[A \emph[title]]{

\lemma:result{If $ x>0 $,

\enumerate{

1. First.
2. Second.

}

}

\proof{Done.
}

}

After.
"#;
    let expected = r#"my sample = "{x}"
...
\frame(ref="a)b")[A \emph[title]]:
    \lemma:result:
        If $ x>0 $,

        \enumerate:
            1. First.
            2. Second.

    \proof:
        Done.

After.
"#;
    let map = json!({"items":[]});
    assert_eq!(format(input, &map), expected);
    assert_eq!(format(expected, &map), expected);
}

#[test]
fn leave_code_empty_arguments_and_inline_braces_intact() {
    let input = r#"my literal = "}"
...
\proof{}

\inline{one}

\drawing(10,20,{
    text_at(pt(1,2),"}{")
})

\example{

}

\unmatched{
"#;
    assert_eq!(format(input, &json!({"items":[]})), input);
}

#[test]
fn inline_calls_and_quoted_delimiters_keep_their_outer_argument() {
    let input = r#"header
...
\frame[Closing \chars("]")]{

\proof{First \emph{step}, then \chars("}").
Next.
}

\example{An \emph{inline} statement.}

}

After.
"#;
    let expected = r#"header
...
\frame[Closing \chars("]")]:
    \proof:
        First \emph{step}, then \chars("}").
        Next.

    \example{An \emph{inline} statement.}

After.
"#;
    let map = json!({"items":[]});
    assert_eq!(format(input, &map), expected);
    let blank = "header\n...\n\\proof{  \t\n \n}\n";
    assert_eq!(format(blank, &map), blank);
}

#[test]
fn indent_the_indexed_equation_only_once() {
    let input = "header\n...\n\\proof{By definition,\n\n$$:eq_x\nx = 1\n$$\n\n}\n\nDone.\n";
    let apply = |text: &str| {
        let map = json!({"items":[],"math":{"formulas":[{
            "kind":"equation","yu_start":text.find("$$").unwrap(),"yu_end":text.rfind("$$").unwrap()+2
        }]}});
        format(text, &map)
    };
    let expected="header\n...\n\\proof:\n    By definition,\n\n    $$:eq_x\n        x = 1\n    $$\n\nDone.\n";
    assert_eq!(apply(input), expected);
    assert_eq!(apply(expected), expected);
    let stray = input.replace("\n$$\n\n}", "\n $$\n\n}");
    assert_eq!(apply(&stray), expected);
    let titled = "header\n...\n    $$:\n        a\n          + b\n    $$\n";
    assert_eq!(apply(&titled.replace("\n    $$\n", "\n $$\n")), titled);
}

#[test]
fn nested_minipage_keeps_braces_tabs_and_markup_inside_a_fence_literal() {
    let code = "int main() {\n\treturn 0;\n}\n}{\n\\sample{\n$$";
    let input = format!("head\n...\n\\minipage{{\n\n```listing C\n{code}\n```\n\n\\minipage{{\n\nNote.\n\n}}\n\n}}\n\nAfter.");
    let indented = code.replace('\n', "\n    ");
    let output = format!("head\n...\n\\minipage:\n    ```listing C\n    {indented}\n    ```\n\n    \\minipage:\n        Note.\n\nAfter.");
    assert_eq!(format(&input, &json!({"items":[]})), output);
}

#[test]
fn two_panes_avoid_capturing_existing_names() {
    let input = "my left_pane = 1\n...\n\\split_columns(0.5, 0.4){\n\nLeft.\n\n}{\n\nRight.\n\n}\n";
    let expected="my left_pane = 1\n...\n\\my left_pane2:\n    Left.\n\n\\split_columns(0.5, 0.4, left_pane2):\n    Right.\n";
    assert_eq!(format(input, &json!({"items":[]})), expected);
}

#[test]
fn upgrade_matches_delimiters_when_edits_move_lines_and_math() {
    let old = "head\n...\n\\proof{First.\n\n$$:eq\nx=1\n$$\n\n}\n\nEnd.";
    let saved = old.replace("First.", "最初の行。");
    let local = saved.replace("x=1", "w=1").replace("End.", "終わり。");
    let map = json!({"items":[], "draft":{"source":old}, "math":{"formulas":[{
        "kind":"equation","yu_start":old.find("$$").unwrap(),"yu_end":old.rfind("$$").unwrap()+2
    }]}});
    let rebase = |text: &str| Document::indented_versions(&map, old, &saved, text);
    let (baseline, accepted, edited) = rebase(&local).unwrap().unwrap();
    let expected = "head\n...\n\\proof:\n    First.\n\n    $$:eq\n        x=1\n    $$\n\nEnd.";
    assert_eq!(baseline, expected);
    assert_eq!(accepted, expected.replace("First.", "最初の行。"));
    assert_eq!(
        edited,
        accepted.replace("x=1", "w=1").replace("End.", "終わり。")
    );
    let more = local.replace("最初", "一行追加\n\n最初");
    let (_, _, revised) = rebase(&more).unwrap().unwrap();
    assert_eq!(revised, edited.replace("最初", "一行追加\n\n    最初"));
    for changed in [
        local.replace("\\proof{", "\\lemma{"),
        local.replace("$$:eq", "$$:different"),
        local.replace("}\n", "削除不可\n"),
        local.replace("}\n", "} More\n"),
    ] {
        assert!(rebase(&changed).is_err(), "{changed}");
    }
}

#[test]
fn distinct_closing_items_keep_their_own_line_breaks() {
    let input = "header\n...\n\\one{\n\n\\two{\n\n\\three{終\n\n}\n\n}\n\n}\n\nNext.";
    let items = input
        .match_indices("}\n\n")
        .map(|(at, _)| json!({"yu_start":at,"yu_end":at+3}))
        .collect::<Vec<_>>();
    let result = format(input, &json!({"items":items}));
    let at = result.find("終").unwrap() + "終".len();
    assert_eq!(&result[at..], "\n\n\n\nNext.");
    let mut ranges = [
        (0, at + 1),
        (at + 1, at + 1),
        (at + 1, at + 1),
        (at + 1, at + 4),
        (at + 4, result.len()),
    ];
    assert!(delimiters(&result, &mut ranges));
    assert_eq!(ranges[0].1, at);
    for &(lo, hi) in &ranges[1..4] {
        assert!(lo < hi && result[lo..hi].trim().is_empty());
    }
    assert!(ranges.windows(2).all(|w| w[0].1 == w[1].0));
}

fn spaced(source: &str, map: &Value) -> String {
    let mut result = source.to_owned();
    let mut changes = spacing(source, map);
    changes.sort_by_key(|c| c.start);
    for c in changes.into_iter().rev() {
        result.replace_range(c.start..c.end, &c.insert);
    }
    result
}

#[test]
fn display_rows_inherit_the_margin_without_splitting_calls_or_strings() {
    let apply = |s: &str| {
        let start = s.find("$$").unwrap();
        let end = s.rfind("$$").unwrap() + 2;
        spaced(
            s,
            &json!({"math":{"formulas":[{"kind":"display","yu_start":start,"yu_end":end}]}}),
        )
    };
    let before = r#"\proof:
    $$ \Gauss;(x) & = "a \ b" \  & = z \ & = 0 $$
Outside."#;
    let after = r#"\proof:
    $$
        \Gauss;(x) & = "a \ b" \
        & = z \
        & = 0
    $$
Outside."#;
    assert_eq!(apply(before), after);
    assert_eq!(apply(after), after);

    let row = "    $$ c & =d+3 $$";
    let aligned = "    $$\n        c & =d+3\n    $$";
    assert_eq!(apply(row), aligned);
    assert_eq!(apply(aligned), aligned);
    let literal = r#"    $$ "a & b" $$"#;
    assert_eq!(apply(literal), literal);

    let labelled = "$$:eq_pair\n    x &=1 \\ & =z\n$$";
    let expected = "$$:eq_pair\n    x &=1 \\\n    & =z\n$$";
    assert_eq!(apply(labelled), expected);
    assert_eq!(apply(expected), expected);
    let prose = "    A sentence. \t  \n\n    $$ x=y $$";
    assert_eq!(apply(prose), "    A sentence.\n\n    $$ x=y $$");
    for text in [
        "  \n\n$$ x=y $$",
        "Code  \n$$ x=y $$",
        "Keep. \n\n$$ x=y $$ and text",
    ] {
        assert_eq!(apply(text), text);
    }
    let inline = r#"A $$ x \ y $$ in prose."#;
    assert_eq!(apply(inline), inline);
}

#[test]
fn spare_paragraph_breaks_respect_mapped_closings_and_the_odd_newline() {
    let source = "my a = 1\n\n\n\n...\n\n\n\nFirst\n\n\n\n\nNext\n\n\n\n\n\nAfter";
    let at = source.find("Next").unwrap() + 4;
    let items = (0..3)
        .map(|n| json!({"yu_start":at+n,"yu_end":at+n+1}))
        .collect::<Vec<_>>();
    assert_eq!(
        spaced(source, &json!({"items":items})),
        "my a = 1\n\n\n\n...\n\nFirst\n\n\nNext\n\n\n\nAfter"
    );
}

#[test]
fn multiline_cases_and_nested_matrices_follow_their_argument_boundaries() {
    let apply = |s: &str| {
        let start = s.find("$$").unwrap();
        let end = s.rfind("$$").unwrap() + 2;
        spaced(
            s,
            &json!({"math":{"formulas":[{"kind":"display","yu_start":start,"yu_end":end}]}}),
        )
    };
    let compact = r#"    $$ f(x)=cases(mat(1,frac(a,b); 3,4) & x in \R;, "a,b" & x<0,) $$"#;
    let long = r#"    $$
        f(x)=cases(
            mat(
                1,frac(a,b);
                3,4
            ) & x in \R;,
            "a,b" & x<0,
        )
    $$"#;
    assert_eq!(apply(compact), long);
    assert_eq!(apply(long), long);
    let labelled = r#"$$:pair
    bmat(\R; + x,0;0,"\u{3b}") + mat(1,2)
$$"#;
    let expanded = r#"$$:pair
    bmat(
        \R; + x,0;
        0,"\u{3b}"
    ) + mat(1,2)
$$"#;
    assert_eq!(apply(labelled), expanded);
    assert_eq!(apply(expanded), expanded);
    for s in [
        r#"$$ "cases(a,b)" + mat(a,b) $$"#,
        r"$$ \cases(x,y) $$",
        r"$$ cases(a,) $$",
        r"$$ substack(i;j) $$",
        r"$$ cases(a,b $$",
        r"Text $$ mat(a;b) $$ here.",
    ] {
        assert_eq!(apply(s), s);
    }
}

#[test]
fn adjacent_displays_keep_the_margin_and_never_join_separate_map_items() {
    let source = "    $$ x $$\n\n \t \n\n    $$ y $$";
    let second = source.rfind("$$ y").unwrap();
    let apply = |item| {
        spaced(
            source,
            &json!({"math":{"formulas":[
                {"item":0,"kind":"display","yu_start":4,"yu_end":11},
                {"item":item,"kind":"display","yu_start":second,"yu_end":source.len()}
            ]}}),
        )
    };
    assert_eq!(apply(0), "    $$ x $$\n\n    $$ y $$");
    assert_eq!(apply(1), source);
}

#[test]
fn multline_and_gather_ignore_padding_at_the_ends_of_math_atoms() {
    let apply = |text: &str| {
        let start = text.find("$$").unwrap();
        let end = text.rfind("$$").unwrap() + 2;
        spaced(
            text,
            &json!({"math":{"formulas":[{"kind":"equation","yu_start":start,"yu_end":end}]}}),
        )
    };
    let source = r#"\proof:
    $$:eq_limit
        multline( Delta(x, y) Big(bar) ,
          " , " x+y,
           Big(bar) + t )
    $$"#;
    let expected = r#"\proof:
    $$:eq_limit
        multline(Delta(x, y) Big(bar),
          " , " x+y,
          Big(bar) + t)
    $$"#;
    assert_eq!(apply(source), expected);
    assert_eq!(apply(expected), expected);
    let gathered = "$$\n    gather(p \",\" ,\n      \" and \" q)\n$$";
    assert_eq!(
        apply(gathered),
        "$$\n    gather(p \",\",\n      \" and \" q)\n$$"
    );
    for text in [
        "$$ gather(x, y) $$",
        "$$\n    \\multline( x ,\n       y )\n$$",
        "$$\n    gather( \"a,\n       b\" )\n$$",
    ] {
        assert_eq!(apply(text), text);
    }
}

#[test]
fn styled_display_ends_before_the_next_paragraph_of_a_statement() {
    let source = r"\document
...
\lemma{

Before.

\textcolor(0,0,255){

$$ x = 1 $$

}

   \blue[\sans_serif[Hence]]

\textcolor(255,0,0){

$$ y = 2 $$

}

  as $ k -> infinity $.

    Offset text.
}
";
    let expected = r"\document
...
\lemma:
    Before.

    \textcolor(0,0,255):
        $$ x = 1 $$

    \blue[\sans_serif[Hence]]

    \textcolor(255,0,0):
        $$ y = 2 $$

    as $ k -> infinity $.

        Offset text.
";
    let map = json!({"items":[]});
    assert_eq!(format(source, &map), expected);
    assert_eq!(format(expected, &map), expected);
}
