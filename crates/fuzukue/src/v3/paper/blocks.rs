//! A displayed cluster can be attributed to a literal, a formula and
//! several enclosing calls. Only its innermost body is editable. A label
//! such as 証明 stands for the header, never for the following paragraphs.
use super::mapping::{Kind, Site};
use crate::indent;
use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
};

enum Part {
    Start,
    Label,
    Body,
}

struct Header {
    range: Range<usize>,
    part: Part,
}

enum Origin {
    Keep,
    Skip,
    BeforeBody,
}

impl Header {
    fn new(source: &str, range: &Range<usize>) -> Option<Self> {
        let (head, _) = source[range.clone()].split_once('\n')?;
        let head = head.trim_end_matches([' ', '\t', '\r']);
        if !indent::opens(head) {
            return None;
        }
        let start = range.start + indent::prefix(head).len();
        Some(Self {
            range: start..range.start + head.len(),
            part: Part::Start,
        })
    }

    fn project(&mut self, source: &str, site: &mut Site, inner: Option<usize>) -> Origin {
        if let Some(at) = inner.filter(|at| self.range.end <= *at && *at < site.range.end) {
            // Some calls (e.g. small) print no label. Put a keyboard-only
            // stop before the first body glyph, never at a page continuation.
            let first = matches!(self.part, Part::Start)
                && source[self.range.end..at]
                    .trim_matches([' ', '\t', '\r', '\n'])
                    .is_empty();
            self.part = Part::Body;
            if !first {
                return Origin::Skip;
            }
            site.range = self.range.clone();
            site.right = site.left;
            return Origin::BeforeBody;
        }
        if matches!(self.part, Part::Body) {
            // A generated ending such as a proof square.
            site.range.start = site.range.end;
        } else {
            site.range = self.range.clone();
            self.part = Part::Label;
        }
        Origin::Keep
    }
}

// Buffer just one cluster. Its enclosing calls arrive inside-out, so an
// unprinted header must precede the glyph that provided its position.
pub(super) fn origins<'a>(
    mapped: impl Iterator<Item = (Site, &'a Range<usize>)> + 'a,
    source: &'a str,
) -> impl Iterator<Item = (Site, &'a Range<usize>)> + 'a {
    let mut headers = HashMap::new();
    let mut mapped = mapped.peekable();
    let mut run = VecDeque::new();
    std::iter::from_fn(move || {
        if run.is_empty() {
            let (first, _) = mapped.peek()?;
            let cluster = |s: &Site| (s.paragraph, s.row, s.left, s.right);
            let here = cluster(first);
            let mut inner = None;
            while let Some((mut site, bytes)) = mapped.next_if(|(s, _)| cluster(s) == here) {
                let nested = inner.replace(site.range.start);
                if site.kind != Kind::Embedding {
                    run.push_back((site, bytes));
                    continue;
                }
                let raw = &source[site.range.clone()];
                let line = raw.trim_start_matches([' ', '\t']);
                if line.starts_with('#') {
                    // A heading's origin can include its indentation.
                    site.range.start += raw.len() - line.len();
                }
                let origin = if line.starts_with(['\\', '[']) {
                    headers
                        .entry(site.range.clone())
                        .or_insert_with(|| Header::new(source, &site.range))
                        .as_mut()
                        .map_or(Origin::Keep, |head| head.project(source, &mut site, nested))
                } else {
                    Origin::Keep
                };
                match origin {
                    Origin::Keep => run.push_back((site, bytes)),
                    Origin::BeforeBody => run.push_front((site, bytes)),
                    Origin::Skip => {}
                }
            }
        }
        run.pop_front()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn before_first_line(page: &super::super::engine::Page, at: usize) {
        use super::super::{mapping, reflow};
        let source = page.source.as_ref();
        let end = source[..at].rfind('\n').unwrap();
        let head = source[..end].trim_end_matches('\r').len();
        let p = reflow::project(page, source.to_owned(), head, None).unwrap();
        let stop = p.sites.iter().find(|s| s.range == (head..head)).unwrap();
        let body = p.sites.iter().find(|s| s.range.start == at).unwrap();
        assert!(stop.top < body.top);
        assert!(
            mapping::press(source, &p.sites, stop.left, (stop.top + stop.bottom) / 2.).is_none()
        );
        let mut draft = source.to_owned();
        draft.insert_str(head, "$x");
        let p = reflow::project(page, draft, head + 2, None).unwrap();
        assert!(p.sites.iter().any(|s| s.range.end == head + 2));
        assert!(p.sites.iter().any(|s| s.range.start == at + 2));
    }

    #[test]
    #[ignore = "needs FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn unprinted_headers_leave_the_first_glyph_clickable() -> anyhow::Result<()> {
        use super::super::{engine, mapping, spelling};
        use fuzukue_v3::{layout::Composer, Files};
        let source = r#"use std::mark::format::*
use std::mark::article::*
use std::mark::print::*

write_article manuscript::get()

...

\small:
    普通の文。

    もう一段落。
"#;
        let source = source.replace("\\small:", "\\small: \t\n  ");
        let source = source.as_str();
        let frame = Composer::default().view("main.yu", source, &Files::new(), 0, None)?;
        let page = smol::block_on(engine::Canvas::default().draw(
            frame.revision,
            0,
            "main.yu",
            source,
            &frame.info,
            frame.frame,
            &Default::default(),
        ))?;
        let at = source.find('普').unwrap();
        before_first_line(&page, at);
        let head = indent::step(source, at, false).unwrap();
        let open = spelling::at(&page, source, head..head, None, true).unwrap();
        assert_eq!(&source[open.span.clone()], r"\small:");
        let site = &open.site;
        let literal = mapping::press(
            source,
            &page.sites,
            site.left,
            (site.top + site.bottom) / 2.,
        )
        .unwrap();
        assert_eq!(literal.range, at..at + '普'.len_utf8());
        let p = spelling::project(
            &page,
            site,
            source.to_owned(),
            open.span,
            head,
            &[0.55; 128],
        )
        .unwrap();
        let first = p.sites.iter().find(|s| s.range.start == at).unwrap();
        assert!(first.top > site.top);
        assert_eq!(
            p.sites.iter().filter(|s| s.kind == Kind::Spelling).count(),
            r"\small:".len()
        );
        assert_eq!(indent::step(source, head, true), Some(at));
        Ok(())
    }

    #[test]
    #[ignore = "needs FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn nested_headers_keep_their_own_text_math_and_end_marks() -> anyhow::Result<()> {
        use super::super::{engine, ink::Op, reflow, spelling};
        use fuzukue_v3::{layout::Composer, Files};
        let manuscript = r#"use std::mark::format::*
use std::mark::typeset::*
use std::mark::*
use std::mark::ams::theorem::*
use std::mark::article::*

write_article manuscript::get()

...

# 展開

\proof:
    ## 小節
    \proof:
        本文は $2 k$ になる。

        次の行。

外の段落。
"#;
        let manuscript = manuscript.replace("    \\proof:\n", "    \\proof:\n      \n");
        let source = format!("\u{feff}{}", manuscript.replace('\n', "\r\n"));
        let frame = Composer::default().view("article.yu", &source, &Files::new(), 0, None)?;
        let page = smol::block_on(engine::Canvas::default().draw(
            frame.revision,
            0,
            "article.yu",
            &source,
            &frame.info,
            frame.frame,
            &Default::default(),
        ))?;
        before_first_line(&page, source.find('本').unwrap());
        for command in [r"\proof:", "## 小節", "$2 k$"] {
            for (start, _) in source.match_indices(command) {
                let head = start + 1;
                let open = spelling::at(&page, &source, head..head, None, false).unwrap();
                assert_eq!(open.span, start..start + command.len());
                let projection = spelling::project(
                    &page,
                    &open.site,
                    source.clone(),
                    open.span,
                    head,
                    &[0.55; 128],
                )
                .unwrap();
                let visible = projection
                    .sites
                    .iter()
                    .filter(|s| s.kind == Kind::Spelling)
                    .map(|s| &source[s.range.clone()])
                    .collect::<String>();
                assert_eq!(visible, command);
            }
        }
        for c in ['小', '本', '次', '外'] {
            let at = source.find(c).unwrap();
            assert!(
                page.sites
                    .iter()
                    .any(|s| s.kind == Kind::Literal && s.range.start == at),
                "{c}"
            );
        }
        let end = source.find("次の行。").unwrap() + "次の行。".len();
        let marks = |sites: &[Site], pos| {
            sites
                .iter()
                .filter(|s| s.kind == Kind::Embedding && s.range == (pos..pos))
                .map(|s| s.left)
                .collect::<Vec<_>>()
        };
        let columns = marks(&page.sites, end);
        assert!(!columns.is_empty());
        for (added, ink, sibling) in [
            ("追記", "追記", false),
            ("\r\n        追記", "追記", false),
            ("\r\n\r\n\\proof:\r\n  ", "\\proof:", true),
        ] {
            let mut updated = source.clone();
            updated.insert_str(end, added);
            let head = end + added.len();
            let p = reflow::project(&page, updated, head, None).unwrap();
            let painted = p
                .ops
                .iter()
                .filter_map(|op| match op {
                    Op::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<String>();
            assert_eq!(painted, ink);
            let target = if sibling { end } else { head };
            assert_eq!(marks(&p.sites, target), columns);
            if sibling {
                assert!(marks(&p.sites, head).is_empty());
            }
        }
        Ok(())
    }
}
