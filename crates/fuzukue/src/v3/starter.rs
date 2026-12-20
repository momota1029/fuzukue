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
    SigningIn(Login),
    Review(StarterPlan),
    Saving,
    Error(String),
}

impl Panel {
    pub fn busy(&self) -> bool {
        matches!(
            self.state,
            State::Checking | State::SigningIn(_) | State::Saving
        )
    }
}

fn validate(origins: &[Origin]) -> Result<()> {
    ensure!(origins.len() == STARTERS.len(), tr!("v3-link-all"));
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
            tr!("v3-link-version")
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
        tr!("v3-link-format")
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
    tmp.persist(path).context(tr!("v3-link-save"))?;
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

// gh owns authentication and credential storage. Keep only the short-lived
// device code in this window, never forward the CLI's output to the log.
#[derive(Default)]
pub struct Login {
    pub code: Option<String>,
    pub cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Login {
    fn drop(&mut self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

fn device_code(line: &str) -> Option<&str> {
    let code = line.split_whitespace().last()?;
    (line.contains("one-time code:")
        && code.len() == 9
        && code.as_bytes()[4] == b'-'
        && code
            .bytes()
            .enumerate()
            .all(|(i, c)| i == 4 || c.is_ascii_uppercase() || c.is_ascii_digit()))
    .then_some(code)
}

pub fn sign_in(
    cli: &Path,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    codes: smol::channel::Sender<String>,
) -> Result<()> {
    use std::{
        io::{BufRead, BufReader, Read},
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let mut command = Command::new(cli);
    command
        .args(["auth", "login", "--hostname", "github.com", "--web"])
        .env_remove("GH_DEBUG")
        .env("NO_COLOR", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command.spawn().context(tr!("v3-gh-start"))?;
    let stderr = child.stderr.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr.take(32 * 1024))
            .lines()
            .map_while(Result::ok)
        {
            if let Some(code) = device_code(&line) {
                let _ = codes.try_send(code.to_owned());
            }
        }
    });
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().context(tr!("v3-login-failed"))? {
            ensure!(status.success(), tr!("v3-login-failed"));
            return Ok(());
        }
        if cancelled.load(std::sync::atomic::Ordering::Acquire)
            || start.elapsed() > Duration::from_secs(900)
        {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!(tr!("v3-login-failed"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
