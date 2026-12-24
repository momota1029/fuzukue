//! Figure attachments for reviewed drafts and standalone exports. Resolve literal
//! names from the current manuscript, never from the sidecar supplied by a caller.
use super::{
    book::Book,
    ensure,
    syntax::{command, group, opaque, option},
    Project, Result,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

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

struct Search<'a> {
    root: &'a str,
    base: &'a str,
    dirs: Vec<String>,
}

impl<'a> Search<'a> {
    fn new(project: &'a Project, entry: &'a str, tex: &str) -> Self {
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
    fn choices(&self, raw: &str) -> Option<(usize, Vec<String>)> {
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
        let mut number = 0;
        let mut by_path = BTreeMap::<(String, usize), String>::new();
        let mut missing = std::collections::BTreeSet::new();
        'images: for raw in doc.pending.into_iter().chain(doc.media_requests) {
            if self.media.names.contains_key(&raw) {
                continue;
            }
            let Some((page, choices)) = search.choices(&raw) else {
                continue;
            };
            for input in choices {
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
                    && (self.media.files.len() >= 128 || total + bytes.len() > 32 * 1024 * 1024)
                {
                    continue 'images;
                }
                total += bytes.len();
                ensure!(
                    self.media.files.len() < 128 && total <= 32 * 1024 * 1024,
                    "画像は128点、合計32 MiBまでです"
                );
                // A previous import can leave an attachment next to the
                // source. Never overwrite it or assume it has the same bytes.
                let output = loop {
                    number += 1;
                    ensure!(number <= 1024, "空いている図のファイル名が見つかりません");
                    let name = format!("{prefix}figure-{number}.{kind}");
                    if let Some(folder) = &parent {
                        match folder.join(&name).symlink_metadata() {
                            // Reuse an earlier figure only if every byte is
                            // unchanged. A modified figure keeps its name.
                            Ok(m)
                                if reusable.contains(&name)
                                    && m.is_file()
                                    && super::super::plain(&m)
                                    && m.len() == bytes.len() as u64
                                    && std::fs::read(folder.join(&name))
                                        .is_ok_and(|b| b == bytes) =>
                            {
                                ()
                            }
                            Ok(_) => continue,
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                            Err(e) => return Err(e.into()),
                        }
                    }
                    break name;
                };
                self.media.names.insert(raw.clone(), output.clone());
                by_path.insert(key, output.clone());
                if let Some(previous) = self.media.digests.insert(input.clone(), revision.clone()) {
                    ensure!(previous == revision, "{input} が更新されました");
                }
                self.media.files.insert(output, bytes);
                break;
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
