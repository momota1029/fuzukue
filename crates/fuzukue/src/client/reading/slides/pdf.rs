//! Simple PDF 1.4 pages. Core Courier for ASCII and vector outlines
//! from local fallback faces for non-ASCII. No source PDF objects survive.
use super::{Content, Publication, Rect, HEIGHT, WIDTH};
use anyhow::{Context, Result};
use flate2::{write::ZlibEncoder, Compression};
use std::{collections::HashMap, fmt::Write as _, io::Write as _};

#[derive(Default)]
struct Objects(Vec<Vec<u8>>);

impl Objects {
    fn add(&mut self, data: impl Into<Vec<u8>>) -> usize {
        self.0.push(data.into());
        self.0.len()
    }

    fn stream(&mut self, attributes: &str, data: &[u8]) -> Result<usize> {
        let mut zip = ZlibEncoder::new(Vec::new(), Compression::fast());
        zip.write_all(data)?;
        let bytes = zip.finish()?;
        let mut stream = format!(
            "<< {attributes} /Filter /FlateDecode /Length {} >>\nstream\n",
            bytes.len()
        )
        .into_bytes();
        stream.extend(bytes);
        stream.extend_from_slice(b"\nendstream");
        Ok(self.add(stream))
    }

    fn finish(self) -> Result<Vec<u8>> {
        let mut out = b"%PDF-1.4\n%\xFF\xFF\xFF\xFF\n".to_vec();
        let count = self.0.len() + 1;
        let mut xref = format!("xref\n0 {count}\n0000000000 65535 f \n");
        for (i, data) in self.0.into_iter().enumerate() {
            writeln!(xref, "{:010} 00000 n ", out.len())?;
            writeln!(out, "{} 0 obj", i + 1)?;
            out.extend(data);
            out.extend_from_slice(b"\nendobj\n");
        }
        let offset = out.len();
        writeln!(
            out,
            "{xref}trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{offset}\n%%EOF"
        )?;
        Ok(out)
    }
}

#[derive(Default)]
struct Outline {
    path: String,
    at: (f32, f32),
}
impl ttf_parser::OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path += &format!("{x:.1} {y:.1} m\n");
        self.at = (x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path += &format!("{x:.1} {y:.1} l\n");
        self.at = (x, y);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.curve_to(
            (self.at.0 + 2. * a) / 3.,
            (self.at.1 + 2. * b) / 3.,
            (x + 2. * a) / 3.,
            (y + 2. * b) / 3.,
            x,
            y,
        );
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.path += &format!("{a:.1} {b:.1} {c:.1} {d:.1} {x:.1} {y:.1} c\n");
        self.at = (x, y);
    }
    fn close(&mut self) {
        self.path.push_str("h\n");
    }
}

struct Glyphs {
    fonts: fontdb::Database,
    paths: HashMap<char, (u16, String)>,
}

impl Glyphs {
    fn new() -> Self {
        let mut fonts = fontdb::Database::new();
        fonts.load_system_fonts();
        Self {
            fonts,
            paths: HashMap::new(),
        }
    }

    fn get(&mut self, c: char) -> Result<&(u16, String)> {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.paths.entry(c) {
            let glyph = self
                .fonts
                .faces()
                .find_map(|info| {
                    self.fonts.with_face_data(info.id, |bytes, index| {
                        let face = ttf_parser::Face::parse(bytes, index).ok()?;
                        let mut outline = Outline::default();
                        face.outline_glyph(face.glyph_index(c)?, &mut outline)?;
                        Some((face.units_per_em(), outline.path))
                    })?
                })
                .with_context(|| format!("missing glyph {c}"))?;
            slot.insert(glyph);
        }
        Ok(&self.paths[&c])
    }

    fn line(&mut self, ops: &mut String, line: &str, x: u32, y: i32, size: u32) -> Result<()> {
        let mut x = x as f32;
        for ch in line.chars() {
            if ch.is_ascii() {
                writeln!(
                    ops,
                    "BT /F {size} Tf {x:.2} {y} Td <{:02X}> Tj ET",
                    ch as u8
                )?;
                x += (size * 3 / 5) as f32;
            } else {
                if !ch.is_whitespace() {
                    let (units, path) = self.get(ch)?;
                    let scale = size as f32 / *units as f32;
                    writeln!(ops, "q {scale:.7} 0 0 {scale:.7} {x:.2} {y} cm\n{path}f Q")?;
                }
                x += size as f32;
            }
        }
        Ok(())
    }
}

impl Publication {
    pub(super) fn pdf(&self) -> Result<Vec<u8>> {
        let mut objects = Objects::default();
        objects.add("<< /Type /Catalog /Pages 2 0 R >>");
        objects.add(Vec::new());
        objects.add("<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>");
        let mut glyphs = Glyphs::new();
        let mut kids = String::new();
        for page in &self.0 {
            let mut ops = String::new();
            let mut resources = String::new();
            for el in page.layers() {
                let Rect { x, y, w, h } = el.rect;
                let bottom = HEIGHT - y - h;
                match &el.content {
                    Content::Box { filled } => {
                        let (color, paint) = if *filled {
                            ("0.72 0.86 0.97 rg", "f")
                        } else {
                            ("0.16 0.4 0.61 RG 3 w", "S")
                        };
                        writeln!(ops, "q {color} {x} {bottom} {w} {h} re {paint} Q")?;
                    }
                    Content::Image(pic) => {
                        let rgb = image::load_from_memory(&pic.bytes()?)?.into_rgb8();
                        let attrs=format!("/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8",rgb.width(),rgb.height());
                        let id = objects.stream(&attrs, &rgb)?;
                        write!(resources, " /I{id} {id} 0 R")?;
                        writeln!(ops, "q {w} 0 0 {h} {x} {bottom} cm /I{id} Do Q")?;
                    }
                    _ => {
                        let size = el.size();
                        let mut baseline = (HEIGHT - y) as i32 - size as i32;
                        for line in el.lines() {
                            glyphs.line(&mut ops, &line, x, baseline, size)?;
                            baseline -= (size * 5 / 4) as i32;
                        }
                    }
                }
            }
            let content = objects.stream("", ops.as_bytes())?;
            let page_id=objects.add(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {WIDTH} {HEIGHT}] /Resources << /Font << /F 3 0 R >> /XObject <<{resources} >> >> /Contents {content} 0 R >>"));
            write!(kids, "{page_id} 0 R ")?;
        }
        objects.0[1] =
            format!("<< /Type /Pages /Count {} /Kids [{kids}] >>", self.0.len()).into_bytes();
        objects.finish()
    }
}
