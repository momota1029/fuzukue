//! Two-phase shutdown for independently launched GUIs on one installation.
//! The gate serializes short registry operations, never the UI's safety checks.
//! Lifetime locks are separate from data files (Windows locks also block reads).
use anyhow::{ensure, Context, Result};
use std::{
    collections::BTreeMap,
    fs::{self, File, TryLockError},
    io::ErrorKind,
    path::{Path, PathBuf},
};

type Peers = BTreeMap<String, (u32, u32)>;

pub(super) struct Member {
    dir: PathBuf,
    name: String,
    registration: File,
}

pub(super) struct Round {
    dir: PathBuf,
    peers: Peers,
    lease: File,
}

pub(super) struct Request {
    dir: PathBuf,
    name: String,
    token: [u8; 16],
}

fn open(path: PathBuf) -> Result<File> {
    Ok(File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?)
}

fn gate(dir: &Path) -> Result<File> {
    let file = open(dir.join("gate"))?;
    // A suspended GUI must not hang another window's event loop.
    let until = std::time::Instant::now() + std::time::Duration::from_millis(150);
    while !acquired(&file)? {
        ensure!(std::time::Instant::now() < until, "Update registry busy");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    Ok(file)
}

fn acquired(file: &File) -> Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

// Only the registering process holds this lock. If it crashed, reclaim
// its unique registration without relying on PID or process-name checks.
fn live(path: PathBuf) -> Result<bool> {
    let file = match File::options().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if !acquired(&file)? {
        return Ok(true);
    }
    drop(file);
    fs::remove_file(path)?;
    Ok(false)
}

fn clear(dir: &Path) -> Result<()> {
    match fs::remove_dir_all(dir.join("round")) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

// Called under the gate. A dead initiator cannot authorize a shutdown,
// even if its last on-disk action was to publish the commit marker.
fn active(dir: &Path) -> Result<bool> {
    if !dir.join("round").try_exists()? {
        return Ok(false);
    }
    let lease = open(dir.join("lease"))?;
    if acquired(&lease)? {
        clear(dir)?;
        return Ok(false);
    }
    Ok(true)
}

impl Member {
    pub(super) fn join(dir: &Path, gui: u32, supervisor: u32) -> Result<Self> {
        ensure!(gui != 0 && supervisor != 0, "Invalid update process ID");
        let dir = dir.join("close-v1");
        let members = dir.join("members");
        fs::create_dir_all(&members)?;
        let _gate = gate(&dir)?;
        // A new GUI invalidates the snapshot even if it exits before the
        // next poll. It must never inherit an outstanding invitation.
        if active(&dir)? {
            open(dir.join("round/abort"))?;
        }
        let name = format!("{gui:010}-{supervisor:010}-{:032x}", rand::random::<u128>());
        let registration = File::create_new(members.join(&name))?;
        registration.try_lock()?;
        Ok(Self {
            dir,
            name,
            registration,
        })
    }

    pub(super) fn alone(&self) -> Result<bool> {
        let _gate = gate(&self.dir)?;
        Ok(self.peers()?.is_empty())
    }

    fn peers(&self) -> Result<Peers> {
        let mut peers = Peers::new();
        let entries =
            fs::read_dir(self.dir.join("members"))?.collect::<std::io::Result<Vec<_>>>()?;
        for entry in entries {
            let name = entry
                .file_name()
                .into_string()
                .ok()
                .context("Invalid update member")?;
            if name == self.name {
                continue;
            }
            ensure!(entry.file_type()?.is_file(), "Invalid update registration");
            let mut parts = name.split('-');
            let gui = parts.next().context("Missing GUI")?.parse()?;
            let supervisor = parts.next().context("Missing supervisor")?.parse()?;
            let suffix = parts.next().context("Missing member ID")?;
            ensure!(
                gui != 0
                    && supervisor != 0
                    && parts.next().is_none()
                    && suffix.len() == 32
                    && suffix.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid member ID"
            );
            if !live(entry.path())? {
                continue;
            }
            peers.insert(name, (gui, supervisor));
        }
        Ok(peers)
    }

    pub(super) fn begin(&self) -> Result<Round> {
        let _gate = gate(&self.dir)?;
        let lease = open(self.dir.join("lease"))?;
        ensure!(acquired(&lease)?, "Another window is preparing the update");
        clear(&self.dir)?;
        let peers = self.peers()?;
        let round = self.dir.join("round");
        fs::create_dir(&round)?;
        fs::write(round.join("token"), rand::random::<u128>().to_le_bytes())?;
        for name in peers.keys() {
            File::create_new(round.join(format!("ask-{name}")))?;
        }
        Ok(Round {
            dir: self.dir.clone(),
            peers,
            lease,
        })
    }

    pub(super) fn pending(&self) -> Result<Option<Request>> {
        let round = self.dir.join("round");
        let ask = round.join(format!("ask-{}", self.name));
        // One metadata lookup per idle poll. Recheck under the gate in case
        // another instance cancelled or replaced the round in between.
        if !ask.try_exists()? {
            return Ok(None);
        }
        let _gate = gate(&self.dir)?;
        if !active(&self.dir)? || !ask.try_exists()? || round.join("abort").try_exists()? {
            return Ok(None);
        }
        let token = fs::read(round.join("token"))?
            .try_into()
            .ok()
            .context("Invalid update request")?;
        fs::remove_file(ask)?;
        Ok(Some(Request {
            dir: self.dir.clone(),
            name: self.name.clone(),
            token,
        }))
    }
}

impl Drop for Member {
    fn drop(&mut self) {
        if let Ok(_gate) = gate(&self.dir) {
            let _ = self.registration.unlock();
            let _ = fs::remove_file(self.dir.join("members").join(&self.name));
        }
    }
}

impl Request {
    fn valid(&self) -> Result<bool> {
        Ok(active(&self.dir)?
            && fs::read(self.dir.join("round/token"))? == self.token
            && !self.dir.join("round/abort").try_exists()?)
    }

    pub(super) fn reply(&self, ready: bool) -> Result<()> {
        let _gate = gate(&self.dir)?;
        if self.valid()? {
            let marker = if ready {
                format!("ready-{}", self.name)
            } else {
                "abort".into()
            };
            open(self.dir.join("round").join(marker))?;
        }
        Ok(())
    }

    pub(super) fn decision(&self) -> Result<Option<bool>> {
        let _gate = gate(&self.dir)?;
        if !self.valid()? {
            return Ok(Some(false));
        }
        Ok(self.dir.join("round/commit").try_exists()?.then_some(true))
    }
}

impl Round {
    pub(super) fn peers(&self) -> Vec<(u32, u32)> {
        self.peers.values().copied().collect()
    }

    fn agreed(&self) -> Result<bool> {
        let round = self.dir.join("round");
        ensure!(
            !round.join("abort").try_exists()?,
            "Another window cancelled the update"
        );
        for name in self.peers.keys() {
            if !round.join(format!("ready-{name}")).try_exists()? {
                ensure!(
                    live(self.dir.join("members").join(name))?,
                    "A window closed during update preparation"
                );
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn ready(&self) -> Result<bool> {
        let _gate = gate(&self.dir)?;
        self.agreed()
    }

    pub(super) fn commit(&self) -> Result<()> {
        let _gate = gate(&self.dir)?;
        ensure!(self.agreed()?, "Not all windows are ready to update");
        File::create_new(self.dir.join("round/commit"))?;
        Ok(())
    }

    pub(super) fn closed(&self) -> Result<bool> {
        let _gate = gate(&self.dir)?;
        ensure!(
            self.agreed()? && self.dir.join("round/commit").try_exists()?,
            "The update has not been committed"
        );
        for name in self.peers.keys() {
            if live(self.dir.join("members").join(name))? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl Drop for Round {
    fn drop(&mut self) {
        if let Ok(_gate) = gate(&self.dir) {
            let _ = clear(&self.dir);
            let _ = self.lease.unlock();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_registry_and_unrelated_profiles_cannot_close_a_window() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let a = Member::join(&dir.path().join("a"), 1, 10)?;
        let b = Member::join(&dir.path().join("b"), 2, 20)?;
        let lock = gate(&a.dir)?;
        assert!(a.begin().is_err());
        drop(lock);
        let round = a.begin()?;
        assert!(round.ready()? && b.pending()?.is_none());
        Ok(())
    }

    #[test]
    fn wait_for_every_vote_then_every_exit() -> Result<()> {
        fn thread_safe<T: Send + Sync>() {}
        thread_safe::<Member>();
        let dir = tempfile::tempdir()?;
        let a = Member::join(dir.path(), 1, 10)?;
        assert!(a.alone()?);
        let b = Member::join(dir.path(), 2, 20)?;
        let c = Member::join(dir.path(), 3, 30)?;
        assert!(!a.alone()?);
        let round = a.begin()?;
        assert_eq!(round.peers(), [(2, 20), (3, 30)]);
        assert!(a.pending()?.is_none());
        assert!(a.begin().is_err() && b.begin().is_err());
        let request = b.pending()?.unwrap();
        assert!(b.pending()?.is_none());
        request.reply(true)?;
        assert!(!round.ready()?);
        assert!(round.commit().is_err());
        assert_eq!(request.decision()?, None);
        c.pending()?.unwrap().reply(true)?;
        assert!(round.ready()?);
        round.commit()?;
        assert!(round.commit().is_err());
        assert_eq!(request.decision()?, Some(true));
        drop(b);
        assert!(!round.closed()?);
        drop(c);
        assert!(round.closed()? && a.alone()?);
        Ok(())
    }

    #[test]
    fn refusal_is_final_and_old_replies_cannot_affect_a_retry() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let a = Member::join(dir.path(), 1, 10)?;
        let b = Member::join(dir.path(), 2, 20)?;
        let round = a.begin()?;
        let old = b.pending()?.unwrap();
        old.reply(false)?;
        old.reply(true)?;
        assert!(b.pending()?.is_none());
        assert!(round.ready().is_err() && round.commit().is_err());
        drop(round);
        let retry = a.begin()?;
        let fresh = b.pending()?.unwrap();
        old.reply(true)?;
        assert!(!retry.ready()?);
        fresh.reply(true)?;
        old.reply(false)?;
        retry.commit()?;
        assert_eq!(old.decision()?, Some(false));
        assert_eq!(fresh.decision()?, Some(true));
        fresh.reply(false)?;
        drop(b);
        assert!(retry.closed().is_err());
        Ok(())
    }

    #[test]
    fn late_join_cancels_before_or_after_commit_even_if_it_exits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let a = Member::join(dir.path(), 1, 10)?;
        for committed in [false, true] {
            let round = a.begin()?;
            assert!(round.ready()?);
            if committed {
                round.commit()?;
            }
            let newcomer = Member::join(dir.path(), 2, 20)?;
            assert!(newcomer.pending()?.is_none());
            drop(newcomer);
            assert!(round.ready().is_err() && round.commit().is_err() && round.closed().is_err());
        }
        Ok(())
    }

    #[test]
    fn a_new_window_revokes_an_exit_decision_that_a_peer_already_saw() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let a = Member::join(dir.path(), 1, 10)?;
        let b = Member::join(dir.path(), 2, 20)?;
        let round = a.begin()?;
        let request = b.pending()?.unwrap();
        request.reply(true)?;
        round.commit()?;
        assert_eq!(request.decision()?, Some(true));
        let _new_window = Member::join(dir.path(), 3, 30)?;
        assert_eq!(request.decision()?, Some(false));
        assert!(round.closed().is_err());
        Ok(())
    }

    #[test]
    fn cancelled_and_abandoned_requests_do_not_close_a_window() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let a = Member::join(dir.path(), 1, 10)?;
        let b = Member::join(dir.path(), 2, 20)?;
        let round = a.begin()?;
        let first = b.pending()?.unwrap();
        first.reply(true)?;
        drop(round);
        assert_eq!(first.decision()?, Some(false));
        let round = a.begin()?;
        let second = b.pending()?.unwrap();
        second.reply(true)?;
        round.commit()?;
        // Simulate a crashed owner: the lease was released without cleanup.
        round.lease.unlock()?;
        assert_eq!(second.decision()?, Some(false));
        drop(round);
        let abandoned = b.dir.join("members").join(&b.name);
        let waiting = a.begin()?;
        drop(b);
        File::create_new(&abandoned)?;
        assert!(waiting.ready().is_err());
        drop(waiting);
        assert!(a.alone()?);
        assert!(!abandoned.exists());
        Ok(())
    }
}
