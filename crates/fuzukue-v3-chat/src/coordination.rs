//! A bounded, opt-in conversation between active workers. The host associates
//! jobs with rooms by project identity and the exact provider allowlist.
use super::Config;
use anyhow::{ensure, Context, Result};
use std::{
    fs::File,
    io::{Seek, Write},
    path::Path,
    sync::{Arc, Mutex, Weak},
};

#[derive(Default)]
struct Room {
    notes: Vec<String>,
    readers: Vec<Weak<Mutex<File>>>,
}

#[derive(Clone, Default)]
pub struct Coordination {
    name: String,
    room: Arc<Mutex<Room>>,
}

impl Coordination {
    pub fn participant(&self, id: &str) -> Self {
        Self {
            name: fuzukue_v3::stamp(id)[..8].to_owned(),
            room: self.room.clone(),
        }
    }
    pub fn notes(&self) -> Vec<String> {
        self.room.lock().unwrap().notes.clone()
    }
    pub fn publish(&self, text: &str) -> Result<()> {
        let text = text.trim();
        ensure!(
            !text.is_empty()
                && text.len() <= 1024
                && !text.contains('\0')
                && !text.contains("sk-or-"),
            "相談は 1024 バイト以内。認証情報は送れません"
        );
        let message = format!("{} · {text}", self.name);
        let mut room = self.room.lock().unwrap();
        if room.notes.last() == Some(&message) {
            return Ok(());
        }
        if room.notes.len() >= 12 {
            room.notes.remove(0);
        }
        room.notes.push(message);
        let notes = serde_json::to_vec(&room.notes)?;
        room.readers.retain(|weak| {
            weak.upgrade()
                .is_some_and(|file| write_notes(&mut file.lock().unwrap(), &notes).is_ok())
        });
        Ok(())
    }
    // Don't follow any path after an agent has access to the checkout.
    pub(crate) fn register(&self, root: &Path) -> Result<Arc<Mutex<File>>> {
        let mut file = File::create_new(root.join(".git/fuzukue-team.json"))?;
        let mut room = self.room.lock().unwrap();
        write_notes(&mut file, &serde_json::to_vec(&room.notes)?)?;
        let handle = Arc::new(Mutex::new(file));
        room.readers.retain(|w| w.strong_count() > 0);
        room.readers.push(Arc::downgrade(&handle));
        Ok(handle)
    }
}
fn write_notes(file: &mut File, data: &[u8]) -> std::io::Result<()> {
    file.rewind()?;
    file.write_all(data)?;
    file.set_len(data.len() as u64)?;
    file.flush()
}

impl Config {
    pub fn with_supervision(
        mut self,
        enabled: bool,
        room: Option<Coordination>,
        handover: Option<String>,
    ) -> Self {
        self.handover = handover;
        self.supervised = enabled;
        self.coordination = room;
        self
    }
    pub(crate) fn can_relay(&self) -> bool {
        self.coordination.is_some()
    }
    pub(crate) fn live_notes(&self) -> Vec<String> {
        self.coordination
            .as_ref()
            .map(Coordination::notes)
            .unwrap_or_default()
    }
    pub(crate) fn relay(&self, text: &str) -> Result<()> {
        self.coordination
            .as_ref()
            .context("相談は無効です")?
            .publish(text)
    }
}

#[test]
fn live_notes_are_bounded_and_only_reach_members_until_their_worker_exits() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    std::fs::create_dir(tmp.path().join(".git"))?;
    let a = Coordination::default().participant("first");
    let b = a.participant("second");
    let reader = b.register(tmp.path())?;
    for i in 0..17 {
        a.publish(&format!("status {i}"))?;
    }
    assert_eq!(b.notes().len(), 12);
    assert!(Coordination::default().notes().is_empty());
    let file = tmp.path().join(".git/fuzukue-team.json");
    assert_eq!(
        serde_json::from_slice::<Vec<String>>(&std::fs::read(&file)?)?,
        b.notes()
    );
    drop(reader);
    a.publish("after")?;
    assert!(!std::fs::read_to_string(file)?.contains("after"));
    assert!(a.publish(&"x".repeat(1025)).is_err());
    Ok(())
}
