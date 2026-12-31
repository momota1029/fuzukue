//! Match an author's compiled PDF to the existing, editable Yumark content.
//! Positions are in millipoints. Keep PDF text inside the host and hand
//! only cluster ranges and distances to the typesetter.
mod align;
pub(super) mod figures;
mod flow;
mod pages;
mod read;
use super::*;
pub use figures::{preview as pdf_preview, size as pdf_figure_size};
pub use read::serve_tex_pdf;
use serde::Deserialize;
use std::collections::BTreeMap;

// Portable across hosts. Bump when text can produce different natural
// lines without any change to the manuscript or the converter's output.
// Version 5 introduces class-specific line and page breaks and optical
// sizes. A guide from preview.26 can match both source revisions while
// the typesetter rejects its layout digest.
// Version 6 includes jsclasses hyphenation and numeric bibliography
// layout. Version 7 includes optical line breaks in AMS articles.
// Version 8 accounts for JS display arrays, AMS title glue, short
// display skips and the extension font selected by lmodern.
// Version 9 accounts for paragraph break penalties, AMS run-in
// headings, bibliography labels and inline math spacing.
// Version 10 accounts for line costs, optical equation tags, AMS
// abstract paragraphs and the final depth at the end of an article.
// Version 11 accounts for AMS float boundaries and caption lengths.
// Version 12 includes roman text in the optical width of inline math.
// Version 14 includes optical sans math and keeps the native placement
// order when a table or figure moves ahead of a paragraph's last lines.
// Version 15 includes jsclasses headings, bibliography widths, vertical
// skips and TeX's optical spacing for three-dot math symbols.
// Version 16 distinguishes split from aligned, measures explicit item
// labels and preserves the closing space before jsclasses headings.
// Version 17 keeps the natural width of names in a bibliography and
// of tabular boxes, and separates deep displays from section titles.
// Version 18 measures bibliography gaps against the local baseline,
// and includes the half-sized skips of amsthm remarks.
// Version 19 uses the article class's local size-dependent baselines
// and measures the actual heading on a localized table of contents.
// Version 20 keeps per-row formula gaps, article font metrics and
// the stretch and shrink of adjacent proofs and displays.
// Version 21 accounts for spanning table headers, their repeated
// rules, separate equation tags and named skips before headings.
// Version 22 measures inference rules, the two empty sets, and the
// size-dependent article list and alignment skips.
// Version 23 measures stacked scripts, article paragraph stretch,
// local table spacing and centered captions beside pictures.
// Version 24 uses the column's text and math sizes, the actual
// section sign font and the glue surrounding longtable rows.
// Version 25 takes LuaTeX's discretionary breaks in typewriter
// labels and the wrapping of missing listing paths into account.
// Version 26 measures tabular* glue without magnifying the type,
// article title lines and optical adjustments in the body.
// Version 27 keeps unrounded line measures and TeX math advances,
// and accounts for the author strut and the abstract's list spacing.
// Version 28 measures article columns and class margins in TeX points.
// Section numbers keep their boxed widths on wrapped and expanded lines.
// Version 29 accounts for title glue, rule boundaries, centered panes
// and the distinction between upright math and prose.
// Version 30 measures proof headings, theorem lists, implication arrows,
// math commas and Japanese dashes.
// Version 31 accounts for \bmod spacing, AMS ties, scalable norms,
// delimiter height and spacing, and optical margins on equation numbers.
// Version 32 measures dotted AMS list labels and stock Beamer math,
// including the skip below a display at the bottom of a frame.
// Only re-fit against the exact original PDF.
const LAYOUT_VERSION: u64 = 32;

#[derive(Deserialize)]
struct Layout {
    key: String,
    width: i64,
    height: i64,
    em: i64,
    top: i64,
    depth: i64,
    left: i64,
    measure: i64,
    movable: bool,
    pages: usize,
    steps: Vec<usize>,
    lines: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    p: usize,
    page: usize,
    role: String,
    a: usize,
    b: usize,
    x: i64,
    y: i64,
    end: i64,
    up: i64,
    down: i64,
    bottom: bool,
    label: Option<String>,
    table: Option<Table>,
    slide: Option<Slide>,
    glyphs: Vec<Glyph>,
}
#[derive(Deserialize)]
struct Table {
    start: bool,
    offset: i64,
    rules: Vec<[i64; 2]>,
}
#[derive(Deserialize)]
struct Slide {
    panel: Option<usize>,
    zone: String,
    layer: Option<[i64; 4]>,
    display: bool,
}

// The compact tuple is the canvas --measure-layout protocol.
#[derive(Deserialize)]
struct Glyph(
    String,
    String,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    serde::de::IgnoredAny,
);
impl Glyph {
    fn letter(&self, latin: bool) -> Option<char> {
        if self.1 != "text" {
            return None;
        }
        let mut chars = self.0.chars();
        let c = chars.next()?;
        (chars.next().is_none() && letter(c, latin)).then_some(c)
    }
}
fn letter(c: char, latin: bool) -> bool {
    matches!(c,'ぁ'..='ヿ'|'㐀'..='鿿'|'豈'..='﫿')
        || "々〇〆、。，．「」『』（）【】".contains(c)
        || latin && (c.is_ascii_alphanumeric() || ('À'..='ÿ').contains(&c))
}

#[derive(Clone, Copy, Debug)]
struct Point {
    page: usize,
    x: i64,
    y: i64,
    size: i64,
}
struct Paragraph {
    rows: Vec<Row>,
    chars: Vec<Glyph>,
    widths: Vec<i64>,
    locations: Vec<usize>,
    anchors: BTreeMap<usize, Point>,
}
impl Paragraph {
    fn role(&self) -> &str {
        &self.rows[0].role
    }
    fn at(&self, i: usize) -> &Row {
        &self.rows[self.locations[i]]
    }
    fn build(layout: &mut Layout) -> Result<Vec<Self>> {
        let mut ps: Vec<Self> = vec![];
        let mut total = 0;
        for mut row in std::mem::take(&mut layout.lines) {
            if row.bottom || row.b == row.a {
                continue;
            }
            ensure!(
                row.b > row.a
                    && row.page < layout.pages
                    && row.b <= 500_000
                    && row.b - row.a == row.glyphs.len(),
                "Invalid canvas range"
            );
            if row.slide.as_ref().is_some_and(|s| s.display) {
                row.role = "Display".to_owned();
            }
            if ps.last().is_none_or(|p| p.rows[0].p != row.p) {
                ps.push(Self {
                    rows: vec![],
                    chars: vec![],
                    widths: vec![],
                    locations: vec![],
                    anchors: BTreeMap::new(),
                });
            }
            let p = ps.last_mut().unwrap();
            ensure!(row.a >= p.chars.len(), "Overlapping canvas ranges");
            total += row.b - p.chars.len();
            ensure!(total <= 500_000, "Too many clusters");
            let size = row.glyphs[0].4;
            while p.chars.len() < row.a {
                p.widths.push(size / 3);
                p.chars.push(Glyph(
                    " ".into(),
                    "text".into(),
                    0,
                    size / 3,
                    size,
                    0,
                    0,
                    0,
                    serde::de::IgnoredAny,
                ));
            }
            for (i, g) in row.glyphs.iter().enumerate() {
                let end = row.glyphs.get(i + 1).map_or(row.end, |next| next.2);
                p.widths.push((end - g.2).max(0));
            }
            p.chars.append(&mut row.glyphs);
            p.locations.resize(row.b, p.rows.len());
            p.rows.push(row);
        }
        ensure!(!ps.is_empty(), "No text in canvas");
        Ok(ps)
    }
}

fn measurement_host() -> Result<Host> {
    let fonts = std::env::var("YUMARK_FONTS")?;
    Ok(Host::launch(
        "FUZUKUE_YUMARK_CANVAS",
        &["--measure-layout", "main.yu", &fonts, ""],
    )?
    .for_batch())
}

fn measure(host: &mut Host, revision: u64, changes: Value) -> Result<Value> {
    host.request(json!({"op":"build","changes":changes,"revision":revision,"english":false}))
}

fn changes(source: &str, files: &fuzukue_v3::Files) -> Value {
    let mut changes = json!({"main.yu":fuzukue_v3::math::for_composer(source).text});
    for (name, bib) in files.iter().filter(|(n, _)| {
        n.ends_with(".bib")
            || matches!(
                n.as_str(),
                fuzukue_v3::layout::REFERENCE_INPUT | fuzukue_v3::yumark_images::MEDIA_INPUT
            )
    }) {
        changes[name] = json!(bib);
    }
    changes
}

struct Reference<'a> {
    pages: Vec<&'a read::Page>,
    math: Vec<Vec<i64>>,
    tags: BTreeMap<(usize, String), i64>,
}
impl<'a> Reference<'a> {
    fn new(doc: &'a read::Document, d: &Layout) -> Result<Self> {
        let slides = !d.steps.is_empty();
        let mut pages = Vec::new();
        if slides {
            ensure!(
                d.steps.len() == d.pages && d.steps.iter().sum::<usize>() == doc.pages.len(),
                "Slide count mismatch"
            );
            let mut last = 0;
            for step in &d.steps {
                ensure!(*step > 0, "Empty slide");
                last += *step;
                pages.push(&doc.pages[last - 1]);
            }
        } else {
            ensure!(
                compatible_pages(d.pages, doc.pages.len(), d.movable),
                "Page count mismatch"
            );
            pages.extend(&doc.pages);
        }
        let mut math = vec![vec![]; pages.len()];
        let mut tags = BTreeMap::new();
        for (i, p) in pages.iter().enumerate() {
            ensure!(
                (p.w - d.width).abs() <= 1000 && (p.h - d.height).abs() <= 1000,
                "Media size mismatch"
            );
            for (k, &(c, x, y, size)) in p.chars.iter().enumerate() {
                if size * 100 > d.em * 85 && size * 10 < d.em * 16 && "=<>≤≥∈≈±→∼≔∥".contains(c)
                {
                    math[i].push(y);
                }
                if c == '(' && x > d.left + d.measure * 3 / 4 {
                    let mut tag = String::from("(");
                    for &(ch, _, b, _) in p.chars[k + 1..].iter().take(24) {
                        if (b - y).abs() > 200 {
                            break;
                        }
                        tag.push(ch);
                        if ch == ')' {
                            tags.insert((i, tag), y);
                            break;
                        }
                        if !ch.is_ascii_alphanumeric() && !".-".contains(ch) {
                            break;
                        }
                    }
                }
            }
        }
        Ok(Self { pages, math, tags })
    }
}

// Keep this budget in step with the guide decoder. At most one page
// per twenty, and never more than four. Text agreement is checked in
// both directions before moving a line to a different page.
fn compatible_pages(natural: usize, reference: usize, movable: bool) -> bool {
    natural == reference
        || movable && natural.abs_diff(reference) <= (natural.min(reference) / 20).clamp(1, 4)
}

#[test]
fn bound_movable_page_counts() {
    assert!(compatible_pages(2, 2, false));
    assert!(!compatible_pages(3, 2, false));
    assert!(compatible_pages(3, 2, true));
    assert!(!compatible_pages(39, 41, true));
    assert!(compatible_pages(54, 56, true));
    assert!(compatible_pages(64, 62, true));
    assert!(!compatible_pages(127, 122, true));
}

fn fit(doc: &read::Document, raw: Value) -> Result<(String, Value)> {
    let mut d: Layout = serde_json::from_value(raw)?;
    ensure!(
        d.em > 0 && d.em < 500_000 && d.pages > 0 && d.pages <= 512,
        "Invalid metrics"
    );
    let pdf = Reference::new(doc, &d)?;
    let mut limits = vec![d.top + d.depth; pdf.pages.len()];
    for r in &d.lines {
        if r.bottom {
            let limit = limits.get_mut(r.page).context("Invalid footnote page")?;
            *limit = (*limit).min(r.y - r.up - d.em / 3);
        }
    }
    let mut ps = Paragraph::build(&mut d)?;
    let mut movable = d.movable && d.steps.is_empty();
    loop {
        let (matched, total) = align::assign(&mut ps, &pdf, &d, movable)?;
        if let Some((guide, fixed, lines)) = flow::plan(&ps, &pdf, &d, &limits, movable) {
            ensure!(fixed > 0, "No matching lines");
            return Ok((
                guide,
                json!({"matched":matched,"compared":total,"pages":doc.pages.len(),"fixed":fixed,"lines":lines}),
            ));
        }
        ensure!(
            movable && d.pages == doc.pages.len(),
            "Cannot fit lines on the page"
        );
        movable = false;
    }
}

fn join(dir: &str, file: &str) -> String {
    if dir.is_empty() {
        file.to_owned()
    } else {
        format!("{dir}/{file}")
    }
}

/// Grouped workspaces publish a whole project in one output folder. Its
/// job name distinguishes editions even when many sources are named main.
/// Generate only names derivable from this entry, never scan for other PDFs.
fn published(dir: &str, name: &str) -> Vec<String> {
    let parts = dir.split('/').collect::<Vec<_>>();
    let (collection, slug, prefix) = match parts.as_slice() {
        [kind @ ("method" | "literature" | "writing" | "slide" | "reading"), slug, ..]
            if *slug != "reference" =>
        {
            (format!("output/{kind}"), *slug, "output".to_owned())
        }
        ["book", side @ ("public" | "private"), "courses", slug, ..] => {
            let out = format!("book/{side}/output");
            (out.clone(), *slug, out)
        }
        _ => return vec![],
    };
    if slug.is_empty() || slug.starts_with('.') {
        return vec![];
    }
    let job = if name.eq_ignore_ascii_case("main") {
        slug.to_owned()
    } else if name.starts_with(slug) {
        name.to_owned()
    } else {
        format!("{slug}-{name}")
    };
    let mut paths = vec![format!("{collection}/{slug}/{job}.pdf")];
    if job != name {
        paths.push(format!("{collection}/{slug}/{name}.pdf"));
    }
    paths.push(format!("{collection}/{job}.pdf"));
    if collection != prefix {
        paths.push(format!("{prefix}/{job}.pdf"));
    }
    paths
}

fn candidates(entry: &str) -> Vec<String> {
    let Some((stem, ext)) = entry.rsplit_once('.') else {
        return vec![];
    };
    if !ext.eq_ignore_ascii_case("tex") {
        return vec![];
    }
    let (dir, name) = stem.rsplit_once('/').unwrap_or(("", stem));
    let mut result = vec![format!("{stem}.pdf")];
    result.extend(published(dir, name));
    let mut base = dir;
    loop {
        let file = join(base, &format!("output/{name}.pdf"));
        if !result.contains(&file) {
            result.push(file);
        }
        if base.is_empty() {
            break;
        }
        base = base.rsplit_once('/').map_or("", |v| v.0);
    }
    result.push(join(dir, &format!(".temp/{name}.pdf")));
    // A main.tex is also commonly built with the project slug as jobname.
    if name.eq_ignore_ascii_case("main") && !dir.is_empty() {
        let folder = dir.strip_suffix("/drafts").unwrap_or(dir);
        let slug = fuzukue_v3::leaf(folder);
        for file in [
            join(folder, &format!("output/{slug}.pdf")),
            format!("output/{slug}.pdf"),
        ] {
            if !result.contains(&file) {
                result.push(file)
            }
        }
    }
    result
}

impl Project {
    /// The isolated importer uses the same candidates as /tex. The only
    /// hidden path generated from a visible entry is its own .temp PDF.
    pub fn tex_reference_inputs(entry: &str) -> Vec<String> {
        if entry.split('/').any(|part| part.starts_with('.')) {
            return Vec::new();
        }
        candidates(entry)
    }

    fn reference_bytes(&self, entry: &str, path: &str) -> Result<Vec<u8>> {
        ensure!(
            candidates(entry).iter().any(|v| v == path),
            "Invalid PDF path"
        );
        if !path.split('/').any(|p| p == ".temp") {
            return self.read_bytes(path, true);
        }
        // A single fixed compiler output is the only exception to hiding
        // dot directories. Never enumerate it or expose it via project_read.
        let parent = entry.rsplit_once('/').map_or("", |v| v.0);
        let locate = || -> Result<std::path::PathBuf> {
            let mut p = self.resolve(parent)?;
            p.push(".temp");
            for dir in [true, false] {
                if !dir {
                    p.push(fuzukue_v3::leaf(path))
                }
                let meta = p.symlink_metadata()?;
                ensure!(
                    super::super::plain(&meta)
                        && meta.is_dir() == dir
                        && !p.starts_with(&self.private)
                        && !self.library.as_ref().is_some_and(|l| p.starts_with(l))
                        && p.canonicalize()? == p,
                    "Unavailable PDF"
                );
            }
            Ok(p)
        };
        use std::io::Read;
        let file = locate()?;
        let f = std::fs::File::open(&file)?;
        ensure!(file == locate()? && f.metadata()?.is_file(), "PDF changed");
        let mut bytes = vec![];
        f.take(64 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 64 * 1024 * 1024, "PDF too large");
        Ok(bytes)
    }

    pub(super) fn check_reference(&self, entry: &str, map: &Value) -> Result<()> {
        if let Some(r) = map
            .get("reference_pdf")
            .filter(|r| r["status"] == "applied")
        {
            let file = r["path"].as_str().context("Missing reference")?;
            ensure!(
                self.reference_bytes(entry, file)
                    .is_ok_and(|b| r["revision"] == stamp(b)),
                "元 PDF が更新されました。変換をやり直してください"
            );
        }
        Ok(())
    }

    /// The CLI can force a particular reference or suppress this step. The
    /// project host always tries the normal build locations in order.
    pub fn automatic_reference(
        &self,
        entry: &str,
        draft: (String, String, Value),
        options: TexExport<'_>,
    ) -> (String, String, Value) {
        self.fit_reference(entry, draft, options, None)
    }

    /// The layout digest is intentionally sensitive to changes such as
    /// font advances. After an upgrade, measure an old guide once against
    /// the exact PDF the author used. A new edition is a separate import.
    pub(super) fn renew_reference(
        &self,
        entry: &str,
        draft: (String, String, Value),
        options: TexExport<'_>,
        previous: &Value,
    ) -> (String, String, Value) {
        let old = &previous["reference_pdf"];
        // Older canvases rejected a matching PDF when a deferred float
        // interrupted a paragraph. Retry only this same file and digest.
        let measured = old["status"] == "applied" && previous["layout_guide"].is_string();
        let rejected = old["status"] == "mismatch" && previous["layout_guide"].is_null();
        if (measured || rejected)
            && old["layout_version"].as_u64().unwrap_or(1) < LAYOUT_VERSION
            && old["path"].is_string()
            && old["revision"].is_string()
        {
            self.fit_reference(entry, draft, options, Some(old))
        } else {
            draft
        }
    }

    fn fit_reference(
        &self,
        entry: &str,
        mut draft: (String, String, Value),
        options: TexExport<'_>,
        previous: Option<&Value>,
    ) -> (String, String, Value) {
        let mut status = json!({"status":"missing"});
        let mut attempts = 0;
        let mut seen = std::collections::BTreeSet::new();
        for path in candidates(entry) {
            if previous.is_some_and(|old| old["path"] != path) {
                continue;
            }
            let Ok(bytes) = self.reference_bytes(entry, &path) else {
                continue;
            };
            let id = stamp(&bytes);
            if previous.is_some_and(|old| old["revision"] != id) || !seen.insert(id.clone()) {
                continue;
            }
            let mut report = json!({"path":path,"revision":id,"status":"unreadable"});
            let try_fit = (|| -> Result<(String, String, Value)> {
                let pdf = read::read(&bytes)?;
                report["pages"] = json!(pdf.pages.len());
                report["status"] = json!("unsupported");
                ensure!(
                    draft.1.contains("js-v1 class=")
                        || draft.1.contains("use std::mark::js::")
                        || draft.1.contains("use std::mark::ams::article::")
                        || draft.1.contains("use std::mark::beamer::"),
                    "Unsupported class"
                );
                // Fixed slide panels have dimensions before their raster is
                // decoded. Measure the surrounding text, keeping the original
                // image names and digests in the verified project manifest.
                let (mut files, images) =
                    self.verify_export(&draft.0, &draft.1, &draft.2, options.images)?;
                fuzukue_v3::yumark_images::measure_attachments(
                    &draft.1,
                    &mut files,
                    &images,
                    pdf_figure_size,
                );
                // A pair may have frozen \today on an earlier day. Use
                // the same date for measurement and the guided pass, even
                // when the PDF has no creation date of its own.
                let day = options.day.or_else(|| {
                    pdf.day
                        .as_deref()
                        .and_then(|raw| raw.parse::<chrono::NaiveDate>().ok())
                });
                let dated;
                let source = if day.is_some()
                    && draft.2["project"]["tokens"]
                        .as_array()
                        .is_some_and(|tokens| tokens.iter().any(|t| t == r"\today()"))
                {
                    dated = self.document_export_config(
                        entry,
                        draft.0.clone(),
                        TexExport { day, ..options },
                    )?;
                    ensure!(dated.2["origin"] == draft.2["origin"], "Source changed");
                    &dated.1
                } else {
                    &draft.1
                };
                // Each candidate owns one session. Keep the fonts and parsed
                // modules for the verification pass, never across imports.
                let mut host = measurement_host()?;
                let raw = measure(&mut host, 1, changes(source, &files))?;
                report["status"] = json!("mismatch");
                report["layout_version"] = json!(LAYOUT_VERSION);
                let (guide, summary) = fit(&pdf, raw)?;
                let mut converted = self.document_export_config(
                    entry,
                    draft.0.clone(),
                    TexExport {
                        day,
                        guide: Some(&guide),
                        ..options
                    },
                )?;
                ensure!(
                    converted.2["origin"] == draft.2["origin"]
                        && converted.2["project"] == draft.2["project"],
                    "Source changed"
                );
                ensure!(
                    previous.is_none() || converted.1 == draft.1,
                    "Refreshing a layout cannot edit the manuscript"
                );
                let mut delta = json!({(fuzukue_v3::layout::REFERENCE_INPUT): guide});
                if source != &converted.1 {
                    delta["main.yu"] = json!(fuzukue_v3::math::for_composer(&converted.1).text);
                }
                let check = measure(&mut host, 2, delta)?;
                ensure!(check["guided"] == true, "Stale coordinates");
                report["status"] = json!("applied");
                report["layout"] = summary;
                converted.2["reference_pdf"] = report.clone();
                if converted.0.is_empty() {
                    ensure!(
                        converted.1.len() <= fuzukue_v3::MANUSCRIPT_BYTES
                            && serde_json::to_vec_pretty(&converted.2)?.len()
                                <= fuzukue_v3::SOURCE_MAP_BYTES,
                        "Too large"
                    );
                }
                Ok(converted)
            })();
            if let Ok(fitted) = try_fit {
                return fitted;
            }
            if report["status"] == "applied" {
                report["status"] = json!("limit")
            }
            if attempts == 0 {
                status = report
            }
            attempts += 1;
            if attempts >= 4 {
                break;
            }
        }
        // Never discard a working guide on failure. Record a confirmed
        // mismatch once per version so that a clean sync stays cheap.
        if previous.is_none()
            || previous.is_some_and(|p| p["status"] == "mismatch") && status["status"] == "mismatch"
        {
            draft.2["reference_pdf"] = status;
        }
        draft
    }
}

#[test]
fn candidate_order_does_not_expand_pdf_access() {
    assert_eq!(
        candidates("papers/topic/talk.TEX"),
        [
            "papers/topic/talk.pdf",
            "papers/topic/output/talk.pdf",
            "papers/output/talk.pdf",
            "output/talk.pdf",
            "papers/topic/.temp/talk.pdf"
        ]
    );
    assert!(candidates("papers/foo/drafts/main.tex").contains(&"output/foo.pdf".to_string()));
    assert!(candidates("a.txt").is_empty());
}

#[test]
fn grouped_projects_prefer_the_published_edition() {
    let input = Project::tex_reference_inputs("writing/notes/drafts/main.tex");
    assert_eq!(input[0], "writing/notes/drafts/main.pdf");
    assert_eq!(input[1], "output/writing/notes/notes.pdf");
    assert_eq!(input[2], "output/writing/notes/main.pdf");
    assert!(input.contains(&"output/notes.pdf".into()));
    assert_eq!(
        input
            .iter()
            .filter(|p| p.contains(".temp"))
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["writing/notes/drafts/.temp/main.pdf"]
    );
    assert!(Project::tex_reference_inputs(".private/main.tex").is_empty());
    assert_eq!(
        input
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        input.len()
    );
    let slide = candidates("slide/notes/talk-en.tex");
    assert_eq!(slide[1], "output/slide/notes/notes-talk-en.pdf");
    assert!(slide.contains(&"output/slide/notes/talk-en.pdf".into()));
    assert!(!slide.iter().any(|path| path.ends_with("/notes.pdf")));
    assert_eq!(
        candidates("method/notes/notes-ja.tex")[1],
        "output/method/notes/notes-ja.pdf"
    );
    assert_eq!(
        candidates("literature/notes/ja.tex")[1],
        "output/literature/notes/notes-ja.pdf"
    );
    assert_eq!(
        candidates("book/private/courses/lecture/main.tex")[1],
        "book/private/output/lecture/lecture.pdf"
    );
    assert!(candidates("reading/notes/intro.tex").contains(&"output/notes-intro.pdf".into()));
    assert!(published("literature/reference", "main").is_empty());
}
