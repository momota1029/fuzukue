//! Figure attachments for reviewed drafts and standalone exports. Resolve literal
//! names from the current manuscript, never from the sidecar supplied by a caller.
use super::{
    book::{moved_topic, Book},
    ensure,
    syntax::{command, group, opaque, option},
    Project, Result,
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

const MAX_IMAGES: usize = 128;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_NUMBER: usize = 1024;

#[derive(Default)]
pub(super) struct Media {
    pub names: BTreeMap<String, String>,
    pub digests: BTreeMap<String, String>,
    pub files: BTreeMap<String, Vec<u8>>,
    pub siblings: bool,
}

// TeX export must be able to use the new name as a literal filename.
// Keep it distinct from other manuscripts sharing the same directory.
pub(super) fn prefix(entry: &str) -> String {
    let leaf = fuzukue_v3::leaf(entry);
    let stem = leaf.rsplit_once('.').map_or(leaf, |s| s.0);
    if (1..=96).contains(&stem.len())
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        format!("{stem}-")
    } else {
        format!(
            "slide-{:.16}-",
            format!("{:x}", Sha256::digest(leaf.as_bytes()))
        )
    }
}

// An old output may have a higher number than the first free filename
// after copying a project. Keep those names stable on a no-op sync.
struct FigureNames<'a> {
    folder: Option<&'a Path>,
    prefix: &'a str,
    previous: BTreeMap<usize, (String, Vec<u8>)>,
    next: usize,
}

impl<'a> FigureNames<'a> {
    fn new(folder: Option<&'a Path>, prefix: &'a str, reusable: &[String]) -> Self {
        let mut previous = BTreeMap::new();
        let mut remaining = MAX_BYTES;
        if let Some(dir) = folder {
            for name in reusable.iter().take(MAX_IMAGES) {
                // The map may have been edited. Construct a sibling name
                // from a bounded slot and a known extension ourselves.
                let Some((slot, kind)) = name
                    .strip_prefix(prefix)
                    .and_then(|s| s.strip_prefix("figure-"))
                    .and_then(|s| s.split_once('.'))
                else {
                    continue;
                };
                let Ok(n @ 1..=MAX_NUMBER) = slot.parse::<usize>() else {
                    continue;
                };
                if !matches!(kind, "png" | "jpg" | "jpeg" | "pdf") {
                    continue;
                }
                let candidate = format!("{prefix}figure-{n}.{kind}");
                if &candidate != name || previous.contains_key(&n) {
                    continue;
                }
                if let Ok(Some(bytes)) = super::reimport::read(&dir.join(&candidate), remaining) {
                    remaining = remaining.saturating_sub(bytes.len());
                    previous.insert(n, (candidate, bytes));
                }
            }
        }
        Self {
            folder,
            prefix,
            previous,
            next: 0,
        }
    }

    fn assign(
        &mut self,
        kind: &str,
        bytes: &[u8],
        assigned: &BTreeMap<String, Vec<u8>>,
    ) -> Result<String> {
        for (name, old) in self.previous.values() {
            if name.rsplit_once('.').is_some_and(|(_, ext)| ext == kind)
                && !assigned.contains_key(name)
                && old == bytes
            {
                return Ok(name.clone());
            }
        }
        loop {
            self.next += 1;
            ensure!(
                self.next <= MAX_NUMBER,
                "空いている図のファイル名が見つかりません"
            );
            if self.previous.contains_key(&self.next) {
                continue;
            }
            let name = format!("{}figure-{}.{kind}", self.prefix, self.next);
            if let Some(folder) = self.folder {
                match folder.join(&name).symlink_metadata() {
                    Ok(_) => continue,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e.into()),
                }
            }
            return Ok(name);
        }
    }
}

fn paths(mut tex: &str) -> Vec<String> {
    let mut dirs = vec![String::new()];
    while !tex.is_empty() {
        if let Some(t) = opaque(tex) {
            tex = t;
            continue;
        }
        if let Some((cmd, t)) = command(tex) {
            if cmd == "begin" && group(t).is_some_and(|p| p.0 == "document") {
                break;
            }
            if cmd == "graphicspath" {
                if let Some((mut inner, _)) = group(t) {
                    while let Some((dir, t)) = group(inner) {
                        if dirs.len() == 16 {
                            return dirs;
                        }
                        if dir.ends_with('/') && dir.len() < 256 {
                            dirs.push(dir.to_owned())
                        }
                        inner = t;
                    }
                }
            }
            tex = t;
        } else {
            tex = &tex[tex.chars().next().unwrap().len_utf8()..]
        }
    }
    dirs
}

fn candidates<'a>(root: &str, raw: &'a str) -> Vec<&'a str> {
    let clean = raw.trim().trim_start_matches("./");
    if clean.len() > 1024
        || clean.contains(['\\', '%', '#', '{', '}', ':'])
        || clean.split('/').enumerate().any(|(i, x)| {
            !super::project_component(x) || i == 0 && x.eq_ignore_ascii_case("reference")
        })
    {
        return vec![];
    }
    let mut names = vec![clean];
    // A paper folder is sometimes selected as the root after the author
    // wrote a path relative to a parent folder.
    if let Some(after) = clean
        .strip_prefix(&format!("{root}/"))
        .or_else(|| clean.split_once(&format!("/{root}/")).map(|p| p.1))
    {
        names.push(after)
    }
    names
}

fn page_number(options: &str) -> Option<usize> {
    let mut page = 1;
    for opt in options.split(',') {
        let Some((key, value)) = opt.split_once('=') else {
            continue;
        };
        if key.trim() == "page" {
            page = value.trim().trim_matches(['{', '}']).parse().ok()?;
            if !(1..=4096).contains(&page) {
                return None;
            }
        }
    }
    Some(page)
}

const MAX_SEARCH: usize = 512;

pub(super) struct Search<'a> {
    root: &'a str,
    base: &'a str,
    dirs: Vec<String>,
}

impl<'a> Search<'a> {
    pub(super) fn new(project: &'a Project, entry: &'a str, tex: &str) -> Self {
        let root = project
            .root
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let base = entry.rsplit_once('/').map_or("", |p| &entry[..=p.0.len()]);
        Self {
            root,
            base,
            dirs: paths(tex),
        }
    }

    // Preserve TeX's explicit path and the existing entry-relative precedence.
    // A bare name never searches sibling projects. Normalize each graphicspath
    // directory together with the requested name, including moved projects.
    pub(super) fn choices(&self, raw: &str) -> Option<(usize, Vec<String>)> {
        let t = raw.strip_prefix(r"\includegraphics")?;
        let (options, t) = option(t).unwrap_or(("", t));
        let (name, "") = group(t)? else { return None };
        let page = page_number(options)?;
        let leaf = name.rsplit('/').next()?;
        let ext = leaf
            .rsplit_once('.')
            .map_or("", |p| p.1)
            .to_ascii_lowercase();
        let suffixes: &[&str] = match ext.as_str() {
            "" => &[".pdf", ".png", ".jpg", ".jpeg"],
            "png" | "jpeg" | "jpg" | "pdf" => &[""],
            _ => return None,
        };
        // A paper-local reference tree is an explicit attachment. Do not
        // turn this into a lookup in the workspace's reference library.
        let literal = name.trim().trim_start_matches("./");
        if literal.split('/').next()?.eq_ignore_ascii_case("reference") {
            let file = format!("{}{literal}", self.base);
            let local = *candidates(self.root, &file).first()?;
            return Some((
                page,
                suffixes.iter().map(|ext| format!("{local}{ext}")).collect(),
            ));
        }
        let path = *candidates(self.root, name).first()?;
        let mut choices = Vec::new();
        for base in [self.base, ""] {
            for dir in &self.dirs {
                if base.is_empty() && !self.base.is_empty() && dir.is_empty() && !path.contains('/')
                {
                    continue;
                }
                for rel in candidates(self.root, &format!("{dir}{path}")) {
                    for suffix in suffixes {
                        let file = format!("{base}{rel}{suffix}");
                        if !choices.contains(&file) {
                            choices.push(file);
                        }
                    }
                }
            }
            if base.is_empty() {
                break;
            }
        }
        // Respect both explicit TeX search locations before trying the
        // paper's new home. This also applies to paths in \graphicspath.
        for dir in &self.dirs {
            let Some(moved) = moved_topic(self.base, &format!("{dir}{path}")) else {
                continue;
            };
            if candidates(self.root, &moved).is_empty() {
                continue;
            }
            for suffix in suffixes {
                let candidate = format!("{moved}{suffix}");
                if !choices.contains(&candidate) {
                    choices.push(candidate);
                }
            }
        }
        Some((page, choices))
    }
}

impl Project {
    /// The local migration launcher runs this on its text copy, before any
    /// PDF figures have been copied. Reuse the actual macro and input context.
    /// Each row lists alternatives for one image, in resolution order.
    pub fn tex_figure_inputs(&self, entry: &str) -> Result<Vec<Vec<String>>> {
        let book = Book::read_with_options(self, entry, true)?;
        if !book.tex.contains("includegraphics") && !book.tex.contains(r"\begin{gdpage}") {
            return Ok(Vec::new());
        }
        let search = Search::new(self, book.parent.as_deref().unwrap_or(entry), &book.tex);
        let mut rows = std::collections::BTreeSet::new();
        let mut budget = 8 * MAX_SEARCH;
        let doc = book.document(false)?;
        for raw in doc.pending.into_iter().chain(doc.media_requests) {
            let Some((_, choices)) = search.choices(&raw) else {
                continue;
            };
            if choices
                .first()
                .is_some_and(|name| name.to_ascii_lowercase().ends_with(".pdf"))
                && !rows.contains(&choices)
            {
                if choices.len() > budget {
                    break;
                }
                budget -= choices.len();
                rows.insert(choices);
            }
        }
        Ok(rows.into_iter().collect())
    }
}

impl Book {
    pub(super) fn load_media(
        &mut self,
        project: &Project,
        entry: &str,
        siblings: bool,
        reusable: &[String],
    ) -> Result<()> {
        if !self.tex.contains("includegraphics") && !self.tex.contains(r"\begin{gdpage}") {
            return Ok(());
        }
        let doc = self.document(false)?;
        let search = Search::new(project, self.parent.as_deref().unwrap_or(entry), &self.tex);
        let mut total = 0;
        let mut attempts = 0;
        let prefix = if siblings {
            prefix(entry)
        } else {
            String::new()
        };
        self.media.siblings = siblings;
        let parent = siblings
            .then(|| project.resolve(entry.rsplit_once('/').map_or("", |p| p.0)))
            .transpose()?;
        let mut names = FigureNames::new(parent.as_deref(), &prefix, reusable);
        let mut by_path = BTreeMap::<(String, usize), String>::new();
        let mut missing = std::collections::BTreeSet::new();
        'images: for raw in doc.pending.into_iter().chain(doc.media_requests) {
            if self.media.names.contains_key(&raw) {
                continue;
            }
            let Some((page, choices)) = search.choices(&raw) else {
                continue;
            };
            for input in choices.iter().cloned() {
                let kind = input.rsplit_once('.').unwrap().1.to_ascii_lowercase();
                if missing.contains(&input) {
                    continue;
                }
                let key = (input.clone(), page);
                if let Some(output) = by_path.get(&key) {
                    self.media.names.insert(raw.clone(), output.clone());
                    break;
                }
                attempts += 1;
                if siblings && attempts > MAX_SEARCH {
                    break 'images;
                }
                ensure!(attempts <= MAX_SEARCH, "画像の探索回数が上限を超えました");
                let Ok(data) = project.read_attachment(&input, kind == "pdf") else {
                    missing.insert(input);
                    continue;
                };
                let revision = format!("{:x}", Sha256::digest(&data));
                let bytes = if kind == "pdf" {
                    let Ok(figure) = super::reference::figures::page(&data, page) else {
                        // A missing page must not silently select the
                        // first page or an unrelated bitmap instead.
                        continue 'images;
                    };
                    figure
                } else if page == 1
                    && fuzukue_v3::yumark_images::matches_image(&format!("image.{kind}"), &data)
                {
                    data
                } else {
                    continue;
                };
                if siblings
                    && (self.media.files.len() >= MAX_IMAGES || total + bytes.len() > MAX_BYTES)
                {
                    continue 'images;
                }
                total += bytes.len();
                ensure!(
                    self.media.files.len() < MAX_IMAGES && total <= MAX_BYTES,
                    "画像は128点、合計32 MiBまでです"
                );
                let output = names.assign(&kind, &bytes, &self.media.files)?;
                self.media.names.insert(raw.clone(), output.clone());
                by_path.insert(key, output.clone());
                if let Some(previous) = self.media.digests.insert(input.clone(), revision.clone()) {
                    ensure!(previous == revision, "{input} が更新されました");
                }
                self.media.files.insert(output, bytes);
                break;
            }
            if !self.media.names.contains_key(&raw) {
                for name in choices {
                    if missing.contains(&name) {
                        self.waiting.absent(project, &name);
                    }
                }
            }
        }
        if !self.media.files.is_empty() {
            // Copy only figures that the completed document placed.
            let placed = self.document(false)?.placed_images;
            self.media.files.retain(|name, _| placed.contains(name));
            self.media.names.retain(|_, name| placed.contains(name));
            self.media.digests.retain(|path, _| {
                by_path
                    .iter()
                    .any(|((p, _), file)| p == path && placed.contains(file))
            });
        }
        Ok(())
    }
}

#[test]
fn reuse_only_matching_sibling_figures_in_numeric_order() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let folder = temp.path();
    let save = |name: &str| std::fs::write(folder.join(name), b"same image");
    let mut previous = Vec::new();
    for name in [
        "notes-figure-11.png",
        "notes-figure-8.png",
        "notes-figure-7.jpg",
        "notes-figure-06.png",
        "notes-figure-1025.png",
        "other-figure-3.png",
    ] {
        save(name)?;
        previous.push(name.to_owned());
    }
    save("notes-figure-1.png")?; // Identical but absent from the map.
    previous.push("../notes-figure-3.png".to_owned());
    let mut names = FigureNames::new(Some(folder), "notes-", &previous);
    assert_eq!(names.previous.len(), 3);
    let mut assigned = BTreeMap::new();
    for n in [8, 11] {
        let name = names.assign("png", b"same image", &assigned)?;
        assert_eq!(name, format!("notes-figure-{n}.png"));
        assigned.insert(name, b"same image".to_vec());
    }
    assert_eq!(
        names.assign("jpg", b"same image", &assigned)?,
        "notes-figure-7.jpg"
    );
    assert_eq!(
        names.assign("png", b"same image", &assigned)?,
        "notes-figure-2.png"
    );
    assert_eq!(
        names.assign("jpg", b"new image", &assigned)?,
        "notes-figure-3.jpg"
    );
    Ok(())
}

#[test]
fn names_stay_inside_project() {
    for raw in [
        "../outside.png",
        "paper/../paper/a.png",
        "/paper/x.png",
        "reference/y.png",
        r"\cmd.png",
    ] {
        assert!(candidates("paper", raw).is_empty())
    }
    assert_eq!(
        candidates("paper", "notes/paper/fig/a.png"),
        vec!["notes/paper/fig/a.png", "fig/a.png"]
    );
    assert_eq!(paths(r"\graphicspath{{a/}{b/}}"), vec!["", "a/", "b/"]);
}
