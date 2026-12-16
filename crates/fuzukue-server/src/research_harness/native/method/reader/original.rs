//! Optional local facsimiles. Never invoke a project converter or read an unpinned PDF.
use super::super::hash;
use super::*;
use hayro::{hayro_interpret::InterpreterSettings, hayro_syntax::Pdf};
use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use serde::{de, Deserialize};
use std::io::Read;

const MAX_PAGE_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_TOTAL_PIXELS: u64 = 256 * 1024 * 1024;
const MAX_PNG_BYTES: usize = 128 * 1024 * 1024;

type Bounds = (usize, f64, f64, f64, f64);
type Sections = Vec<(String, Vec<Bounds>)>;

#[derive(Deserialize)]
struct Manifest {
    source: String,
    sha256: String,
    #[serde(deserialize_with = "sections")]
    sections: Sections,
}

// Keep the author's order (e.g. abstract, 1, 2, …, 10), including route-only readers.
fn sections<'de, D: de::Deserializer<'de>>(decoder: D) -> Result<Sections, D::Error> {
    struct Ordered;
    impl<'de> de::Visitor<'de> for Ordered {
        type Value = Sections;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("PDF sections")
        }
        fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Sections, M::Error> {
            let mut data = Vec::new();
            let mut seen = HashSet::new();
            while let Some((key, values)) = map.next_entry::<String, Vec<Bounds>>()? {
                if !valid_section(&key) || !seen.insert(key.clone()) {
                    return Err(de::Error::custom("invalid or duplicate section"));
                }
                data.push((key, values));
            }
            Ok(data)
        }
    }
    decoder.deserialize_map(Ordered)
}

pub(super) fn valid_section(number: &str) -> bool {
    !number.is_empty()
        && number.len() <= 80
        && (number.bytes().all(|b| b.is_ascii_lowercase())
            || number
                .split('.')
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())))
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>> {
    ensure!(
        path.is_file() && path.metadata()?.len() <= limit,
        "READER-REGION: invalid or oversized input"
    );
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "READER-REGION: input grew while reading"
    );
    Ok(bytes)
}

struct Crop {
    name: String,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

// Hayro truncates scaled dimensions. Cover the last fractional pixel as well.
fn scale(points: f32) -> (f32, u32) {
    let pixels = (2.0 * points).ceil();
    let ratio = pixels / points;
    (
        (if points * ratio < pixels {
            ratio.next_up()
        } else {
            ratio
        }),
        pixels as u32,
    )
}

fn rasterize(
    pdf: &Pdf,
    tasks: BTreeMap<usize, Vec<Crop>>,
    artifacts: &mut Artifacts,
) -> Result<()> {
    let settings = InterpreterSettings {
        render_annotations: false,
        ..Default::default()
    };
    let mut raster_pixels = 0_u64;
    let mut output_pixels = 0_u64;
    let mut output_bytes = 0_usize;
    let cache = hayro::RenderCache::new();
    for (number, crops) in tasks {
        let page = pdf
            .pages()
            .get(number - 1)
            .with_context(|| format!("READER-REGION: missing PDF page {number}"))?;
        let (w, h) = page.render_dimensions();
        ensure!(
            (0.5..=4096.).contains(&w) && (0.5..=4096.).contains(&h),
            "READER-REGION: invalid PDF dimensions"
        );
        let (x_scale, width) = scale(w);
        let (y_scale, height) = scale(h);
        let area = u64::from(width) * u64::from(height);
        raster_pixels += area;
        ensure!(
            area <= MAX_PAGE_PIXELS && raster_pixels <= MAX_TOTAL_PIXELS,
            "READER-REGION: raster budget exceeded"
        );
        for crop in &crops {
            ensure!(
                crop.x + crop.width <= width && crop.y + crop.height <= height,
                "READER-REGION: {} exceeds PDF page {number}",
                crop.name
            );
            output_pixels += u64::from(crop.width) * u64::from(crop.height);
            ensure!(
                output_pixels <= MAX_TOTAL_PIXELS,
                "READER-REGION: crop budget exceeded"
            );
        }
        let pixmap = hayro::render(
            page,
            &cache,
            &settings,
            &Default::default(),
            &hayro::PixmapSettings {
                x_scale,
                y_scale,
                bg_color: hayro::vello_cpu::color::palette::css::WHITE,
            },
        );
        ensure!(
            u32::from(pixmap.width()) == width && u32::from(pixmap.height()) == height,
            "READER-REGION: unexpected raster size"
        );
        let data = pixmap.data_as_u8_slice();
        // Render a page once, then copy only the requested rows into each PNG.
        for crop in crops {
            let len = crop.width as usize * 4;
            let mut pixels = Vec::with_capacity(len * crop.height as usize);
            for row in crop.y..crop.y + crop.height {
                let start = (row * width + crop.x) as usize * 4;
                pixels.extend_from_slice(&data[start..start + len]);
            }
            // Text-only crops are often completely achromatic. Keep exact samples
            // while cutting their PNG filtering and compression input by 75%.
            let color = if pixels
                .chunks_exact(4)
                .all(|p| p[0] == p[1] && p[1] == p[2] && p[3] == 255)
            {
                let len = pixels.len() / 4;
                for i in 0..len {
                    pixels[i] = pixels[4 * i];
                }
                pixels.truncate(len);
                ExtendedColorType::L8
            } else {
                ExtendedColorType::Rgba8
            };
            let mut png = Vec::new();
            PngEncoder::new(&mut png).write_image(&pixels, crop.width, crop.height, color)?;
            output_bytes += png.len();
            ensure!(
                output_bytes <= MAX_PNG_BYTES,
                "READER-REGION: compressed assets too large"
            );
            ensure!(
                artifacts.insert(crop.name, png).is_none(),
                "READER-REGION: duplicate asset"
            );
        }
    }
    Ok(())
}

pub(super) enum Scope<'a> {
    Translation(&'a [Section]),
    Route(&'a [&'a str]),
}

pub(super) fn render(
    root: &Root,
    config: &toml::Table,
    scope: Scope<'_>,
    warnings: &mut BTreeSet<String>,
    artifacts: &mut Artifacts,
) -> Result<Vec<(String, String)>> {
    let Some(option) = config
        .get("reader")
        .and_then(|opts| opts.get("source_regions"))
        .filter(|v| v.as_bool() != Some(false))
    else {
        return Ok(Vec::new());
    };
    let path = paths::local(
        &root.path,
        &root.path,
        option
            .as_str()
            .context("READER-REGION: expected source_regions file")?,
    )?;
    if !path.try_exists()? {
        warnings.insert("READER-UNAVAILABLE source_regions: 原文領域の一覧が未配置".into());
        return Ok(Vec::new());
    }
    let manifest: Manifest = serde_json::from_slice(&read_limited(&path, 1024 * 1024)?)
        .context("READER-REGION: invalid manifest")?;
    ensure!(
        !manifest.sections.is_empty()
            && manifest
                .sections
                .iter()
                .map(|(_, r)| r.len())
                .sum::<usize>()
                <= 2048,
        "READER-REGION: invalid region count"
    );
    let mut expected = HashMap::new();
    match scope {
        Scope::Translation(sections) => {
            for section in sections {
                expected.insert(section.number.as_str(), section.pdf_page);
            }
            ensure!(
                manifest.sections.len() == expected.len()
                    && manifest
                        .sections
                        .iter()
                        .all(|(n, _)| expected.contains_key(n.as_str())),
                "READER-REGION: translation section mismatch"
            );
        }
        Scope::Route(ids) => {
            if !ids.contains(&manifest.source.as_str()) {
                return Ok(Vec::new());
            }
        }
    }
    let card = root
        .card(&manifest.source)
        .filter(|c| c.kind() == "source")
        .context("READER-REGION: missing source card")?;
    let file = card
        .get("file")
        .as_str()
        .context("READER-REGION: source needs local file")?;
    let pdf_path = paths::local(check::passages::local_workspace(root), &root.path, file)?;
    ensure!(
        pdf_path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
            && manifest.sha256.len() == 64
            && manifest.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            && card.get("sha256").as_str() == Some(manifest.sha256.as_str()),
        "READER-REGION: PDF source or fingerprint mismatch"
    );
    if !pdf_path.try_exists()? {
        warnings.insert("READER-UNAVAILABLE source_regions: 原著 PDF が未配置".into());
        return Ok(Vec::new());
    }
    let bytes = read_limited(&pdf_path, 128 * 1024 * 1024)?;
    ensure!(
        hash(&bytes) == manifest.sha256,
        "READER-REGION: PDF fingerprint mismatch"
    );
    let pdf = Pdf::new(bytes).map_err(|_| anyhow::anyhow!("READER-REGION: invalid PDF"))?;
    let href = html::file_url(&pdf_path)?;
    let mut jobs = BTreeMap::<usize, Vec<Crop>>::new();
    let mut output = Vec::new();
    for (number, bounds) in manifest.sections {
        let start = bounds.first().context("READER-REGION: empty section")?.0;
        if let Some(Some(page)) = expected.get(number.as_str()) {
            ensure!(
                *page == start,
                "READER-REGION: §{number} first page mismatch"
            );
        }
        let slug = number.replace('.', "-");
        let mut fragment=format!("<details class=\"original-section\" id=\"ja-source-{slug}\" data-original-section=\"{number}\"><summary>原文画像 §{number}（p.{start}）</summary>");
        let mut previous = 0;
        for (index, &(page, l, t, r, b)) in bounds.iter().enumerate() {
            ensure!(
                page >= 1
                    && page >= previous
                    && l >= 0.
                    && t >= 0.
                    && l < r
                    && t < b
                    && r <= 4096.
                    && b <= 4096.,
                "READER-REGION: §{number} invalid page order or crop"
            );
            previous = page;
            let (x, y) = ((l * 2.).floor() as u32, (t * 2.).floor() as u32);
            let (width, height) = ((r * 2.).ceil() as u32 - x, (b * 2.).ceil() as u32 - y);
            let name = format!("assets/original-sections/{slug}-{}.png", index + 1);
            write!(fragment,"<figure data-original-page=\"{page}\"><figcaption><a href=\"{href}#page={page}\">原著 PDF p.{page}</a> · <a href=\"{name}\" target=\"_blank\" rel=\"noopener\">画像を開く</a></figcaption><img src=\"{name}\" alt=\"原著 PDF p.{page} の該当箇所\" loading=\"lazy\" width=\"{width}\" height=\"{height}\" style=\"max-width:100%;height:auto\"></figure>")?;
            jobs.entry(page).or_default().push(Crop {
                name,
                x,
                y,
                width,
                height,
            });
        }
        fragment.push_str("</details>");
        output.push((number, fragment));
    }
    rasterize(&pdf, jobs, artifacts)?;
    Ok(output)
}

// A route without a translation can show the author's ledger and link to
// included passages, but cannot certify the fingerprints of absent paragraphs.
pub(super) fn route_ledger(
    root: &Root,
    config: &toml::Table,
    maps: &HashSet<&str>,
    warnings: &mut BTreeSet<String>,
) -> Result<Option<String>> {
    let Some(option) = config
        .get("reader")
        .and_then(|r| r.get("paragraph_ledger"))
        .filter(|v| v.as_bool() != Some(false))
    else {
        return Ok(None);
    };
    let mut included = HashSet::new();
    let mut sections = HashSet::new();
    for id in maps {
        if let Some(card) = root.card(id).filter(|card| card.kind() == "map") {
            for passage in sequence(card.get("passages")) {
                included.insert(string(passage, "id"));
                sections.insert(yaml_text(&passage["at"]["section"]));
            }
        }
    }
    if sections.is_empty() {
        return Ok(None);
    }
    let path = paths::local(
        &root.path,
        &root.path,
        option
            .as_str()
            .context("READER-LEDGER: expected paragraph_ledger file")?,
    )?;
    if !path.try_exists()? {
        warnings.insert("READER-UNAVAILABLE paragraph_ledger: 段落表が未配置".into());
        return Ok(None);
    }
    let bytes = read_limited(&path, 4 * 1024 * 1024)?;
    let ledger = legacy_harness_yaml(std::str::from_utf8(&bytes)?)?;
    let mut rows = String::new();
    let mut seen = HashSet::new();
    for (number, entries) in ledger
        .as_mapping()
        .context("READER-LEDGER: expected section mapping")?
    {
        let number = yaml_text(number);
        if !sections.contains(&number) {
            continue;
        }
        ensure!(valid_section(&number), "READER-LEDGER: invalid section");
        for (key, entry) in entries
            .as_mapping()
            .context("READER-LEDGER: expected paragraph mapping")?
        {
            let index = yaml_text(key)
                .parse::<usize>()
                .context("READER-LEDGER: invalid paragraph number")?;
            ensure!(
                index > 0 && seen.insert((number.clone(), index)),
                "READER-LEDGER: invalid or duplicate paragraph"
            );
            let fp = yaml_text(&entry["fp"]);
            ensure!(
                fp.len() == 8 && fp.bytes().all(|b| b.is_ascii_hexdigit()),
                "READER-LEDGER: expected paragraph fingerprint"
            );
            let detail = match (entry["none"].as_str(), entry["passage"].as_str()) {
                (Some(note), None) if !note.trim().is_empty() => escape(note),
                (None, Some(id)) if super::super::ID.is_match(id) && included.contains(id) => {
                    format!("<a href=\"#passage-{id}\">{id}</a>")
                }
                (None, Some(id)) if !id.is_empty() => {
                    warnings.insert(format!(
                        "READER-LEDGER §{number} 第{index}段落: {id} はルートにない"
                    ));
                    format!("{}（ルート外）", escape(id))
                }
                _ => bail!("READER-LEDGER: expected none or passage"),
            };
            write!(rows,"<tr data-paragraph=\"{number}:{index}\"><th>§{number} 第{index}段落</th><td><code>{fp}</code></td><td>{detail}</td></tr>")?;
        }
    }
    if rows.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!("<details id=\"paragraph-ledger\"><summary>段落表</summary><p>訳文がないため、記録済みの指紋と段落の網羅性は未検証です。</p><table>{rows}</table></details>")))
}
