//! Bounded, local import. Never extract paths or follow external resources.
use super::*;
use roxmltree::{Document, Node};
use std::{collections::HashMap, fs, io::Read, path::Path};
type Parts = HashMap<String, Vec<u8>>;
type N<'a> = Node<'a, 'a>;
fn xml<'a>(files: &'a Parts, path: &str) -> Result<Document<'a>> {
    let v = files.get(path).context(tr!("deck-missing-xml"))?;
    ensure!(v.len() <= 8 * 1024 * 1024, tr!("deck-large-xml"));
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
                    .is_some_and(|v| {
                        v.contains("Gothic")
                            || v.contains(fuzukue_i18n::Locale::JAPANESE.text("deck-sans"))
                    })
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
// Move a style out of a cell only when it encloses the complete text.
// Preserve mixed runs and hyperlinks verbatim.
fn cell_text(mut text: &str, style: &mut String) -> String {
    loop {
        let Some((tag, _)) = text.split_once('[') else {
            break;
        };
        let key = if let Some(c) = tag
            .strip_prefix("\\textcolor(")
            .and_then(|v| v.strip_suffix(')'))
            .and_then(formatting::color)
        {
            format!("color=\"{c:06X}\"")
        } else if let Some(size) = tag
            .strip_prefix("\\size(")
            .and_then(|v| v.strip_suffix(')'))
            .and_then(|v| v.parse::<u8>().ok())
        {
            format!("size={size}")
        } else if tag == "\\strong" {
            "bold=true".to_string()
        } else {
            break;
        };
        if figures::close(text, tag.len()) != Some(text.len() - 1) {
            break;
        }
        *style += ", ";
        *style += &key;
        text = &text[tag.len() + 1..text.len() - 1];
    }
    text.to_string()
}

// Nonoverlapping rectangles keep each data row independent of the paint.
fn table_rules(mut cells: Vec<Vec<String>>, rules: &mut String) -> String {
    let m = cells.len();
    let n = cells[0].len();
    let first = cells[0][0].clone();
    let common = first
        .split(", ")
        .filter(|k| {
            cells
                .iter()
                .flatten()
                .all(|s| s.split(", ").any(|v| v == *k))
        })
        .collect::<Vec<_>>();
    for s in cells.iter_mut().flatten() {
        *s = s
            .split(", ")
            .filter(|v| !common.contains(v))
            .collect::<Vec<_>>()
            .join(", ");
    }
    for r in 0..m {
        for c in 0..n {
            let style = cells[r][c].clone();
            if style.is_empty() {
                continue;
            }
            let mut x = c + 1;
            while x < n && cells[r][x] == style {
                x += 1;
            }
            let mut y = r + 1;
            while y < m && cells[y][c..x].iter().all(|v| v == &style) {
                y += 1;
            }
            for row in &mut cells[r..y] {
                for s in &mut row[c..x] {
                    s.clear();
                }
            }
            let sel = if x == n && c == 0 && y == r + 1 {
                format!("row_style({}", r + 1)
            } else if y == m && r == 0 && x == c + 1 {
                format!("column_style({}", c + 1)
            } else if y == r + 1 && x == c + 1 {
                format!("cell_style({},{}", r + 1, c + 1)
            } else {
                format!("range_style({},{},{y},{x}", r + 1, c + 1)
            };
            *rules += &format!("    \\{sel}, {style})\n");
        }
    }
    if common.is_empty() {
        String::new()
    } else {
        format!(", {}", common.join(", "))
    }
}

#[test]
fn imported_styles_stay_out_of_data_rows() {
    let mut style = "stroke=\"none\"".to_owned();
    assert_eq!(
        cell_text("\\size(16)[\\strong[日本語]]", &mut style),
        "日本語"
    );
    assert_eq!(cell_text("\\size(16)[A]B", &mut style), "\\size(16)[A]B");
    let mut s = String::new();
    let common = table_rules(
        vec![
            vec![style.clone(); 2],
            vec![style, "stroke=\"none\"".into()],
        ],
        &mut s,
    );
    assert_eq!(common, ", stroke=\"none\"");
    assert_eq!(
        s,
        "    \\row_style(1, size=16, bold=true)\n    \\cell_style(2,1, size=16, bold=true)\n"
    );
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
        tr!("deck-pptx-only")
    );
    let f = fs::File::open(path)?;
    ensure!(
        f.metadata()?.len() <= 96 * 1024 * 1024,
        tr!("deck-file-limit")
    );
    let mut zip = zip::ZipArchive::new(f)?;
    ensure!(zip.len() <= 4096, tr!("deck-too-many-files"));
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
            tr!("deck-bad-part")
        );
        let mut v = vec![];
        f.take(left.min(32 * 1024 * 1024) + 1).read_to_end(&mut v)?;
        ensure!(v.len() <= 32 * 1024 * 1024, tr!("deck-large-part"));
        left = left
            .checked_sub(v.len() as u64)
            .context(tr!("deck-unpacked-limit"))?;
        ensure!(files.insert(name, v).is_none(), tr!("deck-duplicate-part"))
    }
    Ok(files)
}
pub fn import_file(path: &Path, parent: &Path) -> Result<String> {
    let files = unpack(path)?;
    let path = "ppt/presentation.xml";
    let doc = xml(&files, path)?;
    let rel = rels(&files, path)?;
    let dim = el(doc.root(), "sldSz").context(tr!("deck-no-size"))?;
    let w = num(dim, "cx").context(tr!("deck-no-width"))?;
    let h = num(dim, "cy").context(tr!("deck-no-height"))?;
    ensure!(w > 0 && h > 0, tr!("deck-bad-size"));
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
        let key = attr(p, "id").context(tr!("deck-id-missing"))?;
        order.push(rel.get(key).context(tr!("deck-unlinked"))?.clone())
    }
    ensure!(
        !order.is_empty() && order.len() <= 300,
        tr!("deck-slide-limit")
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
        let tree = el(page.root(), "spTree").context(tr!("deck-no-tree"))?;
        let placeholders = links
            .values()
            .find(|v| v.starts_with("ppt/slideLayouts/"))
            .and_then(|name| inherited_rects(&files, name, scale))
            .unwrap_or_default();
        let mut body = format!("\\anchor(\"page-{}\")\n\n", i + 1);
        let mut title = String::new();
        let styled = |n| markup(n, scale, &palette, &links, &index);
        let solid = |n: N<'_>| -> Option<u32> {
            let fill = n.children().find(|v| v.has_tag_name("solidFill"))?;
            el(fill, "srgbClr")
                .and_then(|v| formatting::color(v.attribute("val")?))
                .or_else(|| {
                    el(fill, "schemeClr").and_then(|v| palette.get(v.attribute("val")?).copied())
                })
        };
        if let Some(c) = el(page.root(), "bgPr")
            .and_then(solid)
            .filter(|&c| c != 0xffffff)
        {
            body += &format!("// background: #{c:06X}\n\n")
        }
        let paint = |n: N<'_>, edge: &str| {
            let rgb = |color: Option<u32>| color.map_or("none".into(), |c| format!("{c:06X}"));
            let mut tag = format!("fill=\"{}\"", rgb(solid(n)));
            if let Some(ln) = el(n, edge) {
                tag += &format!(", stroke=\"{}\"", rgb(solid(ln)));
                if let Some(width) = num(ln, "w") {
                    let pts = ((width as f64 * scale / 12700.).round() as i32).clamp(1, 12);
                    if pts != 1 {
                        tag += &format!(", line={pts}")
                    }
                }
            } else {
                tag += ", stroke=\"none\""
            }
            tag
        };
        let mut objects = HashMap::new();
        let mut wires = vec![];
        let used: std::collections::HashSet<_> = tree
            .descendants()
            .filter(|n| n.has_tag_name("stCxn") || n.has_tag_name("endCxn"))
            .filter_map(|n| num(n, "id"))
            .collect();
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
                let ends = ["stCxn", "endCxn"]
                    .map(|tag| el(shape, tag).and_then(|n| num(n, "id")).unwrap_or(0) as u64);
                let xf = el(shape, "xfrm").unwrap_or(shape);
                let flip = |key| matches!(xf.attribute(key), Some("1" | "true"));
                let size = |k| {
                    el(xf, "ext")
                        .and_then(|n| num(n, k))
                        .map(|v| ((v as f64 * scale / 12700.).round() as i32).clamp(0, 720))
                        .unwrap_or(0)
                };
                let (u, v) = ((r.x + size("cx")).min(716), (r.y + size("cy")).min(394));
                let pts = [false, true].map(|end| {
                    (
                        if flip("flipH") != end { u } else { r.x },
                        if flip("flipV") != end { v } else { r.y },
                    )
                });
                let mut style = String::new();
                for (k, tag) in ["headEnd", "tailEnd"].iter().enumerate() {
                    let head = match el(shape, tag).and_then(|n| n.attribute("type")) {
                        None | Some("none") => "none",
                        Some("diamond") => "bar",
                        _ => "arrow",
                    };
                    if head != ["none", "arrow"][k] {
                        style += &format!(", {}=\"{head}\"", ["start", "end"][k])
                    }
                }
                if el(shape, "prstDash").is_some_and(|n| n.attribute("val") != Some("solid")) {
                    style += ", dash=true"
                }
                if let Some(ln) = el(shape, "ln") {
                    if let Some(c) = solid(ln).filter(|&v| v != 0x173755) {
                        style += &format!(", stroke=\"{c:06X}\"")
                    }
                    if let Some(n) = num(ln, "w") {
                        let pts = ((n as f64 * scale / 12700.).round() as i32).clamp(1, 12);
                        if pts != 2 {
                            style += &format!(", line={pts}")
                        }
                    }
                }
                wires.push((ends, pts, style));
                continue;
            }
            if let Some(table) = el(shape, "tbl") {
                let dim = |v| (v as f64 * scale / 12700.).round() as i32;
                let widths = table
                    .descendants()
                    .filter(|n| n.has_tag_name("gridCol"))
                    .map(|n| dim(num(n, "w").unwrap_or(0)).clamp(12, 720))
                    .collect::<Vec<_>>();
                let rows = table
                    .children()
                    .filter(|n| n.has_tag_name("tr"))
                    .collect::<Vec<_>>();
                if widths.is_empty()
                    || rows.is_empty()
                    || widths.len() > 32
                    || rows.len() > 128
                    || widths.len() * rows.len() > 1024
                {
                    lost += 1;
                    continue;
                }
                let heights = rows
                    .iter()
                    .map(|n| dim(num(*n, "h").unwrap_or(0)).clamp(18, 405))
                    .collect::<Vec<_>>();
                let mut align = vec!["c"; widths.len()];
                let mut rules = String::new();
                let mut data = String::new();
                let mut paints = vec![vec!["stroke=\"none\"".to_owned(); widths.len()]; rows.len()];
                for (row, n) in rows.iter().enumerate() {
                    let mut cells = vec![String::new(); widths.len()];
                    let mut above = false;
                    for (j, cell) in n
                        .children()
                        .filter(|v| v.has_tag_name("tc"))
                        .take(widths.len())
                        .enumerate()
                    {
                        let text = styled(cell).replace('&', "＆");
                        if cell.attribute("vMerge").is_some()
                            || num(cell, "rowSpan").unwrap_or(1) > 1
                        {
                            lost += 1
                        }
                        let merged = num(cell, "gridSpan")
                            .unwrap_or(1)
                            .clamp(1, (widths.len() - j) as i32)
                            as usize;
                        if merged > 1 {
                            rules += &format!(
                                "    \\merge({},{},{},{})\n",
                                row + 1,
                                j + 1,
                                row + 1,
                                j + merged
                            )
                        }
                        match el(cell, "pPr").and_then(|n| n.attribute("algn")) {
                            Some("l") => align[j] = "l",
                            Some("r") => align[j] = "r",
                            _ => {}
                        }
                        if let Some(prop) = el(cell, "tcPr") {
                            let style = paint(prop, "lnL");
                            if el(prop, "lnT").and_then(|n| num(n, "w")).unwrap_or(0)
                                > el(prop, "lnL").and_then(|n| num(n, "w")).unwrap_or(0)
                            {
                                above = true
                            }
                            paints[row][j] = style;
                        }
                        cells[j] = cell_text(&text, &mut paints[row][j]);
                    }
                    data += &format!(
                        "    \\row{}[{}]\n",
                        if above { "(above=\"line\")" } else { "" },
                        cells.join(" & ")
                    );
                }
                let common = table_rules(paints, &mut rules);
                let height = if heights.iter().all(|&v| v == heights[0]) {
                    format!("height={}", heights[0])
                } else {
                    format!("heights={}", compact::sizes(&heights))
                };
                let dims =
                    if widths.iter().sum::<i32>() == r.w && heights.iter().sum::<i32>() == r.h {
                        String::new()
                    } else {
                        format!(", width={}, height={}", r.w, r.h)
                    };
                let code=format!("\\place(x={}, y={}{dims}){{\n  \\table(widths={}, {height}{common})[{}]{{\n{rules}{data}  }}\n}}\n\n",r.x,r.y,compact::sizes(&widths),align.join(","));
                if figures::figures(&code).len() == 1 {
                    body += &code
                } else {
                    lost += 1
                }
                continue;
            }
            if tag != "sp" {
                lost += 1;
                continue;
            }
            let t = styled(shape);
            let props = el(shape, "spPr").unwrap_or(shape);
            let preset = el(props, "prstGeom")
                .and_then(|n| n.attribute("prst"))
                .unwrap_or("");
            let kind = match preset {
                "rect" => "rect",
                "roundRect" => "round",
                "ellipse" => "ellipse",
                "triangle" => "triangle",
                "rightArrow" => "arrow",
                _ => "",
            };
            let text_box = el(shape, "cNvSpPr")
                .is_some_and(|n| matches!(n.attribute("txBox"), Some("1" | "true")));
            let named = id > 0 && used.contains(&(id as i32));
            let name = if named {
                format!("id=\"node{id}\", ")
            } else {
                String::new()
            };
            if t.is_empty() && el(shape, "ph").is_some() {
                continue;
            }
            if t.is_empty() && kind.is_empty() {
                lost += 1;
                continue;
            }
            let style = paint(props, "ln");
            let drawing = if !kind.is_empty() && !text_box && el(shape, "ph").is_none() {
                format!(", shape=\"{kind}\", {style}")
            } else if style != "fill=\"none\", stroke=\"none\"" {
                format!(", {style}")
            } else {
                String::new()
            };
            if drawing.is_empty() {
                let c = Content::parse("", &t);
                let max_size = c.runs.iter().map(|a| a.face.pt).max().unwrap_or(18);
                r.h = r.h.max(max_size + 5).min(405 - r.y);
            }
            if named {
                objects.insert(id, r);
            }
            body += &format!(
                "\\place({name}x={}, y={}, width={}, height={}, wrap=false{drawing}){{{t}}}\n\n",
                r.x, r.y, r.w, r.h
            );
            ensure!(body.len() <= 1024 * 1024, tr!("deck-slide-large"));
        }
        for (ends, pts, style) in wires {
            let [a, b] = [0, 1].map(|k| {
                if objects.contains_key(&ends[k]) {
                    format!("\"node{}\"", ends[k])
                } else {
                    format!("pt({},{})", pts[k].0, pts[k].1)
                }
            });
            body += &format!("\\wire({a}, {b}{style})\n")
        }
        body += "\n";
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
        ensure!(out.len() < 1024 * 1024, tr!("deck-output-limit"));
    }
    fs::write(temp.path().join("main.yu"), out)?;
    Ok(tr!(
        "deck-imported",
        slides = order.len(),
        lost = lost,
        path = temp.keep().join("main.yu").display()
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
