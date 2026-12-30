//! The document owns its layout. Operations share the source buffer,
//! selection, undo stack and the ordinary preview invalidation path.
use super::*;
mod advanced;
mod source;
use source::{Document, Kind};

// Never copy the body of a long manuscript on a toolbar repaint. Above
// this bound the source editor remains available for custom preambles.
fn preamble(source: &ropey::Rope) -> Option<String> {
    let mut end = 0;
    for line in source.lines(ropey::LineType::LF_CR) {
        if end + line.len() > 65536 {
            return None;
        }
        if line.to_string().trim_end() == "..." {
            return Some(source.slice(..end).to_string());
        }
        end += line.len();
    }
    None
}

fn choices(
    doc: &Document<'_>,
    key: &'static str,
    title: &str,
    options: &[(&'static str, &str)],
    cx: &Cx,
) -> Div {
    let current = doc.setting(key);
    let mut group = h_flex()
        .flex_none()
        .gap_1()
        .child(label(title.to_owned()).whitespace_nowrap());
    let Some(current) = current else {
        return group.child(label(tr!("v3-compose-code")));
    };
    if !options.iter().any(|&(value, _)| value == current) {
        group = group.child(label(current.to_owned()).text_color(rgb(GREEN)));
    }
    for (i, &(value, name)) in options.iter().enumerate() {
        group = group.child(btn(
            &format!("compose-{key}-{i}"),
            name.to_owned(),
            current == value,
            cx,
            move |s, w, cx| s.change_composition(key, value, w, cx),
        ));
    }
    group
}

impl Desk {
    pub(super) fn composition_button(&self, cx: &Cx) -> AnyElement {
        btn(
            "document-settings",
            tr!("v3-compose-settings"),
            self.composition_open,
            cx,
            |s, w, cx| {
                if !w.has_marked_text(cx) && s.can_insert(cx) {
                    s.composition_open = !s.composition_open;
                    s.insert_open = false;
                }
            },
        )
    }

    fn change_composition(&mut self, key: &str, value: &str, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || !self.can_insert(cx) || !self.composition_open {
            return;
        }
        let Some(head) = preamble(self.source.read(cx).text()) else {
            return;
        };
        // Re-read at click time. A source edit or an incoming sync can
        // have moved this value since the last toolbar paint.
        let Some(edit) = Document::read(&head).and_then(|doc| doc.change(key, value)) else {
            return;
        };
        self.apply_composition(edit, w, cx);
    }

    fn apply_composition(&mut self, edit: source::Edit, w: &mut Window, cx: &mut Cx) {
        let paper = !self.panes.code() || self.paper.read(cx).on_paper();
        if paper {
            self.paper.update(cx, |p, cx| p.focus_paper(w, cx));
        }
        self.source.update(cx, |e, cx| {
            let selection = edit.relocate(e.selected_range());
            let reversed = e.is_selection_reversed();
            let offset = e.scroll_offset();
            if !paper {
                e.focus(w, cx);
            }
            e.replace_range_atomically(edit.bytes, &edit.text, w, cx);
            e.set_selected_range_with_direction(selection, reversed, cx);
            e.set_scroll_offset(offset, cx);
        });
        self.invalidate();
    }

    fn open_composition_source(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.can_insert(cx) || w.has_marked_text(cx) {
            return;
        }
        let at = preamble(self.source.read(cx).text())
            .and_then(|src| Document::read(&src).map(|doc| doc.arguments))
            .unwrap_or(0);
        self.set_panes(
            if self.panes.paper() {
                Panes::Both
            } else {
                Panes::Code
            },
            w,
            cx,
        );
        self.source
            .update(cx, |e, cx| e.set_selected_range(at..at, cx));
    }

    pub(super) fn composition_panel(&self, cx: &Cx) -> impl IntoElement {
        let header = preamble(self.source.read(cx).text());
        let doc = header.as_deref().and_then(Document::read);
        let row = || h_flex().w_full().gap_2().flex_wrap().items_center();
        let mut first = row();
        let mut second = row();
        if let Some(doc) = &doc {
            if doc.kind != Kind::Japanese {
                let auto = match doc.setting("layout") {
                    Some(r#""tex""#) => tr!("v3-compose-auto-tex"),
                    Some(r#""yumark""#) => tr!("v3-compose-auto-yumark"),
                    _ => tr!("v3-compose-auto"),
                };
                let algorithms = [
                    (r#""auto""#, auto),
                    (r#""tex""#, "TeX"),
                    (r#""yumark""#, "Yumark"),
                ];
                first = first
                    .child(choices(
                        doc,
                        "line_breaks",
                        tr!("v3-compose-lines"),
                        &algorithms,
                        cx,
                    ))
                    .child(choices(
                        doc,
                        "page_breaks",
                        tr!("v3-compose-pages"),
                        &algorithms,
                        cx,
                    ));
            } else if doc.latin_article() {
                first = first.child(label(tr!("v3-compose-article")));
            } else {
                first = first.child(label(tr!("v3-compose-js")));
            }
            if doc.kind == Kind::Grid || doc.latin_article() {
                for (key, name) in [
                    ("english", tr!("v3-compose-dictionary")),
                    ("lmodern", "Latin Modern"),
                ] {
                    if let Some(active) = doc.setting(key).map(|v| v == "true") {
                        first = first.child(btn(
                            &format!("compose-{key}"),
                            name,
                            active,
                            cx,
                            move |s, w, cx| {
                                s.change_composition(
                                    key,
                                    if active { "false" } else { "true" },
                                    w,
                                    cx,
                                )
                            },
                        ));
                    }
                }
            }
            second = second
                .child(choices(
                    doc,
                    "broken_penalty",
                    tr!("v3-compose-broken"),
                    &[
                        ("10000", tr!("v3-compose-never")),
                        ("250", tr!("v3-compose-avoid")),
                        ("0", tr!("v3-compose-allow")),
                    ],
                    cx,
                ))
                .child(choices(
                    doc,
                    "hyphen_limit",
                    tr!("v3-compose-streak"),
                    &[
                        ("-1", tr!("v3-compose-auto")),
                        ("0", tr!("v3-compose-off")),
                        ("1", tr!("v3-compose-one")),
                        ("2", tr!("v3-compose-two")),
                    ],
                    cx,
                ));
        } else {
            first = first.child(label(tr!("v3-compose-unsupported")));
        }
        let actions = h_flex()
            .gap_1()
            .flex_none()
            .when(doc.is_some(), |actions| {
                actions.child(btn(
                    "compose-advanced",
                    tr!("v3-compose-more"),
                    false,
                    cx,
                    Self::open_advanced,
                ))
            })
            .child(btn(
                "compose-code",
                tr!("v3-compose-edit"),
                false,
                cx,
                Self::open_composition_source,
            ))
            .child(btn(
                "compose-close",
                tr!("v3-close"),
                false,
                cx,
                |s, _, _| s.composition_open = false,
            ));
        if doc.is_some() {
            second = second.child(div().flex_1()).child(actions);
        } else {
            first = first.child(div().flex_1()).child(actions);
        }
        v_flex()
            .w_full()
            .flex_none()
            .px_3()
            .py_1()
            .gap_1()
            .bg(rgb(0xf6f8f7))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(first)
            .when(doc.is_some(), |d| d.child(second))
    }
}
