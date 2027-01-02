//! Export only mapped objects and explicitly selected notes. No saved source,
//! editor state, file paths or conversation history is embedded in the ZIP.
use super::*;
use anyhow::{ensure, Context, Result};
use formatting::{Content, Run, COLORS};
use std::io::{Cursor, Write};
mod compact_xml;
mod read;
pub use read::import_file;
const NS: &str = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
const TREE: &str = r#"<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>"#;
const MAP: &str = r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>"#;
const OVERRIDE: &str = "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>";
fn esc(t: &str) -> String {
    t.chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn fill(c: u32) -> String {
    let color = if let Some((k, _)) = COLORS.iter().find(|(_, v)| *v == c) {
        format!(r#"<a:schemeClr val="{k}"/>"#)
    } else {
        format!(r#"<a:srgbClr val="{c:06X}"/>"#)
    };
    format!("<a:solidFill>{color}</a:solidFill>")
}
fn theme() -> String {
    let palette = COLORS
        .iter()
        .map(|(k, c)| format!(r#"<a:{k}><a:srgbClr val="{c:06X}"/></a:{k}>"#))
        .collect::<String>();
    let faces=["majorFont","minorFont"].map(|k|format!(r#"<a:{k}><a:latin typeface="Arial"/><a:ea typeface="Yu Gothic"/><a:cs typeface="Arial"/><a:font script="Jpan" typeface="Yu Gothic"/></a:{k}>"#)).join("");
    let paint = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let paints = paint.repeat(3);
    let pens = [6350, 12700, 19050]
        .map(|w| format!(r#"<a:ln w="{w}">{paint}<a:prstDash val="solid"/></a:ln>"#))
        .join("");
    let effects = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
    format!(
        r#"<a:theme {NS} name="Fuzukue"><a:themeElements><a:clrScheme name="Fuzukue">{palette}</a:clrScheme><a:fontScheme name="Fuzukue">{faces}</a:fontScheme><a:fmtScheme name="Fuzukue"><a:fillStyleLst>{paints}</a:fillStyleLst><a:lnStyleLst>{pens}</a:lnStyleLst><a:effectStyleLst>{effects}</a:effectStyleLst><a:bgFillStyleLst>{paints}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#
    )
}
#[derive(Default)]
struct Rels(Vec<(&'static str, String)>);
impl Rels {
    fn add(&mut self, k: &'static str, path: impl Into<String>) -> usize {
        self.0.push((k, path.into()));
        self.0.len()
    }
    fn xml(&self) -> String {
        let mut r = String::from(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        );
        for (i, (k, v)) in self.0.iter().enumerate() {
            let ext = if *k == "hyperlink" {
                r#" TargetMode="External""#
            } else {
                ""
            };
            r += &format!(
                r#"<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{k}" Target="{}"{ext}/>"#,
                i + 1,
                esc(v)
            )
        }
        r + "</Relationships>"
    }
}
fn coords(r: BoxPt) -> String {
    format!(
        r#"<a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/>"#,
        r.x * 12700,
        r.y * 12700,
        r.w * 12700,
        r.h * 12700
    )
}
fn trans(r: BoxPt, angle: i32) -> String {
    format!(r#"<a:xfrm rot="{}">{}</a:xfrm>"#, angle * 60000, coords(r))
}
// The group owns ID 1. The title owns ID 2, followed by the slide objects.
const TITLE_ID: usize = 2;

fn shape(id: usize, name: &str, r: BoxPt, angle: i32, body: String, geometry: &str) -> String {
    let is_title = id == TITLE_ID;
    let placeholder = if is_title {
        r#"<p:ph type="title"/>"#
    } else {
        ""
    };
    let line = if body.is_empty() {
        format!(r#"<a:ln w="15240">{}</a:ln>"#, fill(0x173755))
    } else {
        "<a:ln><a:noFill/></a:ln>".to_string()
    };
    let tx = if !body.is_empty() && !is_title {
        r#" txBox="1""#
    } else {
        ""
    };
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{}"/><p:cNvSpPr{tx}/><p:nvPr>{placeholder}</p:nvPr></p:nvSpPr><p:spPr>{}<a:prstGeom prst="{geometry}"><a:avLst/></a:prstGeom><a:noFill/>{line}</p:spPr>{body}</p:sp>"#,
        esc(name),
        trans(r, angle)
    )
}
#[derive(Default)]
struct SlideXml {
    background: Option<u32>,
    rels: Rels,
    parts: String,
    notes: Option<String>,
    transition: bool,
}
#[derive(Default)]
pub struct Deck {
    pages: Vec<SlideXml>,
    images: Vec<Vec<u8>>,
    labels: std::collections::HashMap<String, usize>,
    pub warnings: Vec<String>,
    size: [i32; 2],
    pub tables: usize,
    pub wires: usize,
    pub texts: usize,
}
impl Deck {
    pub fn new(s: &str, slides: &[Slide], size: (f32, f32)) -> Self {
        let mut this = Self {
            size: [size.0 as i32, size.1 as i32],
            ..Default::default()
        };
        for (i, slide) in slides.iter().enumerate() {
            for name in ["\\slide_label(\"", "\\anchor(\""] {
                for rest in s[slide.range.clone()].split(name).skip(1) {
                    if let Some((label, _)) = rest.split_once("\")") {
                        this.labels.insert(label.into(), i + 1);
                    }
                }
            }
        }
        this
    }
    fn runs(&mut self, out: &mut SlideXml, runs: &[Run], align: &str) -> String {
        let alg = match align {
            "right" => "r",
            "center" => "ctr",
            _ => "l",
        };
        let mut xml = format!(r#"<a:p><a:pPr algn="{alg}"><a:buNone/></a:pPr>"#);
        for run in runs {
            let f = &run.face;
            let mut hyperlink = String::new();
            if let Some((internal, target)) = &f.link {
                let id = if *internal {
                    self.labels
                        .get(target)
                        .map(|n| out.rels.add("slide", format!("slide{n}.xml")))
                } else if target.starts_with("https://") || target.starts_with("http://") {
                    Some(out.rels.add("hyperlink", target))
                } else {
                    None
                };
                if let Some(id) = id {
                    let action = if *internal {
                        r#" action="ppaction://hlinksldjump""#
                    } else {
                        ""
                    };
                    hyperlink = format!(r#"<a:hlinkClick r:id="rId{id}"{action}/>"#)
                } else {
                    self.warn(tr!("deck-unsupported-link"))
                }
            }
            let (latin, ea) = if f.sans || f.bold {
                ("Arial", "Yu Gothic")
            } else {
                ("Times New Roman", "Yu Mincho")
            };
            let paint = fill(f.ink.unwrap_or(0x232f3a));
            let highlight = f
                .fill
                .map(|c| format!(r#"<a:highlight><a:srgbClr val="{c:06X}"/></a:highlight>"#))
                .unwrap_or_default();
            let props = format!(
                r#"<a:rPr lang="ja-JP" sz="{}" b="{}" i="{}" u="{}" strike="{}">{paint}{highlight}<a:latin typeface="{latin}"/><a:ea typeface="{ea}"/>{hyperlink}</a:rPr>"#,
                f.pt * 100,
                f.bold as u8,
                f.italic as u8,
                if f.under { "sng" } else { "none" },
                if f.strike { "sngStrike" } else { "noStrike" }
            );
            for (j, line) in run.text.split('\n').enumerate() {
                if j != 0 {
                    xml += "<a:br/>"
                }
                xml += &format!("<a:r>{props}<a:t>{}</a:t></a:r>", esc(line));
            }
        }
        xml + "</a:p>"
    }
    fn warn(&mut self, t: &str) {
        let msg = tr!(
            "deck-slide-warning",
            number = self.pages.len() + 1,
            message = t
        );
        if !self.warnings.contains(&msg) {
            self.warnings.push(msg)
        }
    }
    fn text(
        &mut self,
        out: &mut SlideXml,
        id: usize,
        r: BoxPt,
        runs: &[Run],
        name: &str,
        angle: i32,
        align: &str,
    ) {
        let p = self.runs(out, runs, align);
        let wrap = if r.h > runs.iter().map(|r| r.face.pt).max().unwrap_or(16) * 2 {
            "square"
        } else {
            "none"
        };
        let body = format!(
            r#"<p:txBody><a:bodyPr wrap="{wrap}" lIns="0" tIns="0" rIns="0" bIns="0" anchor="t"><a:noAutofit/></a:bodyPr><a:lstStyle/>{p}</p:txBody>"#
        );
        out.parts += &shape(id, name, r, angle, body, "rect");
        self.texts += 1;
    }
    fn table(&mut self, out: &mut SlideXml, id: usize, s: &str, all: &[Object], rows: &[usize]) {
        let r = bounds(all, rows).unwrap();
        let grid = Content::parse(s, all[rows[0]].content(s))
            .cells
            .iter()
            .map(|c| format!(r#"<a:gridCol w="{}"/>"#, c.width * 12700))
            .collect::<String>();
        let mut data = String::new();
        for (idx, &i) in rows.iter().enumerate() {
            let o = &all[i];
            let h = rows
                .get(idx + 1)
                .map_or(o.rect.h, |&next| all[next].rect.y - o.rect.y);
            data += &format!(r#"<a:tr h="{}">"#, h * 12700);
            let row = Content::parse(s, o.content(s));
            if row.math {
                self.warn(tr!("deck-table-scripts"))
            }
            for c in row.cells {
                let p = self.runs(out, &c.runs, &c.align);
                let shade = c
                    .runs
                    .first()
                    .and_then(|r| r.face.fill)
                    .unwrap_or(if idx == 0 { 0xf2f2f2 } else { 0xffffff });
                data += &format!(
                    r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/>{p}</a:txBody><a:tcPr marL="0" marR="0" marT="0" marB="0" anchor="ctr"><a:lnL><a:noFill/></a:lnL><a:lnR><a:noFill/></a:lnR><a:lnT><a:noFill/></a:lnT><a:lnB><a:noFill/></a:lnB>{}</a:tcPr></a:tc>"#,
                    fill(shade)
                )
            }
            data += "</a:tr>"
        }
        out.parts += &format!(
            r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{id}" name="Table {id}"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm>{}</p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr/><a:tblGrid>{grid}</a:tblGrid>{data}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
            coords(r)
        );
        self.tables += 1;
    }
    fn wire(
        &mut self,
        out: &mut SlideXml,
        id: usize,
        all: &[Object],
        a: usize,
        b: usize,
        style: u64,
    ) {
        let start = all[a].visible();
        let end = all[b].visible();
        let (u, v) = endpoints(start, end);
        let r = BoxPt::rect(u, v);
        let port = |p: (i32, i32), r: BoxPt| {
            if p.0 == r.x {
                1
            } else if p.0 == r.x + r.w {
                3
            } else if p.1 == r.y {
                0
            } else {
                2
            }
        };
        let dash = if style == 3 { "dash" } else { "solid" };
        let head = if style == 2 {
            self.warn(tr!("deck-end-marker"));
            "diamond"
        } else {
            "triangle"
        };
        out.parts += &format!(
            r#"<p:cxnSp><p:nvCxnSpPr><p:cNvPr id="{id}" name="Connector {id}"/><p:cNvCxnSpPr><a:stCxn id="{}" idx="{}"/><a:endCxn id="{}" idx="{}"/></p:cNvCxnSpPr><p:nvPr/></p:nvCxnSpPr><p:spPr><a:xfrm flipH="{}" flipV="{}">{}</a:xfrm><a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom><a:ln w="19050">{}<a:prstDash val="{dash}"/><a:tailEnd type="{head}"/></a:ln></p:spPr></p:cxnSp>"#,
            a + 3,
            port(u, start),
            b + 3,
            port(v, end),
            (u.0 > v.0) as u8,
            (u.1 > v.1) as u8,
            coords(r),
            fill(0x173755)
        );
        self.wires += 1
    }
    fn raster(&mut self, out: &mut SlideXml, id: usize, p: &Page, r: BoxPt) -> Result<()> {
        let frame = &p.raster.image;
        let size = frame.size(0);
        let (w, h) = (size.width.0 as u32, size.height.0 as u32);
        let x = |x: i32| ((x as f32 * w as f32 / p.width_pt).round() as u32).min(w);
        let y = |y: i32| ((y as f32 * h as f32 / p.height_pt).round() as u32).min(h);
        let (left, top, right, bottom) = (x(r.x), y(r.y), x(r.x + r.w), y(r.y + r.h));
        ensure!(left < right && top < bottom, tr!("deck-empty-image"));
        let data = frame.as_bytes(0).context("missing image")?;
        let pixels = image::RgbaImage::from_fn(right - left, bottom - top, |i, j| {
            let n = (((top + j) * w + left + i) * 4) as usize;
            image::Rgba([data[n + 2], data[n + 1], data[n], data[n + 3]])
        });
        let mut bytes = Cursor::new(Vec::new());
        pixels.write_to(&mut bytes, image::ImageFormat::Png)?;
        self.images.push(bytes.into_inner());
        let rid = out
            .rels
            .add("image", format!("../media/image{}.png", self.images.len()));
        out.parts += &format!(
            r#"<p:pic><p:nvPicPr><p:cNvPr id="{id}" name="Picture {id}"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId{rid}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#,
            trans(r, 0)
        );
        Ok(())
    }
    pub fn add_page(&mut self, p: &Page, slide: &Slide, notes: bool) -> Result<()> {
        let s = p.source.as_ref();
        let all = objects(p);
        ensure!(
            p.index == slide.last
                && p.width_pt as i32 == self.size[0]
                && p.height_pt as i32 == self.size[1],
            tr!("deck-mismatch")
        );
        let mut out = SlideXml::default();
        out.background = compact::background(s, self.pages.len()).map(|v| v.1);
        out.rels
            .add("slideLayout", "../slideLayouts/slideLayout1.xml");
        if notes {
            if let Some(r) = slide.notes.clone() {
                out.notes = Some(s[r].to_owned());
                out.rels.add(
                    "notesSlide",
                    format!("../notesSlides/notesSlide{}.xml", self.pages.len() + 1),
                );
            }
        }
        if slide.first != slide.last {
            self.warn(tr!("deck-last-build"))
        }
        let title = &s[slide.title.clone()];
        let mut title_text = Content::parse(s, title);
        let mut residual = s[slide.title.end + 1..slide.end].to_string();
        let mut skip = all
            .iter()
            .map(|o| o.call.clone())
            .chain(
                slide
                    .notes
                    .clone()
                    .map(|r| r.start - "\\speaker_notes{".len()..r.end + 1),
            )
            .collect::<Vec<_>>();
        skip.sort_by_key(|r| std::cmp::Reverse(r.start));
        for r in skip {
            let start = slide.title.end + 1;
            if r.start >= start && r.end <= slide.end {
                residual.replace_range(r.start - start..r.end - start, "")
            }
        }
        let flow = residual.lines().map(str::trim).any(|l| {
            !l.is_empty()
                && !matches!(l, "{" | ":" | "\\pause()")
                && !l.starts_with("//")
                && !l.starts_with("\\anchor(")
                && !l.starts_with("\\slide_label(")
        });
        if flow || title_text.unknown {
            self.warn(tr!("deck-page-rasterized"));
            self.raster(
                &mut out,
                2,
                p,
                BoxPt {
                    x: 0,
                    y: 0,
                    w: self.size[0],
                    h: self.size[1],
                },
            )?;
        } else {
            if !title.is_empty() {
                for r in &mut title_text.runs {
                    r.face.bold = true;
                    r.face.ink.get_or_insert(0x163652);
                    if !title.contains("\\size(") {
                        r.face.pt = 26
                    }
                }
                self.text(
                    &mut out,
                    TITLE_ID,
                    BoxPt {
                        x: 32,
                        y: 30,
                        w: self.size[0] - 64,
                        h: 42,
                    },
                    &title_text.runs,
                    tr!("deck-title"),
                    0,
                    "left",
                );
            }
            let mut next = 0;
            for (i, o) in all.iter().enumerate() {
                if i < next {
                    continue;
                }
                let id = i + 3;
                if let Some(f) = &o.fig {
                    self.figure(&mut out, id, s, &all, o, f);
                    continue;
                }
                let b = o.content(s);
                if let Some((a, z)) = links(&all, s, i) {
                    self.wire(&mut out, id, &all, a, z, o.meta.style);
                    continue;
                }
                if b.starts_with("\\image(") {
                    self.raster(&mut out, id, p, o.rect)?;
                    continue;
                }
                if b.starts_with("\\drawing(") && b.matches("draw(").count() == 1 {
                    let geom = if b.contains("draw(rect(") {
                        Some("rect")
                    } else if b.contains("draw(circle(") {
                        Some("ellipse")
                    } else {
                        None
                    };
                    if let Some(geom) = geom {
                        self.warn(tr!("deck-shape-style-default"));
                        out.parts += &shape(
                            id,
                            tr!("deck-shape"),
                            o.rect,
                            o.angle(),
                            String::new(),
                            geom,
                        );
                        continue;
                    }
                }
                let t = Content::parse(s, b);
                if t.unknown || b.starts_with("\\drawing(") {
                    self.warn(tr!("deck-rasterized"));
                    self.raster(&mut out, id, p, o.rect)?;
                    continue;
                }
                if t.cells.len() >= 2 {
                    let rows = formatting::table_rows(s, &all, i);
                    let rows = rows
                        .into_iter()
                        .skip_while(|&j| j < i)
                        .take_while(|&j| {
                            let line = Content::parse(s, all[j].content(s));
                            !line.unknown
                                && line
                                    .cells
                                    .iter()
                                    .map(|c| c.width)
                                    .eq(t.cells.iter().map(|c| c.width))
                                && line.cells.iter().map(|c| c.runs.len()).sum::<usize>()
                                    == line.runs.len()
                        })
                        .collect::<Vec<_>>();
                    if !rows.is_empty() {
                        self.table(&mut out, id, s, &all, &rows);
                        next = i + rows.len();
                        continue;
                    }
                    // A row with a final unboxed label is a sequence of individual labels.
                    let mut x = o.rect.x;
                    let mut at = 0;
                    for (j, cell) in t.cells.iter().enumerate() {
                        self.text(
                            &mut out,
                            if j == 0 {
                                id
                            } else {
                                (j + 1) * (all.len() + 3) + i
                            },
                            BoxPt {
                                x,
                                w: cell.width,
                                ..o.rect
                            },
                            &cell.runs,
                            tr!("deck-item"),
                            0,
                            &cell.align,
                        );
                        x += cell.width;
                        at += cell.runs.len()
                    }
                    if at < t.runs.len() {
                        self.text(
                            &mut out,
                            (t.cells.len() + 1) * (all.len() + 3) + i,
                            BoxPt {
                                x,
                                w: (o.rect.x + o.rect.w - x).max(1),
                                ..o.rect
                            },
                            &t.runs[at..],
                            tr!("deck-item"),
                            0,
                            "left",
                        )
                    }
                    continue;
                }
                if t.math {
                    self.warn(tr!("deck-scripts-text"))
                }
                let align = t.cells.first().map_or("left", |c| c.align.as_str());
                // A tight mouse hit area is too narrow when Office substitutes fonts.
                let r = if o.meta.sizing == 3 || align == "left" {
                    o.rect
                } else {
                    o.visible()
                };
                let name = t.plain().chars().take(38).collect::<String>();
                self.text(&mut out, id, r, &t.runs, &name, o.angle(), align);
            }
        }
        out.transition = s[slide.range.clone()].contains("// fz-transition fade");
        self.pages.push(out);
        ensure!(
            self.images.iter().map(Vec::len).sum::<usize>() <= 96 * 1024 * 1024,
            tr!("deck-images-limit")
        );
        Ok(())
    }
    pub fn build(self) -> Result<Vec<u8>> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut types = String::from(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/>"#,
        );
        let mut add = |path: &str, kind: &str, data: String| -> Result<()> {
            if !kind.is_empty() {
                types += &format!(
                    r#"<Override PartName="/{path}" ContentType="application/vnd.openxmlformats-officedocument.{kind}+xml"/>"#
                )
            }
            roxmltree::Document::parse(&data)?;
            zip.start_file(path, zip::write::SimpleFileOptions::default())?;
            zip.write_all(data.as_bytes())?;
            Ok(())
        };
        let mut root = Rels::default();
        root.add("officeDocument", "ppt/presentation.xml");
        add("_rels/.rels", "", root.xml())?;
        add("ppt/theme/theme1.xml", "theme", theme())?;
        let mut master = Rels::default();
        master.add("slideLayout", "../slideLayouts/slideLayout1.xml");
        master.add("theme", "../theme/theme1.xml");
        let mut layout = Rels::default();
        layout.add("slideMaster", "../slideMasters/slideMaster1.xml");
        add(
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            "",
            master.xml(),
        )?;
        add(
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            "",
            layout.xml(),
        )?;
        let title = shape(
            TITLE_ID,
            tr!("deck-title"),
            BoxPt {
                x: 32,
                y: 30,
                w: self.size[0] - 64,
                h: 42,
            },
            0,
            "<p:txBody><a:bodyPr/><a:lstStyle/><a:p/></p:txBody>".into(),
            "rect",
        );
        add(
            "ppt/slideMasters/slideMaster1.xml",
            "presentationml.slideMaster",
            format!(
                r#"<p:sldMaster {NS}><p:cSld>{TREE}{title}</p:spTree></p:cSld>{MAP}<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>"#
            ),
        )?;
        add(
            "ppt/slideLayouts/slideLayout1.xml",
            "presentationml.slideLayout",
            format!(
                r#"<p:sldLayout {NS} type="titleOnly" preserve="1"><p:cSld name="Fuzukue">{TREE}{title}</p:spTree></p:cSld>{OVERRIDE}</p:sldLayout>"#
            ),
        )?;
        let mut rel = Rels::default();
        rel.add("slideMaster", "slideMasters/slideMaster1.xml");
        let mut ppt = format!(
            r#"<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>"#
        );
        if self.pages.iter().any(|p| p.notes.is_some()) {
            rel.add("notesMaster", "notesMasters/notesMaster1.xml");
            ppt += r#"<p:notesMasterIdLst><p:notesMasterId r:id="rId2"/></p:notesMasterIdLst>"#;
            add("ppt/theme/theme2.xml", "theme", theme())?;
            let mut nr = Rels::default();
            nr.add("theme", "../theme/theme2.xml");
            add("ppt/notesMasters/_rels/notesMaster1.xml.rels", "", nr.xml())?;
            let pic = note_placeholder(2, "sldImg", "", true);
            let body = note_placeholder(3, "body", "", true);
            add(
                "ppt/notesMasters/notesMaster1.xml",
                "presentationml.notesMaster",
                format!(
                    r#"<p:notesMaster {NS}><p:cSld>{TREE}{pic}{body}</p:spTree></p:cSld>{MAP}<p:notesStyle><a:lvl1pPr><a:defRPr sz="1200"/></a:lvl1pPr></p:notesStyle></p:notesMaster>"#
                ),
            )?;
        }
        ppt += "<p:sldIdLst>";
        for (i, p) in self.pages.into_iter().enumerate() {
            let n = i + 1;
            let rid = rel.add("slide", format!("slides/slide{n}.xml"));
            ppt += &format!(r#"<p:sldId id="{}" r:id="rId{rid}"/>"#, 256 + i);
            let effect = if p.transition {
                "<p:transition><p:fade/></p:transition>"
            } else {
                ""
            };
            add(
                &format!("ppt/slides/slide{n}.xml"),
                "presentationml.slide",
                format!(
                    "<p:sld {NS}><p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"{:06X}\"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>{TREE}{}</p:spTree></p:cSld>{OVERRIDE}{effect}</p:sld>",
                    p.background.unwrap_or(0xffffff),p.parts
                ),
            )?;
            add(
                &format!("ppt/slides/_rels/slide{n}.xml.rels"),
                "",
                p.rels.xml(),
            )?;
            if let Some(notes) = p.notes {
                let mut nr = Rels::default();
                nr.add("notesMaster", "../notesMasters/notesMaster1.xml");
                nr.add("slide", format!("../slides/slide{n}.xml"));
                add(
                    &format!("ppt/notesSlides/_rels/notesSlide{n}.xml.rels"),
                    "",
                    nr.xml(),
                )?;
                let pic = note_placeholder(2, "sldImg", "", false);
                let body = note_placeholder(3, "body", &notes, false);
                add(&format!("ppt/notesSlides/notesSlide{n}.xml"),"presentationml.notesSlide",format!("<p:notes {NS}><p:cSld>{TREE}{pic}{body}</p:spTree></p:cSld>{OVERRIDE}</p:notes>"))?;
            }
        }
        ppt += &format!(
            r#"</p:sldIdLst><p:sldSz cx="{}" cy="{}" type="custom"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#,
            self.size[0] * 12700,
            self.size[1] * 12700
        );
        add(
            "ppt/presentation.xml",
            "presentationml.presentation.main",
            ppt,
        )?;
        add("ppt/_rels/presentation.xml.rels", "", rel.xml())?;
        drop(add);
        zip.start_file(
            "[Content_Types].xml",
            zip::write::SimpleFileOptions::default(),
        )?;
        zip.write_all((types + "</Types>").as_bytes())?;
        for (i, png) in self.images.iter().enumerate() {
            zip.start_file(
                format!("ppt/media/image{}.png", i + 1),
                zip::write::SimpleFileOptions::default(),
            )?;
            zip.write_all(png)?
        }
        Ok(zip.finish()?.into_inner())
    }
}

fn note_placeholder(id: usize, kind: &str, content: &str, master: bool) -> String {
    let y = if id == 2 { 550000 } else { 4450000 };
    let pos = if master {
        format!(
            r#"<a:xfrm><a:off x="457200" y="{y}"/><a:ext cx="5943600" cy="3343275"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#
        )
    } else {
        String::new()
    };
    let text = if id == 3 {
        format!(
            "<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{}</a:t></a:r></a:p></p:txBody>",
            esc(content)
        )
    } else {
        String::new()
    };
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{kind}"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="{kind}" idx="{id}"/></p:nvPr></p:nvSpPr><p:spPr>{pos}</p:spPr>{text}</p:sp>"#
    )
}

#[test]
fn translated_names_do_not_change_powerpoint_placeholder_roles() {
    use fuzukue_i18n::Locale;
    let previous = crate::i18n::current();
    let rect = BoxPt {
        x: 0,
        y: 0,
        w: 90,
        h: 36,
    };
    for (tag, expected) in [("en", "Title"), ("ja", "タイトル")] {
        crate::i18n::set_test_locale(Locale::supported(tag).unwrap());
        let title = tr!("deck-title");
        assert_eq!(title, expected);
        let placeholder = r#"<p:ph type="title"/>"#;
        assert!(shape(TITLE_ID, title, rect, 0, String::new(), "rect").contains(placeholder));
        assert!(!shape(3, title, rect, 0, String::new(), "rect").contains(placeholder));
        assert!(tr!("deck-slide-number", number = 7).contains('7'));
    }
    crate::i18n::set_test_locale(previous);
}
