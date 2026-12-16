//! PresentationML, with a blank master and layout. Each layer is a native
//! shape or picture. Relationship targets are generated package names only.
use super::{Content, Publication, Rect};
use anyhow::Result;
use std::{
    fmt::Write as _,
    io::{Cursor, Write},
};
use zip::{write::SimpleFileOptions, ZipWriter};

const NS: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;
const GROUP: &str =
    r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>"#;
const COLORS: &str = r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>"#;

fn rel(id: usize, kind: &str, target: &str) -> String {
    format!(
        r#"<Relationship Id="rId{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"/>"#
    )
}

fn rels(s: &str) -> String {
    format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{s}</Relationships>"#
    )
}

fn part(name: &str, kind: &str) -> String {
    format!(
        r#"<Override PartName="/ppt/{name}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.{kind}+xml"/>"#
    )
}

fn text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn transform(Rect { x, y, w, h }: Rect) -> String {
    format!(
        r#"<a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#,
        x * 12700,
        y * 12700,
        w * 12700,
        h * 12700
    )
}

impl Publication {
    pub(super) fn pptx(&self) -> Result<Vec<u8>> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let mut add = |name: &str, data: &[u8]| -> Result<()> {
            zip.start_file(
                name,
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
            )?;
            zip.write_all(data)?;
            Ok(())
        };
        let mut types = String::from(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>"#,
        );
        types += &part("presentation", "presentation.main");
        types += &part("slideMasters/slideMaster1", "slideMaster");
        types += &part("slideLayouts/slideLayout1", "slideLayout");
        add(
            "_rels/.rels",
            rels(&rel(1, "officeDocument", "ppt/presentation.xml")).as_bytes(),
        )?;
        add("ppt/theme/theme1.xml", include_bytes!("theme.xml"))?;
        let empty = format!("<p:cSld><p:spTree>{GROUP}</p:spTree></p:cSld>");
        add("ppt/slideMasters/slideMaster1.xml",format!(r#"<p:sldMaster {NS}>{empty}{COLORS}<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>"#).as_bytes())?;
        let master = rel(1, "slideLayout", "../slideLayouts/slideLayout1.xml")
            + &rel(2, "theme", "../theme/theme1.xml");
        add(
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            rels(&master).as_bytes(),
        )?;
        add(
            "ppt/slideLayouts/slideLayout1.xml",
            format!(r#"<p:sldLayout {NS} type="blank" preserve="1">{empty}</p:sldLayout>"#)
                .as_bytes(),
        )?;
        add(
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            rels(&rel(1, "slideMaster", "../slideMasters/slideMaster1.xml")).as_bytes(),
        )?;

        let mut links = rel(1, "slideMaster", "slideMasters/slideMaster1.xml");
        let mut ids = String::new();
        for (i, page) in self.0.iter().enumerate() {
            let n = i + 1;
            links += &rel(n + 1, "slide", &format!("slides/slide{n}.xml"));
            types += &part(&format!("slides/slide{n}"), "slide");
            write!(ids, r#"<p:sldId id="{}" r:id="rId{}"/>"#, i + 256, n + 1)?;
            let mut media = rel(1, "slideLayout", "../slideLayouts/slideLayout1.xml");
            let mut tree = String::from(GROUP);
            for (j, el) in page.layers().enumerate() {
                let id = j + 2;
                let geometry = transform(el.rect);
                if let Content::Image(pic) = &el.content {
                    let name = format!("media/image-{n}-{id}.png");
                    add(&format!("ppt/{name}"), &pic.bytes()?)?;
                    media += &rel(id, "image", &format!("../{name}"));
                    let locks = if j == 0 && page.background.is_some() {
                        r#"<a:picLocks noMove="1" noResize="1" noSelect="1"/>"#
                    } else {
                        ""
                    };
                    write!(
                        tree,
                        r#"<p:pic><p:nvPicPr><p:cNvPr id="{id}" name="Picture {id}"/><p:cNvPicPr>{locks}</p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId{id}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{geometry}</p:spPr></p:pic>"#
                    )?;
                    continue;
                }
                let mut body = String::new();
                let (name, props, style) = match el.content {
                    Content::Box { filled } => (
                        "Rectangle",
                        "",
                        if filled {
                            r#"<a:solidFill><a:srgbClr val="B7DCF8"/></a:solidFill>"#
                        } else {
                            r#"<a:noFill/><a:ln w="38100"><a:solidFill><a:srgbClr val="28669B"/></a:solidFill></a:ln>"#
                        },
                    ),
                    _ => {
                        body += r#"<p:txBody><a:bodyPr wrap="none" lIns="0" tIns="0" rIns="0" bIns="0" anchor="t"/><a:lstStyle/>"#;
                        for line in el.lines() {
                            write!(
                                body,
                                r#"<a:p><a:r><a:rPr sz="{}"><a:solidFill><a:srgbClr val="142334"/></a:solidFill></a:rPr><a:t>{}</a:t></a:r></a:p>"#,
                                el.size() * 100,
                                text(&line)
                            )?;
                        }
                        body += "</p:txBody>";
                        (
                            if matches!(el.content, Content::Citation(_)) {
                                "Citation"
                            } else {
                                "Text"
                            },
                            r#" txBox="1""#,
                            "<a:noFill/>",
                        )
                    }
                };
                write!(
                    tree,
                    r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name} {id}"/><p:cNvSpPr{props}/><p:nvPr/></p:nvSpPr><p:spPr>{geometry}{style}</p:spPr>{body}</p:sp>"#
                )?;
            }
            add(
                &format!("ppt/slides/slide{n}.xml"),
                format!(r#"<p:sld {NS}><p:cSld><p:spTree>{tree}</p:spTree></p:cSld></p:sld>"#)
                    .as_bytes(),
            )?;
            add(
                &format!("ppt/slides/_rels/slide{n}.xml.rels"),
                rels(&media).as_bytes(),
            )?;
        }
        types += "</Types>";
        add("[Content_Types].xml", types.as_bytes())?;
        add("ppt/_rels/presentation.xml.rels", rels(&links).as_bytes())?;
        add("ppt/presentation.xml",format!(r#"<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#).as_bytes())?;
        Ok(zip.finish()?.into_inner())
    }
}
