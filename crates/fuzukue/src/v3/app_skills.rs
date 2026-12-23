//! Markdown belongs to fuzukue-apps. A developer may explicitly select a
//! trusted checkout. Otherwise accepted edits live in the desktop profile.
use super::{catalog::Origin, starter::UPSTREAM};
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{
    skills::{self, Skill, Skills},
    stamp,
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

fn packaged() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let bin = exe.parent()?;
    if cfg!(windows) {
        Some(bin.join("data"))
    } else if cfg!(target_os = "macos") {
        Some(bin.parent()?.join("Resources"))
    } else if bin.ends_with("linux") {
        Some(bin.parent()?.to_owned())
    } else {
        None
    }
}

fn regular(path: &Path, limit: usize) -> Result<Option<String>> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        meta => meta?,
    };
    ensure!(
        meta.is_file() && meta.len() <= limit as u64,
        "{}",
        path.display()
    );
    let text = fs::read_to_string(path)?.replace("\r\n", "\n");
    ensure!(
        text.len() <= limit && !text.trim().is_empty() && !text.contains('\0'),
        "{}",
        path.display()
    );
    Ok(Some(text))
}

pub fn local_app(root: &Path, app: &str) -> Result<Option<String>> {
    if Skill::for_app(app).is_none() {
        return Ok(None);
    }
    regular(&root.join(format!("{app}.yu")), super::catalog::MAX_APP)
}

fn skill_file(root: &Path, key: Skill, create: bool) -> Result<PathBuf> {
    let file = root.join(key.path());
    for path in [root.join("skills"), file.parent().unwrap().to_path_buf()] {
        if create && !path.exists() {
            fs::create_dir_all(&path)?;
        }
        match path.symlink_metadata() {
            Ok(meta) => ensure!(meta.is_dir(), "{}", path.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !create => break,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(file)
}
pub(super) fn read(root: &Path, key: Skill) -> Result<Option<String>> {
    let value = regular(&skill_file(root, key, false)?, skills::LIMIT)?;
    if let Some(ref text) = value {
        key.validate(text)?;
    }
    Ok(value)
}

fn snapshot(profile: &Path, commit: &str) -> PathBuf {
    profile.join(format!("starter-skills-{commit}.json"))
}

pub fn save_published(profile: &Path, commit: &str, sources: &Skills) -> Result<()> {
    ensure!(sources.len() == skills::ALL.len(), "Incomplete app skills");
    for (&key, text) in sources {
        key.validate(text)?;
    }
    let mut file = tempfile::NamedTempFile::new_in(profile)?;
    serde_json::to_writer(&mut file, sources)?;
    file.as_file().sync_all()?;
    file.persist(snapshot(profile, commit))?;
    Ok(())
}

pub fn published(profile: &Path, key: Skill, origin: Option<&Origin>) -> Result<Option<String>> {
    if let Some(link) = origin.filter(|o| o.slug == UPSTREAM) {
        link.validate()?;
        if let Some(data) = regular(&snapshot(profile, &link.commit), 1024 * 1024)? {
            let mut set: Skills = serde_json::from_str(&data)?;
            let source = set.remove(&key).context("Missing SKILL.md")?;
            key.validate(&source)?;
            return Ok(Some(source));
        }
    }
    if let Some(root) = packaged() {
        return read(&root, key);
    }
    Ok(None)
}

pub fn effective(profile: &Path, key: Skill, origin: Option<&Origin>) -> Result<Option<String>> {
    if let Some(root) = super::local_apps::selected(profile) {
        if let Some(source) = read(&root, key)? {
            return Ok(Some(source));
        }
    }
    if let Some(edited) = read(profile, key)? {
        return Ok(Some(edited));
    }
    published(profile, key, origin)
}

pub fn request(
    profile: &Path,
    app: &str,
    message: &str,
    origin: Option<&Origin>,
) -> Result<Skills> {
    let mut result = Skills::new();
    for key in skills::targets(app, message) {
        if let Some(value) = effective(profile, key, origin)? {
            result.insert(key, value);
        }
    }
    Ok(result)
}

pub fn approve(
    profile: &Path,
    key: Skill,
    origin: Option<&Origin>,
    base: &str,
    source: &str,
) -> Result<()> {
    let checkout = super::local_apps::selected(profile);
    let root = checkout.as_deref().unwrap_or(profile);
    key.validate(source)?;
    let _lock = super::local_apps::lock(profile)?;
    ensure!(
        root.is_dir() && super::local_apps::selected(profile) == checkout,
        tr!("v3-skill-stale")
    );
    let previous = read(root, key)?;
    let old = effective(profile, key, origin)?.context(tr!("v3-skill-stale"))?;
    ensure!(stamp(&old) == base, tr!("v3-skill-stale"));
    let path = skill_file(root, key, true)?;
    let mut pending = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    pending.write_all(source.as_bytes())?;
    pending.as_file().sync_all()?;
    ensure!(
        super::local_apps::selected(profile) == checkout
            && read(root, key)? == previous
            && effective(profile, key, origin)?.as_deref() == Some(old.as_str()),
        tr!("v3-skill-stale")
    );
    if checkout.is_none() && published(profile, key, origin)?.as_deref() == Some(source) {
        if previous.is_some() {
            fs::remove_file(&path)?;
        }
    } else if previous.is_none() {
        pending.persist_noclobber(path)?;
    } else {
        pending.persist(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_new_local_skill_shadows_the_profile_only_while_selected() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let dir = profile.path();
        let local = tempfile::tempdir()?;
        let key = Skill::Research;
        let old = "---\nname: v3-research\ndescription: Test fixture\n---\nExample\n";
        let new = old.replace("Example", "Local");
        fs::write(skill_file(dir, key, true)?, old)?;
        super::super::local_apps::remember(dir, Some(local.path()))?;
        approve(dir, key, None, &stamp(old), &new)?;
        assert_eq!(read(dir, key)?.as_deref(), Some(old));
        assert_eq!(effective(dir, key, None)?.as_deref(), Some(new.as_str()));
        assert!(approve(dir, key, None, &stamp(old), old).is_err());
        super::super::local_apps::remember(dir, None)?;
        assert_eq!(effective(dir, key, None)?.as_deref(), Some(old));
        assert_eq!(read(local.path(), key)?.as_deref(), Some(new.as_str()));
        Ok(())
    }

    #[test]
    fn scoped_files_and_revision_checks() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let key = Skill::Research;
        let sample = "---\nname: v3-research\ndescription: Test fixture\n---\nExample\n";
        let file = skill_file(dir, key, true)?;
        fs::write(&file, sample)?;
        assert_eq!(read(dir, key)?.as_deref(), Some(sample));
        assert!(read(dir, Skill::Writing)?.is_none());
        assert!(Skill::Common.validate(sample).is_err());
        assert!(local_app(dir, "../other")?.is_none());
        #[cfg(unix)]
        {
            fs::remove_file(&file)?;
            std::os::unix::fs::symlink(dir.join("source"), &file)?;
            assert!(read(dir, key).is_err());
        }
        Ok(())
    }
}
