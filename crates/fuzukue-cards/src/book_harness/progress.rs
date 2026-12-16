//! Count cited physical pages across pinned editions. Citation coverage never
//! marks a page read. No manuscript, progress or review record is updated.
use super::*;
use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;

static LOCATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"^§((?:[0-9]+|[A-Z])(?:\.[0-9]+)*|Glossary) 印刷 ([0-9]+)(?:[-–]([0-9]+))? 頁、PDF ([0-9]+)(?:[-–]([0-9]+))? 頁$"
).unwrap()
});
const METRIC: &str = "unique_physical_pages_in_citations";
const MAX_PAGES: usize = 1_000_000;

#[derive(Deserialize)]
struct Work {
    path: PathBuf,
    sha256: String,
    #[serde(default)]
    roman_sections: BTreeSet<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Pages {
    names: BTreeSet<String>,
    pages: BTreeMap<u32, String>,
}

type Coverage = BTreeMap<String, Pages>;

fn roman(mut n: u32) -> Result<String> {
    ensure!((1..=3999).contains(&n), "Roman page out of bounds");
    let mut label = String::new();
    for (unit, letters) in [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ] {
        while n >= unit {
            n -= unit;
            label.push_str(letters);
        }
    }
    Ok(label)
}

fn add(pages: &mut Pages, pdf: u32, label: String) -> Result<bool> {
    if let Some(previous) = pages.pages.get(&pdf) {
        ensure!(
            previous == &label,
            "inconsistent print labels on PDF page {pdf}"
        );
        Ok(false)
    } else {
        pages.pages.insert(pdf, label);
        Ok(true)
    }
}

fn cite(pages: &mut Pages, work: &Work, locator: &str, budget: &mut usize) -> Result<usize> {
    let cap = LOCATION
        .captures(locator)
        .context("expected printed and physical PDF page locator")?;
    let first: u32 = cap[2].parse()?;
    let last: u32 = cap
        .get(3)
        .map(|s| s.as_str().parse())
        .transpose()?
        .unwrap_or(first);
    let pdf: u32 = cap[4].parse()?;
    let end: u32 = cap
        .get(5)
        .map(|s| s.as_str().parse())
        .transpose()?
        .unwrap_or(pdf);
    ensure!(
        first > 0 && pdf > 0 && last >= first && end >= pdf && last - first == end - pdf,
        "inconsistent PDF and printed spans"
    );
    *budget = budget
        .checked_sub((last - first) as usize + 1)
        .context("too many page references")?;
    let mut count = 0;
    for (n, p) in (first..=last).zip(pdf..=end) {
        let label = if work.roman_sections.contains(&cap[1]) {
            roman(n)?
        } else {
            n.to_string()
        };
        count += usize::from(add(pages, p, label)?);
    }
    Ok(count)
}

fn payload(workspace: &Path, path: &str) -> Result<Vec<u8>> {
    Ok(fs::read(workspace_paths::resolve(
        workspace,
        workspace,
        Path::new(path),
    )?)?)
}

pub(super) fn measure(
    workspace: &Path,
    route: &legacy::Route,
    graph: &Graph,
    ids: impl Iterator<Item = String>,
    edition: &str,
    args: &[String],
) -> Result<serde_json::Value> {
    let [expected, hash, works, file, rest @ ..] = args else {
        bail!("{USAGE}")
    };
    ensure!(
        expected == "--expected" && hash == edition && works == "--works",
        "verify preflight digest and supply --works"
    );
    let mapping: BTreeMap<String, Work> = serde_json::from_slice(&payload(workspace, file)?)?;
    let mut coverage = Coverage::new();
    let mut budget = MAX_PAGES;
    let mut prior = 0;
    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        ensure!(flag == "--prior", "{USAGE}");
        let data = payload(workspace, it.next().context("missing prior report")?)?;
        ensure!(
            it.next() == Some(&pool::digest(&data)),
            "prior report SHA-256 mismatch"
        );
        let mut report: serde_json::Value = serde_json::from_slice(&data)?;
        ensure!(report["metric"] == METRIC, "unknown prior metric");
        let previous: Coverage = serde_json::from_value(report["sources"].take())?;
        for (sha, source) in previous {
            let pages = coverage.entry(sha).or_default();
            pages.names.extend(source.names);
            budget = budget
                .checked_sub(source.pages.len())
                .context("too many prior pages")?;
            for (pdf, label) in source.pages {
                prior += usize::from(add(pages, pdf, label)?);
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut verified = BTreeSet::new();
    let mut kinds = BTreeMap::new();
    for id in ids {
        let card = &graph.cards[&id];
        *kinds.entry(&card.kind).or_insert(0usize) += 1;
        if !card.kind.starts_with('A') {
            continue;
        }
        let refs = &route.metadata[&id]["sources"];
        if refs.is_null() {
            continue;
        }
        for item in refs
            .as_sequence()
            .context("expected list of book sources")?
        {
            let source = item["src"].as_str().context("missing source ID")?;
            let work = mapping
                .get(source)
                .with_context(|| format!("{id}: unpinned source {source}"))?;
            if verified.insert(source) {
                let path = workspace_paths::resolve(workspace, workspace, &work.path)?;
                ensure!(path.is_file(), "missing PDF");
                let mut f = fs::File::open(path)?;
                let mut hasher = Sha256::new();
                io::copy(&mut f, &mut hasher)?;
                ensure!(
                    work.sha256 == format!("{:x}", hasher.finalize()),
                    "{source}: PDF SHA-256 mismatch"
                );
            }
            let loc = item["loc"].as_str().context("missing locator")?;
            let pages = coverage.entry(work.sha256.clone()).or_default();
            pages.names.insert(source.to_owned());
            let mut here = Pages::default();
            cite(&mut here, work, loc, &mut budget).with_context(|| format!("card {id}"))?;
            for (p, label) in here.pages {
                add(pages, p, label)?;
                seen.insert((&work.sha256, p));
            }
        }
    }
    let total: usize = coverage.values().map(|p| p.pages.len()).sum();
    Ok(
        json!({"metric":METRIC,"edition":edition,"cards":kinds,"cited":seen.len(),
              "prior":prior,"additional":total-prior,"sources":coverage}),
    )
}
