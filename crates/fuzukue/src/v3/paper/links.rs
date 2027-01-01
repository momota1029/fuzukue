//! Canvas supplies one hit rectangle per visible piece, in paper points.
//! Only in-manuscript destinations belong to the editor's navigation stack.
use fuzukue_v3::PreviewSite;
use gpui_kit::{div, prelude::*, relative, Div};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Raw {
    page: usize,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    to: usize,
    x: f32,
    y: f32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Link {
    pub origin: PreviewSite,
    pub target: PreviewSite,
    bounds: [f32; 4],
}

impl Link {
    pub fn contains(&self, (x, y): (f32, f32)) -> bool {
        let [left, top, right, bottom] = self.bounds;
        x >= left && x < right && y >= top && y < bottom
    }

    pub fn cursor(&self) -> Div {
        let [left, top, right, bottom] = self.bounds;
        div()
            .absolute()
            .left(relative(left))
            .top(relative(top))
            .w(relative(right - left))
            .h(relative(bottom - top))
            .cursor_pointer()
    }
}

pub(super) fn collect(
    frame: &Value,
    page: usize,
    count: usize,
    width: f32,
    height: f32,
) -> Vec<Link> {
    if !(width > 0. && height > 0. && width.is_finite() && height.is_finite()) {
        return vec![];
    }
    frame
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let Raw {
                page: at,
                left,
                right,
                top,
                bottom,
                to,
                x,
                y,
            } = Raw::deserialize(v).ok()?;
            let origin = PreviewSite {
                page: at,
                left,
                right,
                top,
                bottom,
            };
            if at != page
                || !origin.valid(count)
                || left >= right
                || top >= bottom
                || left < 0.
                || top < 0.
                || right > width
                || bottom > height
                || to >= count
                || !(0.0..=width).contains(&x)
                || !(0.0..=height).contains(&y)
            {
                return None;
            }
            Some(Link {
                origin,
                target: PreviewSite {
                    page: to,
                    left: x,
                    top: y,
                    right: (x + 12.).min(width),
                    bottom: (y + 12.).min(height),
                },
                bounds: [left / width, top / height, right / width, bottom / height],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn page_and_scale_are_respected_and_bad_links_do_not_block_valid_ones() {
        let raw = json!({"page":1,"left":20,"top":15,"right":40,"bottom":30,"to":8,"x":7,"y":18});
        let mut list = vec![raw.clone(), json!({"url":"https://example.org/"})];
        for (key, value) in [
            ("page", 0),
            ("to", 9),
            ("right", 20),
            ("top", -1),
            ("y", 61),
        ] {
            let mut bad = raw.clone();
            bad[key] = value.into();
            list.push(bad);
        }
        let links = collect(&json!({"links":list}), 1, 9, 80., 60.);
        assert_eq!(links.len(), 1);
        let link = links[0];
        assert!(link.contains((0.25, 0.25)));
        assert!(link.contains((0.4, 0.35)));
        assert!(!link.contains((0.5, 0.4)));
        assert!(!link.contains((0.3, 0.6)));
        assert_eq!((link.target.page, link.target.top), (8, 18.));
        assert_eq!((link.origin.page, link.origin.left), (1, 20.));
        assert!(collect(&Value::Null, 0, 1, 80., 60.).is_empty());
    }

    #[test]
    #[ignore = "needs FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn real_contents_and_return_survive_page_rendering() -> anyhow::Result<()> {
        use fuzukue_v3::{layout::Composer, Files};
        let mut composer = Composer::default();
        let mut canvas = super::super::Canvas::default();
        let text = r#"use std::mark::format::*
use std::mark::article::*
use std::mark::jlreq::*
use std::mark::print::{link_to, jump, anchor}

write_japanese(running="手引", manuscript::get())

...

\anchor("start")案内

\contents(depth=2)()

#:entry はじめに

\link_to("result")[結果を読む]

"#
        .to_owned()
            + &"段落の例。\n\n".repeat(90)
            + "##:result 結果\n\n\\jump(\"start\")[目次へ]\n";
        let mut draw = |i| -> anyhow::Result<_> {
            let v = composer.view("main.yu", &text, &Files::new(), i, None)?;
            smol::block_on(canvas.draw(
                v.revision,
                i,
                "main.yu",
                &text,
                &v.info,
                v.frame,
                &Default::default(),
            ))
        };
        let first = draw(0)?;
        let last = first.count - 1;
        assert!(last > 0);
        let targets: Vec<_> = first
            .features
            .links
            .iter()
            .filter(|l| l.target.page == last)
            .collect();
        // Contents title, page number and the reference in the body.
        assert_eq!(targets.len(), 3);
        assert!(targets
            .iter()
            .all(|l| l.target.top == targets[0].target.top));
        let end = draw(last)?;
        let back = end.features.links.last().unwrap();
        assert_eq!((back.origin.page, back.target.page), (last, 0));
        Ok(())
    }
}
