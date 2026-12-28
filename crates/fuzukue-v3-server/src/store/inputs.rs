//! Keep ordinary sidecar sets intact. In a large library the input
//! budget belongs to one manuscript and its chapters, not the directory.
use anyhow::{ensure, Result};
use fuzukue_v3::Files;
use std::{collections::BTreeSet, fs, path::Path};

const MAX_INPUTS: usize = 4 * 1024 * 1024;
const MAX_FILES: usize = 256;

#[derive(Default)]
pub(super) struct Candidates {
    names: BTreeSet<String>,
    bytes: usize,
}

impl Candidates {
    pub(super) fn add(&mut self, name: String, len: u64) {
        if len <= MAX_INPUTS as u64 {
            self.bytes = self.bytes.saturating_add(len as usize);
            self.names.insert(name);
        }
    }

    // Look up only names already admitted by Store::inputs. Text in a
    // manuscript can never supply an arbitrary filesystem path.
    fn references<'a>(&'a self, source: &str, pending: &mut BTreeSet<&'a str>) {
        let mut include = |name: &str| {
            if let Some(local) = self.names.get(name) {
                pending.insert(local.as_str());
            }
        };
        for name in source.split('"') {
            if name.len() <= 180 && name.contains('.') {
                include(name);
            }
        }
        // mod chapter; / use mod chapter::* / \embed mod chapter
        let mut module = false;
        for word in source.split(|c: char| !c.is_alphanumeric() && c != '_') {
            if word.is_empty() {
                continue;
            }
            if module && word.len() <= 177 {
                include(&format!("{word}.yu"));
            }
            module = word == "mod";
        }
    }

    pub(super) fn load(self, dir: &Path, source: &str, out: &mut Files) -> Result<()> {
        let selective = self.bytes > MAX_INPUTS || self.names.len() + out.len() > MAX_FILES;
        let mut pending = BTreeSet::new();
        if selective {
            self.references(source, &mut pending);
        } else {
            pending.extend(self.names.iter().map(String::as_str));
        }
        let mut seen = BTreeSet::new();
        let mut total = 0;
        while let Some(name) = pending.pop_first() {
            if !seen.insert(name) {
                continue;
            }
            let path = dir.join(name);
            let meta = path.symlink_metadata()?;
            if !meta.is_file() || meta.len() > MAX_INPUTS as u64 {
                continue;
            }
            // Non-UTF-8 notes remain available as raw materials. A missing
            // required resource is diagnosed by the compositor as before.
            let text = match fs::read_to_string(path) {
                Err(e) if e.kind() == std::io::ErrorKind::InvalidData => continue,
                result => result?,
            };
            total += text.len();
            ensure!(
                total <= MAX_INPUTS && out.len() < MAX_FILES,
                "組版用ファイルが多すぎます"
            );
            if selective && name.ends_with(".yu") {
                self.references(&text, &mut pending);
            }
            out.insert(name.to_owned(), text);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_library_follows_chapters_and_resources_but_keeps_the_limit() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let mut inputs = Candidates::default();
        for (name, text) in [
            ("章.yu", r#"use mod data_2::*"#),
            ("data_2.yu", r#"mod 章; \bibliography("資料 A.bib")"#),
            ("資料 A.bib", "@misc{A}"),
            ("unused.txt", "unused"),
        ] {
            fs::write(dir.join(name), text).unwrap();
            inputs.add(name.into(), text.len() as u64);
        }
        // No read of the unrelated large file, even if removed during sync.
        inputs.add("unrelated.yu".into(), MAX_INPUTS as u64);
        let mut files = Files::new();
        inputs
            .load(dir, r#"\embed mod 章 "../secret.txt""#, &mut files)
            .unwrap();
        assert_eq!(files.len(), 3);
        assert_eq!(files["資料 A.bib"], "@misc{A}");

        let mut inputs = Candidates::default();
        let mut source = String::new();
        for i in 0..=MAX_FILES {
            let name = format!("n{i}.yu");
            fs::write(dir.join(&name), "").unwrap();
            inputs.add(name, 0);
            source.push_str(&format!("mod n{i};\n"));
        }
        assert!(inputs.load(dir, &source, &mut Files::new()).is_err());
    }
}
