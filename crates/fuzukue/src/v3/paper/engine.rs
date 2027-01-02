//! Turn one complete view or a patch into an immutable page for GPUI.
use std::{collections::HashMap, sync::Arc};

use anyhow::{ensure, Context as _, Result};
use serde::Deserialize;

use super::{
    canvas,
    mapping::{original_offset, Offsets, Site},
    raster, reflow, Raster, Tone,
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
                fuzukue_v3::yumark_images::valid_figure(name),
                "Invalid image name"
            );
            names.insert(name.to_owned());
        }
    }
    Ok(names.into_iter().collect())
}

#[derive(Default)]
pub struct Canvas {
    pub tone: Tone,
    state: canvas::Canvas,
    images: raster::Images,
    book: Option<Accepted>,
}

/// Metadata and the offset map belong to the whole accepted book. Only
/// the page's display list and glyph metrics change while scrolling.
struct Accepted {
    revision: u64,
    source: std::sync::Weak<str>,
    offsets: Offsets,
    book: canvas::Book,
}

#[derive(Default)]
pub(super) struct Features {
    pub links: Vec<super::links::Link>,
    pub relations: super::relations::Relations,
    pub place: bool,
    pub revision: u64,
}

pub struct Page {
    pub width_pt: f32,
    pub height_pt: f32,
    pub index: usize,
    pub count: usize,
    pub(super) area: Option<reflow::Area>,
    pub(super) features: Features,
    pub(super) raster: Raster,
    pub(super) sites: Vec<Site>,
    pub(super) commands: Vec<Site>,
    pub(super) slides: Slides,
    pub(super) source: Arc<str>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(transparent)]
pub(super) struct Slides(Arc<[Slide]>);

#[derive(Deserialize)]
struct Slide {
    #[serde(default)]
    title: String,
    first: usize,
    end: usize,
    #[serde(default)]
    insertions: Vec<usize>,
}

impl Slides {
    fn validate(&self, pages: usize) -> Result<()> {
        let mut next = 0;
        for slide in self.0.iter() {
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
    /// Logical slides and their reveal steps, from the validated layout.
    pub(crate) fn slide_ranges(&self) -> Vec<std::ops::Range<usize>> {
        self.slides.0.iter().map(|s| s.first..s.end).collect()
    }

    /// A projection receives no source text, private history or editor commands.
    pub(crate) fn slide_links(&self) -> Vec<([f32; 4], usize)> {
        self.features
            .links
            .iter()
            .map(|l| {
                let s = l.origin;
                (
                    [
                        s.left / self.width_pt,
                        s.top / self.height_pt,
                        s.right / self.width_pt,
                        s.bottom / self.height_pt,
                    ],
                    l.target.page,
                )
            })
            .collect()
    }
    pub(crate) fn into_projection(self) -> (u64, Arc<gpui_kit::RenderImage>) {
        (self.features.revision, self.raster.image)
    }

    pub(super) fn insertion(&self) -> Option<usize> {
        self.at_step(self.index)
    }
    pub(crate) fn reference_frame(self) -> (u64, Arc<gpui_kit::RenderImage>) {
        (self.features.revision, self.raster.image)
    }
    pub(super) fn after_slide(&self) -> Option<(usize, usize)> {
        let last = self.slides.final_step(self.index);
        let byte = self.at_step(last)?;
        let closing = usize::from(self.source[byte..].starts_with('}'));
        Some((byte + closing, last + 1))
    }
    pub(crate) fn titles(&self) -> Vec<(usize, usize, String)> {
        self.slides
            .0
            .iter()
            .map(|s| (s.first, s.end, s.title.clone()))
            .collect()
    }
    pub(crate) fn at_step(&self, index: usize) -> Option<usize> {
        let slide = self.slides.at(index)?;
        if slide.insertions.len() != slide.end - slide.first {
            return None;
        }
        let byte = original_offset(&self.source)(slide.insertions[index - slide.first])?;
        let tail = self.source.get(byte..)?;
        if index + 1 < slide.end {
            return tail.starts_with("\\pause()").then_some(byte);
        }
        let Some((_, base)) = crate::indent::slide(&self.source, byte) else {
            return tail.starts_with('}').then_some(byte);
        };
        // Legacy hosts could report the '}' of a nested panel as the end
        // of an indented slide. Insert *after* it, never in the panel.
        let end = byte + usize::from(tail.starts_with('}'));
        let rest = &self.source[end..];
        if !rest.is_empty() && !rest.starts_with(['\n', '\r']) {
            return None;
        }
        let next = rest.lines().find(|s| crate::indent::prefix(s) != *s);
        next.is_none_or(|line| crate::indent::prefix(line).len() < base.len())
            .then_some(end)
    }
}

impl Canvas {
    pub fn width_px(&self) -> Option<u32> {
        self.state.width_px
    }

    pub fn set_width(&mut self, width: Option<u32>) {
        self.state.width_px = width;
    }

    /// Repaint the accepted display list, preserving its patch base and map.
    /// Resizing or moving between monitors does not need a typesetter request.
    pub fn resize(&mut self, page: usize, width: u32, sheet: (f32, f32)) -> Result<Raster> {
        ensure!(self.state.base(page).is_some(), "outdated resize");
        self.state.select(page);
        self.set_width(Some(width));
        let pixels = self.state.rasterize(sheet, &self.images)?;
        Ok(Raster::new(pixels, self.tone))
    }

    pub fn base(&self, page: usize) -> Option<u64> {
        self.state.base(page)
    }

    /// A placement is a full transient canvas. Share decoded images but
    /// never replace the checked page's map, path cache or patch base.
    pub async fn preview(
        &mut self,
        ticket: super::Placement,
        info: &str,
        frame: serde_json::Value,
    ) -> Result<Raster> {
        ensure!(
            self.base(ticket.page) == Some(ticket.revision) && frame["patch"] == false,
            "outdated placement preview"
        );
        let book: canvas::Book = serde_json::from_str(info)?;
        ensure!(
            ticket.page < book.count
                && book
                    .area
                    .as_ref()
                    .and_then(|a| a.panels.get(ticket.panel))
                    .is_some_and(|p| (p.page, p.x, p.y) == (ticket.page, ticket.x, ticket.y)),
            "invalid slide placement"
        );
        let mut preview = canvas::Canvas::default();
        preview.width_px = self.width_px();
        let pixels = preview
            .draw_with_images(
                ticket.revision,
                ticket.page,
                &book,
                serde_json::from_value(frame)?,
                &mut self.images,
            )
            .await?;
        Ok(Raster::new(pixels, self.tone))
    }

    /// Supply the original editor text. Its CRLFs and BOM need not match
    /// the normalized input used by the typesetter.
    #[cfg(test)]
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
        self.draw_shared(revision, page, name, source.into(), info, frame, images)
            .await
    }

    /// Nearby pages share the immutable text backing their hit maps.
    #[allow(clippy::too_many_arguments)]
    pub async fn draw_shared(
        &mut self,
        revision: u64,
        page: usize,
        name: &str,
        source: Arc<str>,
        info: &str,
        frame: serde_json::Value,
        images: &HashMap<String, Vec<u8>>,
    ) -> Result<Page> {
        if !info.is_empty() {
            let book: canvas::Book = serde_json::from_str(info)?;
            book.slides.validate(book.count)?;
            self.book = Some(Accepted {
                revision,
                source: Arc::downgrade(&source),
                offsets: Offsets::new(&source),
                book,
            });
        }
        let accepted = self
            .book
            .as_ref()
            .filter(|a| a.revision == revision && a.source.ptr_eq(&Arc::downgrade(&source)))
            .context("Missing preview metadata")?;
        let book = &accepted.book;
        ensure!(page < book.count, "Invalid paper page index");
        let relations =
            super::relations::Relations::read(&frame, page, book.count, book.width, book.height);
        let links = super::links::collect(&frame, page, book.count, book.width, book.height);
        self.images.update(images);
        self.state.effects = super::board::effects(&source, book);
        self.state.background = book
            .slides
            .0
            .iter()
            .position(|r| r.first <= page && page < r.end)
            .and_then(|i| super::board::compact::background(&source, i))
            .map(|v| v.1);
        let pixels = self
            .state
            .draw_with_images(
                revision,
                page,
                book,
                serde_json::from_value(frame)?,
                &mut self.images,
            )
            .await?;
        let mut area = book.area.clone();
        if let Some(area) = &mut area {
            area.glyphs = self.state.text_metrics();
        }
        let offsets = &accepted.offsets;
        let (sites, commands) =
            super::headings::sites(&self.state, name, &source, offsets, book.width, book.height);
        Ok(Page {
            raster: Raster::new(pixels, self.tone),
            sites,
            commands,
            source,
            features: Features {
                links,
                relations,
                revision,
                place: !book.slides.0.is_empty(),
            },
            slides: book.slides.clone(),
            index: page,
            count: book.count,
            width_pt: book.width,
            height_pt: book.height,
            area,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::placement::{press, Hit};
    use super::*;
    use gpui_kit::{point, px, RenderImage};
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn pdf_preview_and_ink_share_the_tone_across_resizes_and_patches() -> Result<()> {
        // A PDF figure arrives as a PNG from the server. Its bytes and
        // cached, decoded pixels must remain suitable for the next redraw.
        let mut bytes = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(8, 8, image::Rgb([36, 106, 192]))
            .write_to(&mut bytes, image::ImageFormat::Png)?;
        let images = HashMap::from([("図.pdf".into(), bytes.into_inner())]);
        let info = r#"{"width":60,"height":20,"count":1}"#;
        let frame = |patch| {
            let marks = if patch {
                json!({"start":0,"end":0,"items":[]})
            } else {
                json!([[-4, 0, 0, 20, 20, "図.pdf"], [-2, 20, 0, 20, 20, 0x246ac0]])
            };
            json!({"patch":patch,"paths":[],"view":json!({"first":0,"pages":[marks]}).to_string()})
        };
        let mut canvas = Canvas::default();
        canvas.set_width(Some(60));
        canvas.tone = Tone::Inverted;
        let draw = |canvas: &mut Canvas, revision| {
            smol::block_on(canvas.draw(
                revision,
                0,
                "main.yu",
                "",
                info,
                frame(revision > 1),
                &images,
            ))
        };
        let pixel = |raster: &Raster, x: usize| {
            let w = raster.image.size(0).width.0 as usize;
            let i = (w * 10 + x) * 4;
            <[u8; 4]>::try_from(&raster.image.as_bytes(0).unwrap()[i..i + 4]).unwrap()
        };
        let dark = draw(&mut canvas, 1)?;
        assert_eq!(pixel(&dark.raster, 10), [219, 133, 63, 255]);
        assert_eq!(pixel(&dark.raster, 30), pixel(&dark.raster, 10));
        assert_eq!(pixel(&dark.raster, 50), [0, 0, 0, 255]);
        let resized = canvas.resize(0, 120, (60., 20.))?;
        assert_eq!(pixel(&resized, 20), pixel(&dark.raster, 10));
        assert_eq!(pixel(&resized, 60), pixel(&dark.raster, 30));
        canvas.tone = Tone::Original;
        let light = draw(&mut canvas, 2)?;
        assert_eq!(pixel(&light.raster, 20), [192, 106, 36, 255]);
        assert_eq!(pixel(&light.raster, 60), pixel(&light.raster, 20));
        assert_eq!(pixel(&light.raster, 100), [255; 4]);
        Ok(())
    }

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
        let red = |page: &Page, x| page.raster.image.as_bytes(0).unwrap()[(1200 * 10 + x) * 4 + 2];
        let before = smol::block_on(canvas.draw(1, 0, "main.yu", "", info, frame(false), &images))?;
        assert!(red(&before, 10usize) >= 250);
        assert_eq!(red(&before, 30), 255);
        let scaled = canvas
            .resize(0, 1800, (before.width_pt, before.height_pt))?
            .image;
        assert_eq!(scaled.size(0).width.0, 1800);
        assert_eq!(scaled.size(0).height.0, 45);
        assert_eq!(scaled.as_bytes(0).unwrap()[(1800 * 15 + 45) * 4 + 2], 255);
        canvas.resize(0, 1200, (before.width_pt, before.height_pt))?;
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
    fn adjacent_pages_share_book_metadata_only_for_the_accepted_source() -> Result<()> {
        let mut canvas = Canvas::default();
        let source: Arc<str> = "a page".into();
        let info = r#"{"width":90,"height":105,"count":2,"slides":[{"first":0,"end":2}]}"#;
        let mut draw = |revision, index, source, info: &str| {
            let frame = json!({"patch":false,"paths":[],"view":json!({"first":index,"pages":[[]]}).to_string()});
            smol::block_on(canvas.draw_shared(
                revision,
                index,
                "main.yu",
                source,
                info,
                frame,
                &HashMap::new(),
            ))
        };
        assert!(draw(1, 0, source.clone(), "").is_err());
        let first = draw(1, 0, source.clone(), info)?;
        let second = draw(1, 1, source.clone(), "")?;
        assert_eq!(second.count, 2);
        assert!(Arc::ptr_eq(&first.slides.0, &second.slides.0));
        assert!(draw(2, 1, source.clone(), "").is_err());
        assert!(draw(1, 1, Arc::from("a page"), "").is_err());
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
        let (_, ops) = drag.paint(&first);
        use super::super::ink::Op;
        let [Op::Clear(old), Op::Copy { from, left, top }] = ops.as_slice() else {
            panic!("expected a live move")
        };
        assert_eq!((old.left, old.top), (120. / 720., 30. / 405.));
        assert_eq!((from.left, from.top), (old.left, old.top));
        assert_eq!((*left, *top), (620. / 720., 0.));
        let ticket = drag.take_placement(&first, 5).unwrap();
        assert!(drag.take_placement(&first, 5).is_none());
        let preview = draw(0, &info)?.raster;
        let mut stale = ticket;
        stale.x = 350;
        drag.accept(stale, Ok(preview.clone()));
        assert!(drag.preview.is_none());
        drag.accept(ticket, Ok(preview.clone()));
        assert!(drag.take_placement(&first, 5).is_none());
        let (display, ops) = drag.paint(&first);
        assert!(Arc::ptr_eq(&display, &preview.image) && ops.is_empty());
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

    #[test]
    #[ignore = "needs FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn indented_steps_end_after_a_nested_panel_or_the_final_text() -> Result<()> {
        use fuzukue_v3::{layout::Composer, Files};
        let input = include_str!("../../../tests/yumark/slides.yu");
        let source = format!("\u{feff}{}", input.replace('\n', "\r\n"));
        let mut composer = Composer::default();
        let mut canvas = Canvas::default();
        let file = "slide.yu";
        let files = Files::new();
        let end = source.rfind('}').unwrap() + 1;
        let last = source.trim_end().len();
        for (index, at, after) in [
            (0, source.find("\\pause").unwrap(), (end, 2)),
            (1, end, (end, 2)),
            (2, last, (last, 3)),
        ] {
            let frame = composer.view(file, &source, &files, index, None)?;
            assert_eq!(frame.count, 3);
            let page = smol::block_on(canvas.draw(
                frame.revision,
                index,
                file,
                &source,
                &frame.info,
                frame.frame,
                &HashMap::new(),
            ))?;
            assert_eq!(page.slide_ranges(), [0..2, 2..3]);
            let deck = super::super::board::deck(&page).expect("indented deck");
            assert_eq!(deck.len(), 2);
            assert_eq!(&source[deck[0].title.clone()], "最初");
            let mut expanded = source.clone();
            let (r, v) =
                super::super::board::table(&source, deck[0].end, (720., 405.), false, "A\tB\n1\t2")
                    .unwrap();
            expanded.replace_range(r, &v);
            assert_eq!(
                composer.view(file, &expanded, &files, index, None)?.count,
                3
            );
            assert_eq!(page.insertion(), Some(at), "step {index}");
            assert_eq!(page.after_slide(), Some(after), "step {index}");
        }
        Ok(())
    }

    #[test]
    #[ignore = "needs FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn editable_powerpoint_round_trip_keeps_notes_opt_in() -> Result<()> {
        use super::super::board::{deck, office};
        use fuzukue_v3::{layout::Composer, Files};
        use std::fs;
        let source = r#"use std::mark::format::*
use std::mark::slides::*
use std::mark::beamer::theme::{speaker_notes}

write_presentation manuscript::get()

...

\slide[対応表]{
\place(x=32, y=90){
  \table(widths="80,90")[l,c]{
    \merge(1,1,1,2)
    \row[確認 & ]
    \row[補題 & 結論]
  }
}

\speaker_notes{発表者の控え}
}
"#;
        let mut composer = Composer::default();
        let files = Files::new();
        let frame = composer.view("slide.yu", source, &files, 0, None)?;
        let page = smol::block_on(Canvas::default().draw(
            frame.revision,
            0,
            "slide.yu",
            source,
            &frame.info,
            frame.frame,
            &HashMap::new(),
        ))?;
        let slides = deck(&page).expect("one slide");
        for include in [false, true] {
            let mut ppt = office::Deck::new(source, &slides, (page.width_pt, page.height_pt));
            ppt.add_page(&page, &slides[0], include)?;
            assert_eq!(ppt.tables, 1, "{:?}", ppt.warnings);
            let root = tempfile::tempdir()?;
            let path = root.path().join("export.pptx");
            fs::write(&path, ppt.build()?)?;
            office::import_file(&path, root.path())?;
            let draft = fs::read_dir(root.path())?
                .flatten()
                .map(|item| item.path().join("main.yu"))
                .find(|file| file.is_file())
                .expect("separate manuscript");
            let body = fs::read_to_string(draft)?;
            assert_eq!(body.contains("発表者の控え"), include);
            assert!(body.contains("補題") && body.contains("結論"), "{body}");
            assert!(body.contains("\\merge(1,1,1,2)"), "{body}");
            assert_eq!(composer.view("main.yu", &body, &files, 0, None)?.count, 1);
        }
        Ok(())
    }

    #[test]
    #[ignore = "needs FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn image_preview_follows_pointer_and_preserves_checked_canvas() -> Result<()> {
        use super::super::ink::Op;
        use fuzukue_v3::{layout::Composer, Files};
        let source = r#"use std::mark::format::*
use std::mark::slides::*

write_presentation manuscript::get()

...

\slide[画像]{
\place(x=42, y=55, width=240, height=180, wrap=false){\image("図.png")}
}
"#;
        let mut bytes = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(16, 8, image::Rgb([255, 0, 0]))
            .write_to(&mut bytes, image::ImageFormat::Png)?;
        let images = HashMap::from([("図.png".to_owned(), bytes.into_inner())]);
        let mut composer = Composer::default();
        let mut canvas = Canvas::default();
        let file = "slide.yu";
        let files = Files::new();
        let full = composer.view(file, source, &files, 0, None)?;
        let rev = full.revision;
        let page =
            smol::block_on(canvas.draw(rev, 0, file, source, &full.info, full.frame, &images))?;
        let grab = point(px(54.), px(67.));
        let Some(Hit::Grab(mut drag)) = press(&page, grab, (54. / 720., 67. / 405.)) else {
            panic!()
        };
        let move_to = |d: &mut super::super::placement::Drag, x: f32, y: f32| {
            d.track(
                &page,
                point(px(x + 12.), px(y + 12.)),
                ((x + 12.) / 720., (y + 12.) / 405.),
            )
        };
        move_to(&mut drag, 360., 200.);
        let ticket = drag.take_placement(&page, 1).unwrap();
        assert_eq!((ticket.panel, ticket.x, ticket.y), (0, 360, 200));
        assert!(composer
            .place(file, "stale", &files, rev, 0, 0, 360, 200)
            .is_err());
        assert!(composer.place_current(rev + 1, 0, 0, 360, 200).is_err());
        let trial = composer.place(file, source, &files, rev, 0, 0, 360, 200)?;
        let preview = smol::block_on(canvas.preview(ticket, &trial.info, trial.frame.clone()))?;
        // Red at the panel center in the trial, white at its old location.
        let pixel = |img: &RenderImage, x: usize, y: usize| {
            let offset = 4 * (y * 1200 + x);
            img.as_bytes(0).unwrap()[offset..offset + 4].to_vec()
        };
        assert_eq!(pixel(&page.raster.image, 270, 242), [0, 0, 255, 255]);
        assert_eq!(pixel(&preview.image, 270, 242), [255; 4]);
        assert_eq!(pixel(&preview.image, 800, 483), [0, 0, 255, 255]);
        canvas.tone = Tone::Inverted;
        let dark = smol::block_on(canvas.preview(ticket, &trial.info, trial.frame))?;
        assert_eq!(pixel(&dark.image, 270, 242), [0, 0, 0, 255]);
        assert_eq!(pixel(&dark.image, 800, 483), [0, 0, 255, 255]);
        canvas.tone = Tone::Original;
        // The pointer moved again before the trial returned. Update flow,
        // but never draw the picture at the old requested coordinates.
        move_to(&mut drag, 228., 108.);
        drag.accept(ticket, Ok(preview));
        let (_, ops) = drag.paint(&page);
        let [Op::Clear(old), Op::Copy { left, top, .. }] = ops.as_slice() else {
            panic!()
        };
        assert_eq!((old.left, old.top), (360. / 720., 200. / 405.));
        assert_eq!((*left, *top), (228. / 720., 108. / 405.));
        assert_eq!(canvas.base(0), Some(rev));
        let (range, text) = drag.edit(&page).unwrap();
        let mut revised = source.to_owned();
        revised.replace_range(range, &text);
        assert_eq!(revised, source.replace("x=42, y=55", "x=228, y=108"));
        let checked = composer.view(file, &revised, &files, 0, Some(rev))?;
        assert_eq!(checked.frame["patch"], true);
        let moved = smol::block_on(canvas.draw(
            checked.revision,
            0,
            file,
            &revised,
            &checked.info,
            checked.frame,
            &images,
        ))?;
        assert_eq!(pixel(&moved.raster.image, 580, 330), [0, 0, 255, 255]);
        assert_eq!(pixel(&moved.raster.image, 270, 242), [255; 4]);
        Ok(())
    }
}
