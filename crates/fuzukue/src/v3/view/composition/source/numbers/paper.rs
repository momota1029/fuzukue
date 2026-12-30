//! Paper dimensions depend on each other. Validate the complete pending
//! set, including defaults for cleared fields, before replacing any text.
use super::{BTreeMap, Document, Group, Kind, Number, Problem};

#[derive(Clone, Copy)]
pub(in super::super::super) enum Frame {
    Ams { width_mm: f64 },
    Grid { japanese: bool },
    Js { short_mm: f64 },
}

impl Document<'_> {
    pub fn frame(&self) -> Frame {
        match self.kind {
            Kind::Ams => Frame::Ams {
                width_mm: if self.literal("paper", r#""letter""#) == r#""letter""# {
                    215.9
                } else {
                    210.
                },
            },
            Kind::Grid => Frame::Grid {
                japanese: self.call.starts_with("write_japanese"),
            },
            Kind::Japanese => {
                let default = if self.call.starts_with("xearticle") || self.latin_article() {
                    r#""letter""#
                } else {
                    r#""a4""#
                };
                let short_mm = match self.literal("stock", default) {
                    r#""a3""# => 297.,
                    r#""a5""# => 148.,
                    r#""a6""# => 105.,
                    r#""b4""# => 257.,
                    r#""b5""# => 182.,
                    r#""b6""# => 128.,
                    r#""iso-b4""# => 250.,
                    r#""iso-b5""# => 176.,
                    r#""iso-b6""# => 125.,
                    r#""letter""# | r#""legal""# => 215.9,
                    _ => 210.,
                };
                Frame::Js { short_mm }
            }
        }
    }

    pub(super) fn paper_controls(&self, out: &mut Vec<Number>) {
        let mut add = |key: &'static str, default: i32, min: i32, max: i32, unit: &'static str| {
            let raw = self.literal(key, "");
            let text = match raw {
                "-1" | "-1.0" | "(-1)" | "(-1.0)" if default == -1 => "",
                _ => raw,
            };
            let mut field = Number {
                group: Group::Paper,
                key,
                name: key,
                default: default.to_string(),
                min,
                max,
                unit,
                raw: None,
            }
            .read(text);
            // A uniform margin cannot replace per-edge geometry.
            if self.kind == Kind::Japanese
                && key == "margin"
                && [
                    "horizontal",
                    "vertical",
                    "left",
                    "right",
                    "top",
                    "bottom",
                    "sheet_width",
                    "sheet_height",
                ]
                .iter()
                .any(|k| self.args.contains_key(k))
            {
                field.raw = None;
            }
            out.push(field)
        };
        match self.frame() {
            Frame::Ams { .. } => {
                add("size", 10, 8, 12, "pt");
                add("leading", 0, 0, 96, "pt");
                add("indent", 12, 0, 120, "pt");
                add("margin", 0, 0, 80, "mm");
                add("emergency_stretch", 0, 0, 14400, "em");
            }
            Frame::Grid { japanese: true } => {
                add("em", 10, 1, 255, "bp");
                add("chars", 42, 1, 595, "zw");
                add("lines", 38, 1, 281, "");
                add("leading", 17, 3, 841, "bp");
                add("indent", 1, 0, 594, "zw");
            }
            Frame::Grid { japanese: false } => {
                add("size", 10, 10, 12, "bp");
                add("chars", 42, 1, 59, "×10 bp");
                add("lines", 38, 1, 70, "");
                add("leading", 17, 12, 841, "bp");
                add("indent", 10, 0, 590, "bp");
            }
            Frame::Js { .. } => {
                if self.call.starts_with("xearticle") || self.latin_article() {
                    add("size", 10, 10, 12, "pt");
                } else {
                    add("size", 10, 8, 43, "pt");
                }
                add("columns", 1, 1, 2, "");
                add("margin", -1, 0, 80, "mm");
                add("stretch", 1, 0, 6, "×");
                add("parskip", 0, 0, 240, "pt");
                add("parindent", -1, 0, 240, "pt");
                add("emergency_stretch", -1, 0, 14400, "em");
            }
        }
    }
}

impl Frame {
    pub fn problem<'a>(
        self,
        fields: impl IntoIterator<Item = (&'a Number, &'a str)>,
    ) -> Option<(&'static str, Problem)> {
        let mut values = BTreeMap::new();
        for (n, raw) in fields {
            if n.raw.is_none() {
                continue;
            }
            let v = match n.normalized(raw) {
                Ok(v) => v,
                Err(p) => return Some((n.key, p)),
            };
            if n.group == Group::Paper || n.key == "caption_indent" {
                let value = if v.is_empty() {
                    n.default.as_str()
                } else {
                    v.as_str()
                };
                if let Ok(value) = value.parse::<f64>() {
                    values.insert(n.key, value);
                }
            }
        }
        let get = |k: &str| values.get(k).copied();
        match self {
            Self::Ams { width_mm } => {
                if let (Some(size), Some(pitch)) = (get("size"), get("leading")) {
                    if pitch != 0. && pitch < size + 2. {
                        return Some(("leading", Problem::Leading));
                    }
                }
                // A computed margin has no known measure. A literal
                // caption in such a file must not block unrelated edits.
                if let (Some(indent), Some(margin)) = (get("caption_indent"), get("margin")) {
                    let measure = if margin == 0. {
                        360.
                    } else {
                        (width_mm - 2. * margin) * 72.27 / 25.4
                    };
                    if 2. * indent >= measure {
                        return Some(("caption_indent", Problem::Measure));
                    }
                }
            }
            Self::Grid { japanese } => {
                let em = if japanese { get("em") } else { Some(10.) };
                if let Some(chars) = get("chars") {
                    if em.is_some_and(|w| w * chars > 595.276) {
                        return Some(("chars", Problem::Width));
                    }
                    let measure = if japanese { chars } else { 10. * chars };
                    if get("indent").is_some_and(|n| n >= measure) {
                        return Some(("indent", Problem::Indent));
                    }
                }
                if let (Some(em), Some(pitch)) = (em, get("leading")) {
                    if pitch < em + 2. {
                        return Some(("leading", Problem::Leading));
                    }
                    if get("lines").is_some_and(|n| em + (n - 1.) * pitch > 841.89) {
                        return Some(("lines", Problem::Height));
                    }
                }
            }
            Self::Js { short_mm } => {
                if get("margin").is_some_and(|m| 2. * m >= short_mm) {
                    return Some(("margin", Problem::Margin));
                }
            }
        }
        None
    }
}
