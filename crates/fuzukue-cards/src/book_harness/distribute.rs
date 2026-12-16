//! Split a trusted, checksum-pinned standalone reader, preserving its own
//! scripts. Never execute the HTML or interpret its anchors as file paths.
use super::*;
use regex::Regex;
use std::sync::LazyLock;

static BOUNDARY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
    r#"(?:<h2 id="book-reading">[^<]*</h2>\s*)?(?:<h2 id="chapter-[^"]+">[^<]*</h2>\s*)?<h3 id="sec-[^"]+">[^<]*</h3>"#,
    r#"|<h2 id="(?:book-details|book-card-index|term-index|formula-index|statement-index|equation-index)">[^<]*</h2>"#,
    r#"|<section class="source-list"><h2 id="works-cited">[^<]*</h2>"#
)).unwrap()
});
static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\sid="([^"]+)""#).unwrap());
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r##"href="#([^"]+)""##).unwrap());
static HEADING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<h[23] [^>]+>([^<]*)</h[23]>"#).unwrap());
static SCRIPT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<script>(.*?)</script>").unwrap());
static BACK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r##"href="(?:section-\d+|index)\.html#"##).unwrap());
const RESTORE: &str = "if (!target || navigation?.type === 'back_forward') return;";
const RETURN: &str = r##"<script>
(() => {
  const links = document.querySelectorAll('main .source-locator a[href]');
  links.forEach((a, i) => a.id = 'reader-citation-' + (i + 1));
  function restore() {
    if (!/^#reader-citation-\d+$/.test(location.hash)) return;
    const a = document.getElementById(location.hash.slice(1));
    if (!a) return;
    for (let n=a; n; n=n.parentElement) if (n instanceof HTMLDetailsElement) n.open=true;
    a.scrollIntoView({ block: 'center' });
  }
  document.addEventListener('click', e => {
    if (e.defaultPrevented || e.button || e.shiftKey || e.ctrlKey || e.altKey || e.metaKey) return;
    const a = e.target.closest('.source-locator a[href]');
    if (a?.id && !a.target && a.hash.startsWith('#ref-')) history.replaceState(history.state,'','#'+a.id);
  });
  window.addEventListener('pageshow', restore);
})();
</script>"##;

fn decode(fragment: &str) -> Result<String> {
    let mut plain = Vec::new();
    let mut tail = fragment.as_bytes().iter().copied();
    while let Some(byte) = tail.next() {
        if byte == b'%' {
            let mut hex = 0;
            for _ in 0..2 {
                hex = hex * 16
                    + (tail.next().context("short fragment encoding")? as char)
                        .to_digit(16)
                        .context("invalid fragment encoding")?;
            }
            plain.push(hex as u8)
        } else {
            plain.push(byte)
        }
    }
    Ok(String::from_utf8(plain)?)
}

fn relocate(
    text: &str,
    index: usize,
    owners: &BTreeMap<&str, usize>,
    files: &[String],
) -> Result<String> {
    let mut changed = String::new();
    let mut pos = 0;
    for row in LINK.captures_iter(text) {
        let key = decode(&row[1])?;
        let owner = *owners
            .get(key.as_str())
            .context("unknown reader destination")?;
        if owner != index {
            let hash = row.get(1).unwrap().start() - 1;
            changed.push_str(&text[pos..hash]);
            changed.push_str(&files[owner]);
            pos = hash;
        }
    }
    changed.push_str(&text[pos..]);
    Ok(changed)
}

pub(super) fn split(workspace: &Path, file: &str, args: &[String]) -> Result<()> {
    let [flag, expected, output @ ..] = args else {
        bail!("{USAGE}")
    };
    ensure!(flag == "--expected", "{USAGE}");
    let path = workspace_paths::resolve(workspace, workspace, Path::new(file))?;
    let out = output_path(workspace, output)?.context("split-html requires --out DIR")?;
    ensure!(
        path.is_file() && fs::metadata(&path)?.len() <= 128 * 1024 * 1024,
        "expected local reader under 128 MiB"
    );
    let src = fs::read_to_string(path)?;
    ensure!(
        pool::digest(src.as_bytes()) == *expected,
        "reader SHA-256 mismatch"
    );
    ensure!(
        src.matches("<main>").count() == 1 && src.matches("</main>").count() == 1,
        "expected one reader"
    );
    let (body, tail) = src.split_once("</main>").unwrap();
    ensure!(
        !BACK.is_match(body)
            && !src.contains("id=\"reader-citation-")
            && tail.matches(RESTORE).count() == 1,
        "already split or unsupported fragment restorer"
    );
    let marks: Vec<_> = BOUNDARY.find_iter(body).collect();
    ensure!(
        marks.len() >= 2 && marks[0].as_str().contains("<h3 id=\"sec-"),
        "unsupported reader headings"
    );
    let head = &body[..marks[0].start()];
    ensure!(
        !ID.is_match(head.split_once("<main>").context("missing introduction")?.1),
        "unplaced introduction"
    );
    let mut libraries = SCRIPT
        .captures_iter(tail)
        .filter(|m| m[1].len() > 1_000_000);
    let library = libraries.next().context("missing embedded math bundle")?;
    ensure!(libraries.next().is_none(), "multiple embedded math bundles");
    let span = library.get(0).unwrap();
    let suffix=format!("{}<script src=\"mathjax-local.js\"></script>{}",&tail[..span.start()],&tail[span.end()..])
        .replace(RESTORE,"if (!target || (navigation?.type === 'back_forward' && !initialHash.startsWith('#reader-citation-'))) return;");
    let overhead = head.len() + suffix.len() + RETURN.len() + 512;
    ensure!(
        marks.len() <= 16384 && overhead.saturating_mul(marks.len()) <= 256 * 1024 * 1024,
        "split reader repeated content exceeds budget"
    );
    let mut owners = BTreeMap::new();
    let mut sections = vec![];
    let mut files = vec![];
    for (i, mark) in marks.iter().enumerate() {
        let text = &body[mark.start()..marks.get(i + 1).map_or(body.len(), |x| x.start())];
        let mut ids = ID
            .captures_iter(text)
            .map(|m| m.get(1).unwrap().as_str())
            .peekable();
        let first = *ids.peek().context("missing first anchor")?;
        ensure!(
            first
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_:.".contains(&c)),
            "unsafe first anchor"
        );
        for id in ids {
            ensure!(owners.insert(id, i).is_none(), "duplicate reader ID");
        }
        let title = HEADING
            .captures_iter(mark.as_str())
            .last()
            .context("missing heading")?
            .get(1)
            .unwrap()
            .as_str();
        files.push(if i == 0 {
            "index.html".to_string()
        } else {
            format!("section-{:02}.html", i + 1)
        });
        sections.push((first, text, title));
    }
    let mut rows = vec![];
    let stage = tempfile::tempdir_in(out.parent().context("missing output parent")?)?;
    fs::write(stage.path().join("mathjax-local.js"), &library[1])?;
    let link =
        |j: usize, title: &str| format!("<a href=\"{}#{}\">{title}</a>", files[j], sections[j].0);
    for (i, &(first, text, title)) in sections.iter().enumerate() {
        let main = relocate(text, i, &owners, &files)?;
        let header = relocate(head, i, &owners, &files)?.replacen(
            "<title>",
            &format!("<title>{title}｜"),
            1,
        );
        let prev = if i > 0 {
            link(i - 1, "← 前へ")
        } else {
            String::new()
        };
        let next = if i + 1 < files.len() {
            link(i + 1, "次へ →")
        } else {
            String::new()
        };
        let nav = format!(
            "<nav aria-label=\"節を移動\">{prev} {} / {} {next}</nav>",
            i + 1,
            files.len()
        );
        let html = format!("{header}{nav}{main}{nav}</main>{RETURN}{suffix}");
        rows.push(json!({"file":files[i],"first":first,"title":title,"sha256":pool::digest(html.as_bytes()),"links":LINK.find_iter(text).count()}));
        fs::write(stage.path().join(&files[i]), html)?;
    }
    let manifest = json!({"source_sha256":expected,"mathjax_sha256":pool::digest(library[1].as_bytes()),
        "targets":owners.len(),"sections":rows});
    // Publish uniquely named files after every link has resolved. The
    // manifest is always last and no existing file can be overwritten.
    fs::create_dir(&out)?;
    for name in files.iter().map(String::as_str).chain(["mathjax-local.js"]) {
        let mut dest = fs::File::create_new(out.join(name))?;
        io::copy(&mut fs::File::open(stage.path().join(name))?, &mut dest)?;
    }
    emit_json(Some(&out.join("manifest.json")), &manifest)?;
    write_json(&manifest)
}
