//! One spending ledger per server. Every isolated role inherits its chat ID.
mod catalog;
mod ledger;
mod select;
mod vault;
use anyhow::{anyhow, ensure, Context, Result};
use chrono::Utc;
use fuzukue_v3::{
    router::{RouterAccount, RouterAction, RouterModel, RouterState},
    stamp,
};
use ledger::Ledger;
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const STATE: &str = "openrouter.json";
const CATALOG: &str = "openrouter-models.json";
const VAULT: &str = "OpenRouter: vault";
const STALE: &str = "OpenRouter: stale";

#[derive(Default, Serialize, Deserialize)]
struct Catalog {
    updated: i64,
    models: Vec<RouterModel>,
}
impl Catalog {
    fn fresh(&self) -> bool {
        !self.models.is_empty()
            && (0..3600).contains(&Utc::now().timestamp().saturating_sub(self.updated))
    }
}
#[derive(Default)]
struct Inner {
    ledger: Ledger,
    catalog: Catalog,
    account: Option<RouterAccount>,
    broken: bool,
}
#[derive(Default)]
struct Service {
    environment: Option<String>,
    home: Option<PathBuf>,
    account: String,
    inner: Mutex<Inner>,
    refresh: Mutex<()>,
}

#[derive(Clone)]
pub(crate) struct Session {
    service: Arc<Service>,
    chat: String,
}

impl Default for Session {
    fn default() -> Self {
        Self::new(Service::default())
    }
}

fn environment() -> Option<String> {
    env::var("OPENROUTER_API_KEY")
        .ok()
        .filter(|s| !s.trim().is_empty())
}
fn valid_key(s: &str) -> bool {
    (1..=2048).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic())
}

fn load<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match fs::File::open(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        result => {
            let file = result?;
            ensure!(
                file.metadata()?.len() <= 8 * 1024 * 1024,
                "OpenRouter: invalid settings"
            );
            Ok(serde_json::from_reader(std::io::BufReader::new(file))?)
        }
    }
}
pub fn configured(home: &Path) -> bool {
    environment().is_some_and(|k| valid_key(&k))
        || load::<Ledger>(&home.join(STATE)).is_ok_and(|l| l.saved)
}

impl Service {
    fn persist(&self, name: &str, value: &impl Serialize) -> Result<()> {
        let Some(home) = &self.home else {
            return Ok(());
        };
        let mut tmp = tempfile::NamedTempFile::new_in(home)?;
        let data = serde_json::to_vec(value)?;
        ensure!(
            data.len() <= 8 * 1024 * 1024,
            "OpenRouter: settings too large"
        );
        tmp.write_all(&data)?;
        tmp.as_file().sync_all()?;
        tmp.persist(home.join(name))?;
        Ok(())
    }
    fn commit(&self, state: &mut Inner, next: Ledger) -> Result<()> {
        self.persist(STATE, &next).context("OpenRouter: settings")?;
        state.ledger = next;
        Ok(())
    }
    fn change_key(&self, state: &mut Inner, mut next: Ledger, key: Option<&str>) -> Result<()> {
        ensure!(self.environment.is_none(), "OpenRouter: environment");
        let before = if state.ledger.saved {
            vault::read(&self.account).map_err(|_| anyhow!(VAULT))?
        } else {
            None
        };
        let replace = |secret: Option<&str>| match secret {
            Some(value) => vault::write(&self.account, value),
            None => vault::delete(&self.account),
        };
        if key.is_some() || before.is_some() {
            replace(key).map_err(|_| anyhow!(VAULT))?;
        }
        next.saved = key.is_some();
        state.account = None;
        if let Err(error) = self.commit(state, next) {
            // The vault and file system cannot share a transaction.
            if (key.is_some() || before.is_some()) && replace(before.as_deref()).is_err() {
                state.broken = true;
                anyhow::bail!(VAULT);
            }
            return Err(error);
        }
        Ok(())
    }
    fn refresh(&self, force: bool) -> Result<()> {
        let _gate = self.refresh.lock().unwrap();
        if !force && self.inner.lock().unwrap().catalog.fresh() {
            return Ok(());
        }
        let catalog = Catalog {
            models: catalog::models().map_err(|_| anyhow!("OpenRouter: catalog"))?,
            updated: Utc::now().timestamp(),
        };
        self.persist(CATALOG, &catalog)
            .context("OpenRouter: catalog")?;
        self.inner.lock().unwrap().catalog = catalog;
        Ok(())
    }
}
impl Session {
    fn new(mut service: Service) -> Self {
        service.environment = environment();
        Self {
            service: Arc::new(service),
            chat: String::new(),
        }
    }
    pub(crate) fn open(home: &Path, space: &str) -> Self {
        let ledger = load::<Ledger>(&home.join(STATE));
        let broken = ledger.is_err();
        let inner = Inner {
            ledger: ledger.unwrap_or_default(),
            broken,
            catalog: load(&home.join(CATALOG)).unwrap_or_default(),
            ..Default::default()
        };
        let account = stamp(format!(
            "{}\0{}",
            home.canonicalize()
                .unwrap_or_else(|_| home.to_owned())
                .display(),
            space
        ));
        Self::new(Service {
            home: Some(home.to_owned()),
            account,
            inner: Mutex::new(inner),
            ..Default::default()
        })
    }
    pub(crate) fn for_chat(mut self, file: &str) -> Self {
        self.chat = if file.is_empty() {
            String::new()
        } else {
            stamp(file)
        };
        self
    }
    pub(crate) fn available(&self) -> bool {
        let state = self.service.inner.lock().unwrap();
        !state.broken
            && self
                .service
                .environment
                .as_deref()
                .map_or(state.ledger.saved, valid_key)
    }
    fn key(&self, state: &Inner) -> Result<String> {
        let secret = if let Some(key) = &self.service.environment {
            key.clone()
        } else if state.ledger.saved {
            vault::read(&self.service.account)
                .map_err(|_| anyhow!(VAULT))?
                .context(VAULT)?
        } else {
            anyhow::bail!("OpenRouter の設定で API キーを登録するか、サーバーの OPENROUTER_API_KEY を確認してください")
        };
        ensure!(valid_key(&secret), "OpenRouter: invalid key");
        Ok(secret)
    }
    fn revision(&self, state: &Inner) -> String {
        stamp(format!(
            "{}:{}:{}:{}",
            self.service.account,
            self.chat,
            state.ledger.revision,
            self.service.environment.is_some()
        ))
    }
    fn state(&self, state: &Inner, can_manage: bool, shared: bool) -> RouterState {
        let mut result = RouterState {
            shared,
            can_manage,
            models: state.catalog.models.clone(),
            updated: state.catalog.updated,
            free_only: state.ledger.free_only,
            ..Default::default()
        };
        if can_manage {
            result.revision = self.revision(state);
            result.account = state.account.clone();
            result.source = if self.service.environment.is_some() {
                "environment"
            } else if state.ledger.saved {
                "vault"
            } else if cfg!(target_os = "linux") && !Path::new("/usr/bin/secret-tool").is_file() {
                "unavailable"
            } else {
                "none"
            }
            .into();
            state.ledger.describe(&self.chat, &mut result);
        }
        result
    }
    pub(crate) fn settings(
        &self,
        manage: bool,
        shared: bool,
        revision: &str,
        action: RouterAction,
    ) -> Result<RouterState> {
        use RouterAction::*;
        ensure!(manage || matches!(action, Status), "OpenRouter: forbidden");
        let service = &self.service;
        if matches!(action, Refresh) {
            service.refresh(true)?;
        }
        let mut state = service.inner.lock().unwrap();
        ensure!(!state.broken, "OpenRouter: settings");
        if !matches!(action, Status | Refresh) {
            ensure!(revision == self.revision(&state), STALE)
        }
        match action {
            Status | Refresh => {}
            Test => {
                let secret = self.key(&state)?;
                state.account = None;
                drop(state);
                let account = catalog::inspect(&secret).map_err(|_| anyhow!("OpenRouter: test"))?;
                state = service.inner.lock().unwrap();
                ensure!(revision == self.revision(&state), STALE);
                state.account = Some(account);
            }
            action => {
                let mut next = state.ledger.clone();
                next.revision = next.revision.checked_add(1).context(STALE)?;
                match action {
                    Policy {
                        monthly,
                        chat,
                        free_only,
                    } => {
                        next.set_policy(&self.chat, monthly, chat, free_only)?;
                        service.commit(&mut state, next)?;
                    }
                    Save { secret } => {
                        ensure!(
                            valid_key(&secret) && secret.starts_with("sk-or-") && secret.len() > 12,
                            "OpenRouter: invalid key"
                        );
                        service.change_key(&mut state, next, Some(&secret))?;
                    }
                    Delete => service.change_key(&mut state, next, None)?,
                    _ => unreachable!(),
                }
            }
        }
        Ok(self.state(&state, manage, shared))
    }
}
