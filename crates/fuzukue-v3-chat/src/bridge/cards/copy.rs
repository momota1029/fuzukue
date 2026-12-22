//! An explicit local CLI operation, never a chat tool. Copy regular source
//! data into a fresh directory. No Git, shell, build or evidence commands.
use super::{under, Map, Project};
use crate::bridge::{plain, project_component};
use anyhow::{ensure, Context, Result};
use fuzukue_v3::stamp;
use std::{fs, io::Write, path::Path};

fn directory(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    Ok(())
}

fn write_new(root: &Path, rel: &str, data: &[u8]) -> Result<()> {
    let (dirs, name) = rel.rsplit_once('/').unwrap_or(("", rel));
    let mut dir = root.to_owned();
    if !dirs.is_empty() {
        for part in dirs.split('/') {
            ensure!(project_component(part), "Invalid card directory");
            dir.push(part);
            if !dir.try_exists()? {
                directory(&dir)?;
            }
            let meta = dir.symlink_metadata()?;
            ensure!(
                meta.is_dir() && plain(&meta) && dir.canonicalize()? == dir,
                "Unexpected copy directory"
            );
        }
    }
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(dir.join(name))?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

impl Project {
    fn card_sources(&self) -> Result<(usize, usize, Map<String, String>)> {
        let decks = self.decks()?;
        ensure!(!decks.is_empty(), "執筆用の cards/ が見つかりません");
        let mut files = Map::new();
        let mut count = 0;
        let mut bytes = 0;
        for deck in &decks {
            let loaded = self.load_deck(deck, None)?;
            ensure!(
                !loaded.rows.is_empty(),
                "空のカードフォルダがあります ({deck})"
            );
            let mut paths = vec![];
            for name in [
                "harness.toml",
                "structure.yaml",
                "story.md",
                "vocab.toml",
                "style.toml",
                "preamble.tex",
                "macros.tex",
            ] {
                if self.marker(deck, name)? {
                    paths.push(under(deck, name));
                }
            }
            count += loaded.rows.len();
            for row in loaded.rows {
                paths.push(row.path);
            }
            for path in paths {
                let data = self.read_bytes(&path, false)?;
                bytes += data.len();
                ensure!(bytes <= 256 * 1024 * 1024, "コピーは合計 256 MiB までです");
                files.insert(path, stamp(&data));
            }
        }
        Ok((decks.len(), count, files))
    }

    /// Both input and output paths come from the operator. No file named by
    /// a YAML/TOML field is opened. The source may itself be a checkout.
    pub fn copy_cards(source: &Path, destination: &Path) -> Result<(usize, usize)> {
        let source = source.canonicalize()?;
        let name = destination
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| project_component(s))
            .context("新規コピー先の名前を指定してください")?;
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .canonicalize()?;
        ensure!(
            !parent.starts_with(&source),
            "元のフォルダの外を指定してください"
        );
        for dir in parent.ancestors() {
            let git = dir.join(".git");
            ensure!(
                !git.try_exists()? && git.symlink_metadata().is_err(),
                "Git 管理外の新規フォルダを指定してください"
            );
        }
        let dest = parent.join(name);
        ensure!(!dest.try_exists()?, "コピー先はすでに存在します");
        let project = |root: std::path::PathBuf| Self {
            private: root.join(".git"),
            root,
            label: "cards".into(),
            library: None,
        };
        let original = project(source);
        let (decks, count, manifest) = original.card_sources()?;
        directory(&dest)?;
        ensure!(dest.canonicalize()? == dest, "コピー先が変わりました");
        let copy = project(dest.clone());
        for (path, hash) in &manifest {
            let bytes = original.read_bytes(path, false)?;
            ensure!(
                &stamp(&bytes) == hash,
                "コピー中に原稿が変わりました ({path})"
            );
            write_new(&dest, path, &bytes)?;
        }
        // Re-enumerate and parse both sets. Detect added/removed cards and
        // metadata changes as well as a partial or concurrent copy.
        for dir in [&copy, &original] {
            let (d, c, m) = dir.card_sources()?;
            ensure!(
                d == decks && c == count && m == manifest,
                "コピーを検証できません。別の新規フォルダでやり直してください"
            );
        }
        let record = serde_json::json!({"format":"fuzukue-card-copy","version":1,"manuscripts":decks,"cards":count,"sha256":manifest});
        write_new(
            &dest,
            ".fuzukue-card-copy.json",
            &serde_json::to_vec_pretty(&record)?,
        )?;
        Ok((decks, count))
    }
}
