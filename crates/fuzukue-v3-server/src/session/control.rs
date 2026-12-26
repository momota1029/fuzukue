//! Local-only control for the tray. No port, RPC, process id or desktop key.
//! Each launch has a new generation. Each stop has its own reply nonce and
//! a file lock held only while the caller is waiting for the answer.
use super::{Published, Session, SESSION};
use crate::{store, Server};
use anyhow::{bail, ensure, Result};
use same_file::Handle;
use std::{
    fs::{self, File, TryLockError},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(super) fn nonce() -> String {
    format!("{:032x}", rand::random::<u128>())
}

fn valid(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(super) fn pending(home: &Path, id: &str) -> PathBuf {
    home.join(format!("server-stop-{id}"))
}

fn busy(home: &Path, ticket: &str) -> PathBuf {
    home.join(format!("server-busy-{ticket}"))
}

fn leased(file: &File) -> Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

// Never create the history directory on a status query. Shared probing
// locks do not make simultaneous probes see each other as a server.
fn running(home: &Path) -> Result<bool> {
    let path = home.join("server.lock");
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        meta => ensure!(meta?.is_file(), "Invalid server lock"),
    }
    match File::open(path)?.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

pub(super) fn current(home: &Path) -> Result<Option<Session>> {
    if !running(home)? {
        return Ok(None);
    }
    let path = home.join(SESSION);
    store::regular(&path, 4096)?;
    let file = File::open(path)?;
    ensure!(leased(&file)?, "Unpublished session");
    let session: Session = serde_json::from_reader(file.take(4097))?;
    ensure!(
        valid(&session.id)
            && session.address.port() != 0
            && (session.tls || session.address.ip().is_loopback())
            && session
                .desktop
                .as_ref()
                .is_none_or(|key| { !session.tls && valid(key) && key != &session.id }),
        "Invalid session"
    );
    Ok(Some(session))
}

fn command(home: &Path, stop: Option<&str>) -> Result<String> {
    let Some(session) = current(home)? else {
        return Ok("STOPPED".into());
    };
    let Some(id) = stop else {
        let kind = if session.desktop.is_some() {
            "DESKTOP"
        } else {
            "SHARED"
        };
        return Ok(format!("{kind} {}", session.id));
    };
    if session.id != id {
        return Ok("STALE".into());
    }

    let ticket = nonce();
    let request = pending(home, id);
    let reply = busy(home, &ticket);
    let stage = store::stage(&request, ticket.as_bytes())?;
    stage.as_file().try_lock_shared()?;
    let _lease = match stage.persist_noclobber(&request) {
        Ok(file) => file,
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => return Ok("BUSY".into()),
        Err(e) => return Err(e.into()),
    };
    let until = Instant::now() + Duration::from_secs(4);
    loop {
        if reply.try_exists()? {
            let _ = fs::remove_file(&reply);
            return Ok("BUSY".into());
        }
        // Acknowledgement of a stop requires the history lock to be free.
        // A disappearing announcement alone can mean shutdown in progress.
        match current(home) {
            Ok(None) => return Ok("STOPPED".into()),
            Ok(Some(s)) if s.id != id => return Ok("STALE".into()),
            _ if Instant::now() >= until => return Ok("UNAVAILABLE".into()),
            _ => std::thread::sleep(Duration::from_millis(25)),
        }
    }
}

pub(crate) fn probe() -> Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let (home, stop) = match args.as_slice() {
        [mode, flag, home] if mode == "--session-status" && flag == "--home" => (home, None),
        [mode, id, flag, home] if mode == "--stop-session" && flag == "--home" => {
            (home, Some(id.to_str().unwrap_or("")))
        }
        _ => bail!("Usage: fuzukue-v3-server (--session-status | --stop-session ID) --home DIR"),
    };
    ensure!(!home.is_empty(), "--home DIR");
    println!(
        "{}",
        command(Path::new(home), stop).unwrap_or_else(|_| "UNAVAILABLE".into())
    );
    Ok(())
}

impl Published {
    pub(super) fn stop_requested(&self, server: &Server) -> Result<bool> {
        match self.pending.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            meta => ensure!(meta?.is_file(), "Invalid stop request"),
        }
        let request = File::open(&self.pending)?;
        // Consume before deciding, even on BUSY or if the caller has gone.
        // A later idle tick must never retry a rejected request.
        fs::remove_file(&self.pending)?;
        let mut ticket = String::new();
        (&request).take(33).read_to_string(&mut ticket)?;
        ensure!(
            valid(&ticket)
                && self.owner == Handle::from_path(server.home.join("server.lock"))?
                && self.lease == Handle::from_path(&self.path)?,
            "Invalid stop request or history owner"
        );
        if !leased(&request)? {
            return Ok(false);
        }
        if server.office.activity.stop(server) {
            return Ok(true);
        }
        let path = busy(&server.home, &ticket);
        store::stage(&path, b"BUSY")?.persist_noclobber(path)?;
        Ok(false)
    }
}
