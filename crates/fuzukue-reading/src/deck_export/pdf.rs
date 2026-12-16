//! PDF 1.7, classic cross-reference table, byte-counted binary streams.
//! User strings are always hex strings or escaped URI literals.
use super::{picture::Picture, Input, Item, Slide};
use anyhow::Result;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::Write as _;

// Helvetica AFM advances for 0x20..=0x7E in WinAnsiEncoding, in units of 1/1000 em.
const LATIN_WIDTHS: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

fn latin(c: char) -> bool {
    (' '..='~').contains(&c)
}

// Unicode, native Symbol encoding byte, and Symbol AFM advance.
// Keep Δ in the Japanese CID font since some Symbol substitutes omit it.
#[rustfmt::skip]
const SYMBOLS: &[(char, u8, u16)] = &[
    ('±', 177, 549), ('×', 180, 549), ('÷', 184, 549),
    ('Γ', 71, 603), ('Θ', 81, 741), ('Λ', 76, 686),
    ('Ξ', 88, 645), ('Π', 80, 768), ('Σ', 83, 592), ('Υ', 85, 690),
    ('Φ', 70, 763), ('Ψ', 89, 795), ('Ω', 87, 768),
    ('α', 97, 631), ('β', 98, 549), ('γ', 103, 411), ('δ', 100, 494),
    ('ε', 101, 439), ('ζ', 122, 494), ('η', 104, 603), ('θ', 113, 521),
    ('ι', 105, 329), ('κ', 107, 549), ('λ', 108, 549), ('μ', 109, 576),
    ('ν', 110, 521), ('ξ', 120, 493), ('π', 112, 549), ('ρ', 114, 549),
    ('σ', 115, 603), ('τ', 116, 439), ('υ', 117, 576), ('φ', 102, 521),
    ('χ', 99, 549), ('ψ', 121, 686), ('ω', 119, 686), ('ϕ', 106, 603),
    ('←', 172, 987), ('→', 174, 987), ('∂', 182, 494), ('∈', 206, 713),
    ('∏', 213, 823), ('∑', 229, 713), ('∞', 165, 713), ('∫', 242, 274),
    ('≈', 187, 549), ('≠', 185, 549), ('≤', 163, 549), ('≥', 179, 549),
    ('⋅', 215, 250),
];

fn symbol(c: char) -> Option<(u8, u16)> {
    let i = SYMBOLS.binary_search_by_key(&c, |entry| entry.0).ok()?;
    let (_, code, width) = SYMBOLS[i];
    Some((code, width))
}

pub(super) fn advance(c: char) -> f64 {
    if latin(c) {
        f64::from(LATIN_WIDTHS[c as usize - ' ' as usize]) / 1000.
    } else {
        super::advance(c)
    }
}

pub(super) fn math_advance(c: char) -> f64 {
    if latin(c) {
        advance(c)
    } else {
        symbol(c).map_or_else(|| advance(c), |(_, width)| f64::from(width) / 1000.)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Font {
    Japanese,
    Latin,
    Symbol,
}

impl Font {
    fn for_char(c: char, math: bool) -> Self {
        if latin(c) {
            Self::Latin
        } else if math && symbol(c).is_some() {
            Self::Symbol
        } else {
            Self::Japanese
        }
    }
}

struct Pdf {
    bytes: Vec<u8>,
    offsets: Vec<usize>,
}

impl Pdf {
    fn reserve(&mut self) -> usize {
        self.offsets.push(0);
        self.offsets.len()
    }

    fn start(&mut self, id: usize) {
        self.offsets[id - 1] = self.bytes.len();
        writeln!(self.bytes, "{id} 0 obj").unwrap();
    }

    fn put(&mut self, id: usize, body: &str) {
        self.start(id);
        writeln!(self.bytes, "{body}\nendobj").unwrap();
    }

    fn object(&mut self, body: &str) -> usize {
        let id = self.reserve();
        self.put(id, body);
        id
    }

    fn stream(&mut self, dict: &str, data: &[u8]) -> usize {
        let id = self.reserve();
        self.start(id);
        writeln!(self.bytes, "<< {dict} /Length {} >>\nstream", data.len()).unwrap();
        self.bytes.extend(data);
        self.bytes.extend(b"\nendstream\nendobj\n");
        id
    }

    fn finish(mut self, root: usize, info: usize) -> Result<Vec<u8>> {
        let start = self.bytes.len();
        let size = self.offsets.len() + 1;
        writeln!(self.bytes, "xref\n0 {size}\n0000000000 65535 f ")?;
        for offset in self.offsets {
            debug_assert!(offset > 0);
            writeln!(self.bytes, "{offset:010} 00000 n ")?;
        }
        writeln!(self.bytes,"trailer\n<< /Size {size} /Root {root} 0 R /Info {info} 0 R >>\nstartxref\n{start}\n%%EOF")?;
        Ok(self.bytes)
    }

    fn font(&mut self, input: &Input) -> usize {
        // Source codes match UniJIS-UTF16-H, including surrogate pairs. Explicit
        // ToUnicode keeps copy/search independent of the substitute font's cmap.
        let chars: BTreeSet<char> = input
            .slides
            .iter()
            .flat_map(|s| &s.items)
            .filter(|i| i.picture.is_none())
            .flat_map(|item| {
                item.lines
                    .iter()
                    .flat_map(|line| line.chars())
                    .filter(|&c| !latin(c))
                    .chain(
                        item.math
                            .iter()
                            .flatten()
                            .flat_map(|line| line.runs.iter().flat_map(|run| run.text.chars()))
                            .filter(|&c| Font::for_char(c, true) == Font::Japanese),
                    )
            })
            .collect();
        let mut map=String::from("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Slides-UCS def\n/CMapType 2 def\n3 begincodespacerange\n<0000> <D7FF>\n<D800DC00> <DBFFDFFF>\n<E000> <FFFF>\nendcodespacerange\n");
        for chunk in chars.into_iter().collect::<Vec<_>>().chunks(100) {
            writeln!(map, "{} beginbfchar", chunk.len()).unwrap();
            for ch in chunk {
                let code = hex(&ch.to_string());
                writeln!(map, "<{code}> <{code}>").unwrap();
            }
            map.push_str("endbfchar\n");
        }
        map.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
        let cmap = self.stream("", map.as_bytes());
        let descriptor=self.object("<< /Type /FontDescriptor /FontName /HeiseiKakuGo-W5 /Flags 4 /FontBBox [-92 -250 1010 922] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 114 >>");
        let cid=self.object(&format!("<< /Type /Font /Subtype /CIDFontType0 /BaseFont /HeiseiKakuGo-W5 /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >> /FontDescriptor {descriptor} 0 R /DW 1000 /W [1 95 500 97 98 500 327 389 500] >>"));
        self.object(&format!("<< /Type /Font /Subtype /Type0 /BaseFont /HeiseiKakuGo-W5-UniJIS-UTF16-H /Encoding /UniJIS-UTF16-H /DescendantFonts [{cid} 0 R] /ToUnicode {cmap} 0 R >>"))
    }

    fn symbol_font(&mut self) -> usize {
        let mut map = String::from("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Slides-Symbol-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n");
        writeln!(map, "{} beginbfchar", SYMBOLS.len()).unwrap();
        for &(ch, code, _) in SYMBOLS {
            writeln!(map, "<{code:02X}> <{:04X}>", ch as u32).unwrap();
        }
        map.push_str(
            "endbfchar\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n",
        );
        let cmap = self.stream("", map.as_bytes());
        self.object(&format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Symbol /ToUnicode {cmap} 0 R >>"
        ))
    }

    fn image(&mut self, pic: &Picture) -> usize {
        let mut dict = format!(
            "/Type /XObject /Subtype /Image /Width {} /Height {} /BitsPerComponent 8",
            pic.width, pic.height
        );
        if !pic.alpha.is_empty() {
            let mask = self.stream(&format!("{dict} /ColorSpace /DeviceGray"), &pic.alpha);
            write!(dict, " /SMask {mask} 0 R").unwrap();
        }
        self.stream(&format!("{dict} /ColorSpace /DeviceRGB"), &pic.rgb)
    }

    fn page(&mut self, slide: &Slide, parent: usize, fonts: [usize; 3]) -> Result<usize> {
        let [font, latin_font, symbol_font] = fonts;
        let mut content = format!("{} rg 0 0 960 540 re f\n", rgb(&slide.background));
        let mut images = String::new();
        let mut annots = String::new();
        for (n, item) in slide.items.iter().enumerate() {
            let (w, h) = (item.w, item.h);
            let cx = item.x + w / 2.;
            let cy = 540. - item.y - h / 2.;
            let (sin, cos) = item.rotate.to_radians().sin_cos();
            // Rotate clockwise about the center. Local origin is bottom left.
            let x = cx - (cos * w + sin * h) / 2.;
            let y = cy - (-sin * w + cos * h) / 2.;
            writeln!(
                content,
                "q {cos:.8} {:.8} {sin:.8} {cos:.8} {x:.5} {y:.5} cm",
                -sin
            )?;
            let desc = item.description();
            if !desc.is_empty() {
                writeln!(content, "/Span << /Alt <FEFF{}> >> BDC", hex(&desc))?;
            }
            draw_shape(&mut content, item)?;
            if let Some(pic) = &item.picture {
                let id = self.image(pic);
                write!(images, " /Im{n} {id} 0 R")?;
                let [l, t, r, b] = item.crop.unwrap_or_default();
                let iw = w / (1. - l - r);
                let ih = h / (1. - t - b);
                writeln!(
                    content,
                    "0 0 {w:.5} {h:.5} re W n {iw:.5} 0 0 {ih:.5} {:.5} {:.5} cm /Im{n} Do",
                    -l * iw,
                    -b * ih
                )?;
            } else {
                draw_text(&mut content, item)?;
            }
            if !desc.is_empty() {
                content.push_str("EMC\n");
            }
            content.push_str("Q\n");
            if !item.link.is_empty() {
                let dx = (cos.abs() * w + sin.abs() * h) / 2.;
                let dy = (sin.abs() * w + cos.abs() * h) / 2.;
                let uri = item.link.replace('(', "\\(").replace(')', "\\)");
                let id=self.object(&format!("<< /Type /Annot /Subtype /Link /Rect [{:.5} {:.5} {:.5} {:.5}] /Border [0 0 0] /Contents <FEFF{}> /A << /S /URI /URI ({uri}) >> >>",cx-dx,cy-dy,cx+dx,cy+dy,hex(&desc)));
                write!(annots, " {id} 0 R")?;
            }
        }
        let stream = self.stream("", content.as_bytes());
        Ok(self.object(&format!("<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 960 540] /Contents {stream} 0 R /Resources << /Font << /F1 {font} 0 R /F2 {latin_font} 0 R /F3 {symbol_font} 0 R >> /ExtGState << /Highlight << /Type /ExtGState /ca 0.4 >> >> /XObject <<{images} >> >> /Annots [{annots}] >>")))
    }
}

fn hex(text: &str) -> String {
    let mut s = String::new();
    for c in text.encode_utf16() {
        write!(s, "{c:04X}").unwrap();
    }
    s
}

fn rgb(color: &str) -> String {
    // Validated ASCII #RRGGBB.
    let ch = |i: usize| f64::from(u8::from_str_radix(&color[i..i + 2], 16).unwrap()) / 255.;
    format!("{:.5} {:.5} {:.5}", ch(1), ch(3), ch(5))
}

fn draw_shape(out: &mut String, item: &Item) -> Result<()> {
    let (w, h) = (item.w, item.h);
    let op = if item.outline() {
        write!(out, "q {} RG 1 w ", rgb(&item.color))?;
        "S"
    } else if item.fill != "none" {
        write!(out, "q {} rg ", rgb(&item.fill))?;
        if item.kind == "highlight" {
            out.push_str("/Highlight gs ");
        }
        "f"
    } else {
        return Ok(());
    };
    if item.kind == "arrow" {
        // DrawingML rightArrow default adj1=adj2=50000.
        let stem = w - w.min(h) / 2.;
        let (a, b) = (h / 4., 3. * h / 4.);
        writeln!(out,"0 {a:.5} m {stem:.5} {a:.5} l {stem:.5} 0 l {w:.5} {:.5} l {stem:.5} {h:.5} l {stem:.5} {b:.5} l 0 {b:.5} l h {op} Q",h/2.)?;
    } else {
        writeln!(out, "0 0 {w:.5} {h:.5} re {op} Q")?;
    }
    Ok(())
}

fn draw_text(out: &mut String, item: &Item) -> Result<()> {
    let line_count = item.math.as_ref().map_or(item.lines.len(), Vec::len);
    if line_count == 0 {
        return Ok(());
    }
    let color = rgb(&item.color);
    let size = item.font_size;
    writeln!(out, "BT {color} rg")?;
    if item.bold {
        writeln!(out, "{color} RG {:.5} w 2 Tr", size * 0.025)?;
    }
    for i in 0..line_count {
        let span = item.math.as_ref().map_or_else(
            || item.lines[i].chars().map(advance).sum::<f64>() * size,
            |math| math[i].width,
        );
        let x = match item.align.as_str() {
            "center" => (item.w - span) / 2.,
            "right" => item.w - span,
            _ => 0.,
        };
        let y = item.h - size * (1. + 1.2 * i as f64);
        let mut position = Some((x, y));
        if let Some(math) = &item.math {
            let runs = &math[i].runs;
            if runs.is_empty() {
                continue;
            }
            // Keep scripts in formula order when copied.
            let actual_text: String = runs.iter().map(|run| run.text.as_str()).collect();
            writeln!(
                out,
                "/Span << /ActualText <FEFF{}> >> BDC",
                hex(&actual_text)
            )?;
            for run in runs {
                let run_size = run.script.size(size);
                let rise = run_size * f64::from(run.script.baseline()) / 100_000.;
                if item.bold {
                    writeln!(out, "{:.5} w", run_size * 0.025)?;
                }
                show_text(out, &run.text, &mut position, run_size, Some(rise))?;
            }
            out.push_str("EMC\n");
        } else {
            show_text(out, &item.lines[i], &mut position, size, None)?;
        }
    }
    out.push_str("ET\n");
    Ok(())
}

// Position each line once. Font changes and text rise leave the current pen
// position intact so the viewer advances using the actual glyph widths.
fn show_text(
    out: &mut String,
    mut text: &str,
    position: &mut Option<(f64, f64)>,
    size: f64,
    rise: Option<f64>,
) -> Result<()> {
    while let Some(first) = text.chars().next() {
        let font = Font::for_char(first, rise.is_some());
        let end = text
            .find(|c| Font::for_char(c, rise.is_some()) != font)
            .unwrap_or(text.len());
        let run = &text[..end];
        let mut code = String::new();
        let font = match font {
            Font::Japanese => {
                code = hex(run);
                "F1"
            }
            Font::Latin => {
                for byte in run.bytes() {
                    write!(code, "{byte:02X}")?;
                }
                "F2"
            }
            Font::Symbol => {
                for ch in run.chars() {
                    write!(code, "{:02X}", symbol(ch).unwrap().0)?;
                }
                "F3"
            }
        };
        let rise = rise.unwrap_or_default();
        writeln!(out, "/{font} {size:.4} Tf {rise:.5} Ts")?;
        if let Some((x, y)) = position.take() {
            write!(out, "1 0 0 1 {x:.5} {y:.5} Tm ")?;
        }
        writeln!(out, "<{code}> Tj")?;
        text = &text[end..];
    }
    Ok(())
}

pub(super) fn write(input: &Input) -> Result<Vec<u8>> {
    let mut pdf = Pdf {
        bytes: b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec(),
        offsets: vec![],
    };
    let pages = pdf.reserve();
    let font = pdf.font(input);
    let latin_font = pdf.object(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    );
    let fonts = [font, latin_font, pdf.symbol_font()];
    let mut kids = String::new();
    let outlines = pdf.reserve();
    let titles: Vec<_> = input.slides.iter().map(|_| pdf.reserve()).collect();
    for (i, slide) in input.slides.iter().enumerate() {
        let page = pdf.page(slide, pages, fonts)?;
        write!(kids, " {page} 0 R")?;
        let mut links = String::new();
        if i > 0 {
            write!(links, " /Prev {} 0 R", titles[i - 1])?;
        }
        if let Some(next) = titles.get(i + 1) {
            write!(links, " /Next {next} 0 R")?;
        }
        let title = if slide.title.is_empty() {
            &slide.id
        } else {
            &slide.title
        };
        pdf.put(
            titles[i],
            &format!(
                "<< /Title <FEFF{}> /Parent {outlines} 0 R /Dest [{page} 0 R /Fit]{links} >>",
                hex(title)
            ),
        );
    }
    let count = titles.len();
    pdf.put(
        outlines,
        &format!(
            "<< /Type /Outlines /Count {count} /First {} 0 R /Last {} 0 R >>",
            titles[0],
            titles[count - 1]
        ),
    );
    pdf.put(
        pages,
        &format!("<< /Type /Pages /Count {count} /Kids [{kids}] >>"),
    );
    let root = pdf.object(&format!(
        "<< /Type /Catalog /Pages {pages} 0 R /Outlines {outlines} 0 R /Lang (ja-JP) >>"
    ));
    let info = pdf.object(&format!("<< /Title <FEFF{}> >>", hex(&input.title)));
    pdf.finish(root, info)
}
