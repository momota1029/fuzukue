//! Review the editable text of a Yumark manuscript, never the rendered strings.
//! An isolated letter can equally be a name or a variable. Only the author can decide.
use super::*;
use std::ops::Range;
use yu_syntax::SyntaxKind as K;

fn prose(source: &str) -> Vec<Range<usize>> {
    let raw = source.trim_start_matches('\u{feff}');
    let bom = source.len() - raw.len();
    let root = article::syntax::parse(raw);
    root.descendants_with_tokens()
        .filter_map(|part| {
            let t = part.into_token()?;
            if t.kind() != K::YmText
                || t.parent()?.ancestors().any(|n| {
                    matches!(
                        n.kind(),
                        K::YmCodeFence
                            | K::YmInlineCode
                            | K::BlockMathExpression
                            | K::InlineMathExpression
                            | K::YmYulangArgs
                            | K::YmInlineApplyHead
                            | K::YmCommandArgs
                            | K::YmInlineImage
                    )
                })
            {
                return None;
            }
            let r = t.text_range();
            let span = usize::from(r.start()) + bom..usize::from(r.end()) + bom;
            let content = source.get(span.clone())?;
            // Some unresolved shorthand commands are ordinary text nodes
            // in the empty syntax environment. Protect the raw argument as well.
            let prefix = source[..span.start].rsplit('\n').next()?;
            let last = prefix.rsplit(char::is_whitespace).next()?;
            if content.contains('\\')
                || content.trim_start().starts_with("//")
                || prefix.trim_start().starts_with("//")
                || content.contains("://")
                || last.contains("://")
                || last.ends_with("#:")
                // The first argument of math_grid is column alignment, even
                // when the parser represents its letters as ordinary text.
                || prefix.rsplit_once("\\math_grid").is_some_and(|(_,tail)|
                    tail.contains('[') && !tail.contains(']'))
                || last.rsplit_once('\\').is_some_and(|(_, tail)| {
                    !tail.contains([';', '[', '{', ']', '}']) && tail.contains([':', '('])
                })
            {
                return None;
            }
            Some(span)
        })
        .collect()
}

fn candidates(source: &str, spans: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut found = vec![];
    for span in spans {
        let s = &source[span.clone()];
        let identifier = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let mut begin = None;
        let mut end = 0;
        let mut depth = 0usize;
        for (i, c) in s.char_indices() {
            let next = i + c.len_utf8();
            let before = &source[..span.start + i];
            let after = &source[span.start + next..];
            let enumerator = c == 'i' && before.ends_with('（') && after.starts_with('）');
            let initial = c.is_ascii_uppercase()
                && after
                    .strip_prefix(". ")
                    .is_some_and(|name| name.starts_with(|ch: char| ch.is_ascii_uppercase()));
            // A Roman volume after an author's name and a title.
            let volume = c == 'I'
                && before.ends_with(' ')
                && before.rsplit('\n').next().is_some_and(|line| {
                    line.contains(". ")
                        && line.contains(", ")
                        && line
                            .trim_end()
                            .ends_with(|ch: char| ch.is_ascii_lowercase())
                });
            let single = c.is_ascii_alphabetic()
                && !enumerator
                && !initial
                && !volume
                && !s[..i].ends_with(identifier)
                && !s[next..].starts_with(identifier);
            let number = c.is_ascii_digit()
                && !s[..i].ends_with(identifier)
                && s[next..]
                    .trim_start_matches(|k: char| k.is_ascii_digit() || k == ' ')
                    .starts_with(|k: char| "∈∉≤≥≠=＝<>".contains(k));
            if single
                || number
                || (c == ')' && depth > 0)
                || (depth > 0 && (c == ',' || c == '，'))
                || "∈∉⊆⊂⊇∅∧∨¬⇒⇔∀∃⊢⊨≤≥≠∫∑ℕℝℚℤℂαβγδεθλμνπσφωΓΔΩ".contains(c)
                || (begin.is_some() && (c.is_ascii_digit() || "(+-=→×∪∩^_<>＝：".contains(c)))
            {
                begin.get_or_insert(i);
                if c == '(' {
                    depth += 1;
                } else if c == ')' {
                    depth -= 1;
                }
                end = next;
            } else if c != ' ' {
                depth = 0;
                if let Some(start) = begin.take() {
                    found.push(span.start + start..span.start + end);
                }
            }
        }
        if let Some(start) = begin {
            found.push(span.start + start..span.start + end);
        }
    }
    found
}

// The author can also select the single symbol in $N$ or $italic(N)$.
// Only replace a whole, simple mathematical atom. Leave commands, labels,
// strings, excerpts of complex expressions and existing styles untouched.
fn notation_edit(
    src: &str,
    selection: Range<usize>,
    italic: bool,
    numbers: bool,
) -> Option<(Range<usize>, String)> {
    if selection.is_empty() {
        return None;
    }
    let raw = src.get(selection.clone())?;
    let formatted = paper::inline_notation(raw, italic, numbers)?;
    if prose(src)
        .iter()
        .any(|r| r.start <= selection.start && selection.end <= r.end)
    {
        return Some((selection, formatted));
    }
    if raw.len() != 1 || !raw.as_bytes()[0].is_ascii_uppercase() {
        return None;
    }
    let doc = src.trim_start_matches('\u{feff}');
    let bom = src.len() - doc.len();
    for node in article::syntax::parse(doc)
        .descendants()
        .filter(|n| n.kind() == K::InlineMathExpression)
    {
        let r = node.text_range();
        let range = usize::from(r.start()) + bom..usize::from(r.end()) + bom;
        if range.start >= selection.start || selection.end >= range.end {
            continue;
        }
        let formula = src.get(range.clone())?;
        if (formula == format!("${raw}$") || (numbers && formula == format!("$italic({raw})$")))
            && formula != formatted
        {
            return Some((range, formatted));
        }
    }
    None
}

fn candidate(list: &[Range<usize>], selected: Range<usize>, previous: bool) -> Option<usize> {
    if list.is_empty() {
        return None;
    }
    Some(if previous {
        list.partition_point(|r| r.end <= selected.start)
            .checked_sub(1)
            .unwrap_or(list.len() - 1)
    } else {
        list.partition_point(|r| r.start < selected.end) % list.len()
    })
}

impl Desk {
    pub(super) fn review_math(&mut self, w: &mut Window, cx: &mut Cx) {
        self.step_math(false, w, cx);
    }
    fn step_math(&mut self, previous: bool, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let source = text(&self.source, cx);
        let selected = self.source.read(cx).selected_range();
        let list = candidates(&source, &prose(&source));
        let Some(index) = candidate(&list, selected, previous) else {
            self.math_review = None;
            self.status = tr!("nav-math-none").into();
            return;
        };
        if !self.panes.code() {
            self.set_panes(Panes::Both, w, cx);
        }
        let r = &list[index];
        self.paper.update(cx, |p, cx| p.focus_source(cx));
        self.source_jump = None;
        self.source.update(cx, |e, cx| {
            e.focus(w, cx);
            e.set_selected_range(r.clone(), cx);
        });
        self.math_review = Some((index + 1, list.len(), r.clone()));
        if self.panes == Panes::Both && self.editor_options.click_sync {
            self.request_jump(true, w, cx);
        }
    }

    pub(super) fn enclose_math(&mut self, numbers: bool, w: &mut Window, cx: &mut Cx) {
        self.apply_notation(numbers, self.editor_options.italic_variables, w, cx)
    }
    pub(super) fn italic_selection(&mut self, w: &mut Window, cx: &mut Cx) {
        self.apply_notation(false, true, w, cx)
    }
    fn apply_notation(&mut self, numbers: bool, italic: bool, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx)
            || self.paper.read(cx).composing()
            || !self.conflicts.is_empty()
            || !self.source.read(cx).is_editable()
            || self.known.source.is_empty()
        {
            return;
        }
        let src = text(&self.source, cx);
        let span = self.source.read(cx).selected_range();
        let Some((span, value)) = notation_edit(&src, span, italic, numbers) else {
            self.status = if numbers {
                tr!("nav-number-hint")
            } else {
                tr!("nav-math-hint")
            }
            .into();
            return;
        };
        self.paper.update(cx, |p, cx| p.focus_source(cx));
        self.source.update(cx, |e, cx| {
            let at = span.start + value.len();
            e.focus(w, cx);
            e.replace_range_atomically(span, &value, w, cx);
            e.set_selected_range(at..at, cx);
        });
        if self.math_review.take().is_some() {
            // Advance only the selection. Every conversion requires a new click.
            let field = self.source.clone();
            let after = field.read(cx).text().clone();
            cx.defer_in(w, move |s, w, cx| {
                if s.source == field
                    && s.panes.code()
                    && s.can_insert(cx)
                    && ropey::extra::esoterica::ropes_are_instances(
                        &after,
                        s.source.read(cx).text(),
                    )
                {
                    s.review_math(w, cx);
                    cx.notify();
                }
            });
        }
    }
    pub(super) fn italic_option(&self, cx: &Cx) -> AnyElement {
        btn(
            "uppercase-style",
            tr!("nav-math-style"),
            self.editor_options.italic_variables,
            cx,
            |s, _, _| s.change_editor_options(|o| o.italic_variables = !o.italic_variables),
        )
    }
    pub(super) fn notation_tools(&self, cx: &Cx) -> impl IntoElement {
        let mut row = h_flex()
            .id("notation-tools")
            .w_full()
            .flex_none()
            .overflow_x_scroll()
            .h(px(36.))
            .px_1()
            .gap_1()
            .bg(rgb(PAPER))
            .border_b_1()
            .border_color(rgb(LINE));
        if let Some((i, n, _)) = &self.math_review {
            row = row
                .child(label(format!("{}  {i}/{n}", tr!("nav-math-review"))).whitespace_nowrap());
        }
        for (prev, id, glyph, name) in [
            (true, "prev-math", "‹", tr!("compact-prev")),
            (false, "review-math", "›", tr!("compact-next")),
        ] {
            row = row.child(
                div()
                    .id(id)
                    .tooltip(move |w, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(name).build(w, cx)
                    })
                    .child(btn(
                        &format!("{id}-step"),
                        glyph,
                        false,
                        cx,
                        move |s, w, cx| s.step_math(prev, w, cx),
                    )),
            );
        }
        row.child(btn(
            "make-math",
            tr!("compact-convert"),
            true,
            cx,
            |s, w, cx| s.enclose_math(false, w, cx),
        ))
        .when(self.number_selected(cx), |row| {
            row.child(btn("number-system", "ℕ", false, cx, |s, w, cx| {
                s.enclose_math(true, w, cx)
            }))
        })
        .child(btn("close-review", "×", false, cx, |s, _, _| {
            s.math_review = None
        }))
    }
    fn number_selected(&self, cx: &Cx) -> bool {
        let field = self.source.read(cx);
        let r = field.selected_range();
        r.len() == 1
            && paper::inline_notation(&field.text().slice(r).to_string(), false, true).is_some()
    }
    pub(super) fn selection_tools(&self, cx: &Cx) -> Option<AnyElement> {
        let field = self.source.read(cx);
        let r = field.selected_range();
        if r.is_empty()
            || r.len() > 256
            || self.paper.read(cx).on_paper()
            || self.paper.read(cx).composing()
            || !self.can_insert(cx)
        {
            return None;
        }
        // Do not parse the manuscript on every frame of a drag. The action
        // checks the actual syntax node and the current range again on click.
        let raw = field.text().slice(r).to_string();
        paper::inline_notation(&raw, false, false)?;
        let number = self.number_selected(cx);
        let upper = raw.chars().any(|c| c.is_ascii_uppercase());
        let (cursor, line) = field.cursor_layout()?;
        let clip = field.input_bounds();
        let position = cursor.center() + field.scroll_offset();
        if !clip.contains(&position) {
            return None;
        }
        let width = px(72. + if number { 34. } else { 0. } + if upper { 52. } else { 0. });
        let x = (position.x - clip.left() - width * 0.5)
            .min(clip.size.width - width - px(4.))
            .max(px(2.));
        let y = position.y - clip.top();
        let above = y - line * 0.5 - px(41.);
        let top = if above >= px(2.) {
            above
        } else {
            y + line * 0.5 + px(4.)
        };
        Some(
            h_flex()
                .id("selection-math")
                .absolute()
                .top(top)
                .left(x)
                .px_1()
                .h(px(36.))
                .rounded_lg()
                .border_1()
                .border_color(rgb(LINE))
                .bg(rgb(PAPER))
                .shadow_md()
                .occlude()
                .on_mouse_down(gpui_kit::MouseButton::Left, |_, w, cx| {
                    w.prevent_default();
                    cx.stop_propagation()
                })
                .child(btn(
                    "make-math",
                    tr!("compact-convert"),
                    true,
                    cx,
                    |s, w, cx| s.enclose_math(false, w, cx),
                ))
                .when(number, |d| {
                    d.child(btn("number-system", "ℕ", false, cx, |s, w, cx| {
                        s.enclose_math(true, w, cx)
                    }))
                })
                .when(upper, |d| {
                    d.child(btn(
                        "italic-math",
                        tr!("compact-italic"),
                        false,
                        cx,
                        Self::italic_selection,
                    ))
                })
                .into_any_element(),
        )
    }
}

#[test]
fn review_moves_both_ways_and_wraps() {
    let list = [3..4, 9..17, 21..22];
    assert_eq!(candidate(&[], 0..0, false), None);
    assert_eq!(candidate(&list, 0..0, false), Some(0));
    assert_eq!(candidate(&list, 3..4, true), Some(2));
    assert_eq!(candidate(&list, 21..22, false), Some(0));
    assert_eq!(candidate(&list, 9..17, true), Some(0));
    assert_eq!(candidate(&list, 9..17, false), Some(2));
}

#[test]
fn prose_notation_scope() {
    let doc="\u{feff}use std::mark::*\n...\n\n#:test 変数 X\n\n$A$ と n ∈ ℕ。 \\ref:eq;\n\n// A\n\n`B`\n\n```\nZ\n```\n\n\\strong[写像 f]。";
    let spans = prose(doc);
    let keys = candidates(doc, &spans)
        .into_iter()
        .map(|r| &doc[r])
        .collect::<Vec<_>>();
    assert_eq!(keys, ["X", "n ∈ ℕ", "f"]);
}

#[test]
fn selected_notation_scope() {
    for (sample, expected) in [
        ("N", "$bb(N)$"),
        ("$N$", "$bb(N)$"),
        ("$italic(N)$", "$bb(N)$"),
    ] {
        let doc = format!("...\n\n{sample} を集合とする。");
        let n = doc.find('N').unwrap();
        let (span, value) = notation_edit(&doc, n..n + 1, true, true).unwrap();
        assert_eq!(&doc[span], sample);
        assert_eq!(value, expected);
    }
    for sample in [
        "$bb(N)$",
        "$A + N$",
        "\u{0060}N\u{0060}",
        "\\ref:N;",
        "// N",
        "https://a/N",
        "\\label(\"N\")",
    ] {
        let doc = format!("...\n\n{sample}");
        let n = doc.find('N').unwrap();
        assert!(
            notation_edit(&doc, n..n + 1, true, true).is_none(),
            "{sample}"
        );
    }
}

#[test]
fn check_notation_scope_in_context() {
    let doc = r"...

0 ∈ N と f(x,y) と (X) を考える。\ref:N;
";
    let list = candidates(doc, &prose(doc));
    assert_eq!(
        list.into_iter().map(|r| &doc[r]).collect::<Vec<_>>(),
        ["0 ∈ N", "f(x,y)", "X"]
    );
}

#[test]
fn check_notation_scope_preserves_column_alignment_and_initials() {
    let doc = r"...

\math_grid(grid=true)[c,c,l,r]{
\row[x][y][z][w]
}

（i）を参照。A. B. Example, Proofs I

集合 X をとる。";
    let spans = prose(doc);
    let index = doc.find("c,c").unwrap();
    assert!(notation_edit(doc, index..index + 1, true, false).is_none());
    let list = candidates(doc, &spans)
        .into_iter()
        .map(|r| &doc[r])
        .collect::<Vec<_>>();
    assert_eq!(list, ["x", "y", "z", "w", "X"]);
}
