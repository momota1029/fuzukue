//! Bounded, local import. Never extract paths or follow external resources.
use super::*;
use roxmltree::{Document, Node};
use std::{collections::HashMap, fs, io::Read, path::Path};
type Parts = HashMap<String, Vec<u8>>;
type N<'a> = Node<'a, 'a>;
fn xml<'a>(files: &'a Parts, path: &str) -> Result<Document<'a>> {
    let v = files.get(path).context("参照先の XML がありません")?;
    ensure!(v.len() <= 8 * 1024 * 1024, "大きすぎる XML");
    Ok(Document::parse_with_options(
        std::str::from_utf8(v)?,
        roxmltree::ParsingOptions {
            nodes_limit: 200_000,
            ..Default::default()
        },
    )?)
}
fn el<'a>(n: N<'a>, name: &str) -> Option<N<'a>> {
    n.descendants().find(|c| c.has_tag_name(name))
}
fn attr<'a>(n: N<'a>, k: &str) -> Option<&'a str> {
    n.attributes()
        .find(|a| a.name() == k && a.namespace().is_some())
        .map(|a| a.value())
}
fn num(n: N<'_>, k: &str) -> Option<i32> {
    n.attribute(k)?.parse().ok()
}
type Links = HashMap<String, String>;
fn rels(files: &Parts, part: &str) -> Result<Links> {
    let (dir, name) = part.rsplit_once('/').context("invalid part")?;
    let path = format!("{dir}/_rels/{name}.rels");
    let mut map = Links::new();
    if !files.contains_key(&path) {
        return Ok(map);
    }
    let doc = xml(files, &path)?;
    for r in doc.descendants().filter(|n| n.has_tag_name("Relationship")) {
        let (Some(id), Some(t)) = (r.attribute("Id"), r.attribute("Target")) else {
            continue;
        };
        if r.attribute("TargetMode") == Some("External") {
            if t.starts_with("https://") || t.starts_with("http://") {
                map.insert(id.into(), t.into());
            }
            continue;
        }
        let mut path = if t.starts_with('/') {
            vec![]
        } else {
            dir.split('/').collect()
        };
        for k in t.split('/') {
            match k {
                "." | "" => {}
                ".." => {
                    path.pop();
                }
                _ => path.push(k),
            }
        }
        map.insert(id.into(), path.join("/"));
    }
    Ok(map)
}
fn safe(t: &str) -> String {
    t.replace('\\', "＼")
        .replace('[', "［")
        .replace(']', "］")
        .replace('{', "｛")
        .replace('}', "｝")
        .replace('$', "＄")
        .replace("//", "／／")
        .replace(['\n', '\r', '\t'], " ")
        .replace('\u{60}', "｀")
        .replace("log₂FC", r#"$ "log"_2 "FC" $"#)
        .replace("IC₅₀", r#"$ "IC"_(50) $"#)
}
fn text_of(n: N<'_>) -> String {
    n.descendants()
        .filter(|c| c.has_tag_name("t"))
        .filter_map(|t| t.text())
        .map(safe)
        .collect()
}
fn markup(
    n: N<'_>,
    scale: f64,
    palette: &HashMap<String, u32>,
    links: &Links,
    index: &HashMap<String, usize>,
) -> String {
    let mut result = String::new();
    for p in n.descendants().filter(|n| n.has_tag_name("p")) {
        if !result.is_empty() {
            result += "\\newline()"
        }
        for r in p.children().filter(|c| c.is_element()) {
            if r.has_tag_name("br") {
                result += "\\newline()";
                continue;
            }
            if !r.has_tag_name("r") && !r.has_tag_name("fld") {
                continue;
            }
            let mut t = text_of(r);
            if t.is_empty() {
                continue;
            }
            if let Some(pr) = el(r, "rPr") {
                let mut tag = |name: &str| t = format!("\\{name}[{t}]");
                if matches!(pr.attribute("b"), Some("1" | "true")) {
                    tag("strong")
                } else if el(pr, "ea")
                    .and_then(|n| n.attribute("typeface"))
                    .is_some_and(|v| v.contains("Gothic") || v.contains("ゴシック"))
                {
                    tag("sans_serif")
                }
                if matches!(pr.attribute("i"), Some("1" | "true")) {
                    tag("textit")
                }
                if matches!(pr.attribute("u"), Some("sng" | "dbl")) {
                    tag("underline")
                }
                if pr.attribute("strike") == Some("sngStrike") {
                    tag("strike")
                }
                if let Some(size) = num(pr, "sz") {
                    tag(&format!(
                        "size({})",
                        ((size as f64 * scale / 100.).round() as i32).clamp(6, 96)
                    ))
                }
                if let Some(paint) = el(pr, "solidFill") {
                    let c = el(paint, "srgbClr")
                        .and_then(|n| formatting::color(n.attribute("val")?))
                        .or_else(|| {
                            el(paint, "schemeClr")
                                .and_then(|c| palette.get(c.attribute("val")?).copied())
                        });
                    if let Some(c) = c {
                        tag(&format!("textcolor({})", formatting::components(c)))
                    }
                }
                if let Some(dest) = el(pr, "hlinkClick").and_then(|c| links.get(attr(c, "id")?)) {
                    if let Some(i) = index.get(dest) {
                        tag(&format!("jump(\"page-{i}\")"))
                    } else if let Ok(url) = url::Url::parse(dest) {
                        if matches!(url.scheme(), "https" | "http")
                            && !url
                                .as_str()
                                .contains(['"', '\\', '[', ']', '(', ')', '$', '{', '}'])
                        {
                            tag(&format!("link(\"{url}\")"))
                        }
                    }
                }
            }
            result += &t
        }
    }
    result
}
fn geometry(n: N<'_>, scale: f64) -> Option<BoxPt> {
    let xfrm = el(n, "xfrm")?;
    let off = el(xfrm, "off")?;
    let ext = el(xfrm, "ext")?;
    let v = |a, b| num(a, b).map(|n| (n as f64 * scale / 12700.).round() as i32);
    let x = v(off, "x")?.clamp(0, 708);
    let y = v(off, "y")?.clamp(0, 393);
    Some(BoxPt {
        x,
        y,
        w: v(ext, "cx")?.clamp(12, 720 - x),
        h: v(ext, "cy")?.clamp(12, 405 - y),
    })
}
// Content placeholders frequently have coordinates only in the slide layout.
// Match them by idx. Collect rectangles without evaluating layout content.
fn placeholder_rects(root: N<'_>, scale: f64) -> HashMap<i32, BoxPt> {
    root.descendants()
        .filter(|node| node.has_tag_name("sp"))
        .filter_map(|shape| {
            let slot = el(shape, "ph")?;
            Some((num(slot, "idx").unwrap_or(0), geometry(shape, scale)?))
        })
        .collect()
}

// A slide inherits a placeholder by index from its layout. Layouts can
// inherit their coordinates in turn from the master by placeholder type.
fn inherited_rects(files: &Parts, layout_name: &str, scale: f64) -> Option<HashMap<i32, BoxPt>> {
    let layout = xml(files, layout_name).ok()?;
    let mut positions = placeholder_rects(layout.root(), scale);
    let parents = rels(files, layout_name).unwrap_or_default();
    if let Some(master) = parents
        .values()
        .find(|v| v.starts_with("ppt/slideMasters/"))
        .and_then(|name| xml(files, name).ok())
    {
        let mut by_type = HashMap::new();
        for sp in master.descendants().filter(|v| v.has_tag_name("sp")) {
            if let (Some(ph), Some(rect)) = (el(sp, "ph"), geometry(sp, scale)) {
                by_type
                    .entry(ph.attribute("type").unwrap_or("obj"))
                    .or_insert(rect);
            }
        }
        for ph in layout.descendants().filter(|v| v.has_tag_name("ph")) {
            let kind = match ph.attribute("type").unwrap_or("obj") {
                "ctrTitle" => "title",
                "obj" | "subTitle" | "pic" | "chart" | "tbl" | "media" | "clipArt" | "dgm" => {
                    "body"
                }
                t => t,
            };
            if let Some(rect) = by_type.get(kind) {
                positions
                    .entry(num(ph, "idx").unwrap_or(0))
                    .or_insert(*rect);
            }
        }
    }
    Some(positions)
}

fn panel(r: BoxPt, b: &str) -> String {
    format!(
        "\\place(x={}, y={}, width={}, height={}, wrap=false){{{b}}}\n\n",
        r.x, r.y, r.w, r.h
    )
}
fn unpack(path: &Path) -> Result<Parts> {
    ensure!(
        path.extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("pptx")),
        ".pptx を選んでね。"
    );
    let f = fs::File::open(path)?;
    ensure!(
        f.metadata()?.len() <= 96 * 1024 * 1024,
        "96 MB 以下のファイルを選んでね。"
    );
    let mut zip = zip::ZipArchive::new(f)?;
    ensure!(zip.len() <= 4096, "ファイル数の上限を超えています");
    let mut left = 160u64 * 1024 * 1024;
    let mut files = Parts::new();
    for i in 0..zip.len() {
        let f = zip.by_index(i)?;
        let name = f.name().to_owned();
        if !name.starts_with("ppt/")
            || !(name.ends_with(".xml")
                || name.ends_with(".rels")
                || name.starts_with("ppt/media/"))
        {
            continue;
        }
        ensure!(
            f.enclosed_name().is_some() && f.size() <= left && f.size() <= 32 * 1024 * 1024,
            "無効なパーツ"
        );
        let mut v = vec![];
        f.take(left.min(32 * 1024 * 1024) + 1).read_to_end(&mut v)?;
        ensure!(v.len() <= 32 * 1024 * 1024, "パーツが大きすぎます");
        left = left
            .checked_sub(v.len() as u64)
            .context("展開サイズの上限")?;
        ensure!(files.insert(name, v).is_none(), "パーツ名の重複")
    }
    Ok(files)
}
pub fn import_file(path: &Path, parent: &Path) -> Result<String> {
    let files = unpack(path)?;
    let path = "ppt/presentation.xml";
    let doc = xml(&files, path)?;
    let rel = rels(&files, path)?;
    let dim = el(doc.root(), "sldSz").context("スライド寸法なし")?;
    let w = num(dim, "cx").context("幅なし")?;
    let h = num(dim, "cy").context("高さなし")?;
    ensure!(w > 0 && h > 0, "スライド寸法が不正です");
    let scale = (9144000. / w as f64).min(5143500. / h as f64);
    let mut palette: HashMap<_, _> = COLORS.map(|(k, c)| (k.to_owned(), c)).into_iter().collect();
    if let Ok(theme) = xml(&files, "ppt/theme/theme1.xml") {
        if let Some(scheme) = el(theme.root(), "clrScheme") {
            for c in scheme.children().filter(|v| v.is_element()) {
                if let Some(rgb) =
                    el(c, "srgbClr").and_then(|v| formatting::color(v.attribute("val")?))
                {
                    palette.insert(c.tag_name().name().to_string(), rgb);
                }
            }
        }
    }
    let mut order = Vec::new();
    for p in doc.descendants().filter(|v| v.has_tag_name("sldId")) {
        let key = attr(p, "id").context("スライド ID なし")?;
        order.push(rel.get(key).context("スライドの対応なし")?.clone())
    }
    ensure!(
        !order.is_empty() && order.len() <= 300,
        "1～300 枚の資料を選んでね。"
    );
    let index = order
        .iter()
        .enumerate()
        .map(|(i, k)| (k.clone(), i + 1))
        .collect::<HashMap<_, _>>();
    let temp = tempfile::Builder::new()
        .prefix("PowerPoint-")
        .tempdir_in(parent)?;
    let mut out=String::from("use std::mark::format::*\nuse std::mark::typeset::*\nuse std::mark::slides::*\nuse std::mark::print::*\nuse std::mark::drawing::*\nuse std::mark::beamer::theme::{speaker_notes}\n\nwrite_presentation manuscript::get()\n\n...\n\n");
    let mut lost = 0;
    let mut images = Links::new();
    for (i, key) in order.iter().enumerate() {
        let page = xml(&files, key)?;
        let links = rels(&files, key)?;
        let tree = el(page.root(), "spTree").context("図形一覧なし")?;
        let placeholders = links
            .values()
            .find(|v| v.starts_with("ppt/slideLayouts/"))
            .and_then(|name| inherited_rects(&files, name, scale))
            .unwrap_or_default();
        let mut body = format!("\\anchor(\"page-{}\")\n\n", i + 1);
        let mut title = String::new();
        let styled = |n| markup(n, scale, &palette, &links, &index);
        let mut objects = HashMap::new();
        let mut wires = vec![];
        for shape in tree.children().filter(|n| n.is_element()) {
            let tag = shape.tag_name().name();
            if matches!(tag, "nvGrpSpPr" | "grpSpPr") {
                continue;
            }
            if el(shape, "ph")
                .is_some_and(|n| matches!(n.attribute("type"), Some("title" | "ctrTitle")))
                && title.is_empty()
            {
                title = styled(shape);
                continue;
            }
            let inherited = el(shape, "ph")
                .and_then(|ph| placeholders.get(&num(ph, "idx").unwrap_or(0)))
                .copied();
            let Some(mut r) = geometry(shape, scale).or(inherited) else {
                lost += 1;
                continue;
            };
            let id = el(shape, "cNvPr")
                .and_then(|n| num(n, "id"))
                .filter(|id| *id > 0)
                .unwrap_or(0) as u64;
            if tag == "pic" {
                let Some(file) = el(shape, "blip").and_then(|b| links.get(attr(b, "embed")?))
                else {
                    lost += 1;
                    continue;
                };
                let Some(v) = files.get(file) else {
                    lost += 1;
                    continue;
                };
                let ext = if v.starts_with(b"\x89PNG\r\n\x1a\n") {
                    "png"
                } else if v.starts_with(&[255, 216, 255]) {
                    "jpg"
                } else {
                    lost += 1;
                    continue;
                };
                if !images.contains_key(file) {
                    let name = format!("image{}.{ext}", images.len() + 1);
                    fs::write(temp.path().join(&name), v)?;
                    images.insert(file.clone(), name);
                }
                body += &panel(r, &format!("\\image(\"{}\")", images[file]));
                continue;
            }
            if tag == "cxnSp" {
                let a = el(shape, "stCxn").and_then(|v| num(v, "id")).unwrap_or(0) as u64;
                let b = el(shape, "endCxn").and_then(|v| num(v, "id")).unwrap_or(0) as u64;
                let style =
                    if el(shape, "prstDash").is_some_and(|n| n.attribute("val") == Some("dash")) {
                        3
                    } else if el(shape, "tailEnd")
                        .is_some_and(|n| n.attribute("type") == Some("diamond"))
                    {
                        2
                    } else {
                        1
                    };
                wires.push((a, b, style));
                continue;
            }
            if let Some(table) = el(shape, "tbl") {
                let widths = table
                    .descendants()
                    .filter(|n| n.has_tag_name("gridCol"))
                    .map(|n| {
                        ((num(n, "w").unwrap_or(0) as f64 * scale / 12700.).round() as i32)
                            .clamp(1, 720)
                    })
                    .collect::<Vec<_>>();
                for row in table.children().filter(|n| n.has_tag_name("tr")) {
                    if r.y >= 394 {
                        lost += 1;
                        break;
                    }
                    r.h = ((num(row, "h").unwrap_or(0) as f64 * scale / 12700.).round() as i32)
                        .clamp(12, 405 - r.y);
                    let mut data = String::new();
                    for (cell, width) in
                        row.children().filter(|n| n.has_tag_name("tc")).zip(&widths)
                    {
                        let t = styled(cell);
                        let a = if el(cell, "pPr").is_some_and(|n| n.attribute("algn") == Some("l"))
                        {
                            "left"
                        } else {
                            "center"
                        };
                        data += &format!(
                            "\\inline_box(width={width}.0,align=\"{a}\")[{}]",
                            if t.is_empty() { "　" } else { &t }
                        )
                    }
                    if !data.is_empty() {
                        body += &panel(r, &data)
                    }
                    r.y += r.h;
                }
                continue;
            }
            if tag != "sp" {
                lost += 1;
                continue;
            }
            let mut t = styled(shape);
            if t.is_empty() {
                if el(shape, "ph").is_some() {
                    continue;
                }
                let preset = el(shape, "prstGeom")
                    .and_then(|n| n.attribute("prst"))
                    .unwrap_or("");
                let (w, h) = ((r.w - 2) * 1000 / 18, (r.h - 4) * 1000 / 18);
                let draw = match preset {
                    "rect" => format!("rect(pt(10,10),pt({},{}))", w - 10, h - 10),
                    "ellipse" => format!("circle(pt({},{}),{})", w / 2, h / 2, w.min(h) / 2 - 10),
                    _ => {
                        lost += 1;
                        continue;
                    }
                };
                t = format!("\\drawing({w}, {h}, {{ draw({draw}) }})")
            } else {
                let c = Content::parse("", &t);
                let max_size = c.runs.iter().map(|a| a.face.pt).max().unwrap_or(18);
                r.h = r.h.max(max_size + 5).min(405 - r.y);
            }
            objects.insert(id, r);
            if id > 0 {
                body += &Meta {
                    id,
                    ..Default::default()
                }
                .write("\n")
            }
            body += &panel(r, &t);
            ensure!(body.len() <= 1024 * 1024, "スライドが大きすぎます");
        }
        for (a, b, style) in wires {
            if let Some((r, t)) = objects.get(&a).zip(objects.get(&b)).and_then(|(l, r)| {
                connector(
                    *l,
                    *r,
                    style,
                    BoxPt {
                        x: 0,
                        y: 0,
                        w: 720,
                        h: 405,
                    },
                )
            }) {
                body += &Meta {
                    ends: [a, b],
                    style,
                    ..Default::default()
                }
                .write("\n");
                body += &panel(r, &t)
            } else {
                lost += 1
            }
        }
        if let Some(notes) = links.values().find(|v| v.starts_with("ppt/notesSlides/")) {
            if let Ok(doc) = xml(&files, notes) {
                for sp in doc.descendants().filter(|n| n.has_tag_name("sp")) {
                    if el(sp, "ph").is_some_and(|n| n.attribute("type") == Some("body")) {
                        let t = text_of(sp);
                        if !t.is_empty() {
                            body += &format!("\\speaker_notes{{{t}}}\n")
                        }
                        break;
                    }
                }
            }
        }
        if el(page.root(), "fade").is_some() {
            body += "// fz-transition fade\n"
        }
        out += &format!("// slide: page-{}\n\\slide[{title}]{{\n{body}}}\n\n", i + 1);
        ensure!(out.len() < 1024 * 1024, "変換後の原稿が 1 MB を超えました");
    }
    fs::write(temp.path().join("main.yu"), out)?;
    Ok(format!(
        "{}枚を別稿に変換。省略 {lost}件。書体・改行・図形は要確認　{}",
        order.len(),
        temp.keep().join("main.yu").display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inherits_body_rect_in_points() {
        let layout=Document::parse(r#"<layout><sp><ph idx="1"/><xfrm><off x="254000" y="508000"/><ext cx="7620000" cy="1270000"/></xfrm></sp></layout>"#).unwrap();
        let r = placeholder_rects(layout.root(), 1.)[&1];
        assert_eq!((r.x, r.y, r.w, r.h), (20, 40, 600, 100));
    }
    #[test]
    fn slide_text_stays_literal() {
        assert_eq!(
            safe(r"\include[abc]{xyz}$//"),
            "＼include［abc］｛xyz｝＄／／"
        );
    }
}

#[test]
fn body_inherits_master_when_layout_has_no_coordinates() {
    let mut parts = Parts::new();
    parts.insert("ppt/slideLayouts/layout.xml".into(),br#"<layout><sp><ph idx="5"/></sp><sp><ph idx="7"/><xfrm><off x="0" y="0"/><ext cx="254000" cy="254000"/></xfrm></sp></layout>"#.to_vec());
    parts.insert("ppt/slideLayouts/_rels/layout.xml.rels".into(),br#"<Relationships><Relationship Id="rId1" Target="../slideMasters/master.xml"/></Relationships>"#.to_vec());
    parts.insert("ppt/slideMasters/master.xml".into(),br#"<master><sp><ph type="body" idx="1"/><xfrm><off x="254000" y="508000"/><ext cx="7620000" cy="1270000"/></xfrm></sp></master>"#.to_vec());
    let slots = inherited_rects(&parts, "ppt/slideLayouts/layout.xml", 1.).unwrap();
    let r = slots[&5];
    assert_eq!((r.x, r.y, r.w, r.h), (20, 40, 600, 100));
    assert_eq!(slots[&7].w, 20);
}
