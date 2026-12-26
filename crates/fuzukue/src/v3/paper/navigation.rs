//! Vertical motion follows the displayed typesetter rows, not the source
//! editor's soft wrapping. As in Playground, preserve the chosen edge and
//! prefer the original x even after a short line or a page boundary.
use super::mapping::{Kind, Site};
use std::cell::Cell;

#[derive(Default)]
pub(super) struct Motion {
    pub active: bool,
    pub aim: Option<f32>,
    pub turn: Option<Turn>,
    pub follow: Cell<bool>,
}

impl Motion {
    pub fn reset(&mut self) {
        self.aim = None;
        self.turn = None;
    }
}

#[derive(Clone, Copy)]
pub(super) struct Turn {
    pub origin: usize,
    pub page: usize,
    pub repeats: u8,
    pub head: usize,
    pub anchor: Option<usize>,
    pub down: bool,
    pub x: f32,
}

impl Turn {
    // Coalesce auto-repeat during a page fetch. Reversing direction first
    // unwinds repeated steps, then cancels the page turn itself.
    pub fn repeat(&mut self, down: bool, extend: bool) -> bool {
        if self.down != down {
            let Some(remaining) = self.repeats.checked_sub(1) else {
                return false;
            };
            self.repeats = remaining;
        } else if self.anchor.is_some() == extend {
            self.repeats = self.repeats.saturating_add(1);
        }
        true
    }
}

pub(super) fn adjacent(page: usize, count: usize, down: bool) -> Option<usize> {
    if down {
        page.checked_add(1).filter(|p| *p < count)
    } else {
        page.checked_sub(1)
    }
}

fn line(s: &Site) -> (usize, usize) {
    (s.paragraph, s.row)
}

pub(super) fn edge(s: &Site, byte: usize) -> f32 {
    if byte == s.range.end {
        s.right
    } else {
        s.left
    }
}

/// Resolve a drag in the margin or a screen-sized step to an editable
/// cluster. Choose the nearest row first and then the nearest column.
pub(super) fn closest(sites: &[Site], x: f32, y: f32) -> Option<usize> {
    let distance = |s: &Site| {
        let dy = (y - s.bottom).max(s.top - y).max(0.);
        let dx = (x - s.right).max(s.left - x).max(0.);
        (dy, dx)
    };
    sites
        .iter()
        .enumerate()
        .filter(|(_, s)| s.kind != Kind::Embedding)
        .min_by(|(_, a), (_, b)| {
            let (ay, ax) = distance(a);
            let (by, bx) = distance(b);
            ay.total_cmp(&by).then_with(|| ax.total_cmp(&bx))
        })
        .map(|(index, _)| index)
}

/// A provisional reflow puts the edited paragraph first. Use row identities
/// when the definitive layout replaces it, rather than keeping a stale index.
pub(super) fn relocate(sites: &[Site], head: usize, old: &Site) -> Option<(usize, usize)> {
    let i = sites.iter().position(|s| {
        s.kind != Kind::Embedding
            && line(s) == line(old)
            && (s.range.start == head || s.range.end == head)
            && (edge(s, head) - edge(old, head)).abs() < 0.01
    })?;
    Some((head, i))
}

/// None as the starting site means the cursor has just crossed a page edge.
/// A generated row with no editable mapping has no safe insertion position.
#[cfg(test)]
fn destination(sites: &[Site], from: Option<&Site>, down: bool, x: f32) -> Option<(usize, usize)> {
    destination_with_commands(sites, from, down, x, None)
}

pub(super) fn destination_with_commands(
    sites: &[Site],
    from: Option<&Site>,
    down: bool,
    x: f32,
    text: Option<&str>,
) -> Option<(usize, usize)> {
    let editable = |s: &Site| {
        s.kind != Kind::Embedding
            || (s.left < s.right && text.is_some_and(|t| super::spelling::command(t, s)))
    };
    let rows = sites.iter().filter(|s| editable(s)).map(line);
    let target = if down {
        rows.filter(|row| from.is_none_or(|s| *row > line(s)))
            .min()?
    } else {
        rows.filter(|row| from.is_none_or(|s| *row < line(s)))
            .max()?
    };
    let (_, byte, index) = sites
        .iter()
        .enumerate()
        .filter(|(_, s)| line(s) == target && editable(s))
        // A title/author command can have one embedding per literal glyph.
        // Landing on the wrapper would always jump to its opening slash.
        .filter(|(_, s)| {
            s.kind != Kind::Embedding
                || !sites.iter().any(|glyph| {
                    glyph.kind != Kind::Embedding
                        && line(glyph) == target
                        && glyph.left == s.left
                        && glyph.right == s.right
                })
        })
        .flat_map(|(i, s)| {
            if s.kind == Kind::Embedding {
                let byte = super::spelling::near(text.unwrap(), s, x);
                return [((s.left - x).max(x - s.right).max(0.), byte, i); 2];
            }
            [
                ((s.left - x).abs(), s.range.start, i),
                ((s.right - x).abs(), s.range.end, i),
            ]
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))?;
    Some((byte, index))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(start: usize, row: usize, x: f32) -> Site {
        Site {
            range: start..start + 3,
            kind: Kind::Literal,
            paragraph: 2,
            row,
            left: x,
            right: x + 0.1,
            top: row as f32 / 10.,
            bottom: (row + 1) as f32 / 10.,
        }
    }

    #[test]
    fn moving_onto_a_command_with_a_literal_uses_the_clicked_glyph_edge() {
        let text = "\\title: 題";
        let glyph = site(text.find('題').unwrap(), 0, 0.5);
        let wrapper = Site {
            range: 0..text.len(),
            kind: Kind::Embedding,
            ..glyph.clone()
        };
        assert_eq!(
            destination_with_commands(&[wrapper, glyph], None, true, 0.58, Some(text)),
            Some((text.len(), 1))
        );
    }

    #[test]
    fn keep_visual_column_over_short_lines_and_shared_wrap_bytes() {
        // The local projection may store the changed paragraph first.
        let sites = [
            Site {
                paragraph: 3,
                ..site(12, 3, 0.7)
            },
            site(0, 0, 0.7),
            site(3, 1, 0.1),
            Site {
                kind: Kind::Embedding,
                ..site(6, 2, 0.7)
            },
            site(9, 2, 0.7),
        ];
        let aim = sites[1].right;
        let short = destination(&sites, Some(&sites[1]), true, aim).unwrap();
        assert_eq!(short, (6, 2));
        let long = destination(&sites, Some(&sites[short.1]), true, aim).unwrap();
        assert_eq!(long, (12, 4));
        // Byte 12 is both the right of row 2 and the left of row 3.
        assert_eq!(
            destination(&sites, Some(&sites[long.1]), false, aim),
            Some(short)
        );
        let mut moved = sites.clone();
        moved.swap(1, 4);
        assert_eq!(relocate(&moved, 12, &sites[4]), Some((12, 1)));
        assert_eq!(
            destination(&sites, Some(&sites[long.1]), true, aim),
            Some((15, 0))
        );
        assert_eq!(destination(&sites, Some(&sites[0]), true, aim), None);
    }

    #[test]
    fn repeated_keys_can_reverse_before_the_page_is_ready() {
        let mut turn = Turn {
            origin: 0,
            page: 1,
            repeats: 0,
            head: 72,
            anchor: Some(18),
            down: true,
            x: 0.42,
        };
        assert!(turn.repeat(true, true));
        assert!(turn.repeat(true, true));
        assert!(turn.repeat(false, true));
        assert_eq!(turn.repeats, 1);
        assert_eq!(turn.anchor, Some(18));
        assert!(turn.repeat(false, true));
        assert!(!turn.repeat(false, true));
    }

    #[test]
    fn page_edges_and_generated_rows() {
        let sites = [
            site(3, 0, 0.1),
            Site {
                kind: Kind::Embedding,
                ..site(6, 1, 0.2)
            },
            site(9, 2, 0.4),
        ];
        assert_eq!(
            destination(&sites, Some(&sites[0]), true, 0.2),
            Some((9, 2))
        );
        assert_eq!(destination(&sites, None, true, 0.2), Some((6, 0)));
        assert_eq!(destination(&sites, None, false, 0.2), Some((9, 2)));
        assert_eq!(destination(&sites[1..2], None, false, 0.2), None);
        assert_eq!(adjacent(0, 2, false), None);
        assert_eq!(adjacent(0, 2, true), Some(1));
        assert_eq!(adjacent(1, 2, false), Some(0));
        assert_eq!(adjacent(1, 2, true), None);
    }

    #[test]
    #[ignore = "needs FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn real_wrapped_rows_and_cross_page_edit_use_original_utf8_bytes() -> anyhow::Result<()> {
        use super::super::{engine::Canvas, reflow};
        use fuzukue_v3::{layout::Composer, Files};
        let mut source = format!(
            "\u{feff}{}\r\n{}",
            include_str!("../document.yu").replace('\n', "\r\n"),
            "遠くの測点から山の方角を調べる。".repeat(120)
        );
        let mut composer = Composer::default();
        let mut canvas = Canvas::default();
        let mut draw = |src: &str, index: usize| -> anyhow::Result<_> {
            let frame = composer.view("article.yu", src, &Files::new(), index, None)?;
            smol::block_on(canvas.draw(
                frame.revision,
                index,
                "article.yu",
                src,
                &frame.info,
                frame.frame,
                &Default::default(),
            ))
        };
        let first = draw(&source, 0)?;
        assert!(first.count > 1 && !first.features.place);
        let body = source.find("遠く").unwrap();
        let row = first
            .sites
            .iter()
            .find(|s| s.range.start == body + 30)
            .unwrap();
        let x = row.left;
        let (next, i) = destination(&first.sites, Some(row), true, x).unwrap();
        assert!(next > row.range.end && !source[row.range.end..next].contains('\n'));
        assert!((edge(&first.sites[i], next) - x).abs() < 0.01);
        let (last, j) = destination(&first.sites, None, false, x).unwrap();
        assert!(destination(&first.sites, Some(&first.sites[j]), true, x).is_none());
        let second = draw(&source, 1)?;
        let (at, k) = destination(&second.sites, None, true, x).unwrap();
        assert!(at > last && (edge(&second.sites[k], at) - x).abs() < 0.01);
        assert!(!first.needs_location(body + 30));
        assert!(second.needs_location(body + 30));
        assert!(!second.needs_location(at));
        source.insert_str(at, "頂");
        let inserted = at..at + "頂".len();
        let local = reflow::project(&second, source.clone(), inserted.end, None).unwrap();
        assert!(local.sites.iter().any(|s| s.range == inserted));
        let edited = draw(&source, 1)?;
        let marker = edited.sites.iter().find(|s| s.range == inserted).unwrap();
        assert_eq!(&source[marker.range.clone()], "頂");
        assert_eq!(line(marker), line(&second.sites[k]));
        Ok(())
    }
}
