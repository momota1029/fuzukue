//! Opt-in slide attachments for standalone native export. Resolve literal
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
        || clean
            .split('/')
            .any(|x| !super::project_component(x) || x.eq_ignore_ascii_case("reference"))
    {
        return vec![];
    }
    let mut names = vec![clean];
    // A paper folder is sometimes selected as the root after the author
    // wrote a path relative to a parent folder.
    if let Some((_, after)) = clean.split_once(&format!("/{root}/")) {
        names.push(after)
    }
    names
}

impl Book {
    pub(super) fn load_media(&mut self, project: &Project, entry: &str) -> Result<()> {
        let doc = self.document(false)?;
        if !doc.slides {
            return Ok(());
        }
        let dirs = paths(&self.tex);
        let base = entry.rsplit_once('/').map_or("", |p| &entry[..=p.0.len()]);
        let root = project
            .root
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let mut total = 0;
        let mut attempts = 0;
        for raw in doc.pending {
            let Some(t) = raw.strip_prefix(r"\includegraphics") else {
                continue;
            };
            if self.media.names.contains_key(&raw) {
                continue;
            }
            let Some((name, "")) = group(option(t).map_or(t, |p| p.1)) else {
                continue;
            };
            let ext = name
                .rsplit_once('.')
                .map_or("", |p| p.1)
                .to_ascii_lowercase();
            if !matches!(ext.as_str(), "png" | "jpeg" | "jpg") {
                continue;
            }
            'file: for path in candidates(root, name) {
                for dir in &dirs {
                    attempts += 1;
                    ensure!(attempts <= 256, "画像の探索回数が上限を超えました");
                    let input = format!("{base}{dir}{path}");
                    let Ok(bytes) = project.read_bytes(&input, false) else {
                        continue;
                    };
                    if !(ext == "png" && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                        || ext != "png" && bytes.starts_with(&[255, 216, 255]))
                    {
                        continue;
                    }
                    total += bytes.len();
                    ensure!(
                        self.media.files.len() < 32 && total <= 32 * 1024 * 1024,
                        "画像は32点、合計32 MiBまでです"
                    );
                    let output = format!("figure-{}.{}", self.media.files.len() + 1, ext);
                    self.media.names.insert(raw.clone(), output.clone());
                    self.media
                        .digests
                        .insert(input, format!("{:x}", Sha256::digest(&bytes)));
                    self.media.files.insert(output, bytes);
                    break 'file;
                }
            }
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
