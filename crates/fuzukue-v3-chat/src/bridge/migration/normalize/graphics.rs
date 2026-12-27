//! Read graphicx dimensions at the call site, including the simple width
//! constants used by shared preambles. Only the selected PDF rectangle is
//! copied, so the resulting Yumark does not need PDF-specific options.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(in super::super) struct PdfPage {
    pub number: usize,
    // Integer thousandths of a PDF point, in graphicx order.
    pub trim: [i32; 4],
    pub media_box: bool,
}

fn trim_amount(s: &str) -> Option<i32> {
    let bp = s.parse::<f64>().ok().or_else(|| layout::points(s))?;
    (-8192.0..=8192.0)
        .contains(&bp)
        .then(|| (bp * 1000.).round() as i32)
}

fn edges(value: &str) -> Option<[i32; 4]> {
    let mut parts = value.split_whitespace();
    let mut result = [0; 4];
    for item in &mut result {
        *item = trim_amount(parts.next()?)?;
    }
    parts.next().is_none().then_some(result)
}

fn fields(options: &str) -> impl Iterator<Item = (&str, &str)> {
    options.split(',').map(|s| {
        let (key, value) = s.split_once('=').unwrap_or((s, "true"));
        let value = value.trim();
        let value = value
            .strip_prefix('{')
            .and_then(|v| v.strip_suffix('}'))
            .unwrap_or(value);
        (key.trim(), value.trim())
    })
}

impl PdfPage {
    pub(in super::super) fn parse(options: &str) -> Option<Self> {
        let mut number = 1;
        let mut trim = None;
        let mut clip = false;
        let mut media_box = false;
        for (key, value) in fields(options) {
            match key {
                "page" => number = value.parse().ok()?,
                "clip" => clip = value == "true",
                "trim" => trim = Some(value),
                "pagebox" => media_box = value == "mediabox",
                _ => {}
            }
        }
        if !(1..=4096).contains(&number) {
            return None;
        }
        let trim = match trim {
            Some(value) if clip => edges(value)?,
            _ => [0; 4],
        };
        Some(Self {
            number,
            trim,
            media_box,
        })
    }
}

impl Document {
    fn graphic_size(&self, key: &str, value: &str) -> Option<String> {
        let width = key == "width";
        let scale = if width {
            [r"\linewidth", r"\columnwidth", r"\textwidth"]
                .iter()
                .find_map(|suffix| value.strip_suffix(suffix))
        } else {
            value.strip_suffix(r"\textheight")
        };
        if let Some(n) = scale {
            let fraction = if n.trim().is_empty() {
                1.0
            } else {
                self.literal_value(n)?.trim().parse::<f64>().ok()?
            };
            if !(0.0001..=1.).contains(&fraction) {
                return None;
            }
            if width && fraction == 1. {
                return Some(String::new());
            }
            let arg = if width { "width" } else { "height_percent" };
            return Some(format!("{arg}={}", jsclasses::decimal(100. * fraction)));
        }
        let n = self
            .layout
            .js
            .as_ref()
            .and_then(|js| js.front_space(value, 10))
            .map(|v| v as f64 / 1000.)
            .or_else(|| layout::points(value))?;
        let arg = if width { "points" } else { "height" };
        (0.1..=10000.)
            .contains(&n)
            .then(|| format!("{arg}={}", jsclasses::decimal(n)))
    }

    pub(super) fn graphic_args(&mut self, options: &str, name: &str) -> Vec<String> {
        let mut args = vec![];
        let pdf = name.ends_with(".pdf");
        let clip = fields(options)
            .filter(|(key, _)| *key == "clip")
            .last()
            .is_some_and(|(_, value)| value == "true");
        for (key, value) in fields(options) {
            match (key, value) {
                ("", _) | ("keepaspectratio", "true") => continue,
                // Page selection and explicit clipping were applied to the sibling.
                ("page", _) | ("pagebox", "mediabox" | "cropbox") | ("clip", "true" | "false")
                    if pdf =>
                {
                    continue
                }
                ("trim", _) if pdf && clip => continue,
                ("width" | "height" | "totalheight", _) => {
                    if let Some(arg) = self.graphic_size(key, value) {
                        if !arg.is_empty() {
                            args.push(arg);
                        }
                        continue;
                    }
                }
                _ => {}
            }
            self.notes
                .insert(format!("図の倍率、切り抜き、回転を確認: {name}"));
        }
        args.push(format!("\"{name}\""));
        args
    }
}

#[test]
fn selected_pdf_rectangle_uses_graphicx_units_and_order() {
    let view =
        PdfPage::parse("page={2},clip,trim={1in 10bp 72.27pt 2.54cm},pagebox=mediabox").unwrap();
    assert_eq!(view.number, 2);
    assert_eq!(view.trim, [72000, 10000, 72000, 72000]);
    assert!(view.media_box);
    let other = PdfPage::parse("trim=72 10.0 72bp 72,clip=true").unwrap();
    assert_eq!(other.trim, view.trim);
    assert_eq!(
        PdfPage::parse("trim=1 2 3 4,clip=false").unwrap().trim,
        [0; 4]
    );
    for bad in [
        "page=0",
        "page=4097",
        "trim=0 1 2,clip",
        "trim=0 0 0 NaN,clip",
        "clip,trim=1 2 3 \\cut",
        "clip,trim=1 2 3 4 5",
    ] {
        assert!(PdfPage::parse(bad).is_none(), "{bad}");
    }
}
