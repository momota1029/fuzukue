//! Turn one complete view or a patch into an immutable page for GPUI.
use std::{collections::HashMap, sync::Arc};

use anyhow::{ensure, Context as _, Result};
use gpui_kit::RenderImage;
use serde::Deserialize;

use super::{
    canvas,
    mapping::{original_offset, Site},
    raster, reflow,
};

/// Images introduced by this view. Keep previous bytes across incremental
/// views: unchanged image marks are absent from a splice.
pub fn image_names(frame: &serde_json::Value) -> Result<Vec<String>> {
    let raw = frame["view"].as_str().context("Missing canvas view")?;
    if !raw.contains("-4") {
        return Ok(Vec::new());
    }
    let view: serde_json::Value = serde_json::from_str(raw)?;
    let page = &view["pages"][0];
    let marks = if frame["patch"] == true {
        &page["items"]
    } else {
        page
    };
    let mut names = std::collections::BTreeSet::new();
    for mark in marks.as_array().context("Missing page marks")? {
        if mark[0] == -4 {
            let name = mark[5].as_str().context("Missing image name")?;
            ensure!(
                fuzukue_server_protocol::yumark_images::valid_name(name),
                "Invalid image name"
            );
            names.insert(name.to_owned());
        }
    }
    Ok(names.into_iter().collect())
}

#[derive(Default)]
pub struct Canvas {
    state: canvas::Canvas,
    images: raster::Images,
}

#[derive(Default)]
pub(super) struct Features {
    pub place: bool,
}

pub struct Page {
    pub width_pt: f32,
    pub height_pt: f32,
    pub index: usize,
    pub count: usize,
    pub(super) area: Option<reflow::Area>,
    pub(super) features: Features,
    pub(super) image: Arc<RenderImage>,
    pub(super) sites: Vec<Site>,
    pub(super) slides: Slides,
    pub(super) source: Arc<str>,
}

#[derive(Default, Deserialize)]
#[serde(transparent)]
pub(super) struct Slides(Vec<Slide>);

#[derive(Deserialize)]
struct Slide {
    first: usize,
    end: usize,
    #[serde(default)]
    insertions: Vec<usize>,
}

impl Slides {
    fn validate(&self, pages: usize) -> Result<()> {
        let mut next = 0;
        for slide in &self.0 {
            ensure!(
                slide.first == next && next < slide.end && slide.end <= pages,
                "Invalid slide range"
            );
            next = slide.end;
        }
        ensure!(next == 0 || next == pages, "Incomplete slide ranges");
        Ok(())
    }

    fn at(&self, page: usize) -> Option<&Slide> {
        self.0.get(self.0.partition_point(|s| s.end <= page))
    }

    pub(super) fn final_step(&self, page: usize) -> usize {
        self.at(page).map_or(page, |s| s.end - 1)
    }
}

impl Page {
    pub(super) fn insertion(&self) -> Option<usize> {
        let slide = self.slides.at(self.index)?;
        if slide.insertions.len() != slide.end - slide.first {
            return None;
        }
        let byte = original_offset(&self.source)(slide.insertions[self.index - slide.first])?;
        let tail = self.source.get(byte..)?;
        (tail.starts_with('}') || tail.starts_with("\\pause()")).then_some(byte)
    }
}

impl Canvas {
    pub fn base(&self, page: usize) -> Option<u64> {
        self.state.base(page)
    }

    /// Supply the original editor text. Its CRLFs and BOM need not match
    /// the normalized input used by the typesetter.
    #[allow(clippy::too_many_arguments)]
    pub async fn draw(
        &mut self,
        revision: u64,
        page: usize,
        name: &str,
        source: &str,
        info: &str,
        frame: serde_json::Value,
        images: &HashMap<String, Vec<u8>>,
    ) -> Result<Page> {
        let book: canvas::Book = serde_json::from_str(info)?;
        ensure!(page < book.count, "Invalid paper page index");
        book.slides.validate(book.count)?;
        self.images.update(images);
        let image = self
            .state
            .draw_with_images(
                revision,
                page,
                &book,
                serde_json::from_value(frame)?,
                &mut self.images,
            )
            .await?;
        Ok(Page {
            image,
            sites: self.state.map().for_source(name, source),
            source: source.into(),
            features: Features {
                place: !book.slides.0.is_empty(),
            },
            slides: book.slides,
            index: page,
            count: book.count,
            width_pt: book.width,
            height_pt: book.height,
            area: book.area,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::placement::{press, Hit};
    use super::*;
    use gpui_kit::{point, px};
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn patch_reuses_marks_but_honors_new_image_bytes() -> Result<()> {
        let image = |red, format| -> Result<Vec<u8>> {
            let mut buf = Cursor::new(Vec::new());
            image::RgbImage::from_pixel(8, 8, image::Rgb([red, 0, 0]))
                .write_to(&mut buf, format)?;
            Ok(buf.into_inner())
        };
        let mut images = HashMap::from([
            ("写真.JPG".to_owned(), image(255, image::ImageFormat::Jpeg)?),
            ("赤.png".to_owned(), image(255, image::ImageFormat::Png)?),
        ]);
        let mut canvas = Canvas::default();
        let info = r#"{"width":1200,"height":30,"count":1}"#;
        let frame = |patch| {
            let page = if patch {
                json!({"start":0,"end":0,"items":[]})
            } else {
                json!([
                    [-4, 0, 0, 20, 20, "写真.JPG"],
                    [-4, 20, 0, 20, 20, "赤.png"]
                ])
            };
            json!({"patch":patch,"paths":[],"view":json!({"first":0,"pages":[page]}).to_string()})
        };
        assert_eq!(image_names(&frame(false))?, ["写真.JPG", "赤.png"]);
        assert!(image_names(&frame(true))?.is_empty());
        let patch = |name: &str| json!({"patch":true,"view":json!({"pages":[{"items":[[-4,0,0,20,20,name]]}]}).to_string()});
        assert_eq!(image_names(&patch("図.jpg"))?, ["図.jpg"]);
        assert!(image_names(&patch("../図.jpg")).is_err());
        let red = |page: &Page, x| page.image.as_bytes(0).unwrap()[(1200 * 10 + x) * 4 + 2];
        let before = smol::block_on(canvas.draw(1, 0, "main.yu", "", info, frame(false), &images))?;
        assert!(red(&before, 10usize) >= 250);
        assert_eq!(red(&before, 30), 255);
        assert_eq!(canvas.base(0), Some(1));
        images.insert("赤.png".to_owned(), image(12, image::ImageFormat::Png)?);
        let after = smol::block_on(canvas.draw(2, 0, "main.yu", "", info, frame(true), &images))?;
        assert_eq!(red(&after, 30), 12);
        images.clear();
        assert!(
            smol::block_on(canvas.draw(3, 0, "main.yu", "", info, frame(true), &images)).is_err()
        );
        Ok(())
    }

    #[test]
    fn slide_steps_retain_their_own_drop_byte_and_one_drag_edit() -> Result<()> {
        let source = "\u{feff}題\r\n\\place(y=30,x=120){図}\r\n\\pause()\r\n}";
        let normalized = source.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        let span = |start, end| json!({"start":start,"end":end});
        let arg = |s: &str| {
            let start = normalized.find(s).unwrap();
            span(start, start + s.len())
        };
        let mut info = json!({
            "width":720,"height":405,"count":2,
            "slides":[{"first":0,"end":2,"insertions":[normalized.find("\\pause").unwrap(), normalized.len()-1]}],
            "area":{"left":[0,0],"width":720,"bottom":405,"leading":17,"em":10,"columns_at":null,"gutter":0,"wide":[],
                "panels":[{"page":0,"first":0,"end":1,"x":120,"y":30,"width":100,"height":50,"wrap":false,
                    "source":{"x":arg("120"),"y":arg("30"),"command":span(normalized.find('\\').unwrap(),normalized.find('}').unwrap()+1)}}]}
        });
        let mut canvas = Canvas::default();
        let mut draw = |index, info: &serde_json::Value| {
            let frame = json!({"patch":false,"paths":[],"view":json!({"first":index,"pages":[[]]}).to_string()});
            smol::block_on(canvas.draw(
                1,
                index,
                "main.yu",
                source,
                &info.to_string(),
                frame,
                &HashMap::new(),
            ))
        };
        let first = draw(0, &info)?;
        assert_eq!(first.insertion(), source.find("\\pause"));
        assert_eq!(draw(1, &info)?.insertion(), source.rfind('}'));
        let hit = |page: &Page| press(page, point(px(0.), px(0.)), (0.2, 0.1));
        let Some(Hit::Grab(mut drag)) = hit(&first) else {
            panic!("expected direct placement")
        };
        drag.track(&first, point(px(500.), px(-20.)), (1.5, -0.2));
        assert!(drag.moving);
        assert_eq!(drag.point, (620, 0));
        let (range, text) = drag.edit(&first).unwrap();
        let mut moved = source.to_owned();
        moved.replace_range(range, &text);
        assert_eq!(moved, source.replace("y=30,x=120", "y=0,x=620"));
        info["area"]["panels"][0]["source"]["x"] = json!(null);
        assert!(
            matches!(hit(&draw(0,&info)?),Some(Hit::Open(range)) if &source[range.clone()]=="\\place(y=30,x=120){図}")
        );
        Ok(())
    }
}
