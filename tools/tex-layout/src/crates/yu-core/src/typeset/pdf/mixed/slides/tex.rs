//! Fractional baselines for TeX slide overlays. Panel bounds remain in
//! ordinary points for flow and hit testing. Text is shaped and reflowed
//! normally before the final sub-point displacement is applied.
use super::super::{Alignment, Content, Paragraph, Row, Run};
use std::num::NonZeroU32;
mod stack;
pub(super) mod stock;
use stack::{Layer, Zone};
pub(in super::super) use stack::{fit, paint};

/// Each slot is the first font in a complete, verified optional family.
#[derive(Clone, Copy, Default)]
pub struct SlideFonts {
    pub extra: bool,
    pub ipa: bool,
    pub heros: Option<usize>,
    pub liberation: Option<usize>,
    pub symbols: Option<usize>,
}
#[derive(Clone, Copy, PartialEq)]
pub(in super::super) struct Format {
    pub(in super::super) symbol: bool,
    pub(in super::super) hang: f32,
    dx: i32,
    baseline: u32,
    zone: Zone,
    layer: Option<Layer>,
    stock: Option<stock::Setting>,
}

impl Paragraph {
    pub fn slide_format(
        &mut self,
        spec: &str,
        fonts: SlideFonts,
        first: bool,
    ) -> Result<(), String> {
        let mut fields = spec.split_whitespace();
        let font = fields.next().ok_or("missing slide face")?;
        let mut number = || {
            fields
                .next()
                .and_then(|s| s.parse::<i32>().ok())
                .ok_or("invalid slide dimension")
        };
        let em = number()?;
        let pitch = number()?;
        let dx = number()?;
        let baseline = number()?;
        let align = fields.next().unwrap_or("left");
        let zone = Zone::read(fields.next().unwrap_or(""))?;
        if fields.next().is_some()
            || !matches!(
                font,
                "heros" | "bold" | "ipa" | "sans" | "sans-bold" | "roman"
            )
            || !matches!(align, "left" | "right" | "center")
            || !(1000..=72000).contains(&em)
            || !(1000..=144000).contains(&pitch)
            || dx.unsigned_abs() > 1000
            || !(0..=2_000_000).contains(&baseline)
        {
            return Err("invalid slide typography".into());
        }
        let panel = self
            .slide
            .as_ref()
            .and_then(|s| s.panel)
            .ok_or("slide typography requires an absolute panel")?;
        if panel.wrap
            || (panel.x == 0 && dx < 0)
            || baseline != 0
                && ((baseline as u64) < 1000 * u64::from(panel.y)
                    || (baseline as u64) > 1000 * (u64::from(panel.y) + u64::from(panel.height)))
        {
            return Err("invalid slide text baseline".into());
        }
        if !self.display_math {
            self.block.align = match align {
                "right" => Alignment::Right,
                "center" => Alignment::Center,
                _ => Alignment::Left,
            };
        }
        let style = Format {
            dx,
            baseline: baseline as u32,
            zone,
            layer: None,
            hang: 0.,
            stock: None,
            symbol: false,
        };
        self.typeset_slide(style, (font, em, pitch), fonts, first);
        Ok(())
    }
    fn typeset_slide(
        &mut self,
        mut style: Format,
        (font, em, pitch): (&str, i32, i32),
        fonts: SlideFonts,
        first: bool,
    ) {
        let SlideFonts {
            extra, ipa, heros, ..
        } = fonts;
        let zone = style.zone;
        const PT: f32 = 72.0 / 72.27;
        let marker = self.text.split_once('\u{fffc}').map_or("", |s| s.0);
        let bullet = marker == "▶";
        let numbered = marker
            .strip_suffix('.')
            .is_some_and(|s| s.parse::<u16>().is_ok());
        let item = bullet || numbered;
        let marker_len = marker.len();
        let symbol = fonts.symbols.filter(|_| bullet && style.stock.is_some());
        style.symbol = symbol.is_some();
        let title = first && zone.boxed();
        let pt = if title {
            10. * PT
        } else {
            em as f32 * 0.001 * PT
        };
        let quad = style.stock.map_or(10.95, |st| st.quad) * PT;
        let hang = if item {
            self.composition.side = Some(2. * quad);
            self.composition.left_only = true;
            let width = if symbol.is_some() {
                pt * (7. / 9.)
            } else if bullet {
                5. * PT
            } else {
                pt * (0.556 * (marker_len - 1) as f32 + 0.278)
            };
            (width + 0.5 * quad).min(2. * quad)
        } else {
            0.
        };
        style.hang = hang;
        self.slide_format = Some(style);
        if item && style.stock.is_some() {
            let old = self
                .colors
                .first()
                .filter(|c| c.0 == 0)
                .map_or([0; 3], |c| c.1);
            self.set_initial_ink([51, 51, 179]);
            if self.colors.get(1).is_none_or(|c| c.0 > marker_len) {
                self.colors.insert(1, (marker_len, old));
            }
        }
        self.line_pitch =
            NonZeroU32::new(((if title { 12000 } else { pitch }) as f32 * PT).round() as u32);
        self.composition.enabled = true;
        self.composition.quad = pt;
        self.composition.ink_metrics = true;
        let ja = pt
            * if matches!(font, "heros" | "bold") {
                0.962216
            } else {
                1.
            };
        let old = std::mem::take(&mut self.runs);
        let mut index = Vec::with_capacity(old.len());
        for (i, r) in old.iter().enumerate() {
            index.push(self.runs.len());
            if !matches!(r.content, Content::Text) {
                let size = if item && r.start == marker_len && matches!(r.content, Content::Glue(_))
                {
                    quad
                } else {
                    pt
                };
                self.runs.push(Run {
                    size: Some(size),
                    ..*r
                });
                continue;
            }
            let end = old.get(i + 1).map_or(self.text.len(), |r| r.start);
            let bold = matches!(font, "bold" | "sans-bold") || r.face == 1;
            let mut last = None;
            for (offset, c) in self.text[r.start..end].char_indices() {
                let western =
                    c.is_ascii_graphic() || c == ' ' || ('\u{a0}'..='\u{ff}').contains(&c);
                let id = if let Some(face) = symbol.filter(|_| r.start + offset == 0) {
                    face
                } else if western {
                    if let Some(slot) = heros.filter(|_| matches!(font, "heros" | "bold")) {
                        slot + if r.face == 2 {
                            3
                        } else if bold {
                            2
                        } else {
                            1
                        }
                    } else if extra {
                        if font == "roman" {
                            if bold { 3 } else { 2 }
                        } else if bold {
                            7
                        } else if pt < 8.5 {
                            14
                        } else if pt < 9.5 {
                            9
                        } else if pt > 15. {
                            11
                        } else if pt >= 11.5 {
                            8
                        } else {
                            10
                        }
                    } else {
                        1
                    }
                } else if ipa && font == "ipa" {
                    18
                } else if bold {
                    heros.unwrap_or(1)
                } else if font == "roman" {
                    0
                } else {
                    1
                };
                if last != Some((id, western)) {
                    self.runs.push(Run {
                        start: r.start + offset,
                        face: id,
                        size: Some(if bullet && r.start + offset == 0 && symbol.is_none() {
                            5. * PT
                        } else if western || symbol == Some(id) {
                            pt
                        } else {
                            ja
                        }),
                        ..*r
                    });
                    last = Some((id, western));
                }
            }
        }
        for slot in &mut self.slots {
            slot.run = index[slot.run];
        }
    }
}

pub(super) fn position(rows: &mut [Row], paragraphs: &[Paragraph]) {
    let mut start = 0;
    while start < rows.len() {
        let p = &paragraphs[rows[start].paragraph];
        let Some(panel) = p.slide.as_ref().and_then(|s| s.panel) else {
            start += 1;
            continue;
        };
        if let Some(style) = p.slide_format
            && style.zone != Zone::Fixed
        {
            let mut end = start + 1;
            while end < rows.len() && rows[end].paragraph == rows[start].paragraph {
                end += 1;
            }
            if style.baseline != 0 {
                let shift = i64::from(style.baseline) - rows[start].baseline as i64;
                for row in &mut rows[start..end] {
                    row.baseline = row.baseline.saturating_add_signed(shift).max(row.up);
                    if let Some((x, _)) = &mut row.area {
                        *x += style.dx as f32 * 0.001;
                    }
                }
            }
            start = end;
            continue;
        }
        let mut end = start + 1;
        while end < rows.len()
            && paragraphs[rows[end].paragraph]
                .slide
                .as_ref()
                .and_then(|s| s.panel)
                == Some(panel)
        {
            end += 1;
        }
        let group = &mut rows[start..end];
        start = end;
        let Some(style) = p.slide_format else {
            continue;
        };
        let top = u64::from(panel.y) * 1000;
        let bottom = top + u64::from(panel.height) * 1000;
        let offset = if style.baseline == 0 {
            0
        } else {
            let first = &group[0];
            let last = group.last().unwrap();
            let wanted = i64::from(style.baseline) - first.baseline as i64;
            wanted.clamp(
                -((first.baseline.saturating_sub(top + first.up)) as i64),
                bottom.saturating_sub(last.baseline + last.down) as i64,
            )
        };
        for row in group {
            row.baseline = row.baseline.saturating_add_signed(offset);
            if let Some((x, _)) = &mut row.area {
                *x += style.dx as f32 * 0.001;
            }
        }
    }
}
