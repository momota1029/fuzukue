//! Local filesystem work. All callers run on the blocking pool.
use anyhow::{ensure, Context as _, Result};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Debug, PartialEq, Eq)]
struct Version {
    bytes: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
}

fn version(path: &Path) -> Result<Option<Version>> {
    let info = match fs::symlink_metadata(path) {
        Ok(info) => info,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(info.is_file(), "通常のファイルを指定してください。");
    ensure!(
        !info.permissions().readonly(),
        "読み取り専用のファイルです。"
    );
    Ok(Some(Version {
        bytes: info.len(),
        modified: info.modified()?,
        created: info.created().ok(),
    }))
}

#[derive(Debug)]
pub struct Choice {
    pub path: PathBuf,
    previous: Option<Version>,
}

impl Choice {
    pub fn exists(&self) -> bool {
        self.previous.is_some()
    }

    /// Never silently replace a file created during typesetting. If the user
    /// confirmed an overwrite, check the observed version again before rename.
    pub fn persist(self, temp: tempfile::NamedTempFile) -> Result<()> {
        if self.exists() {
            ensure!(
                version(&self.path)? == self.previous,
                "保存先のファイルが変更されました。もう一度選んでください。"
            );
            temp.persist(self.path)?;
        } else {
            temp.persist_noclobber(self.path)?;
        }
        Ok(())
    }
}

pub(super) enum Target {
    Folder(PathBuf),
    File(Choice),
}

pub(super) fn resolve(base: &Path, value: &str) -> Result<PathBuf> {
    ensure!(
        !value.trim().is_empty() && !value.chars().any(char::is_control),
        "パスを入力してください。"
    );
    let path = Path::new(value);
    if let Ok(rest) = path.strip_prefix("~") {
        return Ok(dirs::home_dir()
            .context("ホームが見つかりません。")?
            .join(rest));
    }
    #[cfg(windows)]
    if value.len() == 2 && value.as_bytes()[0].is_ascii_alphabetic() && value.ends_with(':') {
        return Ok(PathBuf::from(format!("{value}\\")));
    }
    let path = base.join(path);
    ensure!(path.is_absolute(), "フォルダの絶対パスを指定してください。");
    Ok(path)
}

pub(super) fn inspect(mut path: PathBuf, extension: Option<&str>) -> Result<Target> {
    match fs::metadata(&path) {
        Ok(meta) if meta.is_dir() => return Ok(Target::Folder(path)),
        Ok(meta) => ensure!(meta.is_file(), "通常のファイルを選んでください。"),
        Err(err) if extension.is_some() && err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    let mut previous = None;
    if let Some(ext) = extension {
        let leaf = path
            .file_name()
            .and_then(|n| n.to_str())
            .context("ファイル名を入力してください。")?;
        ensure!(
            !leaf.ends_with(['.', ' ']) && !leaf.trim().is_empty(),
            "ファイル名の末尾を確認してください。"
        );
        #[cfg(windows)]
        ensure!(
            !leaf.contains([':', '<', '>', '"', '|', '?', '*']),
            "ファイル名に使えない文字があります。"
        );
        if path.extension().is_none() {
            path.set_extension(ext);
        }
        ensure!(
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(ext)),
            "保存先に .{ext} を指定してください。"
        );
        let parent = path.parent().context("保存先のフォルダが必要です。")?;
        ensure!(parent.is_dir(), "保存先のフォルダが見つかりません。");
        previous = version(&path)?;
    }
    Ok(Target::File(Choice { path, previous }))
}

pub(super) struct Entry {
    pub name: String,
    pub folder: bool,
}

pub(super) struct Listing {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
}

pub(super) fn listing(
    dir: PathBuf,
    extension: Option<&str>,
    all: bool,
    cancelled: impl Fn() -> bool,
) -> Result<Listing> {
    #[cfg(windows)]
    let dir = std::path::absolute(dir)?;
    #[cfg(not(windows))]
    let dir = dir.canonicalize()?;
    ensure!(
        dir.to_str().is_some(),
        "このフォルダのパスを表示できません。"
    );
    let mut entries = Vec::new();
    for entry in fs::read_dir(&dir)? {
        if cancelled() {
            break;
        }
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.chars().any(char::is_control) {
            continue;
        }
        let Ok(ty) = entry.file_type() else { continue };
        let folder = ty.is_dir() || (ty.is_symlink() && entry.path().is_dir());
        if !folder {
            if !ty.is_file() && !ty.is_symlink() {
                continue;
            }
            if !all {
                let ext = Path::new(&name)
                    .extension()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let matches = match extension {
                    Some(format) => ext == format,
                    None => matches!(
                        ext.to_str(),
                        Some(
                            "txt"
                                | "pdf"
                                | "md"
                                | "yu"
                                | "bib"
                                | "tex"
                                | "csv"
                                | "tsv"
                                | "toml"
                                | "json"
                                | "yaml"
                                | "yml"
                                | "rst"
                                | "log"
                        )
                    ),
                };
                if !matches {
                    continue;
                }
            }
        }
        entries.push(Entry { name, folder });
    }
    entries.sort_by_cached_key(|e| (!e.folder, e.name.to_lowercase()));
    Ok(Listing { dir, entries })
}

pub(super) fn places() -> Vec<(String, PathBuf)> {
    let mut places = Vec::new();
    for (label, dir) in [
        ("ホーム", dirs::home_dir()),
        ("デスクトップ", dirs::desktop_dir()),
        ("ドキュメント", dirs::document_dir()),
        ("ダウンロード", dirs::download_dir()),
    ] {
        if let Some(path) = dir {
            places.push((label.to_owned(), path))
        }
    }
    #[cfg(windows)]
    {
        // As in expos, enumerate letters without probing sleepy or remote drives.
        // SAFETY: GetLogicalDrives has no arguments or preconditions.
        let mask = unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() };
        for i in 0..26 {
            if (mask & (1u32 << i)) != 0 {
                let letter = (b'A' + i) as char;
                places.push((format!("{letter}:"), PathBuf::from(format!("{letter}:\\"))));
            }
        }
    }
    #[cfg(not(windows))]
    places.push(("ルート /".to_owned(), PathBuf::from("/")));
    places
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::{tempdir, NamedTempFile};

    fn save_path(path: &Path) -> Result<Choice> {
        let Target::File(choice) = inspect(path.to_owned(), Some("pdf"))? else {
            anyhow::bail!("expected output file")
        };
        Ok(choice)
    }

    #[test]
    fn browse_direct_path_and_filter_by_use() -> Result<()> {
        let dir = tempdir()?;
        let base = dir.path();
        let folder = base.join("章 1");
        fs::create_dir(&folder)?;
        for name in ["b.PDF", "a.txt", "raw.bin", "Z.tex"] {
            fs::write(base.join(name), "text")?;
        }
        let names = |ext, all| -> Result<Vec<_>> {
            let list = listing(base.to_owned(), ext, all, || false)?;
            Ok(list.entries.into_iter().map(|e| e.name).collect())
        };
        assert_eq!(names(None, false)?, ["章 1", "a.txt", "b.PDF", "Z.tex"]);
        assert_eq!(names(Some("pdf"), false)?, ["章 1", "b.PDF"]);
        assert_eq!(names(None, true)?.len(), 5);
        let cancelled = listing(base.to_owned(), None, true, || true)?;
        assert!(cancelled.entries.is_empty());
        let Target::Folder(dir) = inspect(resolve(base, "章 1")?, None)? else {
            panic!()
        };
        assert_eq!(dir, folder);
        let input = base.join("a.txt");
        let Target::File(open) = inspect(resolve(&dir, input.to_str().unwrap())?, None)? else {
            panic!()
        };
        assert_eq!(open.path, input);
        assert!(inspect(base.join("missing"), None).is_err());
        assert!(resolve(base, "  ").is_err());
        assert!(resolve(base, "a\nb").is_err());
        Ok(())
    }

    #[test]
    fn confirm_resolved_extension_then_recheck_before_rename() -> Result<()> {
        let dir = tempdir()?;
        let plain = dir.path().join("測量");
        let pdf = plain.with_extension("pdf");
        let temp = || -> Result<NamedTempFile> {
            let mut tmp = NamedTempFile::new_in(dir.path())?;
            tmp.write_all(b"export")?;
            Ok(tmp)
        };
        let fresh = save_path(&plain)?;
        assert_eq!(fresh.path, pdf);
        assert!(!fresh.exists());
        fs::write(&pdf, b"created during export")?;
        assert!(fresh.persist(temp()?).is_err());
        assert_eq!(fs::read(&pdf)?, b"created during export");

        let cancelled = save_path(&plain)?;
        assert!(cancelled.exists());
        drop(cancelled);
        assert_eq!(fs::read(&pdf)?, b"created during export");
        let changed = save_path(&plain)?;
        fs::write(&pdf, b"newer")?;
        assert!(changed.persist(temp()?).is_err());
        assert_eq!(fs::read(&pdf)?, b"newer");
        let confirmed = save_path(&plain)?;
        assert!(confirmed.exists());
        confirmed.persist(temp()?)?;
        assert_eq!(fs::read(&pdf)?, b"export");
        assert!(save_path(&plain.with_extension("yu")).is_err());
        assert!(save_path(&dir.path().join("empty.")).is_err());
        assert!(save_path(&dir.path().join("missing/item")).is_err());
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn symbolic_links_cannot_be_overwrite_targets() -> Result<()> {
        let dir = tempdir()?;
        let original = dir.path().join("real.pdf");
        let link = dir.path().join("link.pdf");
        fs::write(&original, b"source")?;
        std::os::unix::fs::symlink(&original, &link)?;
        assert!(save_path(&link).is_err());
        assert_eq!(fs::read(&original)?, b"source");
        Ok(())
    }
}
