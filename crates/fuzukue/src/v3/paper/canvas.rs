//! Rasterize the engine's positioned outlines. In particular, math variants need
//! not have a Unicode character or a corresponding font installed in GPUI.
use std::collections::HashMap;

use super::mapping::{Entry, Map, SourceMap};
use anyhow::{bail, ensure, Context as _, Result};
use image::RgbaImage;
use serde::Deserialize;
use svgtypes::{SimplePathSegment::*, SimplifyingPathParser};
use tiny_skia::{
    Color, FillRule, LineJoin, Paint, Path, PathBuilder, Pixmap, Rect, Stroke, StrokeDash,
    Transform,
};

#[derive(Deserialize)]
pub(super) struct Book {
    pub width: f32,
    pub height: f32,
    pub area: Option<super::reflow::Area>,
    pub count: usize,
    #[serde(default)]
    pub slides: super::slides::Slides,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Mark {
    Turn(i8, f32, f32, f32),
    Image(
        i8,
        f32,
        f32,
        f32,
        f32,
        String,
        #[serde(default)] Option<([f32; 4], bool)>,
    ),
    Glyph(u32, f32, f32, f32, u32),
    Rule(i8, f32, f32, f32, f32, u32),
    Stroke(i8, f32, f32, f32, f32, f32, u32),
    Vector(Box<Vector>),
}

#[derive(Deserialize)]
struct View<T> {
    first: usize,
    pages: Vec<T>,
    map: Option<SourceMap>,
    entries: Option<Patch<Entry>>,
}

#[derive(Deserialize)]
struct Patch<T> {
    start: usize,
    end: usize,
    items: Vec<T>,
}

#[derive(Deserialize)]
pub(super) struct Frame {
    view: String,
    paths: Vec<(u32, String)>,
    patch: bool,
}

struct Glyph {
    em: f32,
    path: Option<Path>,
}

impl Glyph {
    fn parse(data: &str) -> Result<Self> {
        let (metrics, outline) = data.split_once(' ').context("Missing glyph outline")?;
        let em: f32 = metrics.split(',').next().unwrap_or_default().parse()?;
        ensure!(em > 0. && em.is_finite(), "Invalid glyph scale");
        // Whitespace has an advance but no outline.
        Ok(Self {
            em,
            path: path_data(outline)?,
        })
    }
}

fn path_data(outline: &str) -> Result<Option<Path>> {
    let mut pen = PathBuilder::new();
    for segment in SimplifyingPathParser::from(outline) {
        match segment? {
            MoveTo { x, y } => pen.move_to(x as f32, y as f32),
            LineTo { x, y } => pen.line_to(x as f32, y as f32),
            Quadratic { x1, y1, x, y } => pen.quad_to(x1 as f32, y1 as f32, x as f32, y as f32),
            CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => pen.cubic_to(
                x1 as f32, y1 as f32, x2 as f32, y2 as f32, x as f32, y as f32,
            ),
            ClosePath => pen.close(),
        }
    }
    Ok(pen.finish())
}

// RenderImage consumes BGRA and the paper is opaque.
fn ink(paint: &mut Paint<'_>, color: u32) {
    let [_, r, g, b] = color.to_be_bytes();
    paint.set_color_rgba8(b, g, r, 255);
}

// Unlike font outlines, drawing paths use document coordinates with Y down.
#[derive(Deserialize)]
struct Vector(i8, f32, f32, f32, String, f32, f32, f32, Option<u32>, u32);

impl Vector {
    fn paint(
        &self,
        paper: &mut Pixmap,
        paint: &mut Paint<'_>,
        scale: f32,
        turn: Transform,
    ) -> Result<()> {
        let &Vector(tag, x, y, size, ref commands, width, dash, gap, fill, color) = self;
        ensure!(tag == -3, "Unknown Yumark path command");
        let Some(path) = path_data(commands)? else {
            return Ok(());
        };
        let s = scale * size;
        let pos = Transform::from_row(s, 0., 0., s, x * scale, y * scale).post_concat(turn);
        if let Some(fill) = fill {
            ink(paint, fill);
            paper.fill_path(&path, paint, FillRule::Winding, pos, None);
        }
        if width > 0. {
            let stroke = Stroke {
                width,
                line_join: LineJoin::Round,
                dash: if dash > 0. {
                    StrokeDash::new(vec![dash, gap], 0.)
                } else {
                    None
                },
                ..Default::default()
            };
            ink(paint, color);
            paper.stroke_path(&path, paint, &stroke, pos, None);
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Canvas {
    /// Snapped device pixels of the visible paper, when the host tracks them.
    pub(super) background: Option<u32>,
    pub(super) width_px: Option<u32>,
    glyphs: HashMap<u32, Glyph>,
    pub(super) effects: Vec<super::board::Effect>,
    shown: Option<(u64, usize)>,
    marks: Vec<Mark>,
    map: Map,
    // Keep the recently visible display lists, but just one outline cache.
    // A background page must not evict the baseline of the page being edited.
    recent: std::collections::VecDeque<DisplayList>,
}

struct DisplayList {
    revision: u64,
    page: usize,
    marks: Vec<Mark>,
    map: Map,
}

impl Canvas {
    pub(super) fn select(&mut self, page: usize) {
        if self.shown.is_some_and(|(_, i)| i == page) {
            return;
        }
        let wanted = self
            .recent
            .iter()
            .position(|p| p.page == page)
            .and_then(|i| self.recent.remove(i));
        if let Some((revision, page)) = self.shown.take() {
            self.recent.push_front(DisplayList {
                revision,
                page,
                marks: std::mem::take(&mut self.marks),
                map: std::mem::take(&mut self.map),
            });
            self.recent.truncate(7);
        }
        if let Some(saved) = wanted {
            self.shown = Some((saved.revision, saved.page));
            self.marks = saved.marks;
            self.map = saved.map;
        }
    }

    // Keep the glyph origin, baseline and actual em in paper coordinates.
    // The provisional editor can then match a title or a run in a mixed row.
    #[allow(dead_code)]
    pub(super) fn text_metrics(&self) -> Vec<(f32, f32, f32)> {
        self.origins().map(|(_, x, y, em)| (x, y, em)).collect()
    }

    fn origins(&self) -> impl Iterator<Item = (u32, f32, f32, f32)> + '_ {
        let mut turn = Transform::identity();
        self.marks.iter().filter_map(move |mark| match *mark {
            Mark::Turn(-5, x, y, angle) => {
                turn = Transform::from_rotate_at(angle.to_degrees(), x, y);
                None
            }
            Mark::Glyph(id, x, baseline, em, _) => {
                let mut pt = tiny_skia::Point::from_xy(x, baseline);
                turn.map_point(&mut pt);
                Some((id, pt.x, pt.y, em))
            }
            _ => None,
        })
    }

    /// Stretchable glue before a proof ending has a source-map box, but
    /// no glyph. Don't copy it as fixed-width ink when a line is edited.
    pub(super) fn has_glyph(&self, left: f32, right: f32, top: f32, bottom: f32) -> bool {
        self.origins().any(|(_, x, baseline, _)| {
            left - 0.01 <= x && x < right - 0.01 && (top..=bottom).contains(&baseline)
        })
    }

    /// Distinguish an actual em space from a visible full-width character.
    #[allow(dead_code)]
    pub(super) fn blank_em(&self, left: f32, top: f32, bottom: f32, width: f32) -> bool {
        self.origins().any(|(id, x, baseline, em)| {
            (x - left).abs() < 0.01
                && (top..=bottom).contains(&baseline)
                && (em - width).abs() < 0.01
                && self
                    .glyphs
                    .get(&id)
                    .is_some_and(|glyph| glyph.path.is_none())
        })
    }

    pub fn map(&self) -> &Map {
        &self.map
    }

    pub fn base(&self, page: usize) -> Option<u64> {
        self.shown
            .filter(|&(_, index)| index == page)
            .map(|(revision, _)| revision)
            .or_else(|| {
                self.recent
                    .iter()
                    .find(|p| p.page == page)
                    .map(|p| p.revision)
            })
    }

    #[cfg(test)]
    fn draw(&mut self, revision: u64, page: usize, book: &Book, frame: Frame) -> Result<RgbaImage> {
        smol::block_on(self.draw_with_images(revision, page, book, frame, &mut Default::default()))
    }

    pub async fn draw_with_images(
        &mut self,
        revision: u64,
        page: usize,
        book: &Book,
        frame: Frame,
        images: &mut super::raster::Images,
    ) -> Result<RgbaImage> {
        // The process sends an outline only once, even for superseded requests.
        for (key, data) in frame.paths {
            self.glyphs.insert(key, Glyph::parse(&data)?);
        }
        self.select(page);
        if frame.patch {
            let mut view: View<Patch<Mark>> = serde_json::from_str(&frame.view)?;
            ensure!(
                self.base(page).is_some() && view.first == page && view.pages.len() == 1,
                "Unexpected page patch"
            );
            let part = view.pages.remove(0);
            ensure!(
                part.start <= part.end && part.end <= self.marks.len(),
                "Invalid page patch"
            );
            if let Some(changes) = view.entries {
                self.map.patch(
                    changes.start..changes.end,
                    changes.items,
                    book.width,
                    book.height,
                )?;
            } else {
                self.map = Map::default();
            }
            self.marks.splice(part.start..part.end, part.items);
        } else {
            let mut view: View<Vec<Mark>> = serde_json::from_str(&frame.view)?;
            ensure!(
                view.first == page && view.pages.len() == 1,
                "Unexpected page range"
            );
            self.map = view
                .map
                .map(|map| Map::new(map, page, book.width, book.height))
                .unwrap_or_default();
            self.marks = view.pages.remove(0);
        }
        self.shown = Some((revision, page));
        let names = self
            .marks
            .iter()
            .filter_map(|mark| match mark {
                Mark::Image(-4, _, _, _, _, name, _) => Some(name.as_str()),
                _ => None,
            })
            .collect();
        images.prepare(names).await?;
        self.rasterize((book.width, book.height), images)
    }

    pub(super) fn rasterize(
        &self,
        (w, h): (f32, f32),
        images: &super::raster::Images,
    ) -> Result<RgbaImage> {
        ensure!(
            w > 0. && h > 0. && w.is_finite() && h.is_finite(),
            "Invalid paper size"
        );
        let (width, height, scale) = raster_size(w, h, self.width_px);
        let mut paper = Pixmap::new(width, height).context("Invalid paper size")?;
        let [_, r, g, b] = self.background.unwrap_or(0xffffff).to_be_bytes();
        paper.fill(Color::from_rgba8(b, g, r, 255));
        let mut paint = Paint::default();
        let mut turn = Transform::identity();
        let mut sheet = Transform::from_scale(scale, scale);
        let effects = self
            .effects
            .iter()
            .filter(|e| Some(e.page) == self.shown.map(|(_, i)| i))
            .collect::<Vec<_>>();
        for item in &self.marks {
            // Match only a validated direct, isolated panel. Do not change
            // the display list, which remains the engine's splice baseline.
            let origin = match *item {
                Mark::Glyph(_, x, y, size, _) => Some((x, y - size * 0.33)),
                Mark::Rule(_, x, y, _, _, _) | Mark::Stroke(_, x, y, _, _, _, _) => Some((x, y)),
                Mark::Vector(ref v) => Some((v.1, v.2)),
                Mark::Image(_, x, y, _, _, _, _) => Some((x, y)),
                _ => None,
            };
            let effect = origin
                .and_then(|(x, y)| effects.iter().find(|e| e.rect.contains(x as i32, y as i32)));
            let extra = effect.map_or_else(Transform::identity, |e| {
                Transform::from_rotate_at(
                    e.angle,
                    (e.rect.x as f32 + e.rect.w as f32 / 2.) * scale,
                    (e.rect.y as f32 + e.rect.h as f32 / 2.) * scale,
                )
            });
            let color = match *item {
                Mark::Turn(tag, x, y, angle) => {
                    ensure!(
                        tag == -5 && x.is_finite() && y.is_finite() && angle.is_finite(),
                        "Invalid Yumark rotation"
                    );
                    turn = Transform::from_rotate_at(angle.to_degrees(), x * scale, y * scale);
                    sheet = Transform::from_scale(scale, scale).post_concat(turn);
                    continue;
                }
                Mark::Image(tag, x, y, width, height, ref name, viewport) => {
                    ensure!(tag == -4, "Unknown Yumark image command");
                    let viewport = effect
                        .filter(|e| e.crop > 0.)
                        .map(|e| ([e.crop; 4], false))
                        .or(viewport);
                    images.paint(
                        name,
                        &mut paper,
                        scale,
                        [x, y, width, height],
                        viewport,
                        extra,
                    )?;
                    continue;
                }
                Mark::Vector(ref vector) => {
                    vector.paint(&mut paper, &mut paint, scale, turn.post_concat(extra))?;
                    continue;
                }
                Mark::Glyph(_, _, _, _, c)
                | Mark::Rule(_, _, _, _, _, c)
                | Mark::Stroke(_, _, _, _, _, _, c) => c,
            };
            let turn = turn.post_concat(extra);
            let sheet = sheet.post_concat(extra);
            ink(&mut paint, color);
            match *item {
                Mark::Glyph(id, x, y, size, _) => {
                    let glyph = self.glyphs.get(&id).context("Missing glyph")?;
                    if let Some(path) = &glyph.path {
                        let s = scale * size / glyph.em;
                        let pos = Transform::from_row(s, 0., 0., -s, x * scale, y * scale)
                            .post_concat(turn);
                        paper.fill_path(path, &paint, FillRule::Winding, pos, None);
                    }
                }
                Mark::Rule(-2, x, y, w, h, _) => {
                    if let Some(rect) = Rect::from_xywh(x, y, w, h) {
                        paper.fill_rect(rect, &paint, sheet, None);
                    }
                }
                Mark::Stroke(-1, x, y, dx, dy, width, _) => {
                    let mut pen = PathBuilder::new();
                    pen.move_to(x, y);
                    pen.line_to(x + dx, y + dy);
                    if let Some(path) = pen.finish() {
                        let stroke = Stroke {
                            width,
                            ..Default::default()
                        };
                        paper.stroke_path(&path, &paint, &stroke, sheet, None);
                    }
                }
                _ => bail!("Unknown Yumark drawing command"),
            }
        }
        RgbaImage::from_raw(width, height, paper.take()).context("Invalid page bitmap")
    }
}

pub(super) fn raster_size(w: f32, h: f32, width_px: Option<u32>) -> (u32, u32, f32) {
    // One physical pixel per texel up to 300% on the 900 logical pixel
    // sheet. Keep the previous cap for clients without a measured viewport.
    let (max_w, max_h) = match width_px {
        Some(width) => (width.clamp(1, 2700) as f32, 3840.),
        None => (1200., 1800.),
    };
    let scale = (max_w / w).min(max_h / h);
    (
        (w * scale).round() as u32,
        (h * scale).round() as u32,
        scale,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raster_tracks_the_device_width_without_unbounded_allocations() {
        for width in [675, 900, 1125, 1350, 1800, 2700] {
            let (w, h, _) = raster_size(595., 842., Some(width));
            assert_eq!(w, width);
            assert_eq!(h, (width as f32 * 842. / 595.).round() as u32);
        }
        assert_eq!(raster_size(595., 842., None).0, 1200);
        assert_eq!(raster_size(720., 405., Some(u32::MAX)).0, 2700);
        assert_eq!(raster_size(100., 1000., Some(2000)).1, 3840);
    }

    #[test]
    fn vector_fill_and_source_only_patch_keep_the_previous_map_snapshot() {
        let book = Book {
            slides: Default::default(),
            area: None,
            width: 1200.,
            height: 100.,
            count: 1,
        };
        let mut canvas = Canvas::default();
        let entry = |start| {
            serde_json::json!({
                "kind":"literal", "source":{"start":start, "end":start + 1},
                "placement":{"page":0,"left":10.,"right":30.,"top":10.,"bottom":30.}
            })
        };
        let frame = Frame {
            paths: vec![],
            patch: false,
            view: serde_json::json!({
                "first":0, "pages":[[[-3,10,10,2,"M0 0L10 0L10 10L0 10Z",1,2,1,16711680,255]]],
                "map":{"file":"main.yu","entries":[entry(0)]}
            })
            .to_string(),
        };
        let before = canvas.draw(1, 0, &book, frame).unwrap();
        assert_eq!(before[(20, 20)].0, [0, 0, 255, 255]);
        let saved = canvas.map().clone();
        let patch = |end: usize| Frame {
            paths: vec![],
            patch: true,
            view: serde_json::json!({
                "first":0,"pages":[{"start":1,"end":1,"items":[]}],
                "entries":{"start":0,"end":end,"items":[entry(2)]}
            })
            .to_string(),
        };
        assert!(canvas.draw(2, 0, &book, patch(2)).is_err());
        let after = canvas.draw(3, 0, &book, patch(1)).unwrap();
        assert_eq!(before, after);
        assert_eq!(saved.for_source("main.yu", "a")[0].range, 0..1);
        assert_eq!(canvas.map().for_source("main.yu", "  a")[0].range, 2..3);
    }

    #[test]
    fn reuses_outlines_across_patches_and_checks_page_and_splice_bounds() {
        let book = Book {
            slides: Default::default(),
            area: None,
            width: 1200.,
            height: 80.,
            count: 2,
        };
        let mut canvas = Canvas::default();
        let frame = Frame {
            paths: vec![(2, "10,11 M0 0L10 0L10 10L0 10Z".into())],
            view: r#"{"first":0,"pages":[[[2,10,20,10,16711680],[-2,30,10,10,10,255],[-1,50,15,20,0,2,0]]]}"#.into(),
            patch: false,
        };
        let image = canvas.draw(1, 0, &book, frame).unwrap();
        let pixel = |image: &RgbaImage, x| image[(x, 15)].0;
        assert_eq!(pixel(&image, 15), [0, 0, 255, 255]);
        assert_eq!(pixel(&image, 35), [255, 0, 0, 255]);
        assert_eq!(pixel(&image, 55), [0, 0, 0, 255]);
        assert_eq!(canvas.base(0), Some(1));
        assert_eq!(canvas.base(1), None);
        let next = Frame {
            paths: vec![],
            view: r#"{"first":1,"pages":[[[2,10,20,10,16711680]]]}"#.into(),
            patch: false,
        };
        canvas.draw(1, 1, &book, next).unwrap();
        assert_eq!(canvas.base(0), Some(1));
        assert_eq!(canvas.base(1), Some(1));
        let patch = |end: usize| {
            Frame {
            paths: vec![],
            view: serde_json::json!({"first":0,"pages":[{"start":0,"end":end,"items":[[2,80,20,10,0]]}]}).to_string(),
            patch: true,
        }
        };
        assert!(canvas.draw(2, 1, &book, patch(1)).is_err());
        assert!(canvas.draw(2, 0, &book, patch(4)).is_err());
        let updated = canvas.draw(2, 0, &book, patch(1)).unwrap();
        assert_eq!(pixel(&updated, 15), [255; 4]);
        assert_eq!(pixel(&updated, 85), [0, 0, 0, 255]);
        assert_eq!(pixel(&updated, 35), [255, 0, 0, 255]);
    }
}
