//! Transitional PresentationML. Shape IDs are local to each slide, relationship
//! IDs local to each source part. Geometry is in points until serialization.
use super::{zip::Zip, Input, Item, Slide};
use anyhow::Result;
use std::fmt::Write;

const NS: &str = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MAP: &str = r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>"#;
const INHERIT: &str = "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>";
const FONT: &str =
    r#"<a:latin typeface="Arial"/><a:ea typeface="Yu Gothic"/><a:cs typeface="Arial"/>"#;
const LAYOUT: &str = "../slideLayouts/slideLayout1.xml";

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
        .replace('\n', "&#10;")
        .replace('\r', "&#13;")
        .replace('\t', "&#9;")
}

fn fill(color: &str, highlight: bool) -> String {
    if color == "none" {
        return "<a:noFill/>".into();
    }
    let alpha = if highlight {
        r#"<a:alpha val="40000"/>"#
    } else {
        ""
    };
    format!(
        r#"<a:solidFill><a:srgbClr val="{}">{alpha}</a:srgbClr></a:solidFill>"#,
        &color[1..]
    )
}

fn theme() -> String {
    let mut colors = String::new();
    for (key, value) in [
        ("dk1", "000000"),
        ("lt1", "FFFFFF"),
        ("dk2", "193944"),
        ("lt2", "EEF2EF"),
        ("accent1", "259487"),
        ("accent2", "D8963A"),
        ("accent3", "5378AC"),
        ("accent4", "953E7B"),
        ("accent5", "A04F42"),
        ("accent6", "435E3A"),
        ("hlink", "00695E"),
        ("folHlink", "953E7B"),
    ] {
        write!(colors, r#"<a:{key}><a:srgbClr val="{value}"/></a:{key}>"#).unwrap();
    }
    let ph = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let fills = ph.repeat(3);
    let lines = format!(r#"<a:ln w="12700">{ph}</a:ln>"#).repeat(3);
    let effects = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
    format!(
        r#"<a:theme {NS} name="Slides"><a:themeElements>
<a:clrScheme name="Slides">{colors}</a:clrScheme>
<a:fontScheme name="Slides"><a:majorFont>{FONT}</a:majorFont><a:minorFont>{FONT}</a:minorFont></a:fontScheme>
<a:fmtScheme name="Slides"><a:fillStyleLst>{fills}</a:fillStyleLst><a:lnStyleLst>{lines}</a:lnStyleLst>
<a:effectStyleLst>{effects}</a:effectStyleLst><a:bgFillStyleLst>{fills}</a:bgFillStyleLst></a:fmtScheme>
</a:themeElements></a:theme>"#
    )
}

#[derive(Default)]
struct Rels {
    entries: String,
    count: usize,
}

impl Rels {
    fn add(&mut self, kind: &str, target: &str) -> usize {
        self.count += 1;
        let mode = if kind == "hyperlink" {
            r#" TargetMode="External""#
        } else {
            ""
        };
        write!(
            self.entries,
            r#"<Relationship Id="rId{}" Type="{REL}/{kind}" Target="{}"{mode}/>"#,
            self.count,
            xml(target)
        )
        .unwrap();
        self.count
    }

    fn save(self, zip: &mut Zip, path: &str) -> Result<()> {
        zip.add(path,format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{}</Relationships>"#,self.entries).as_bytes())
    }
}

#[derive(Default)]
struct Package {
    zip: Zip,
    overrides: String,
    media: usize,
}

impl Package {
    fn part(&mut self, path: &str, kind: &str, body: String) -> Result<()> {
        let path = format!("ppt/{path}.xml");
        write!(
            self.overrides,
            r#"<Override PartName="/{path}" ContentType="application/vnd.openxmlformats-officedocument.{kind}+xml"/>"#
        )?;
        self.zip.add(&path, body.as_bytes())
    }

    fn masters(&mut self) -> Result<()> {
        self.part("theme/theme1", "theme", theme())?;
        let blank = tree("", "", "");
        self.part(
            "slideMasters/slideMaster1",
            "presentationml.slideMaster",
            format!(
                r#"<p:sldMaster {NS}>{blank}{MAP}
<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>"#
            ),
        )?;
        let mut master = Rels::default();
        master.add("slideLayout", LAYOUT);
        master.add("theme", "../theme/theme1.xml");
        master.save(
            &mut self.zip,
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
        )?;
        self.part(
            "slideLayouts/slideLayout1",
            "presentationml.slideLayout",
            format!(
                r#"<p:sldLayout {NS} type="blank" preserve="1">{blank}{INHERIT}</p:sldLayout>"#
            ),
        )?;
        let mut layout = Rels::default();
        layout.add("slideMaster", "../slideMasters/slideMaster1.xml");
        layout.save(
            &mut self.zip,
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
        )?;
        let notes = tree("", "", &notes_shapes(""));
        self.part(
            "notesMasters/notesMaster1",
            "presentationml.notesMaster",
            format!(r#"<p:notesMaster {NS}>{notes}{MAP}</p:notesMaster>"#),
        )?;
        let mut notes = Rels::default();
        notes.add("theme", "../theme/theme1.xml");
        notes.save(
            &mut self.zip,
            "ppt/notesMasters/_rels/notesMaster1.xml.rels",
        )
    }

    fn slide(&mut self, n: usize, slide: &Slide) -> Result<()> {
        let mut rels = Rels::default();
        rels.add("slideLayout", LAYOUT);
        rels.add("notesSlide", &format!("../notesSlides/notesSlide{n}.xml"));
        let mut shapes = String::new();
        let mut id = 1;
        // A group occupies one z slot. Split non-contiguous occurrences in place.
        for run in slide
            .items
            .chunk_by(|a, b| !a.group.is_empty() && a.group == b.group)
        {
            if !run[0].group.is_empty() {
                id += 1;
                shapes.push_str(&group(id, run));
            }
            for item in run {
                id += 1;
                shapes.push_str(&self.shape(id, item, &mut rels)?);
            }
            if !run[0].group.is_empty() {
                shapes.push_str("</p:grpSp>");
            }
        }
        let content = tree(&slide.title, &slide.background, &shapes);
        self.part(
            &format!("slides/slide{n}"),
            "presentationml.slide",
            format!("<p:sld {NS}>{content}{INHERIT}</p:sld>"),
        )?;
        rels.save(
            &mut self.zip,
            &format!("ppt/slides/_rels/slide{n}.xml.rels"),
        )?;
        let notes = tree("", "", &notes_shapes(&slide.notes));
        self.part(
            &format!("notesSlides/notesSlide{n}"),
            "presentationml.notesSlide",
            format!("<p:notes {NS}>{notes}{INHERIT}</p:notes>"),
        )?;
        let mut back = Rels::default();
        back.add("notesMaster", "../notesMasters/notesMaster1.xml");
        back.add("slide", &format!("../slides/slide{n}.xml"));
        back.save(
            &mut self.zip,
            &format!("ppt/notesSlides/_rels/notesSlide{n}.xml.rels"),
        )
    }

    fn shape(&mut self, id: usize, item: &Item, rels: &mut Rels) -> Result<String> {
        let click = if item.link.is_empty() {
            String::new()
        } else {
            let r = rels.add("hyperlink", &item.link);
            format!(r#"<a:hlinkClick r:id="rId{r}"/>"#)
        };
        let mut description = item.description();
        if item.kind == "math" && !item.text.is_empty() {
            if !description.is_empty() {
                description.push('\n');
            }
            description.push_str("Math source: ");
            description.push_str(&item.text);
        }
        let nv = format!(
            r#"<p:cNvPr id="{id}" name="{} {}" descr="{}">{click}</p:cNvPr>"#,
            item.kind,
            xml(&item.id),
            xml(&description)
        );
        let geom = if item.kind == "arrow" {
            "rightArrow"
        } else {
            "rect"
        };
        let transform = format!(
            r#"<a:xfrm rot="{}"><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="{geom}"><a:avLst/></a:prstGeom>"#,
            (item.rotate * 60000.).round() as i32,
            emu(item.x),
            emu(item.y),
            emu(item.w),
            emu(item.h)
        );
        let bg = fill(&item.fill, item.kind == "highlight");
        if let Some(pic) = &item.picture {
            self.media += 1;
            let name = format!("media/image{}.{}", self.media, pic.ext);
            self.zip.add(&format!("ppt/{name}"), &pic.bytes)?;
            let r = rels.add("image", &format!("../{name}"));
            let [l, t, right, b] = item
                .crop
                .unwrap_or_default()
                .map(|f| (f * 100000.).round() as u32);
            return Ok(format!(
                r#"<p:pic><p:nvPicPr>{nv}<p:cNvPicPr/><p:nvPr/></p:nvPicPr>
<p:blipFill><a:blip r:embed="rId{r}"/><a:srcRect l="{l}" t="{t}" r="{right}" b="{b}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>
<p:spPr>{transform}{bg}<a:ln><a:noFill/></a:ln></p:spPr></p:pic>"#
            ));
        }
        let outline = if item.outline() {
            fill(&item.color, false)
        } else {
            "<a:noFill/>".into()
        };
        let tx = u8::from(matches!(
            item.kind.as_str(),
            "text" | "math" | "raw" | "image"
        ));
        let body = text_body(item);
        Ok(format!(
            r#"<p:sp><p:nvSpPr>{nv}<p:cNvSpPr txBox="{tx}"/><p:nvPr/></p:nvSpPr>
<p:spPr>{transform}{bg}<a:ln w="12700">{outline}</a:ln></p:spPr>{body}</p:sp>"#
        ))
    }
}

fn emu(n: f64) -> i64 {
    (n * 12700.).round() as i64
}

fn group(id: usize, items: &[Item]) -> String {
    let mut x = f64::INFINITY;
    let mut y = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    let mut bottom = f64::NEG_INFINITY;
    for item in items {
        x = x.min(item.x);
        y = y.min(item.y);
        right = right.max(item.x + item.w);
        bottom = bottom.max(item.y + item.h);
    }
    let (x, y, w, h) = (emu(x), emu(y), emu(right - x), emu(bottom - y));
    format!(
        r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="{id}" name="{}"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>
<p:grpSpPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/>
<a:chOff x="{x}" y="{y}"/><a:chExt cx="{w}" cy="{h}"/></a:xfrm></p:grpSpPr>"#,
        xml(&items[0].group)
    )
}

fn tree(name: &str, background: &str, shapes: &str) -> String {
    let bg = if background.is_empty() {
        String::new()
    } else {
        format!(
            "<p:bg><p:bgPr>{}<a:effectLst/></p:bgPr></p:bg>",
            fill(background, false)
        )
    };
    format!(
        r#"<p:cSld name="{}">{bg}<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree></p:cSld>"#,
        xml(name)
    )
}

fn text_body(item: &Item) -> String {
    let mut body = String::from(
        r#"<p:txBody><a:bodyPr wrap="none" lIns="0" tIns="0" rIns="0" bIns="0" anchor="t"><a:noAutofit/></a:bodyPr><a:lstStyle/>"#,
    );
    let align = match item.align.as_str() {
        "center" => "ctr",
        "right" => "r",
        _ => "l",
    };
    let size = (item.font_size * 100.).round() as u32;
    let height = (item.font_size * 120.).round() as u32;
    let bold = u8::from(item.bold);
    let color = fill(&item.color, false);
    let line_count = item.math.as_ref().map_or(item.lines.len(), Vec::len);
    if line_count == 0 {
        body.push_str("<a:p/>");
    }
    for i in 0..line_count {
        write!(body,r#"<a:p><a:pPr algn="{align}"><a:lnSpc><a:spcPts val="{height}"/></a:lnSpc><a:spcBef><a:spcPts val="0"/></a:spcBef><a:spcAft><a:spcPts val="0"/></a:spcAft><a:buNone/></a:pPr>
"#).unwrap();
        if let Some(math) = &item.math {
            for run in &math[i].runs {
                let run_size = (run.script.size(item.font_size) * 100.).round() as u32;
                let baseline = run.script.baseline();
                write!(body, r#"<a:r><a:rPr lang="ja-JP" sz="{run_size}" b="{bold}" baseline="{baseline}">{color}{FONT}</a:rPr><a:t>{}</a:t></a:r>"#, xml(&run.text)).unwrap();
            }
        } else {
            write!(body, r#"<a:r><a:rPr lang="ja-JP" sz="{size}" b="{bold}">{color}{FONT}</a:rPr><a:t>{}</a:t></a:r>"#, xml(&item.lines[i])).unwrap();
        }
        write!(body, r#"<a:endParaRPr sz="{size}"/></a:p>"#).unwrap();
    }
    body.push_str("</p:txBody>");
    body
}

fn notes_shapes(notes: &str) -> String {
    let mut body = String::new();
    for s in notes.split('\n') {
        write!(
            body,
            r#"<a:p><a:r><a:rPr lang="ja-JP" sz="1200">{FONT}</a:rPr><a:t>{}</a:t></a:r></a:p>"#,
            xml(s)
        )
        .unwrap();
    }
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="Slide image"/><p:cNvSpPr/><p:nvPr><p:ph type="sldImg" idx="1"/></p:nvPr></p:nvSpPr>
<p:spPr><a:xfrm><a:off x="457200" y="685800"/><a:ext cx="5943600" cy="3343275"/></a:xfrm></p:spPr></p:sp>
<p:sp><p:nvSpPr><p:cNvPr id="3" name="Notes"/><p:cNvSpPr/><p:nvPr><p:ph type="body" idx="2"/></p:nvPr></p:nvSpPr>
<p:spPr><a:xfrm><a:off x="457200" y="4572000"/><a:ext cx="5943600" cy="4114800"/></a:xfrm></p:spPr>
<p:txBody><a:bodyPr/><a:lstStyle/>{body}</p:txBody></p:sp>"#
    )
}

pub(super) fn write(input: &Input) -> Result<Vec<u8>> {
    let mut pkg = Package::default();
    pkg.masters()?;
    let mut pres = Rels::default();
    pres.add("slideMaster", "slideMasters/slideMaster1.xml");
    pres.add("notesMaster", "notesMasters/notesMaster1.xml");
    let mut ids = String::new();
    for (i, slide) in input.slides.iter().enumerate() {
        let n = i + 1;
        pkg.slide(n, slide)?;
        let r = pres.add("slide", &format!("slides/slide{n}.xml"));
        write!(ids, r#"<p:sldId id="{}" r:id="rId{r}"/>"#, 255 + n)?;
    }
    pkg.part("presentation","presentationml.presentation.main",format!(r#"<p:presentation {NS}>
<p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>
<p:notesMasterIdLst><p:notesMasterId r:id="rId2"/></p:notesMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst>
<p:sldSz cx="12192000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#))?;
    pres.save(&mut pkg.zip, "ppt/_rels/presentation.xml.rels")?;
    pkg.zip.add("_rels/.rels",format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="{REL}/officeDocument" Target="ppt/presentation.xml"/>
<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#).as_bytes())?;
    pkg.zip.add("docProps/core.xml",format!(r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{}</dc:title></cp:coreProperties>"#,xml(&input.title)).as_bytes())?;
    pkg.zip.add("[Content_Types].xml",format!(r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="jpeg" ContentType="image/jpeg"/>
<Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>{}</Types>"#,pkg.overrides).as_bytes())?;
    pkg.zip.finish()
}
