//! The desktop explicitly chooses a working copy. The server never picks
//! this directory and no repository is created, fetched or published here.
use super::{app_skills, roots, Application, Desk, STARTERS};
use anyhow::{ensure, Context as _, Result};
use fuzukue_v3::{skills, stamp};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const FILE: &str = "local-apps.json";

pub(super) fn selected(profile: &Path) -> Option<PathBuf> {
    match fs::read(profile.join(FILE)) {
        Ok(bytes) => serde_json::from_slice::<Option<PathBuf>>(&bytes)
            .ok()
            .flatten()
            .filter(|p| p.is_absolute()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::env::var_os("FUZUKUE_APPS_DIR")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
        Err(_) => None,
    }
}

pub(super) fn lock(profile: &Path) -> Result<fs::File> {
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(profile.join("app-skills.lock"))?;
    lock.lock()?;
    Ok(lock)
}

pub(super) fn remember(profile: &Path, root: Option<&Path>) -> Result<()> {
    let _lock = lock(profile)?;
    let mut pending = tempfile::NamedTempFile::new_in(profile)?;
    serde_json::to_writer(&mut pending, &root)?;
    pending.as_file().sync_all()?;
    pending.persist(profile.join(FILE))?;
    Ok(())
}

pub(super) fn validate(root: &Path) -> Result<()> {
    ensure!(root.is_absolute() && root.is_dir(), tr!("v3-apps-invalid"));
    let mut found = false;
    for (key, _, _) in STARTERS {
        found |= app_skills::local_app(root, key)?.is_some();
    }
    ensure!(found, tr!("v3-apps-invalid"));
    for key in skills::ALL {
        app_skills::read(root, key)?;
    }
    Ok(())
}

pub(super) fn scratch(profile: &Path) -> PathBuf {
    profile.join("fuzukue-apps")
}

pub(super) fn prepare(profile: &Path, apps: &[Application]) -> Result<PathBuf> {
    let root = scratch(profile);
    if root.try_exists()? {
        validate(&root)?;
        return Ok(root);
    }
    // Assemble the working files off to the side. Never overwrite an
    // existing tree, including a checkout previously detached by the user.
    let temp = tempfile::Builder::new()
        .prefix(".starter-")
        .tempdir_in(profile)?;
    // A scratch copy has no Git history. Keep its initial versions next
    // to it so that a later PR can apply only the user's edits, even
    // after an upgrade of the desktop or a change to upstream main.
    let initial = temp.path().join(".fuzukue-base");
    fs::create_dir(&initial)?;
    fs::write(initial.join(".gitignore"), "*\n")?;
    let seed = |file: &Path, source: &str| -> Result<()> {
        for dir in [temp.path(), initial.as_path()] {
            let target = dir.join(file);
            fs::create_dir_all(target.parent().unwrap())?;
            fs::write(target, source)?;
        }
        Ok(())
    };
    for (key, _, source) in STARTERS {
        seed(Path::new(&format!("{key}.yu")), source)?;
    }
    let origin = apps.first().and_then(|app| app.origin.as_ref());
    for key in skills::ALL {
        if let Some(text) = app_skills::effective(profile, key, origin)? {
            seed(Path::new(key.path()), &text)?;
        }
    }
    validate(temp.path())?;
    ensure!(!root.try_exists()?, tr!("v3-proposal-stale"));
    fs::rename(temp.path(), &root)?;
    Ok(root)
}

/// Save only the proposal based on this exact file. Do not create a
/// duplicate installed app or overwrite an intervening editor save.
pub(super) fn save(profile: &Path, root: &Path, key: &str, base: &str, code: &str) -> Result<()> {
    let (_, _, default) = STARTERS
        .iter()
        .find(|(name, _, _)| *name == key)
        .context(tr!("v3-apps-invalid"))?;
    ensure!(
        code.len() <= super::catalog::MAX_APP && !code.contains('\0') && !code.trim().is_empty(),
        tr!("v3-apps-invalid")
    );
    let _lock = lock(profile)?;
    let path = root.join(format!("{key}.yu"));
    let mut pending = tempfile::NamedTempFile::new_in(root)?;
    pending.write_all(code.as_bytes())?;
    pending.as_file().sync_all()?;
    ensure!(
        selected(profile).as_deref() == Some(root),
        tr!("v3-proposal-stale")
    );
    let current = app_skills::local_app(root, key)?;
    ensure!(
        stamp(current.as_deref().unwrap_or(default)) == base,
        tr!("v3-proposal-stale")
    );
    if current.is_none() {
        pending.persist_noclobber(path)?;
    } else {
        pending.persist(path)?;
    }
    Ok(())
}

struct Snapshot {
    root: Option<PathBuf>,
    sources: Vec<Option<String>>,
}

impl Snapshot {
    fn read(profile: &Path) -> Result<Self> {
        let root = selected(profile);
        let mut sources = Vec::with_capacity(STARTERS.len());
        for (key, _, _) in STARTERS {
            let source = if let Some(dir) = root.as_ref() {
                ensure!(
                    dir.is_dir(),
                    "{} · {}",
                    tr!("v3-apps-invalid"),
                    dir.display()
                );
                app_skills::local_app(dir, key)?
            } else {
                None
            };
            sources.push(source);
        }
        Ok(Self { root, sources })
    }
}

impl Desk {
    pub(super) fn command_apps(&self) -> Option<String> {
        roots::key(&self.config.endpoint)?;
        let root = selected(&self.config.profile)?;
        if !root.is_dir() {
            return None;
        }
        #[cfg(windows)]
        {
            root.to_str().map(str::to_owned)
        }
        #[cfg(not(windows))]
        {
            root.canonicalize().ok()?.to_str().map(str::to_owned)
        }
    }

    pub(super) fn can_read_apps(&self, cx: &super::Cx) -> bool {
        !self.busy()
            && self.review.is_none()
            && self.app_event.is_none()
            && self.app_dirty(cx).is_none()
            && self.vm.is_some()
    }

    // Reading a checkout may involve WSL, a network drive or a slow editor
    // save. Never block keystrokes, and discard a result if the choice or an
    // editable field changed while the read was running.
    pub(super) fn poll_local_apps(&mut self, w: &mut super::Window, cx: &mut super::Cx) {
        let started = std::time::Instant::now();
        self.last_app_check = started;
        self.checking_apps = true;
        let profile = self.config.profile.clone();
        cx.spawn_in(w, async move |view, cx| {
            let result = smol::unblock(move || Snapshot::read(&profile)).await;
            let _ = view.update_in(cx, |this, w, cx| {
                this.checking_apps = false;
                if this.last_app_check != started
                    || !this.foreground
                    || !this.can_read_apps(cx)
                    || this.paper.read(cx).composing()
                    || w.has_marked_text(cx)
                {
                    return;
                }
                match result {
                    Ok(snapshot) => {
                        if this.install_local(snapshot) {
                            cx.notify()
                        }
                    }
                    Err(err) => {
                        let message = err.to_string();
                        if message != this.status {
                            this.status = message;
                            cx.notify();
                        }
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn refresh_local(&mut self) -> Result<bool> {
        self.last_app_check = std::time::Instant::now();
        Ok(self.install_local(Snapshot::read(&self.config.profile)?))
    }

    fn install_local(&mut self, snapshot: Snapshot) -> bool {
        if snapshot.root.is_none() && self.local_apps_dir.is_none() {
            return false;
        }
        let mut changed = snapshot.root != self.local_apps_dir;
        self.local_apps_dir = snapshot.root;
        for (i, ((app, (key, _, builtin)), local)) in self
            .apps
            .iter_mut()
            .zip(STARTERS)
            .zip(snapshot.sources)
            .enumerate()
        {
            if app.key != key {
                continue;
            }
            let source = local.as_deref().unwrap_or(builtin);
            if app.source == source {
                continue;
            }
            app.source = local.unwrap_or_else(|| builtin.to_owned());
            if i == self.active && !fuzukue_v3::is_dialogue(&self.file) && self.vm.is_some() {
                self.resume = true;
                self.app_error.clear();
            }
            changed = true;
        }
        changed
    }

    pub(super) fn editable_app(&self) -> Option<&str> {
        let i = if fuzukue_v3::is_dialogue(&self.file) && !self.research_thread() {
            0
        } else {
            self.active
        };
        let (key, _, _) = *STARTERS.get(i)?;
        (self.apps[i].key == key).then_some(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn select_edit_resume_and_leave_without_overwriting() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let profile = tmp.path();
        remember(profile, None)?;
        let root = prepare(profile, &[])?;
        let (key, _, original) = STARTERS[0];
        remember(profile, Some(&root))?;
        assert_eq!(selected(profile), Some(root.clone()));
        let edited = format!("{original}\n// a local edit\n");
        save(profile, &root, key, &stamp(original), &edited)?;
        assert!(save(profile, &root, key, &stamp(original), "old").is_err());
        assert!(save(profile, &root, "../outside", &stamp(original), "bad").is_err());
        remember(profile, None)?;
        assert!(selected(profile).is_none());
        assert!(save(profile, &root, key, &stamp(&edited), original).is_err());
        assert_eq!(prepare(profile, &[])?, root);
        assert_eq!(
            app_skills::local_app(&root, key)?.as_deref(),
            Some(edited.as_str())
        );
        assert_eq!(
            app_skills::local_app(&root.join(".fuzukue-base"), key)?.as_deref(),
            Some(original)
        );
        Ok(())
    }
}
