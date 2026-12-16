//! Extract labelled review formulas as data. Never render a page or run TeX.
use anyhow::{ensure, Context, Result};
use hayro_syntax::{
    object::{Array, Dict, Number, String as PdfString},
    Pdf,
};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Component, Path},
};

type Rectangle = [f64; 4];
type Formula = (f64, f64, f64, f64, String);

fn rectangle(dict: &Dict<'_>, key: &str) -> Result<Rectangle> {
    let values = dict
        .get::<Array<'_>>(key)
        .with_context(|| format!("missing PDF {key}"))?;
    ensure!(
        values.raw_iter().take(5).count() == 4,
        "invalid PDF rectangle"
    );
    let mut values = values.iter::<Number>();
    let mut result = [0.; 4];
    for n in &mut result {
        *n = values
            .next()
            .context("invalid rectangle coordinate")?
            .as_f64();
        ensure!(n.is_finite(), "nonfinite PDF coordinate");
    }
    ensure!(
        result[0] < result[2] && result[1] < result[3],
        "empty or inverted PDF rectangle"
    );
    Ok(result)
}

// Resolve tagged pages strictly. A default A4 fallback would silently move
// annotations in malformed documents. Never follow cyclic page trees forever.
fn bounds(page: &Dict<'_>) -> Result<Rectangle> {
    let mut node = page.clone();
    let mut crop = None;
    let mut media = None;
    let mut rotate = None;
    for _ in 0..64 {
        if rotate.is_none() && node.contains_key("Rotate") {
            rotate = Some(
                node.get::<Number>("Rotate")
                    .context("invalid Rotate")?
                    .as_f64(),
            );
        }
        if crop.is_none() && node.contains_key("CropBox") {
            crop = Some(rectangle(&node, "CropBox")?);
        }
        if media.is_none() && node.contains_key("MediaBox") {
            media = Some(rectangle(&node, "MediaBox")?);
        }
        if !node.contains_key("Parent") {
            ensure!(
                rotate.unwrap_or(0.) == 0.,
                "review formulas require an unrotated page"
            );
            return crop.or(media).context("missing PDF page bounds");
        }
        node = node
            .get::<Dict<'_>>("Parent")
            .context("invalid page parent")?;
    }
    anyhow::bail!("PDF page tree too deep")
}

fn decode(value: &[u8]) -> Result<String> {
    ensure!(value.len() <= 128 * 1024, "oversized formula");
    let mut bytes = Vec::with_capacity(value.len() / 2);
    let mut high = None;
    for &byte in value.iter().filter(|c| !c.is_ascii_whitespace()) {
        let digit = char::from(byte)
            .to_digit(16)
            .context("non-hexadecimal LaboTeX")? as u8;
        if let Some(first) = high.take() {
            bytes.push(first * 16 + digit);
        } else {
            high = Some(digit);
        }
    }
    ensure!(
        high.is_none() && !bytes.is_empty(),
        "empty or incomplete LaboTeX"
    );
    String::from_utf8(bytes).context("invalid UTF-8 in LaboTeX")
}

fn formulas(pdf: &Pdf) -> Result<BTreeMap<usize, Vec<Formula>>> {
    let mut output = BTreeMap::new();
    let mut total = 0;
    let mut count = 0;
    ensure!(
        pdf.pages().len() <= 20_000 && !pdf.pages().is_empty(),
        "invalid PDF page count"
    );
    for (index, page) in pdf.pages().iter().enumerate() {
        let doc = page.raw();
        if !doc.contains_key("Annots") {
            continue;
        }
        let annots = doc
            .get::<Array<'_>>("Annots")
            .context("invalid PDF annotations")?;
        let mut area = None;
        for ann in annots.iter::<Dict<'_>>() {
            count += 1;
            ensure!(count <= 200_000, "too many PDF annotations");
            if !ann.contains_key("LaboTeX") {
                continue;
            }
            if area.is_none() {
                area = Some(bounds(doc)?);
            }
            let [left, bottom, right, top] = area.unwrap();
            let [x0, y0, x1, y1] = rectangle(&ann, "Rect")?;
            let value = ann
                .get::<PdfString<'_>>("LaboTeX")
                .context("invalid LaboTeX string")?;
            let tex = decode(value.as_bytes())?;
            total += tex.len();
            ensure!(total <= 16 * 1024 * 1024, "too much formula data");
            let (width, height) = (right - left, top - bottom);
            let row = (
                (x0 - left) / width,
                (top - y1) / height,
                (x1 - x0) / width,
                (y1 - y0) / height,
                tex,
            );
            ensure!(
                [row.0, row.1, row.2, row.3].into_iter().all(f64::is_finite),
                "invalid normalized PDF coordinates"
            );
            output.entry(index + 1).or_insert_with(Vec::new).push(row);
        }
    }
    Ok(output)
}

pub(super) fn run(root: &Path, args: &[&str]) -> Result<i32> {
    let [name] = args else {
        anyhow::bail!("usage: slide pdf-math FILE.pdf")
    };
    let root = root.canonicalize()?;
    let mut path = root.clone();
    let requested = Path::new(name);
    let relative = if requested.is_absolute() {
        requested
            .strip_prefix(&root)
            .context("PDF outside workspace")?
    } else {
        requested
    };
    for part in relative.components() {
        match part {
            Component::CurDir => continue,
            Component::Normal(key) => path.push(key),
            _ => anyhow::bail!("invalid PDF path"),
        }
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_file() || meta.is_dir(),
            "linked or special PDF input"
        );
    }
    let max = 128 * 1024 * 1024;
    ensure!(
        path.is_file()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("pdf"))
            && path.metadata()?.len() <= max
            && path.canonicalize()? == path,
        "invalid PDF path or size"
    );
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(max + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= max, "PDF too large");
    let pdf = Pdf::new(bytes).map_err(|_| anyhow::anyhow!("invalid or locked PDF"))?;
    let data = formulas(&pdf)?;
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, &data)?;
    writeln!(out)?;
    Ok(0)
}
