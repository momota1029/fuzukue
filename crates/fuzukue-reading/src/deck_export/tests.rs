use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn item(kind: &str) -> Value {
    json!({"id":"i","kind":kind,"x":10,"y":20,"w":200,"h":80})
}
fn deck(item: &Value) -> String {
    json!({"version":1,"slides":[{"id":"s","items":[item]}]}).to_string()
}

#[test]
fn deck_export_shared_defaults() {
    let mut shape = item("rect");
    shape["text"] = json!("日本語");
    let minimal = deck(&shape);
    let mut explicit: Value = serde_json::from_str(&minimal).unwrap();
    let slide = &mut explicit["slides"][0];
    slide["background"] = json!("#FFFFFF");
    let full = &mut slide["items"][0];
    full["color"] = json!("#000000");
    full["fill"] = json!("none");
    full["align"] = json!("left");
    full["font_size"] = json!(20);
    full["rotate"] = json!(0);
    full["bold"] = json!(false);
    for format in [pptx, pdf] {
        assert_eq!(
            format(&minimal).unwrap(),
            format(&explicit.to_string()).unwrap()
        );
    }
}

#[test]
fn deck_export_pdf_japanese_mapping_and_private_notes() {
    let mut text = item("text");
    text["text"] = json!("日本語𠮷");
    let input =
        json!({"version":1,"slides":[{"id":"s","notes":"秘密","items":[text]}]}).to_string();
    let bytes = pdf(&input).unwrap();
    let data = String::from_utf8_lossy(&bytes);
    assert!(data.contains("/ToUnicode "));
    let (_, map) = data.split_once("beginbfchar\n").unwrap();
    let mapping: BTreeMap<_, _> = map
        .split_once("endbfchar")
        .unwrap()
        .0
        .lines()
        .map(|line| line[1..line.len() - 1].split_once("> <").unwrap())
        .collect();
    let mut codes = data
        .split_once(" Tm <")
        .unwrap()
        .1
        .split_once("> Tj")
        .unwrap()
        .0;
    let mut extracted = Vec::new();
    while !codes.is_empty() {
        let n = if mapping.contains_key(&codes[..4]) {
            4
        } else {
            8
        };
        let dest = mapping[&codes[..n]];
        for i in (0..dest.len()).step_by(4) {
            extracted.push(u16::from_str_radix(&dest[i..i + 4], 16).unwrap());
        }
        codes = &codes[n..];
    }
    assert_eq!(String::from_utf16(&extracted).unwrap(), "日本語𠮷");
    assert!(!data.contains("秘密") && !data.contains("79D85BC6"));
}

// Synthetic RGBA (fixed Huffman), Adam7 palette (stored), RGB (dynamic Huffman).
const RGBA:&str="iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAADklEQVR4nGP4z8AAQgEAD0oDTgKZatAAAAAASUVORK5CYII=";
const PALETTE:&str="iVBORw0KGgoAAAANSUhEUgAAAAIAAAACAQMAAAE/f6/xAAAABlBMVEUBAgMKFB7fePkEAAAAAnRSTlP/AOW3MEoAAAARSURBVHgBAQYA+f8AgAAAAEACxgDBMrCRhwAAAABJRU5ErkJggg==";
const DYNAMIC:&str="iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAAeklEQVR4nO3PsQkAIBDAwK+trd1/TIewOIRABrjM2ufrhgsa0IIGtKABLWhACxrQgga0oAEtaEALGtCCBrSgAS1oQAsa0IIGtKABLWhACxrQgga0oAEtaEALGtCCBrSgAS1oQAsa0IIGtKABLWhACxrQgga0oAEteOwCPYTALpDZ0hEAAAAASUVORK5CYII=";

fn sample() -> String {
    json!({"version":1,"title":"日本 & <A>","extra":{"tag":2},"slides":[
        {"id":"1","title":"A \"slide\"","background":"#112233","notes":"秘密\n二行目","items":[
            {"id":"first","kind":"text","x":10,"y":20,"w":40,"h":80,"text":"日本語\nA&B","color":"#FF0000","bold":true,"align":"center","group":"g\"&","source":"出典 <1>","link":"https://example.org/(a)?p=1&q=2"},
            {"id":"arrow","kind":"arrow","x":50,"y":30,"w":90,"h":20,"fill":"#FFEECC","rotate":90,"group":"g\"&"},
            {"id":"pic","kind":"image","x":0,"y":0,"w":100,"h":80,"src":format!("data:image/png;base64,{RGBA}"),"crop":[0.25,0.1,0.25,0.4]},
            {"id":"hi","kind":"highlight","x":10,"y":20,"w":70,"h":30,"fill":"#FFFF00","group":"g\"&"}
        ]},
        {"id":"2","items":[{"id":"note","kind":"note","text":"公開","x":0,"y":0,"w":70,"h":30}]}
    ]}).to_string()
}

// Walk the central directory independently and verify every local header and CRC.
fn unzip(data: &[u8]) -> BTreeMap<&str, &[u8]> {
    let u16_at = |i: usize| u16::from_le_bytes(data[i..i + 2].try_into().unwrap()) as usize;
    let u32_at = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap()) as usize;
    let end = data.len() - 22;
    assert_eq!(&data[end..end + 4], b"PK\x05\x06");
    let mut pos = u32_at(end + 16);
    assert_eq!(pos + u32_at(end + 12), end);
    let mut files = BTreeMap::new();
    for _ in 0..u16_at(end + 10) {
        assert_eq!(&data[pos..pos + 4], b"PK\x01\x02");
        let local = u32_at(pos + 42);
        assert_eq!(&data[local..local + 4], b"PK\x03\x04");
        assert_eq!(&data[pos + 6..pos + 32], &data[local + 4..local + 30]);
        assert_eq!(u16_at(local + 8), 0);
        let name_len = u16_at(pos + 28);
        let name = &data[pos + 46..pos + 46 + name_len];
        let start = local + 30 + name_len;
        assert_eq!(name, &data[local + 30..start]);
        let body = &data[start..start + u32_at(pos + 24)];
        assert_eq!(crc32(body) as usize, u32_at(pos + 16));
        assert!(files
            .insert(std::str::from_utf8(name).unwrap(), body)
            .is_none());
        pos += 46 + name_len;
    }
    assert_eq!(pos, end);
    files
}

// Check nesting and attribute syntax for this writer's XML subset (no DTD,
// comments, CDATA or processing instructions). Follow internal package targets.
#[test]
fn deck_export_zip_xml_and_relationships() {
    assert_eq!(crc32(b"123456789"), 0xcbf43926);
    let bytes = pptx(&sample()).unwrap();
    let files = unzip(&bytes);
    let tag = regex::Regex::new(r#"^</?[\w:.]+(?: [\w:.]+="[^"<]*")*/?>$"#).unwrap();
    let target = regex::Regex::new(r#" Target="([^"]+)""#).unwrap();
    let types = std::str::from_utf8(files["[Content_Types].xml"]).unwrap();
    for (&path, &data) in &files {
        if path.ends_with(".png") {
            continue;
        }
        let xml = std::str::from_utf8(data).unwrap();
        let mut stack = Vec::new();
        for part in xml.split('<').skip(1) {
            let s = part.split_once('>').unwrap().0;
            assert!(tag.is_match(&format!("<{s}>")), "bad XML tag {s}");
            if let Some(end) = s.strip_prefix('/') {
                assert_eq!(stack.pop(), Some(end));
            } else if !s.ends_with('/') {
                stack.push(s.split_whitespace().next().unwrap());
            }
        }
        assert!(stack.is_empty());
        if path.ends_with(".rels") {
            for caps in target.captures_iter(xml) {
                let mut dest = path.split('/').collect::<Vec<_>>();
                dest.truncate(dest.len() - 2);
                let url = caps.get(1).unwrap().as_str();
                if url.starts_with("https://") {
                    assert!(xml.contains(r#"TargetMode="External""#));
                    continue;
                }
                for segment in url.split('/') {
                    if segment == ".." {
                        dest.pop().unwrap();
                    } else {
                        dest.push(segment);
                    }
                }
                assert!(
                    files.contains_key(dest.join("/").as_str()),
                    "{path} -> {url}"
                );
            }
        } else if path != "[Content_Types].xml" {
            assert!(types.contains(&format!("PartName=\"/{path}\"")));
        }
    }
    assert!(files.contains_key("ppt/theme/theme1.xml"));
    assert!(files.contains_key("ppt/slides/slide2.xml"));
    let slide = std::str::from_utf8(files["ppt/slides/slide1.xml"]).unwrap();
    let notes = std::str::from_utf8(files["ppt/notesSlides/notesSlide1.xml"]).unwrap();
    assert!(notes.contains("秘密") && notes.contains("二行目") && !slide.contains("秘密"));
    assert!(slide.contains("出典 &lt;1&gt;") && slide.contains("A&amp;B"));
    assert!(slide.contains("<a:t>日本</a:t>") && slide.contains("<a:t>語</a:t>"));
    assert!(slide.contains(r#"name="g&quot;&amp;""#));
    assert_eq!(slide.matches("<p:grpSp>").count(), 2);
    assert!(slide.contains(r#"rot="5400000""#) && slide.contains("rightArrow"));
    assert!(slide.contains(r#"<a:srcRect l="25000" t="10000" r="25000" b="40000"/>"#));
    assert!(slide.contains(r#"<a:alpha val="40000"/>"#));
    assert!(slide.contains("<a:hlinkClick"));
    let rels = std::str::from_utf8(files["ppt/slides/_rels/slide1.xml.rels"]).unwrap();
    assert!(rels.contains("https://example.org/(a)?p=1&amp;q=2"));
    assert_eq!(
        files["ppt/media/image1.png"],
        STANDARD.decode(RGBA).unwrap()
    );
}

#[test]
fn deck_export_pdf_xref_streams_links_and_geometry() {
    let bytes = pdf(&sample()).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.7") && bytes.ends_with(b"%%EOF\n"));
    let doc = String::from_utf8_lossy(&bytes);
    let offset = doc.lines().rev().nth(1).unwrap().parse::<usize>().unwrap();
    let mut lines = std::str::from_utf8(&bytes[offset..]).unwrap().lines();
    assert_eq!(lines.next(), Some("xref"));
    let count = lines.next().unwrap()[2..].parse::<usize>().unwrap();
    lines.next();
    for id in 1..count {
        let start = lines.next().unwrap()[..10].parse::<usize>().unwrap();
        let obj = &bytes[start..];
        assert!(obj.starts_with(format!("{id} 0 obj\n").as_bytes()));
        let dict = std::str::from_utf8(obj.split(|&b| b == b'\n').nth(1).unwrap()).unwrap();
        if let Some((_, tail)) = dict.split_once("/Length ") {
            let size = tail
                .split_whitespace()
                .next()
                .unwrap()
                .parse::<usize>()
                .unwrap();
            let marker = obj.windows(8).position(|s| s == b"\nstream\n").unwrap();
            assert!(obj[marker + 8 + size..].starts_with(b"\nendstream\nendobj"));
        }
    }
    assert_eq!(doc.matches("/MediaBox [0 0 960 540]").count(), 2);
    assert!(doc.contains("/Rect [10.00000 440.00000 50.00000 520.00000]"));
    assert!(doc.contains(r"/URI (https://example.org/\(a\)?p=1&q=2)"));
    assert!(doc.contains("/SMask ") && doc.contains("/DeviceGray"));
    assert!(doc.contains("re W n 200.00000 0 0 160.00000 -50.00000 -64.00000 cm"));
    assert!(doc.contains("1.00000 0.00000 0.00000 rg"));
    assert!(doc.contains("10.00000 36.00000 Tm <8A9E> Tj"));
    assert!(doc.find("<65E5672C> Tj").unwrap() < doc.find("/Im2 Do").unwrap());
    assert!(doc.find("/Im2 Do").unwrap() < doc.find("/Highlight gs").unwrap());
    assert!(doc.contains("<516C958B> Tj") && !doc.contains("79D85BC6"));
}

#[test]
fn deck_export_png_pixels_and_interlace() {
    let decode =
        |data: &str| picture::decode(&format!("data:image/png;base64,{data}"), &mut 0).unwrap();
    let p = decode(RGBA);
    assert_eq!(p.rgb, [255, 0, 0, 0, 0, 255]);
    assert_eq!(p.alpha, [255, 80]);
    let p = decode(PALETTE);
    assert_eq!(p.rgb, [10, 20, 30, 1, 2, 3, 1, 2, 3, 10, 20, 30]);
    assert_eq!(p.alpha, [0, 255, 255, 0]);
    let p = decode(DYNAMIC);
    assert_eq!(p.rgb, [10, 20, 30].repeat(64 * 64));
    assert!(p.alpha.is_empty());
}

#[test]
fn deck_export_jpeg_in_both_formats() {
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode(&[5, 10, 20], 1, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
    let mut img = item("image");
    img["src"] = json!(format!("data:image/jpeg;base64,{}", STANDARD.encode(&jpeg)));
    let input = deck(&img);
    assert_eq!(unzip(&pptx(&input).unwrap())["ppt/media/image1.jpeg"], jpeg);
    assert!(String::from_utf8_lossy(&pdf(&input).unwrap())
        .contains("/Subtype /Image /Width 1 /Height 1"));
}

fn rejected(input: &str) {
    assert!(pptx(input).is_err());
    assert!(pdf(input).is_err());
}

#[test]
fn deck_export_unsafe_paths_xml_and_uri_injection() {
    for link in [
        "javascript:alert(1)",
        "file:///x",
        "http://",
        "https:///x",
        "//server/x",
        "https://a@b.example/x",
        "https://a.example\\x",
        "https://a.example/\nx",
        "http://test/%XX",
    ] {
        let mut obj = item("text");
        obj["link"] = json!(link);
        rejected(&deck(&obj));
    }
    for src in [
        "../test.png",
        "https://example.org/p.png",
        "data:image/svg+xml;base64,AAAA",
        "data:image/png;base64,?",
        "data:image/jpeg;base64,AAAA",
        "data:image/png;base64,/9j/2Q==",
    ] {
        let mut obj = item("image");
        obj["src"] = json!(src);
        rejected(&deck(&obj));
    }
    for field in ["text", "group", "id", "source"] {
        let mut obj = item("text");
        obj[field] = json!("x\u{0}y");
        rejected(&deck(&obj));
    }
    let mut literal = item("raw");
    literal["text"] = json!("</a:t><evil>");
    literal["link"] = json!("https://example.org/語)><");
    literal["id"] = json!("\"/><evil/>");
    let input = deck(&literal);
    let package = pptx(&input).unwrap();
    let xml = String::from_utf8_lossy(&package);
    assert!(!xml.contains("<evil") && xml.contains("&lt;evil&gt;"));
    let bytes = pdf(&input).unwrap();
    assert!(
        String::from_utf8_lossy(&bytes).contains(r"/URI (https://example.org/%E8%AA%9E\)%3E%3C)")
    );
}

#[test]
fn deck_export_invalid_contract_and_limits() {
    for input in [
        "{",
        r#"{"version":2,"slides":[]}"#,
        r#"{"version":1,"slides":[]}"#,
        r#"{"version":1,"slides":[{"id":"s","items":[]},{"id":"s","items":[]}]}"#,
    ] {
        rejected(input);
    }
    for (field, value) in [
        ("kind", json!("widget")),
        ("x", json!("10")),
        ("y", json!(null)),
        ("w", json!(0)),
        ("h", json!(-1)),
        ("font_size", json!(0)),
        ("align", json!("start")),
        ("color", json!("#ffffff\"")),
        ("fill", json!("transparent")),
        ("id", json!("")),
        ("crop", json!([0, 0, 0, 0])),
        ("bold", json!(1)),
    ] {
        let mut obj = item("text");
        obj[field] = value;
        rejected(&deck(&obj));
    }
    for bad in [
        json!([1, 0, 0, 0]),
        json!([0.6, 0, 0.4, 0]),
        json!([0, -0.1, 0, 0]),
        json!([0, 0]),
    ] {
        let mut obj = item("image");
        obj["src"] = json!(format!("data:image/png;base64,{RGBA}"));
        obj["crop"] = bad;
        rejected(&deck(&obj));
    }
    let mut obj = item("text");
    obj["text"] = json!("\n".repeat(32769));
    rejected(&deck(&obj));
    obj["text"] = json!("x".repeat(1024 * 1024));
    rejected(&deck(&obj));
}

#[test]
fn deck_export_png_limits_corruption_and_expansion() {
    let raw = STANDARD.decode(DYNAMIC).unwrap();
    for dim in [1u32, 8192, u32::MAX] {
        let mut bad = raw.clone();
        for pos in [16, 20] {
            bad[pos..pos + 4].copy_from_slice(&dim.to_be_bytes());
        }
        let crc = crc32(&bad[12..29]);
        bad[29..33].copy_from_slice(&crc.to_be_bytes());
        let mut obj = item("image");
        obj["src"] = json!(format!("data:image/png;base64,{}", STANDARD.encode(bad)));
        rejected(&deck(&obj));
    }
    let mut bad = raw.clone();
    bad[42] ^= 1;
    assert!(picture::decode(
        &format!("data:image/png;base64,{}", STANDARD.encode(bad)),
        &mut 0
    )
    .is_err());
    assert!(picture::decode(&format!("data:image/png;base64,{RGBA}"), &mut 23_999_999).is_err());
    let compressed = &raw[41..raw.len() - 16];
    for n in 0..compressed.len() {
        assert!(inflate::inflate(&compressed[..n], 64 * 193).is_err());
    }
    assert!(inflate::inflate(compressed, 10).is_err());
}

#[test]
fn deck_export_literal_content_and_image_placeholder() {
    for kind in ["text", "raw", "rect", "image"] {
        let mut obj = item(kind);
        obj["text"] = json!(r"\alpha");
        obj["w"] = json!(500);
        let input = deck(&obj);
        let package = pptx(&input).unwrap();
        let xml = String::from_utf8_lossy(&package);
        assert!(xml.contains(r"\alpha"));
        assert_eq!(xml.contains("[image unavailable]"), kind == "image");
        let bytes = pdf(&input).unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("5C616C706861> Tj"));
    }
}

#[test]
fn deck_export_math_rich_runs_and_metadata() {
    let mut obj = item("math");
    obj["text"] = json!("x^2 + y^2 = r^2\r\n\\Delta h=h_1-h_2\n\\alpha_{i} \\leq \\beta \\times 3");
    obj["rotate"] = json!(90);
    obj["align"] = json!("center");
    obj["bold"] = json!(true);
    obj["link"] = json!("https://example.org/math");
    obj["source"] = json!("Attribution <A>");
    let input = deck(&obj);
    let package = pptx(&input).unwrap();
    let parts = unzip(&package);
    let slide = std::str::from_utf8(parts["ppt/slides/slide1.xml"]).unwrap();
    assert!(slide.contains(r#"descr="Attribution &lt;A&gt;&#10;Math source: x^2 + y^2 = r^2&#13;&#10;\Delta h=h_1-h_2&#10;\alpha_{i} \leq \beta \times 3""#));
    assert!(slide.contains(r#"rot="5400000""#));
    assert!(slide.contains(r#"<a:pPr algn="ctr">"#));
    assert_eq!(
        slide.matches(r#"sz="1300" b="1" baseline="50000""#).count(),
        3
    );
    assert_eq!(
        slide
            .matches(r#"sz="1300" b="1" baseline="-27000""#)
            .count(),
        3
    );
    assert!(slide.contains("<a:t>Δh=h</a:t>"));
    assert!(slide.contains("<a:t> ≤β×3</a:t>"));
    assert!(slide.contains("<a:hlinkClick"));
    assert!(
        std::str::from_utf8(parts["ppt/slides/_rels/slide1.xml.rels"])
            .unwrap()
            .contains("https://example.org/math")
    );

    let bytes = pdf(&input).unwrap();
    let data = String::from_utf8_lossy(&bytes);
    assert!(data.contains("q 0.00000000 -1.00000000 1.00000000 0.00000000 70.00000 580.00000 cm"));
    assert!(data.contains("/Rect [70.00000 380.00000 150.00000 580.00000]"));
    assert!(data.contains("/URI (https://example.org/math)"));
    assert_eq!(
        data.matches("/F2 13.0000 Tf 6.50000 Ts\n<32> Tj").count(),
        3
    );
    assert!(data.contains("/F2 13.0000 Tf -3.51000 Ts\n<69> Tj"));
    assert!(data.contains("/F2 20.0000 Tf 0.00000 Ts\n<202B2079> Tj"));
    assert!(data.contains(" 60.00000 Tm <78> Tj"));
    assert!(data.contains(" 36.00000 Tm <0394> Tj"));
    assert!(data.contains(" 12.00000 Tm <61> Tj"));
    assert!(data.contains("/BaseFont /Symbol /ToUnicode "));
    assert!(data.contains("/ActualText <FEFF007800320020002B0020007900320020003D002000720032>"));
    for mapping in ["<0394> <0394>", "<61> <03B1>", "<A3> <2264>", "<B4> <00D7>"] {
        assert!(data.contains(mapping));
    }
}

#[test]
fn deck_export_math_wrap_keeps_base_and_script_together() {
    let mut obj = item("math");
    obj["text"] = json!("y x^{23}\nx_i");
    obj["w"] = json!(30);
    for measure in [advance, pdf::advance] {
        let prepared = prepare(&deck(&obj), measure, measure).unwrap();
        let layout = prepared.slides[0].items[0].math.as_ref().unwrap();
        let runs: Vec<Vec<&str>> = layout
            .iter()
            .map(|l| l.runs.iter().map(|r| r.text.as_str()).collect())
            .collect();
        assert_eq!(runs, [vec!["y "], vec!["x", "23"], vec!["x", "i"]]);
    }
}

#[test]
fn deck_export_math_unsupported_is_wholly_literal() {
    let long = "x^2 ".repeat(257);
    for formula in [
        r"x^2 + \frac{a}{b}",
        "x^{2",
        "x^",
        "x_1^2",
        "x^{y_1}",
        "$x^2$",
        &long,
    ] {
        let mut obj = item("math");
        obj["text"] = json!(formula);
        obj["w"] = json!(100_000);
        let input = deck(&obj);
        let package = pptx(&input).unwrap();
        let parts = unzip(&package);
        let slide = std::str::from_utf8(parts["ppt/slides/slide1.xml"]).unwrap();
        assert!(slide.contains(&format!("<a:t>{formula}</a:t>")));
        assert!(!slide.contains(" baseline="));
        let bytes = pdf(&input).unwrap();
        let code: String = formula.bytes().map(|b| format!("{b:02X}")).collect();
        assert!(String::from_utf8_lossy(&bytes).contains(&format!("<{code}> Tj")));
    }
}

#[test]
fn deck_export_pdf_latin_widths_wrap_and_align_mixed_text() {
    let input = json!({"version":1,"slides":[{"id":"s","items":[
        {"id":"wrap","kind":"text","x":0,"y":0,"w":30,"h":80,"text":"WW\niiii"},
        {"id":"align","kind":"text","x":0,"y":80,"w":100,"h":80,"align":"right","text":"Wi日本"},
        {"id":"title","kind":"text","x":0,"y":160,"w":500,"h":80,"text":"Sky Garden Journal (fiction)\nDay 1"}
    ]}]}).to_string();
    let bytes = pdf(&input).unwrap();
    let data = String::from_utf8_lossy(&bytes);
    assert!(data.contains("/BaseFont /Helvetica /Encoding /WinAnsiEncoding"));
    assert!(data.contains("0.00000 60.00000 Tm <57> Tj"));
    assert!(data.contains("0.00000 36.00000 Tm <57> Tj"));
    assert!(data.contains("0.00000 12.00000 Tm <69696969> Tj"));
    assert!(
        data.contains("36.68000 60.00000 Tm <5769> Tj\n/F1 20.0000 Tf 0.00000 Ts\n<65E5672C> Tj")
    );
    assert!(data.contains("<65E5> <65E5>"));
    assert!(data.contains("<536B792047617264656E204A6F75726E616C202866696374696F6E29> Tj"));
    assert!(data.contains("<4461792031> Tj"));
    let package = pptx(&input).unwrap();
    let parts = unzip(&package);
    let slide = std::str::from_utf8(parts["ppt/slides/slide1.xml"]).unwrap();
    assert!(slide.contains("<a:t>WW</a:t>"));
}
