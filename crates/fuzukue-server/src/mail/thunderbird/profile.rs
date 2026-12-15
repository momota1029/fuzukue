use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{open, Mode};

use anyhow::{ensure, Context, Result};

const MAX_INI: u64 = 1024 * 1024;

pub(super) fn roots(home: &Path, flatpak: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".thunderbird"),
        home.join(".mozilla/thunderbird"),
        home.join("snap/thunderbird/common/.thunderbird"),
        home.join("snap/thunderbird/current/.thunderbird"),
        flatpak.join(".thunderbird"),
        flatpak.join("config/thunderbird"),
        flatpak.join("config/.thunderbird"),
        flatpak.join("data/thunderbird"),
        home.join("Library/Thunderbird"),
    ]
}

pub(super) fn discovery_roots() -> Result<Vec<PathBuf>> {
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME が未設定")?);
    Ok(roots(&home, &home.join(".var/app/org.mozilla.Thunderbird")))
}

pub(super) fn profiles(root: &Path) -> Result<Vec<PathBuf>> {
    ensure!(super::absolute_path(root), "Thunderbird の設定ディレクトリーは絶対パスで指定する");
    let input: fs::File = match open(root.join("profiles.ini"), super::ENTRY, Mode::empty()) {
        Ok(file) => file.into(),
        Err(rustix::io::Errno::NOENT) => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    ensure!(input.metadata()?.is_file(), "profiles.ini は通常ファイルが必要");
    let mut text = String::new();
    input.take(MAX_INI + 1).read_to_string(&mut text)?;
    ensure!(text.len() as u64 <= MAX_INI, "profiles.ini が大きすぎる");
    let mut result = BTreeSet::new();
    let mut fields = BTreeMap::new();
    let mut profile = false;
    for line in text.trim_start_matches('\u{feff}').lines().chain(["[]"]) {
        let line = line.trim();
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if profile {
                if let Some(&path) = fields.get("Path") {
                    let path = profile_path(root, path, fields.get("IsRelative").copied());
                    if let Some(path) = path.filter(|path| path.is_dir()) {
                        result.insert(fs::canonicalize(path)?);
                    }
                }
            }
            fields.clear();
            profile = section.strip_prefix("Profile")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()));
        } else if profile {
            if let Some((key, value)) = line.split_once('=') {
                fields.insert(key.trim(), value.trim());
            }
        }
    }
    Ok(result.into_iter().collect())
}

fn profile_path(root: &Path, value: &str, relative: Option<&str>) -> Option<PathBuf> {
    match relative {
        Some("1") => {
            let path = PathBuf::from(value.replace('\\', "/"));
            super::relative_path(&path).then(|| root.join(path))
        }
        Some("0") => {
            let path = PathBuf::from(value);
            if super::absolute_path(&path) {
                return Some(path);
            }
            // WSL can discover a Windows absolute entry when profiles.ini lives
            // under a standard /mnt/<drive>/ automount.
            let mounts = Path::new("/mnt");
            let mut parts = root.strip_prefix(mounts).ok()?.components();
            let Component::Normal(drive) = parts.next()? else { return None };
            if drive.as_encoded_bytes().len() != 1 || !drive.as_encoded_bytes()[0].is_ascii_alphabetic() {
                return None;
            }
            let (drive, path) = value.split_once(':')?;
            let drive = drive.as_bytes();
            if drive.len() != 1 || !drive[0].is_ascii_alphabetic() {
                return None;
            }
            let path = path.replace('\\', "/");
            let path = Path::new(path.strip_prefix('/')?);
            super::relative_path(path)
                .then(|| mounts.join(char::from(drive[0].to_ascii_lowercase()).to_string()).join(path))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_only_profile_sections_from_explicit_synthetic_root() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = fs::canonicalize(temp.path())?;
        let path = root.join("Profiles/a.default");
        fs::create_dir_all(&path)?;
        fs::write(root.join("profiles.ini"),
            "[Install0]\nPath=Profiles/unused\nIsRelative=1\n[Profile0]\nPath=Profiles\\a.default\nIsRelative=1\n\
             [Profile1]\nIsRelative=1\nPath=../outside\n")?;
        assert_eq!(profiles(&root)?, vec![path]);
        assert_eq!(
            profile_path(Path::new("/mnt/c/Users/Fixture/AppData/Roaming/Thunderbird"),
                r"D:\mail\example", Some("0")),
            Some(PathBuf::from("/mnt/d/mail/example"))
        );
        let home = Path::new("/home/fixture");
        let layouts = roots(home, &home.join(".var/app/org.mozilla.Thunderbird"));
        assert!(layouts.contains(&home.join("snap/thunderbird/common/.thunderbird")));
        assert!(layouts.contains(&home.join(".var/app/org.mozilla.Thunderbird/.thunderbird")));
        assert!(layouts.contains(&home.join("Library/Thunderbird")));
        Ok(())
    }
}
