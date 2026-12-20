//! A named connection owns a Desk. Socket addresses assigned by the launcher
//! and its desktop keys live only for this session.
use super::*;
use anyhow::ensure;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
mod panel;
mod wsl;
pub(super) use panel::open;

#[derive(Clone, Default)]
pub(super) struct Launch {
    pub choice: Option<String>,
    pub wsl: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Site {
    name: String,
    address: SocketAddr,
    tls: Option<PathBuf>,
}

impl Site {
    fn parse(name: &str, address: &str, directory: &str) -> Result<Self> {
        let address: SocketAddr = address.trim().parse().context(tr!("v3-connection-ip"))?;
        let directory = directory.trim();
        let site = Self {
            name: if name.trim().is_empty() {
                address.to_string()
            } else {
                name.trim().into()
            },
            address,
            tls: (!directory.is_empty()).then(|| directory.into()),
        };
        site.validate()?;
        Ok(site)
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.name.trim().is_empty()
                && self.name.trim() == self.name
                && !self.name.chars().any(char::is_control)
                && self.name.chars().count() <= 64,
            tr!("v3-endpoint-name")
        );
        ensure!(
            self.address.port() != 0 && !self.address.ip().is_unspecified(),
            tr!("v3-connection-ip")
        );
        ensure!(
            self.address.ip().is_loopback() || self.tls.is_some(),
            tr!("v3-connection-mtls")
        );
        ensure!(
            self.tls.as_ref().is_none_or(|p| p.is_absolute()),
            tr!("v3-connection-directory")
        );
        Ok(())
    }
    fn connect(&self) -> Result<Endpoint> {
        self.validate()?;
        let endpoint =
            Endpoint::new(self.address, self.tls.as_deref()).context(tr!("v3-connection-certs"))?;
        probe(&endpoint)?;
        Ok(endpoint)
    }
}
fn probe(endpoint: &Endpoint) -> Result<()> {
    ensure!(
        matches!(
            endpoint
                .connection()
                .call(Request::List)
                .context(tr!("v3-connection-failed"))?,
            Reply::Files { .. }
        ),
        tr!("v3-connection-failed")
    );
    Ok(())
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Book {
    #[serde(default)]
    launch: Option<String>,
    #[serde(default)]
    sites: Vec<Site>,
}
impl Book {
    fn load(profile: &Path) -> Result<Self> {
        let path = profile.join("connections.json");
        match fs::read(path) {
            Ok(data) => Ok(serde_json::from_slice(&data)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    fn save(&self, profile: &Path) -> Result<()> {
        let mut f = tempfile::NamedTempFile::new_in(profile)?;
        serde_json::to_writer_pretty(f.as_file_mut(), self)?;
        f.as_file().sync_all()?;
        f.persist(profile.join("connections.json"))?;
        Ok(())
    }
}
pub(super) fn remembered(profile: &Path, availability: &str) -> Option<String> {
    let choice = Book::load(profile).ok()?.launch?;
    let (paired, status) = match availability.split_once('-') {
        Some(("include", _)) => return None, // explicit -WithWsl
        Some(("offer", s)) => (true, s),
        _ => (false, availability),
    };
    match choice.as_str() {
        "demo" => Some(choice),
        "codex" if matches!(status, "local" | "both" | "windows" | "wsl") => Some(choice),
        "demo+wsl" | "codex+wsl" if paired => Some(choice),
        _ => None,
    }
}

pub(super) struct State {
    profile: PathBuf,
    launch: Launch,
    book: Book,
    // Keep the connection list intact if a newer version wrote an unreadable profile.
    read_error: Option<String>,
    pending: Vec<String>,
    errors: HashMap<String, String>,
    message: String,
    child: Option<wsl::Service>,
}

#[derive(Clone)]
enum Target {
    Remote(Site),
    Wsl(PathBuf, bool),
}
impl Target {
    fn name(&self) -> &str {
        match self {
            Self::Remote(site) => &site.name,
            Self::Wsl(..) => "WSL",
        }
    }
    fn connect(&self) -> Result<(Endpoint, Option<wsl::Service>)> {
        match self {
            Self::Remote(site) => Ok((site.connect()?, None)),
            Self::Wsl(dir, codex) => {
                let service = wsl::start(dir, *codex)?;
                let endpoint = Endpoint::new(service.addr, None)?;
                probe(&endpoint)?;
                Ok((endpoint, Some(service)))
            }
        }
    }
}
impl State {
    pub(super) fn new(settings: &Settings) -> Self {
        let (book, read_error) = match Book::load(&settings.profile) {
            Ok(s) => (s, None),
            Err(e) => (Book::default(), Some(format!("connections.json · {e}"))),
        };
        let mut s = Self {
            profile: settings.profile.clone(),
            launch: settings.launch.clone(),
            book,
            read_error,
            pending: Vec::new(),
            errors: HashMap::new(),
            message: String::new(),
            child: None,
        };
        if let Some(choice) = s.launch.choice.clone() {
            if s.book.launch.as_deref() != Some(&choice) {
                if let Err(e) = s.edit(|b| b.launch = Some(choice)) {
                    s.message = e.to_string();
                }
            }
        }
        s
    }

    fn edit(&mut self, change: impl FnOnce(&mut Book)) -> Result<()> {
        if let Some(e) = &self.read_error {
            bail!("{e}")
        }
        let mut next = self.book.clone();
        change(&mut next);
        next.save(&self.profile)?;
        self.book = next;
        Ok(())
    }
    pub(super) fn status(&self) -> String {
        let title = tr!("v3-connections");
        if !self.errors.is_empty() || !self.message.is_empty() || self.read_error.is_some() {
            format!("{title} !")
        } else if !self.pending.is_empty() {
            format!("{title} …")
        } else {
            title.to_owned()
        }
    }
    pub(super) fn remote(&self, addr: SocketAddr) -> bool {
        self.book.sites.iter().any(|site| site.address == addr)
    }
    fn wsl(&self) -> Option<Target> {
        let codex = self.launch.choice.as_deref()?.starts_with("codex");
        Some(Target::Wsl(self.launch.wsl.clone()?, codex))
    }
    fn pair(&mut self, value: bool) -> Result<()> {
        let Some(choice) = self.book.launch.as_deref() else {
            return Ok(());
        };
        let mode = choice.trim_end_matches("+wsl");
        let next = if value {
            format!("{mode}+wsl")
        } else {
            mode.into()
        };
        if choice != next {
            self.edit(|b| b.launch = Some(next))?;
        }
        Ok(())
    }
}

impl Workspace {
    pub(super) fn restore_sites(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .links
            .launch
            .choice
            .as_ref()
            .is_some_and(|s| s.ends_with("+wsl"))
        {
            if let Some(target) = self.links.wsl() {
                self.connect_site(target, w, cx)
            }
        }
        for site in self.links.book.sites.clone() {
            self.connect_site(Target::Remote(site), w, cx);
        }
    }
    fn connect_site(&mut self, target: Target, w: &mut Window, cx: &mut Context<Self>) {
        let name = target.name().to_owned();
        if self.links.pending.contains(&name) {
            return;
        }
        self.links.errors.remove(&name);
        self.links.message.clear();
        self.links.pending.push(name.clone());
        cx.notify();
        cx.spawn_in(w, async move |host, cx| {
            let (target, result) = smol::unblock(move || {
                let result = target.connect();
                (target, result)
            })
            .await;
            let _ = host.update_in(cx, |s, w, cx| {
                s.links.pending.retain(|n| n != &name);
                let result = result.and_then(|(endpoint, service)| {
                    let servers = &s.desks[0].read(cx).servers;
                    ensure!(
                        !servers
                            .items
                            .iter()
                            .any(|(n, e)| n == &name || e.address() == endpoint.address()),
                        tr!("v3-connection-duplicate")
                    );
                    match target {
                        Target::Remote(site) => {
                            if !s.links.book.sites.contains(&site) {
                                ensure!(
                                    !s.links
                                        .book
                                        .sites
                                        .iter()
                                        .any(|v| v.name == name || v.address == site.address),
                                    tr!("v3-connection-duplicate")
                                );
                                s.links.edit(|b| b.sites.push(site))?;
                            }
                        }
                        Target::Wsl(..) => s.links.pair(true)?,
                    }
                    if let Some(mut service) = service {
                        service.attach();
                        s.links.child = Some(service);
                    }
                    s.add_endpoint(name.clone(), endpoint, w, cx);
                    Ok(())
                });
                if let Err(e) = result {
                    let error = format!("{e:#}");
                    if matches!(name.as_str(), "WSL")
                        || s.links.book.sites.iter().any(|r| r.name == name)
                    {
                        s.links.errors.insert(name, error);
                    } else {
                        s.links.message = error;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn disconnect(&mut self, name: &str, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let id = self.desks[0]
            .read(cx)
            .servers
            .items
            .iter()
            .position(|(n, _)| n == name);
        if let Some(id) = id {
            ensure!(id != 0, tr!("v3-connection-fixed"));
            ensure!(
                !w.has_marked_text(cx) && self.desks.iter().all(|d| !d.read(cx).exporting),
                tr!("v3-pending-changes")
            );
            let clean = self.desks[id].update(cx, |s, cx| {
                s.can_close(cx)
                    && !s.paper.read(cx).composing()
                    && s.prompt.read(cx).text().len() == 0
                    && s.drafts.values().all(String::is_empty)
                    && !s.uploads.unsent()
            });
            ensure!(clean, tr!("v3-connection-unsent"));
        }
        if name == "WSL" && self.links.wsl().is_some() {
            self.links.pair(false)?;
            self.links.child.take();
        } else {
            self.links.edit(|b| b.sites.retain(|v| v.name != name))?;
        }
        if let Some(id) = id {
            self.remove_endpoint(id, w, cx);
        }
        self.links.errors.remove(name);
        self.links.message.clear();
        cx.notify();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_reuses_only_an_available_choice_and_can_forget_it() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let path = profile.path();
        assert_eq!(remembered(path, "offer-local"), None);
        for (stored, availability, want) in [
            ("codex", "local", Some("codex")),
            ("codex", "missing", None),
            ("codex+wsl", "offer-missing", Some("codex+wsl")),
            ("codex+wsl", "local", None),
            ("demo", "missing", Some("demo")),
            ("demo+wsl", "offer-local", Some("demo+wsl")),
            ("demo", "include-local", None),
            ("other", "local", None),
        ] {
            Book {
                launch: Some(stored.into()),
                ..Default::default()
            }
            .save(path)?;
            assert_eq!(remembered(path, availability).as_deref(), want);
        }
        Book::default().save(path)?;
        assert_eq!(remembered(path, "local"), None);
        fs::write(path.join("connections.json"), "{")?;
        assert_eq!(remembered(path, "local"), None);
        Ok(())
    }

    #[test]
    fn server_profile_contains_only_name_address_and_identity_path() -> Result<()> {
        let d = tempfile::tempdir()?;
        let path = d.path();
        fs::write(path.join("key.pem"), "fixture: never copy these bytes")?;
        let v4 = Site::parse(" lab ", "192.0.2.11:39741", path.to_str().unwrap())?;
        let v6 = Site::parse("", "[::1]:39742", "")?;
        assert_eq!(v4.name, "lab");
        assert_eq!(v6.name, "[::1]:39742");
        let mut book = Book {
            sites: vec![v4, v6],
            ..Default::default()
        };
        book.save(path)?;
        assert_eq!(book.sites, Book::load(path)?.sites);
        assert!(!fs::read_to_string(path.join("connections.json"))?.contains("never copy"));
        book.sites.remove(0);
        book.save(path)?;
        assert_eq!(book.sites, Book::load(path)?.sites);
        for bad in ["0.0.0.0:1234", "127.0.0.1:0", "192.0.2.5:4001", "server"] {
            assert!(Site::parse("host", bad, "").is_err());
        }
        assert!(Site::parse("host", "192.0.2.3:4001", "relative").is_err());
        Ok(())
    }
}
