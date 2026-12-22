//! Keep very long source and JSON lines out of the initial editor layout.
//! Pages affect display only. The reviewed request always retains its
//! complete contents and the server verifies them again before saving.
use super::*;
use std::ops::Range;

type Current = fn(&mut Desk) -> Option<&mut Review>;

const LIMIT: usize = 8 * 1024;
fn pages(text: &str) -> Vec<Range<usize>> {
    let mut spans = vec![];
    let mut at = 0;
    while at < text.len() {
        let end = text.floor_char_boundary((at + LIMIT).min(text.len()));
        let s = &text[at..end];
        let limit = s.match_indices('\n').nth(95).map(|p| p.0 + 1);
        let n = limit.unwrap_or_else(|| {
            if end < text.len() {
                s.rfind('\n').map_or(s.len(), |pos| pos + 1)
            } else {
                s.len()
            }
        });
        spans.push(at..at + n);
        at += n;
    }
    if spans.is_empty() {
        spans.push(0..0)
    }
    spans
}

struct Section {
    title: String,
    text: String,
    spans: Vec<Range<usize>>,
    page: usize,
}
impl Section {
    fn current(&self) -> &str {
        &self.text[self.spans[self.page].clone()]
    }
}

pub(super) struct Review {
    input: Input,
    sections: Vec<Section>,
    active: usize,
}
impl Review {
    pub(super) fn plain(w: &mut Window, cx: &mut Cx, text: String) -> Self {
        Self::new(w, cx, [(String::new(), text)])
    }

    pub(super) fn new(
        w: &mut Window,
        cx: &mut Cx,
        parts: impl IntoIterator<Item = (String, String)>,
    ) -> Self {
        let sections = parts
            .into_iter()
            .map(|(title, text)| Section {
                title,
                spans: pages(&text),
                text,
                page: 0,
            })
            .collect::<Vec<_>>();
        Self {
            input: input(w, cx, sections[0].current()),
            sections,
            active: 0,
        }
    }

    fn go(&mut self, tab: usize, page: usize, w: &mut Window, cx: &mut Cx) {
        let Some(section) = self.sections.get_mut(tab) else {
            return;
        };
        if page >= section.spans.len() {
            return;
        }
        self.active = tab;
        section.page = page;
        self.input = input(w, cx, section.current());
        w.blur(cx);
        cx.notify();
    }

    pub(super) fn render(&self, current: Current, cx: &Cx) -> AnyElement {
        let active = self.active;
        let section = &self.sections[active];
        let page = section.page;
        let count = section.spans.len();
        let mut pane = v_flex().flex_1().min_h_0().gap_1();
        let select = |at: usize, page: usize| {
            move |s: &mut Desk, w: &mut Window, cx: &mut Cx| {
                if let Some(body) = current(s) {
                    body.go(at, page, w, cx);
                }
            }
        };
        if self.sections.len() > 1 || count > 1 {
            let mut tabs = h_flex().gap_1();
            if self.sections.len() > 1 {
                for (i, part) in self.sections.iter().enumerate() {
                    tabs = tabs.child(btn(
                        &format!("review-{i}"),
                        part.title.clone(),
                        i == active,
                        cx,
                        select(i, part.page),
                    ));
                }
            }
            if count > 1 {
                tabs = tabs
                    .child(div().flex_1())
                    .when(page > 0, |d| {
                        d.child(btn(
                            "review-prev",
                            tr!("v3-review-prev"),
                            false,
                            cx,
                            select(active, page - 1),
                        ))
                    })
                    .child(label(format!("{} / {}", page + 1, count)))
                    .when(page + 1 < count, |d| {
                        d.child(btn(
                            "review-next",
                            tr!("v3-review-next"),
                            false,
                            cx,
                            select(active, page + 1),
                        ))
                    });
            }
            pane = pane.child(tabs);
        }
        pane.child(
            div().flex_1().min_h_0().child(
                Editor::new(&self.input)
                    .w_full()
                    .h(relative(1.))
                    .readonly(true),
            ),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_review_preserves_long_and_multibyte_lines_verbatim() {
        for text in [
            String::new(),
            "仮定🙂".repeat(10000),
            "a\r\n日本語\n".repeat(1100),
            format!("短い\n{}\n最後", "式".repeat(14000)),
        ] {
            let ranges = pages(&text);
            assert!(ranges.iter().all(|r| r.len() <= LIMIT));
            let roundtrip = ranges.into_iter().map(|r| &text[r]).collect::<String>();
            assert_eq!(roundtrip, text);
        }
    }
}
