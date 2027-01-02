//! A placement is editable only if the renderer identifies a unique direct
//! call. Recheck the source bytes against the displayed coordinates before
//! treating either argument as a replaceable decimal.
use super::super::mapping::original_offset;
use super::{Page, Position};
use serde::Deserialize;
use std::ops::Range;

#[derive(Clone, Deserialize)]
pub(crate) struct Source {
    pub(crate) command: Range<usize>,
    x: Option<Range<usize>>,
    y: Option<Range<usize>>,
}

pub(in super::super) enum Hit {
    Open(Range<usize>),
    Move(Target),
}

pub(in super::super) struct Target {
    pub panel: usize,
    pub origin: Position,
    pub size: Position,
    axes: [Range<usize>; 2],
}

pub(super) fn hit(page: &Page, x: f32, y: f32) -> Option<Hit> {
    if !page.features.place {
        return None;
    }
    let (x, y) = (x * page.width_pt, y * page.height_pt);
    let (panel, p) = page
        .area
        .as_ref()?
        .panels
        .iter()
        .enumerate()
        .rev()
        .find(|(_, p)| {
            p.page == page.index
                && x >= p.x as f32
                && y >= p.y as f32
                && x < p.x as f32 + p.width as f32
                && y < p.y as f32 + p.height as f32
        })?;
    // A non-editable object also blocks any panel underneath it.
    p.source
        .as_ref()?
        .resolve(&page.source, panel, (p.x, p.y), (p.width, p.height))
}

impl Source {
    pub(in super::super) fn movable(&self) -> bool {
        self.x.is_some() && self.y.is_some()
    }
    pub(in super::super) fn resolve(
        &self,
        text: &str,
        panel: usize,
        origin: Position,
        size: Position,
    ) -> Option<Hit> {
        let offset = original_offset(text);
        let bytes = |r: &Range<usize>| Some(offset(r.start)?..offset(r.end)?);
        let command = bytes(&self.command)?;
        let raw = text.get(command.clone())?;
        if !raw.starts_with("\\place") && !raw.starts_with("\\overlay") {
            return None;
        }
        let (Some(x), Some(y)) = (&self.x, &self.y) else {
            return Some(Hit::Open(command));
        };
        let valid = |r: &Range<usize>, expected: u32| {
            let r = bytes(r)?;
            let s = text.get(r.clone())?;
            (command.start < r.start
                && r.end < command.end
                && s.bytes().all(|b| b.is_ascii_digit())
                && s.parse::<u32>().ok() == Some(expected))
            .then_some(r)
        };
        let axes = [valid(x, origin.0)?, valid(y, origin.1)?];
        if axes[0].start < axes[1].end && axes[1].start < axes[0].end {
            return None;
        }
        Some(Hit::Move(Target {
            panel,
            origin,
            size,
            axes,
        }))
    }
}

impl Target {
    // One contiguous atomic edit also works when arguments are reordered,
    // separated by comments or have different numbers of digits.
    pub fn edit(&self, text: &str, to: Position) -> Option<(Range<usize>, String)> {
        let [x, y] = &self.axes;
        if self.origin == to {
            return None;
        }
        if self.origin.0 == to.0 {
            return Some((y.clone(), to.1.to_string()));
        }
        if self.origin.1 == to.1 {
            return Some((x.clone(), to.0.to_string()));
        }
        let (a, b, first, last) = if x.start < y.start {
            (x, y, to.0, to.1)
        } else {
            (y, x, to.1, to.0)
        };
        Some((
            a.start..b.end,
            format!("{}{}{}", first, text.get(a.end..b.start)?, last),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_edit_retains_intervening_bytes_in_original_order() {
        let src = "\u{feff}表紙\r\n\\place(y=09,\r\n width=42, x=420, height=10){絵}";
        let normalized = src.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        let x = normalized.find("420").unwrap();
        let y = normalized.find("09").unwrap();
        let site = Source {
            command: normalized.find('\\').unwrap()..normalized.len(),
            x: Some(x..x + 3),
            y: Some(y..y + 2),
        };
        let resolve = |s: &Source| s.resolve(src, 2, (420, 9), (42, 10));
        let Some(Hit::Move(target)) = resolve(&site) else {
            panic!()
        };
        let mut text = src.to_owned();
        let (r, replacement) = target.edit(src, (4, 112)).unwrap();
        text.replace_range(r, &replacement);
        assert_eq!(text, src.replace("420", "4").replace("09", "112"));
        assert_eq!(target.edit(src, (4, 9)).unwrap().1, "4");
        assert!(target.edit(src, (420, 9)).is_none());
        assert!(site.resolve(src, 2, (42, 9), (42, 10)).is_none());
        assert!(resolve(&Source {
            x: Some(x..x + 6),
            ..site.clone()
        })
        .is_none());
        assert!(
            matches!(resolve(&Source{x:None,..site}),Some(Hit::Open(r)) if &src[r.clone()]=="\\place(y=09,\r\n width=42, x=420, height=10){絵}")
        );
    }
}
