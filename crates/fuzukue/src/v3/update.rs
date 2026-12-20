//! Only an installed Actions build updates itself. No endpoint supplies a
//! download URL, a version or an installer. GitHub is the release authority.
use super::*;
mod development;
fn build_id() -> Option<u64> {
    option_env!("FUZUKUE_BUILD_ID")?.parse().ok()
}
use anyhow::ensure;
use std::{
    env, fs,
    path::Path,
    process::{Command, Stdio},
};
use tempfile::TempDir;

const VERSION: &str = match option_env!("FUZUKUE_RELEASE_TAG") {
    Some(s) => s,
    None => "",
};
const PREFIX: &str = "v3.0.0-preview.";
const RELEASES: &str = "https://api.github.com/repos/momota1029/fuzukue/releases?per_page=30";
const LIMIT: usize = 192 * 1024 * 1024;
fn number(tag: &str) -> Option<u32> {
    let n = tag.strip_prefix(PREFIX)?;
    let i = n.parse::<u32>().ok()?;
    (i > 0 && n == i.to_string()).then_some(i)
}

fn asset() -> &'static str {
    match (env::consts::OS, env::consts::ARCH) {
        ("windows", "x86_64") => "fuzukue-v3-windows-wsl-x64.zip",
        ("linux", "x86_64") => "fuzukue-v3-wsl-x64.tar.gz",
        ("macos", "aarch64") => "fuzukue-v3-macos-arm64.tar.gz",
        ("macos", "x86_64") => "fuzukue-v3-macos-x86_64.tar.gz",
        _ => "",
    }
}

fn installed() -> bool {
    let Ok(exe) = env::current_exe() else {
        return false;
    };
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    let active = match env::consts::OS {
        "windows" => {
            let Some(local) = dirs::data_local_dir() else {
                return false;
            };
            let dir = local.join("Programs/Fuzukue-v3");
            if !dir.join(".fuzukue-v3.manifest").is_file() {
                return false;
            }
            dir.join("Start.exe")
        }
        "macos" => home.join("Applications/Fuzukue v3.app/Contents/MacOS/fuzukue"),
        "linux" => {
            let Ok(link) = fs::read_link(home.join(".local/bin/fuzukue")) else {
                return false;
            };
            let Some(base) = link.ancestors().nth(2) else {
                return false;
            };
            if base.parent() != Some(&home.join(".local/lib/fuzukue-v3"))
                || !link.ends_with("scripts/start-v3-linux.sh")
            {
                return false;
            }
            base.join("linux/fuzukue-v3-client")
        }
        _ => return false,
    };
    // Windows can return the same executable with and without the extended path prefix.
    matches!((active.canonicalize(), exe.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

#[derive(Debug)]
struct Release {
    tag: String,
    size: usize,
    digest: String,
}
fn newer(index: &Value, current: u32, name: &str) -> Result<Option<Release>> {
    let latest = index
        .as_array()
        .context("release index")?
        .iter()
        .filter_map(|entry| {
            if entry["draft"] != false || !entry["published_at"].is_string() {
                return None;
            }
            let n = number(entry["tag_name"].as_str()?)?;
            (n > current).then_some((n, entry))
        })
        .max_by_key(|(n, _)| *n);
    let Some((version, entry)) = latest else {
        return Ok(None);
    };
    let file = entry["assets"]
        .as_array()
        .context("assets")?
        .iter()
        .find(|a| a["name"] == name && a["state"] == "uploaded")
        .context("missing archive")?;
    let size = usize::try_from(file["size"].as_u64().context("size")?)?;
    let digest = file["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .context("SHA256")?;
    ensure!(
        (1..=LIMIT).contains(&size)
            && digest.len() == 64
            && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid archive"
    );
    Ok(Some(Release {
        tag: format!("{PREFIX}{version}"),
        size,
        digest: digest.to_ascii_lowercase(),
    }))
}

fn fetch(url: &str, limit: usize, seconds: u32) -> Result<Vec<u8>> {
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new(
            PathBuf::from(env::var_os("SystemRoot").context("SystemRoot")?)
                .join("System32/curl.exe"),
        );
        c.creation_flags(0x08000000);
        c
    };
    #[cfg(unix)]
    let mut cmd = Command::new("/usr/bin/curl");
    let output = cmd
        .args([
            "-q",
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            &seconds.to_string(),
            "--max-filesize",
            &limit.to_string(),
            "-A",
            "fuzukue-updater",
            url,
        ])
        .output()?;
    ensure!(
        output.status.success() && output.stdout.len() <= limit,
        "download failed"
    );
    Ok(output.stdout)
}

struct Ready {
    release: Release,
    dir: TempDir,
    incumbent: String,
}

fn prepare(release: Release, bytes: &[u8]) -> Result<Ready> {
    ensure!(
        bytes.len() == release.size && stamp(bytes) == release.digest,
        "archive mismatch"
    );
    let dir = tempfile::Builder::new()
        .prefix("fuzukue-update-")
        .tempdir()?;
    fs::write(dir.path().join("payload"), bytes)?;
    let incumbent = stamp(fs::read(env::current_exe()?)?);
    Ok(Ready {
        release,
        dir,
        incumbent,
    })
}

fn download(current: u32) -> Result<Option<Ready>> {
    let list: Value = serde_json::from_slice(&fetch(RELEASES, 4 * 1024 * 1024, 20)?)?;
    let Some(r) = newer(&list, current, asset())? else {
        return Ok(None);
    };
    let url = format!(
        "https://github.com/momota1029/fuzukue/releases/download/{}/{}",
        r.tag,
        asset()
    );
    let bytes = fetch(&url, r.size, 300)?;
    prepare(r, &bytes).map(Some)
}

impl Ready {
    // Run the same installer as a manual update, with its digest pinned in
    // this process. The launcher owns the servers and exits after the GUI.
    fn schedule(self, profile: &Path) -> Result<()> {
        let pid = env::var("FUZUKUE_SUPERVISOR_PID")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(std::process::id());
        let dir = self.dir.path();
        #[cfg(unix)]
        let mut cmd = {
            let mut c = Command::new("/bin/bash");
            let installer = include_str!("../../../../scripts/release/install-v3.sh.in");
            let body = format!("{}\n{}", include_str!("update/wait.sh"), installer)
                .replace("@TAG@", &self.release.tag)
                .replace("@ARM64@", &self.release.digest)
                .replace("@INTEL@", &self.release.digest)
                .replace("@WSL@", &self.release.digest);
            c.arg("-c").arg(body);
            c
        };
        #[cfg(windows)]
        let mut cmd = {
            use std::os::windows::process::CommandExt;
            let mut c = Command::new(
                PathBuf::from(env::var_os("SystemRoot").context("SystemRoot")?)
                    .join("System32/WindowsPowerShell/v1.0/powershell.exe"),
            );
            let script = include_str!("../../../../scripts/release/install-v3.ps1.in")
                .replace("@TAG@", &self.release.tag)
                .replace("@WINDOWS@", &self.release.digest);
            fs::write(dir.join("apply.ps1"), script)?;
            c.creation_flags(0x08000000).args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("update/wait.ps1"),
            ]);
            c
        };
        let log = fs::File::create(profile.join("desktop-update.log"))?;
        cmd.current_dir(env::temp_dir())
            .env("FUZUKUE_WAIT_PID", pid.to_string())
            .env("FUZUKUE_GUI_PID", std::process::id().to_string())
            .env("FUZUKUE_VERIFIED_ARCHIVE", dir.join("payload"))
            .env("FUZUKUE_INCUMBENT", self.incumbent)
            .env("FUZUKUE_CURRENT", env::current_exe()?)
            .env("FUZUKUE_UPDATE_OFF", profile.join("disable-updates"))
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()?;
        let _ = self.dir.keep();
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct State {
    profile: PathBuf,
    current: Option<u32>,
    enabled: bool,
    dev: bool,
    generation: u64,
    checking: bool,
    failed: bool,
    closing: bool,
    ready: Option<Ready>,
}
impl State {
    pub(super) fn new(profile: &Path) -> Self {
        let current = number(VERSION)
            .or_else(|| build_id().map(|_| 0))
            .filter(|_| !asset().is_empty() && installed());
        Self {
            current,
            dev: profile.join("development-updates").exists(),
            profile: profile.into(),
            enabled: current.is_some() && !profile.join("disable-updates").exists(),
            ..Default::default()
        }
    }
    pub(super) fn label(&self) -> String {
        if self.current.is_none() {
            return tr!("v3-update-manual").into();
        }
        let status = if !self.enabled {
            tr!("v3-update-off").to_string()
        } else if let Some(p) = &self.ready {
            tr!("v3-update-ready", tag = &p.release.tag)
        } else if self.failed && self.dev {
            tr!("v3-update-gh").to_string()
        } else if self.failed {
            tr!("v3-update-failed").to_string()
        } else if self.checking {
            tr!("v3-update-check").to_string()
        } else if self.dev {
            tr!("v3-update-main").to_string()
        } else {
            tr!("v3-update-latest").to_string()
        };
        let version = if VERSION.is_empty() {
            format!("main-{}", build_id().unwrap_or_default())
        } else {
            VERSION.into()
        };
        format!("{version}  ·  {status}")
    }
    pub(super) fn toggle(&self) -> Option<bool> {
        self.current.map(|_| self.enabled)
    }
    pub(super) fn dev(&self) -> bool {
        self.dev
    }
    fn set(&mut self, on: bool, dev: bool) -> Result<()> {
        let channel = self.profile.join("development-updates");
        if self.dev != dev {
            if dev {
                fs::File::create_new(channel)?;
            } else {
                fs::remove_file(channel)?;
            }
        }
        let off = self.profile.join("disable-updates");
        if on {
            if let Err(e) = fs::remove_file(&off) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    return Err(e.into());
                }
            }
        } else if !off.exists() {
            fs::File::create_new(off)?;
        }
        self.generation += 1;
        self.dev = dev;
        self.enabled = on;
        self.ready = None;
        self.checking = false;
        self.failed = false;
        Ok(())
    }
}

impl Workspace {
    pub(super) fn check_release(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.updates.current.filter(|_| self.updates.enabled) else {
            return;
        };
        self.updates.checking = true;
        let dev = self.updates.dev;
        let generation = self.updates.generation;
        cx.spawn(async move |host, cx| {
            let result = smol::unblock(move || {
                if dev {
                    development::download()
                } else {
                    download(current)
                }
            })
            .await;
            let _ = host.update(cx, |s, cx| {
                if s.updates.generation != generation {
                    return;
                }
                s.updates.checking = false;
                s.updates.failed = result.is_err();
                s.updates.ready = result.ok().flatten();
                s.desks[s.active].update(cx, |_, cx| cx.notify());
            });
        })
        .detach();
    }

    // A close request, never a timer, starts shutdown. Check every owned
    // server, including those with a background turn in a hidden tab.
    pub(super) fn update_on_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.updates.ready.is_none() {
            return true;
        }
        if self.updates.closing {
            return false;
        }
        self.updates.closing = true;
        let generation = self.updates.generation;
        let servers: Vec<_> = self
            .desks
            .iter()
            .filter_map(|d| {
                let endpoint = d.read(cx).config.endpoint.clone();
                roots::key(&endpoint).map(|key| (endpoint, key))
            })
            .collect();
        cx.spawn_in(w, async move |host, cx| {
            let idle = smol::unblock(move || {
                servers.into_iter().all(|(endpoint, key)| {
                    matches!(
                        endpoint.connection().call(Request::DesktopIdle { key }),
                        Ok(Reply::Accepted)
                    )
                })
            })
            .await;
            let _ = host.update_in(cx, |s, w, cx| {
                s.updates.closing = false;
                if generation != s.updates.generation || !s.saved(w, cx) {
                    return;
                }
                if !idle {
                    s.desks[s.active].update(cx, |d, cx| {
                        d.status = tr!("v3-update-busy").into();
                        cx.notify()
                    });
                    return;
                }
                if let Some(ready) = s.updates.ready.take() {
                    if ready.schedule(&s.updates.profile).is_err() {
                        s.updates.failed = true;
                        s.desks[s.active].update(cx, |d, cx| {
                            d.status = tr!("v3-update-failed").into();
                            cx.notify()
                        });
                        return;
                    }
                }
                w.remove_window();
            });
        })
        .detach();
        false
    }
}

impl Desk {
    pub(super) fn toggle_updates(&self, channel: bool, w: &Window, cx: &mut Cx) {
        self.with_workspace(w, cx, move |host, _, cx| {
            let on = channel || !host.updates.enabled;
            let dev = host.updates.dev ^ channel;
            if host.updates.set(on, dev).is_err() {
                host.desks[host.active].update(cx, |d, cx| {
                    d.status = tr!("v3-update-pref-error").into();
                    cx.notify()
                });
                return;
            }
            host.check_release(cx);
            host.desks[host.active].update(cx, |_, cx| cx.notify());
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_newer_previews_by_number_and_verify_payload() -> Result<()> {
        let entry = |n: u32, draft: bool| {
            json!({"tag_name":format!("{PREFIX}{n}"),"published_at":"today","draft":draft,
            "assets":[{"name":"a","state":"uploaded","size":3,"digest":format!("sha256:{}",stamp("abc"))}]})
        };
        let list = json!([entry(9, false), entry(11, true), entry(10, false)]);
        for bad in [
            "v3.0.0-preview.01",
            "v3.0.0-preview.1/evil",
            "v3.0.0-preview.+1",
            "main",
            "v3.0.0-preview.0",
        ] {
            assert_eq!(number(bad), None);
        }
        assert!(newer(&list, 10, "a")?.is_none());
        assert!(newer(&list, 9, "b").is_err());
        let r = newer(&list, 9, "a")?.unwrap();
        assert_eq!(r.tag, "v3.0.0-preview.10");
        assert!(prepare(r, b"abd").is_err());
        let ready = prepare(newer(&list, 9, "a")?.unwrap(), b"abc")?;
        assert_eq!(fs::read(ready.dir.path().join("payload"))?, b"abc");
        Ok(())
    }

    #[test]
    fn preferences_survive_restart_and_invalidate_stale_downloads() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = State::new(dir.path());
        let generation = s.generation;
        s.set(true, true)?;
        assert_ne!(generation, s.generation);
        assert!(State::new(dir.path()).dev);
        s.set(false, true)?;
        assert!(dir.path().join("disable-updates").is_file());
        s.set(true, false)?;
        assert!(!State::new(dir.path()).dev);
        assert!(!dir.path().join("disable-updates").exists());
        Ok(())
    }
}
