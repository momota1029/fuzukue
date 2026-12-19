//! Find a reference through the same authorized listings as the Files picker.
//! Automatic associations are re-evaluated when reopened. Only a user's
//! explicit choice belongs in the saved reference preferences.
use std::{
    collections::{BTreeSet, HashMap},
    net::SocketAddr,
    path::Path,
};

use anyhow::{ensure, Context as _, Result};
use fuzukue_cards::DeckMeta;
use fuzukue_server_protocol::{
    is_environment_path, synctex_navigation::TEX_OUTPUT_DIRS, DocumentLocator, FileEntry, Request,
    Response, ENVIRONMENT_DOCUMENT_ROOT,
};

use crate::{
    document_browser::{list_environment_files, list_folder},
    document_content::DocumentFile,
    wire,
};

pub(super) enum Match {
    Found(DocumentFile),
    Missing,
    Ambiguous,
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.into()
    } else {
        format!("{}/{name}", dir.trim_end_matches('/'))
    }
}

fn local(path: &str) -> bool {
    super::super::synctex_navigation::valid_path(path)
        && !path
            .split('/')
            .any(|part| part.eq_ignore_ascii_case(".git") || part == ".fuzukue")
}

// Project listings are relative to the registered root. For native paths,
// never walk above the innermost saved folder containing the manuscript.
// A file opened directly only authorizes discovery in its own directory.
async fn boundary(address: SocketAddr, file: &DocumentLocator, dir: &str) -> String {
    if file.root_id != ENVIRONMENT_DOCUMENT_ROOT {
        return String::new();
    }
    let Ok(Response::ReferenceFolders { folders }) =
        wire::command(address, &Request::ListReferenceFolders).await
    else {
        return dir.into();
    };
    folders
        .into_iter()
        .filter(|f| f.toryo_id == file.toryo_id && is_environment_path(&f.path))
        .map(|f| f.path.trim_end_matches('/').to_owned())
        .filter(|base| {
            !base.is_empty()
                && (dir == base
                    || dir
                        .strip_prefix(base)
                        .is_some_and(|tail| tail.starts_with('/')))
        })
        .max_by_key(String::len)
        .unwrap_or_else(|| dir.into())
}

fn configured(meta: &DeckMeta, source: &str) -> BTreeSet<String> {
    let path = Path::new(source);
    let build = meta.build.as_ref();
    if let Some(entry) = build.and_then(|b| b.entries.iter().find(|e| e.tex_root == path)) {
        return [entry.pdf().to_string_lossy().replace('\\', "/")].into();
    }
    let root = build
        .and_then(|b| b.tex_root.as_deref())
        .or(meta.manuscript_main.as_deref());
    if root.is_some_and(|p| p != path) || build.is_some_and(|b| !b.entries.is_empty()) {
        return BTreeSet::new();
    }
    let outputs: Vec<_> = meta
        .outputs
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
        .collect();
    let mut paths: BTreeSet<_> = outputs
        .iter()
        .filter(|p| {
            (root.is_some() && outputs.len() == 1)
                || (p.file_stem() == path.file_stem() && (root.is_some() || !source.contains('/')))
        })
        .filter_map(|p| p.to_str())
        .map(|p| p.strip_prefix("./").unwrap_or(p).to_owned())
        .collect();
    if paths.is_empty() {
        if let Some(pdf) = build.and_then(|b| b.default_pdf()) {
            paths.insert(pdf.to_string_lossy().replace('\\', "/"));
        }
    }
    paths
}

// Read the parent first, so an unavailable directory cannot be mistaken
// for a missing candidate. Cache listings shared by build/ and build/entries/.
struct Listings<F> {
    read: F,
    cached: HashMap<String, Vec<FileEntry>>,
}

impl<F: AsyncFn(&str) -> Result<Vec<FileEntry>>> Listings<F> {
    async fn list(&mut self, dir: &str) -> Result<&[FileEntry]> {
        if !self.cached.contains_key(dir) {
            let entries = (self.read)(dir).await?;
            self.cached.insert(dir.to_owned(), entries);
        }
        Ok(&self.cached[dir])
    }

    async fn lookup(&mut self, dir: &str, path: &str) -> Result<Option<FileEntry>> {
        ensure!(local(path));
        let mut base = dir.to_owned();
        let mut parts = path.split('/').peekable();
        while let Some(name) = parts.next() {
            let target = join(&base, name);
            let rows = self.list(&base).await?;
            let Some(entry) = rows
                .iter()
                .find(|e| e.relative_path == target && e.name == name)
            else {
                return Ok(None);
            };
            if parts.peek().is_none() {
                return Ok((!entry.is_directory).then(|| entry.clone()));
            }
            if !entry.is_directory {
                return Ok(None);
            }
            base = target;
        }
        Ok(None)
    }

    async fn candidates(
        &mut self,
        file: &DocumentFile,
        dir: &str,
        limit: &str,
        config: impl AsyncFn(&FileEntry) -> Result<DeckMeta>,
    ) -> Result<Vec<FileEntry>> {
        let path = &file.locator.relative_path;
        let name = path.rsplit('/').next().unwrap();
        let (stem, ext) = name.rsplit_once('.').context("Missing extension")?;
        ensure!(ext.eq_ignore_ascii_case("tex") && !stem.is_empty());
        let mut folder = dir;
        let mut source = name.to_owned();
        let mut found = Vec::new();
        loop {
            let rows = self.list(folder).await?;
            if folder == dir {
                ensure!(rows.iter().any(|e| !e.is_directory
                    && e.relative_path == *path
                    && e.document_id.as_ref() == Some(&file.id)));
            }
            let manifest = ["deck.toml", "cards.toml", "harness.toml"]
                .iter()
                .find_map(|name| {
                    rows.iter()
                        .find(|e| !e.is_directory && e.relative_path == join(folder, name))
                });
            let mut reserved = BTreeSet::new();
            if let Some(entry) = manifest {
                let meta = config(entry).await?;
                let outputs = configured(&meta, &source);
                if !outputs.is_empty() {
                    found.clear();
                    for output in outputs {
                        found.extend(self.lookup(folder, &output).await?);
                    }
                    break;
                }
                // A deck can build chapters/main.tex as build/main.pdf.
                // Never offer that file for a different main.tex.
                if let Some(build) = &meta.build {
                    if let Some(output) = build.default_pdf() {
                        reserved.insert(output.to_string_lossy().replace('\\', "/"));
                    }
                    reserved.extend(
                        build
                            .entries
                            .iter()
                            .map(|e| e.pdf().to_string_lossy().replace('\\', "/")),
                    );
                }
                reserved.extend(
                    meta.outputs
                        .iter()
                        .filter_map(|p| p.to_str())
                        .map(|p| p.strip_prefix("./").unwrap_or(p).to_owned()),
                );
            }
            let mut paths = vec![format!(
                "build/entries/{}.pdf",
                source.rsplit_once('.').unwrap().0
            )];
            if folder == dir {
                let pdf = format!("{stem}.pdf");
                paths.extend(TEX_OUTPUT_DIRS.map(|output| join(output, &pdf)));
                paths.push(pdf);
            }
            for path in paths {
                if !reserved.contains(&path) {
                    found.extend(self.lookup(folder, &path).await?);
                }
            }
            if folder == limit || folder.is_empty() {
                break;
            }
            let (parent, subdir) = folder.rsplit_once('/').unwrap_or(("", folder));
            ensure!(parent.len() >= limit.len());
            folder = parent;
            source = join(subdir, &source);
        }
        Ok(found)
    }
}

pub(super) async fn discover(address: SocketAddr, source: &DocumentFile) -> Result<Match> {
    let owner = &source.locator;
    let path = &owner.relative_path;
    let native = owner.root_id == ENVIRONMENT_DOCUMENT_ROOT;
    ensure!(if native {
        is_environment_path(path)
    } else {
        local(path)
    });
    let mut dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    if native && (dir.is_empty() || dir.ends_with(':')) {
        dir = &path[..dir.len() + 1];
    }
    let limit = boundary(address, owner, dir).await;
    let mut listings = Listings {
        cached: HashMap::new(),
        read: async |dir: &str| {
            if native {
                list_environment_files(address, &owner.toryo_id, dir).await
            } else {
                list_folder(address, &owner.toryo_id, dir).await
            }
        },
    };
    let checked = async |entry: &FileEntry| -> Result<DocumentFile> {
        let id = entry.document_id.as_ref().context("Unregistered file")?;
        ensure!(id != &source.id);
        let file = DocumentFile {
            id: id.clone(),
            locator: DocumentLocator {
                relative_path: entry.relative_path.clone(),
                ..owner.clone()
            },
        };
        file.verify_locator(address).await?;
        Ok(file)
    };
    let candidates = listings
        .candidates(source, dir, &limit, async |entry: &FileEntry| {
            let config = checked(entry).await?.read_text(address).await?;
            Ok(toml::from_str(&config.text)?)
        })
        .await?;
    match candidates.as_slice() {
        [] => Ok(Match::Missing),
        [entry] => Ok(Match::Found(checked(entry).await?)),
        _ => Ok(Match::Ambiguous),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Model the exact, non-recursive directory replies returned by Files.
    fn search(source: &str, limit: &str, paths: &[&str], config: &str) -> Result<Vec<String>> {
        let file = DocumentFile {
            id: source.into(),
            locator: DocumentLocator {
                toryo_id: "host".into(),
                root_id: if is_environment_path(source) {
                    ENVIRONMENT_DOCUMENT_ROOT
                } else {
                    "project"
                }
                .into(),
                relative_path: source.into(),
            },
        };
        let mut listings = Listings {
            cached: HashMap::new(),
            read: async |dir: &str| {
                assert!(dir.starts_with(limit));
                let prefix = join(dir, "");
                let mut rows = Vec::<FileEntry>::new();
                for path in std::iter::once(source).chain(paths.iter().copied()) {
                    let Some(rest) = path.strip_prefix(&prefix) else {
                        continue;
                    };
                    let name = rest.split('/').next().unwrap();
                    if rows.iter().any(|e| e.name == name) {
                        continue;
                    }
                    rows.push(FileEntry {
                        name: name.into(),
                        relative_path: join(dir, name),
                        document_id: (rest == name).then(|| path.into()),
                        is_directory: rest != name,
                        size: None,
                        modified: None,
                    });
                }
                Ok(rows)
            },
        };
        let dir = source.rsplit_once('/').map_or("", |(dir, _)| dir);
        let entries = smol::block_on(listings.candidates(
            &file,
            dir,
            limit,
            async |_: &FileEntry| Ok(toml::from_str(config)?),
        ))?;
        Ok(entries.into_iter().map(|e| e.relative_path).collect())
    }

    #[test]
    fn finds_only_the_matching_output_without_requiring_synctex() -> Result<()> {
        for (base, limit) in [
            ("papers/one", ""),
            ("/lab/one", "/lab/one"),
            ("D:/lab/one", "D:/lab"),
        ] {
            let source = join(base, "main.tex");
            for name in [
                "main.pdf",
                "out/main.pdf",
                "output/main.pdf",
                "build/main.pdf",
                "build/entries/main.pdf",
            ] {
                let output = join(base, name);
                assert_eq!(
                    search(&source, limit, &[&output, "other/main.pdf", "main.pdf"], "")?,
                    [output]
                );
            }
        }
        assert!(search("main.tex", "", &["other/main.pdf", "output/other.pdf"], "")?.is_empty());
        assert_eq!(
            search("main.tex", "", &["main.pdf", "output/main.pdf"], "")?.len(),
            2
        );
        Ok(())
    }

    #[test]
    fn configured_output_must_belong_to_this_exact_manuscript() -> Result<()> {
        let outputs = [
            "deck.toml",
            "build/main.pdf",
            "release/final.pdf",
            "one/main.pdf",
        ];
        let config = "outputs = ['release/final.pdf']\n[build]\ntex_root = 'one/main.tex'";
        assert_eq!(
            search("one/main.tex", "", &outputs, config)?,
            ["release/final.pdf"]
        );
        assert!(search("main.tex", "", &outputs, config)?.is_empty());
        assert_eq!(
            search(
                "one/main.tex",
                "",
                &outputs,
                "[build]\ntex_root='one/main.tex'"
            )?,
            ["build/main.pdf"]
        );
        assert!(search("one/main.tex", "", &["deck.toml", "one/main.pdf"], config)?.is_empty());
        let config = "[[build.entries]]\ntex_root='one/main.tex'\n[[build.entries]]\ntex_root='two/main.tex'";
        let paths = [
            "deck.toml",
            "build/entries/one/main.pdf",
            "build/entries/two/main.pdf",
        ];
        assert_eq!(
            search("one/main.tex", "", &paths, config)?,
            ["build/entries/one/main.pdf"]
        );
        assert!(search("main.tex", "", &["deck.toml"], "outputs=['../main.pdf']").is_err());
        assert!(search(
            "/lab/one/main.tex",
            "/lab/one",
            &["/lab/build/entries/one/main.pdf"],
            ""
        )?
        .is_empty());
        Ok(())
    }
}
