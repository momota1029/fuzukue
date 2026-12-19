//! A single, optional association for the four built-ins. Never install a
//! second copy, change application keys or load executable code from this file.
use super::{catalog::Origin, forge::StarterPlan, Application, STARTERS};
use anyhow::{ensure, Context, Result};
use fuzukue_v3::stamp;
use std::{fs, path::Path};

pub(super) const UPSTREAM: &str = "momota1029/fuzukue-apps";
const FILE: &str = "starter-links.json";

#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    pub state: State,
}

#[derive(Default)]
pub(super) enum State {
    #[default]
    Idle,
    Checking,
    Review(StarterPlan),
    Saving,
    Error(String),
}

impl Panel {
    pub fn busy(&self) -> bool {
        matches!(self.state, State::Checking | State::Saving)
    }
}

fn validate(origins: &[Origin]) -> Result<()> {
    ensure!(
        origins.len() == STARTERS.len(),
        "4 アプリをまとめて連携してください"
    );
    let first = &origins[0];
    for (origin, (key, _, source)) in origins.iter().zip(STARTERS) {
        origin.validate()?;
        ensure!(
            origin.slug == UPSTREAM
                && origin.branch == first.branch
                && origin.commit == first.commit
                && origin.fork == first.fork
                && origin.file == format!("{key}.yu")
                && origin.digest == stamp(source),
            "標準アプリと連携先の版が一致しません"
        );
    }
    Ok(())
}

fn read(profile: &Path) -> Result<Vec<Origin>> {
    let path = profile.join(FILE);
    let info = match path.symlink_metadata() {
        Ok(info) => info,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        info.is_file() && info.len() <= 64 * 1024,
        "連携設定の形式が違います"
    );
    let origins: Vec<Origin> = serde_json::from_slice(&fs::read(path)?)?;
    validate(&origins)?;
    Ok(origins)
}

pub(super) fn restore(profile: &Path, apps: &mut [Application]) -> Result<()> {
    apply(apps, read(profile)?);
    Ok(())
}

pub(super) fn apply(apps: &mut [Application], origins: Vec<Origin>) {
    let mut links = origins.into_iter();
    for app in apps.iter_mut().take(STARTERS.len()) {
        app.origin = links.next();
    }
}

pub(super) fn save(profile: &Path, origins: &[Origin]) -> Result<()> {
    let path = profile.join(FILE);
    if origins.is_empty() {
        return match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        };
    }
    validate(origins)?;
    let mut tmp = tempfile::NamedTempFile::new_in(profile)?;
    serde_json::to_writer(&mut tmp, origins)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)
        .context("この端末に標準アプリの連携先を記録できません")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Fork;

    #[test]
    fn linking_survives_restart_and_does_not_add_apps_or_replace_their_keys() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let profile = dir.path();
        let mut apps = STARTERS.map(|(key, name, source)| Application {
            key: key.into(),
            name: name.into(),
            source: source.into(),
            origin: None,
        });
        let mut origins = STARTERS.map(|(key, _, source)| Origin {
            slug: UPSTREAM.into(),
            commit: "a".repeat(40),
            branch: "main".into(),
            file: format!("{key}.yu"),
            digest: stamp(source),
            fork: Some(Fork {
                slug: "alice/books".into(),
                id: 42,
                owner_id: 2,
                parent_id: 36,
            }),
        });
        restore(profile, &mut apps)?;
        for direct in [false, true] {
            if direct {
                for o in &mut origins {
                    o.fork = None;
                }
            }
            save(profile, &origins)?;
            restore(profile, &mut apps)?;
            assert!(super::super::catalog::list(profile)?.is_empty());
            for (i, app) in apps.iter().enumerate() {
                assert_eq!(app.origin.as_ref(), Some(&origins[i]));
                assert_eq!(app.key, STARTERS[i].0);
                assert_eq!(app.source, STARTERS[i].2);
            }
            assert!(save(profile, &origins[..3]).is_err());
            let mut mixed = origins.clone();
            mixed[2].commit = "c".repeat(40);
            assert!(save(profile, &mixed).is_err());
            mixed[2].commit = mixed[1].commit.clone();
            mixed[2].slug = "alice/other".into();
            assert!(save(profile, &mixed).is_err());
            assert_eq!(read(profile)?, origins);
        }
        let mut stale = origins.clone();
        stale[3].digest = stamp("a different version");
        fs::write(profile.join(FILE), serde_json::to_vec(&stale)?)?;
        assert!(restore(profile, &mut apps).is_err());
        assert_eq!(apps[3].origin.as_ref(), Some(&origins[3]));
        save(profile, &[])?;
        restore(profile, &mut apps)?;
        assert!(apps.iter().all(|app| app.origin.is_none()));
        Ok(())
    }
}
