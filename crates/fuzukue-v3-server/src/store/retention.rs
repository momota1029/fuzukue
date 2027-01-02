//! Retention belongs to the room. Bytes may be shared across rooms and files.
//! All operations here, including the final reference check, hold the store lock.
use super::*;
use crate::inbox::{deadline, limits};
use fuzukue_v3::{InboxAction, InboxItem, Retention, TRASH_MS};
use std::collections::HashSet;

fn next(doc: &Document) -> Option<u64> {
    doc.rooms()
        .flat_map(|r| &r.inbox)
        .filter(|i| i.retention != Retention::Pinned)
        .filter_map(|i| {
            i.trashed_ms
                .map(|t| t.saturating_add(TRASH_MS))
                .or(i.expires_ms)
        })
        .min()
}

fn trash(item: &mut InboxItem, when: u64) {
    item.trashed_ms = Some(when);
    item.expires_ms = None;
    item.retention = Retention::Normal;
}

// On restart use the original deadline, never the time the app happened to open.
fn advance(doc: &mut Document, now: u64) -> HashSet<String> {
    let mut retired = HashSet::new();
    for room in doc.rooms_mut() {
        room.inbox.retain_mut(|item| {
            if item.retention == Retention::Pinned {
                return true;
            }
            if let Some(t) = item.expires_ms.filter(|&t| t <= now) {
                trash(item, t);
            }
            if item
                .trashed_ms
                .is_some_and(|t| now >= t.saturating_add(TRASH_MS))
            {
                retired.insert(item.sha256.clone());
                return false;
            }
            true
        });
    }
    retired
}

fn change(
    room: &mut Conversation,
    names: &[String],
    action: InboxAction,
    now: u64,
) -> Result<HashSet<String>> {
    if let InboxAction::Default(policy) = action {
        ensure!(names.is_empty(), "既定値の対象が不正です");
        deadline(policy, now)?;
        room.inbox_default = policy;
        return Ok(HashSet::new());
    }
    ensure!(
        !names.is_empty() && names.len() <= 1024,
        "添付を選択してください"
    );
    // Validate the complete selection before mutating even one item. A stale
    // or mixed batch must never be silently reduced to the remaining files.
    let wanted: HashSet<_> = names.iter().map(String::as_str).collect();
    ensure!(wanted.len() == names.len(), "添付が重複しています");
    let selected = |i: &InboxItem| wanted.contains(i.name.as_str());
    let mut missing = wanted.clone();
    let in_bin = matches!(action, InboxAction::Restore | InboxAction::Purge);
    for item in room.inbox.iter().filter(|i| selected(i)) {
        ensure!(missing.remove(item.name.as_str()), "添付名が重複しています");
        ensure!(item.trashed_ms.is_some() == in_bin, "添付が移動しました");
        if item.retention == Retention::Pinned {
            ensure!(
                matches!(action, InboxAction::Set(Retention::Normal)),
                "先にピンを外してください"
            );
        }
    }
    ensure!(missing.is_empty(), "添付が更新されました");
    let mut retired = HashSet::new();
    if matches!(action, InboxAction::Purge | InboxAction::DeleteNow) {
        room.inbox.retain(|item| {
            if selected(item) {
                retired.insert(item.sha256.clone());
                return false;
            }
            true
        });
    } else {
        for item in room.inbox.iter_mut().filter(|i| selected(i)) {
            match action {
                InboxAction::Set(policy) => {
                    item.expires_ms = deadline(policy, now)?;
                    item.retention = policy;
                }
                InboxAction::Trash => trash(item, now),
                InboxAction::Restore => {
                    item.trashed_ms = None;
                    item.retention = Retention::Normal;
                    item.expires_ms = None;
                }
                _ => unreachable!(),
            }
        }
    }
    limits(room)?;
    Ok(retired)
}

impl Store {
    pub(crate) fn manage_inbox(
        &mut self,
        file: &str,
        app: &str,
        base: &str,
        names: &[String],
        action: InboxAction,
    ) -> Result<Reply> {
        let now = now_ms();
        self.age_inbox(file, now)?;
        let mut doc = self.doc(file)?;
        let room = doc.room_mut(app)?;
        ensure!(
            !room.active(),
            "この対話の処理が終わってから整理してください"
        );
        ensure!(
            room.index()?.stamp == base,
            "添付が更新されました。選び直してください"
        );
        let retired = change(room, names, action, now)?;
        self.commit(file, doc)?;
        self.release_inbox(retired);
        Ok(Reply::Accepted)
    }

    // Install a durable wake-up before saving any timed item, including a draft
    // saved under a new name. A stale wake-up is harmless after a failed write.
    pub(super) fn watch_inbox(&mut self, file: &str, doc: &Document) -> Result<()> {
        let Some(due) = next(doc) else { return Ok(()) };
        let dir = self.home.join("inbox-watch");
        fs::create_dir_all(&dir)?;
        ensure!(
            dir.symlink_metadata()?.is_dir(),
            "invalid inbox watch directory"
        );
        let marker = dir.join(stamp(file));
        if !marker.try_exists()? {
            replace(&marker, file.as_bytes())?;
        }
        self.inbox_next
            .entry(file.into())
            .and_modify(|t| *t = (*t).min(due))
            .or_insert(due);
        Ok(())
    }

    pub(crate) fn age_inbox(&mut self, file: &str, now: u64) -> Result<()> {
        let doc = self.cached(file)?;
        if next(doc).is_some_and(|t| t <= now) {
            let mut doc = doc.clone();
            let retired = advance(&mut doc, now);
            self.commit(file, doc)?;
            self.release_inbox(retired);
        }
        Ok(())
    }

    pub(crate) fn sweep_inboxes(&mut self) -> Result<()> {
        let dir = self.home.join("inbox-watch");
        if !dir.try_exists()? {
            return Ok(());
        }
        ensure!(
            dir.symlink_metadata()?.is_dir(),
            "invalid inbox watch directory"
        );
        let now = now_ms();
        for result in fs::read_dir(dir)? {
            let run = || -> Result<()> {
                let e = result?;
                if !e.file_type()?.is_file() || e.file_name().len() != 64 {
                    return Ok(());
                }
                regular(&e.path(), 64 * 1024)?;
                let file = fs::read_to_string(e.path())?;
                ensure!(
                    e.file_name().as_os_str() == std::ffi::OsStr::new(&stamp(&file)),
                    "invalid inbox watch"
                );
                if self.inbox_next.get(&file).is_some_and(|&due| due > now) {
                    return Ok(());
                }
                if self.path(&file).try_exists()? {
                    self.age_inbox(&file, now)?;
                    if let Some(t) = next(self.cached(&file)?) {
                        self.inbox_next.insert(file, t);
                        return Ok(());
                    }
                }
                self.inbox_next.remove(&file);
                fs::remove_file(e.path())?;
                Ok(())
            };
            if let Err(e) = run() {
                eprintln!("inbox watch: {e:#}")
            }
        }
        Ok(())
    }

    fn release_inbox(&self, retired: HashSet<String>) {
        if retired.is_empty() {
            return;
        }
        // The conversation was already saved. On any uncertain reference keep
        // the bytes. Never scan workspace directories or ordinary copy folders.
        if let Err(e) = release(&self.home, retired) {
            eprintln!("inbox bytes retained: {e:#}");
        }
    }
}

#[derive(Deserialize, Default)]
struct Links {
    #[serde(default)]
    inbox: Vec<InboxItem>,
}

#[derive(Deserialize)]
struct References {
    #[serde(default)]
    inbox: Vec<InboxItem>,
    #[serde(default)]
    rooms: HashMap<String, Links>,
    #[serde(rename = "turns")]
    _turns: serde::de::IgnoredAny,
}

fn release(home: &Path, mut hashes: HashSet<String>) -> Result<()> {
    for e in fs::read_dir(home)? {
        let e = e?;
        let path = e.path();
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.extension().is_none_or(|x| x != "json")
            || id.len() != 64
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
        {
            continue;
        }
        ensure!(e.file_type()?.is_file(), "invalid transcript");
        let doc: References = serde_json::from_slice(&fs::read(path)?)?;
        for i in doc
            .inbox
            .iter()
            .chain(doc.rooms.values().flat_map(|r| &r.inbox))
        {
            hashes.remove(&i.sha256);
        }
        if hashes.is_empty() {
            return Ok(());
        }
    }
    let dir = home.join("inbox");
    ensure!(dir.symlink_metadata()?.is_dir(), "invalid inbox directory");
    for id in hashes {
        ensure!(
            id.len() == 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "invalid inbox id"
        );
        let path = dir.join(&id);
        if !path.try_exists()? {
            continue;
        }
        regular(&path, fuzukue_v3::UPLOAD_LIMIT)?;
        ensure!(stamp(fs::read(&path)?) == id, "changed inbox bytes");
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::{persist, prepare, read};
    use fuzukue_v3::{Upload, INBOX_MINUTES};

    fn upload(name: &str) -> Upload {
        Upload {
            name: name.into(),
            data: "YWJj".into(),
            retention: None,
        }
    }

    #[test]
    fn legacy_and_presets() -> Result<()> {
        let mut doc: Document = serde_json::from_str(
            r#"{"apps":{},"turns":[],
            "inbox":[{"name":"old","sha256":"old","bytes":1,"mime":"text/plain"}]}"#,
        )?;
        assert_eq!(doc.previous.inbox_default, Retention::Normal);
        assert!(advance(&mut doc, u64::MAX).is_empty());
        assert!(doc.previous.inbox[0].visible_at(u64::MAX));
        assert_eq!(doc.previous.inbox[0].added_ms, 0);
        assert!(deadline(Retention::Minutes(0), 3).is_err());
        assert!(deadline(Retention::Minutes(31), 3).is_err());
        for &n in INBOX_MINUTES {
            assert_eq!(
                deadline(Retention::Minutes(n), 3)?,
                Some(3 + u64::from(n) * 60_000)
            );
        }
        Ok(())
    }

    #[test]
    fn exact_boundary_restore_and_pin() -> Result<()> {
        let mut doc = Document::default();
        let names = vec!["a".into()];
        prepare(&mut doc.previous, vec![upload("a"), upload("b")])?;
        change(
            &mut doc.previous,
            &names,
            InboxAction::Set(Retention::Minutes(30)),
            100,
        )?;
        assert!(advance(&mut doc, 1_800_099).is_empty());
        assert!(doc.previous.inbox[0].visible_at(1_800_099));
        assert!(!doc.previous.inbox[0].visible_at(1_800_100));
        assert!(advance(&mut doc, 1_800_100).is_empty());
        assert_eq!(doc.previous.inbox[0].trashed_ms, Some(1_800_100));
        change(&mut doc.previous, &names, InboxAction::Restore, 1_800_101)?;
        assert_eq!(next(&doc), None);
        change(
            &mut doc.previous,
            &names,
            InboxAction::Set(Retention::Pinned),
            4_000_000,
        )?;
        let batch = vec!["b".into(), "a".into()];
        assert!(change(&mut doc.previous, &batch, InboxAction::Trash, 4_000_001).is_err());
        assert!(doc.previous.inbox.iter().all(|i| i.trashed_ms.is_none()));
        change(
            &mut doc.previous,
            &names,
            InboxAction::Set(Retention::Normal),
            4_000_002,
        )?;
        change(&mut doc.previous, &batch, InboxAction::Trash, 4_000_003)?;
        assert!(advance(&mut doc, 4_000_002 + TRASH_MS).is_empty());
        assert_eq!(advance(&mut doc, 4_000_003 + TRASH_MS).len(), 1);
        assert!(doc.previous.inbox.is_empty());
        Ok(())
    }

    #[test]
    fn upload_does_not_shorten_existing_and_reset_is_scoped() -> Result<()> {
        let mut room = Conversation::default();
        prepare(&mut room, vec![upload("a")])?;
        change(
            &mut room,
            &[],
            InboxAction::Default(Retention::Minutes(60)),
            0,
        )?;
        let mut once = upload("b");
        once.retention = Some(Retention::Minutes(1440));
        prepare(&mut room, vec![upload("a"), once, upload("c")])?;
        assert_eq!(room.inbox.len(), 4);
        assert_eq!(room.inbox[0].expires_ms, None);
        assert_eq!(room.inbox[1].name, "(2) a");
        assert_eq!(room.inbox[1].retention, Retention::Minutes(60));
        assert_eq!(room.inbox[2].retention, Retention::Minutes(1440));
        assert_eq!(room.inbox[3].retention, Retention::Minutes(60));
        Ok(())
    }

    #[test]
    fn expired_is_unreadable_and_old_trash_is_swept_on_restart() -> Result<()> {
        let root = tempfile::tempdir()?;
        let home = root.path().join("history");
        let mut store = Store::open(root.path(), &home)?;
        let mut doc = Document::default();
        let p = prepare(&mut doc.previous, vec![upload("gone")])?;
        persist(&home, &doc.previous, p)?;
        change(
            &mut doc.previous,
            &["gone".into()],
            InboxAction::Set(Retention::Minutes(30)),
            1,
        )?;
        assert!(read(&home, &doc.previous, "gone").is_err());
        assert!(persist(&home, &doc.previous, vec![])?.is_empty());
        store.commit(DIALOGUE, doc)?;
        drop(store);
        let mut store = Store::open(root.path(), &home)?;
        store.sweep_inboxes()?;
        assert!(store.doc(DIALOGUE)?.previous.inbox.is_empty());
        assert!(!home.join("inbox").join(stamp(b"abc")).exists());
        Ok(())
    }

    #[test]
    fn retry_reuses_deadline_and_bad_input_keeps_bytes() -> Result<()> {
        let mut room = Conversation::default();
        let mut file = upload("a");
        file.retention = Some(Retention::Minutes(30));
        let first = prepare(&mut room, vec![file.clone()])?;
        let retry = crate::inbox::prepare_request(&mut room, vec![file], Some(vec!["a".into()]))?;
        assert_eq!(first, retry);
        assert_eq!(room.inbox.len(), 1);
        let home = tempfile::tempdir()?;
        persist(home.path(), &room, first)?;
        let hash = stamp(b"abc");
        fs::write(home.path().join(format!("{}.json", stamp("bad"))), b"{")?;
        assert!(release(home.path(), HashSet::from([hash.clone()])).is_err());
        assert!(home.path().join("inbox").join(hash).is_file());
        Ok(())
    }

    #[test]
    fn delete_now_checks_pin_and_location_before_removing_anything() -> Result<()> {
        let mut doc = Document::default();
        let a = vec!["a".into()];
        let b = vec!["b".into()];
        let room = &mut doc.previous;
        prepare(room, vec![upload("a"), upload("b")])?;
        change(room, &a, InboxAction::Set(Retention::Minutes(10)), 10)?;
        change(room, &a, InboxAction::Set(Retention::Pinned), 11)?;
        assert_eq!(room.inbox[0].expires_ms, None);
        assert!(change(room, &a, InboxAction::DeleteNow, 12).is_err());
        assert!(change(room, &a, InboxAction::Trash, 12).is_err());
        change(room, &a, InboxAction::Set(Retention::Normal), 13)?;
        assert!(change(room, &["a".into(), "a".into()], InboxAction::DeleteNow, 14).is_err());
        assert!(change(room, &a, InboxAction::Purge, 15).is_err());
        change(room, &b, InboxAction::Trash, 16)?;
        assert!(change(room, &b, InboxAction::DeleteNow, 17).is_err());
        assert_eq!(room.inbox.len(), 2);
        assert_eq!(
            change(room, &a, InboxAction::DeleteNow, 18)?,
            HashSet::from([stamp(b"abc")])
        );
        assert_eq!(room.inbox.len(), 1);
        assert_eq!(room.inbox[0].name, "b");
        assert_eq!(room.inbox[0].trashed_ms, Some(16));
        Ok(())
    }

    #[test]
    fn delete_now_rejects_the_whole_invalid_batch() -> Result<()> {
        let mut room = Conversation::default();
        prepare(&mut room, vec![upload("a"), upload("pin"), upload("bin")])?;
        change(
            &mut room,
            &["pin".into()],
            InboxAction::Set(Retention::Pinned),
            1,
        )?;
        change(&mut room, &["bin".into()], InboxAction::Trash, 2)?;
        let before = room.inbox.clone();
        assert!(change(&mut room, &[], InboxAction::DeleteNow, 3).is_err());
        for other in ["missing", "a", "pin", "bin"] {
            let batch = ["a".to_owned(), other.to_owned()];
            assert!(change(&mut room, &batch, InboxAction::DeleteNow, 3).is_err());
            assert_eq!(room.inbox, before);
        }
        Ok(())
    }

    #[test]
    fn delete_now_commits_only_the_confirmed_batch_and_keeps_shared_bytes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let home = root.path().join("history");
        let mut store = Store::open(root.path(), &home)?;
        let mut doc = Document::default();
        let room = &mut doc.previous;
        let mut unique = upload("unique");
        unique.data = "ZGVm".into();
        let pending = prepare(room, vec![upload("shared"), unique, upload("keep")])?;
        persist(&home, room, pending)?;
        let batch = ["unique".to_owned(), "shared".to_owned()];
        let base = room.index()?.stamp.clone();
        store.commit(DIALOGUE, doc)?;
        let pin = InboxAction::Set(Retention::Pinned);
        store.manage_inbox(DIALOGUE, "", &base, &["keep".into()], pin)?;
        let delete = InboxAction::DeleteNow;
        assert!(store
            .manage_inbox(DIALOGUE, "", &base, &batch, delete)
            .is_err());
        let live = store.doc(DIALOGUE)?.previous;
        assert_eq!(live.inbox.len(), 3);
        for name in &batch {
            read(&home, &live, name)?;
        }

        let fresh = live.index()?.stamp.clone();
        store.manage_inbox(DIALOGUE, "", &fresh, &batch, delete)?;
        drop(store);
        let mut store = Store::open(root.path(), &home)?;
        let saved = store.doc(DIALOGUE)?.previous;
        assert_eq!(saved.inbox.len(), 1);
        assert_eq!(saved.inbox[0].retention, Retention::Pinned);
        read(&home, &saved, "keep")?;
        for name in &batch {
            assert!(read(&home, &saved, name).is_err());
        }
        assert!(!home.join("inbox").join(stamp(b"def")).exists());
        Ok(())
    }

    #[test]
    fn delete_now_survives_restart_and_preserves_history_and_shared_bytes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let home = root.path().join("history");
        let mut store = Store::open(root.path(), &home)?;
        let mut doc = Document::default();
        let names = vec!["a".into()];
        let pending = prepare(&mut doc.previous, vec![upload("a"), upload("b")])?;
        persist(&home, &doc.previous, pending)?;
        doc.previous.turns.push(Turn {
            attachments: names.clone(),
            phase: Phase::Done,
            ..Default::default()
        });
        let other = vec!["b".into()];
        change(&mut doc.previous, &other, InboxAction::Trash, now_ms())?;
        let base = doc.previous.index()?.stamp.clone();
        store.commit(DIALOGUE, doc)?;
        store.manage_inbox(DIALOGUE, "", &base, &names, InboxAction::DeleteNow)?;
        let path = home.join("inbox").join(stamp(b"abc"));
        assert!(path.is_file());
        drop(store);
        let mut store = Store::open(root.path(), &home)?;
        let mut doc = store.doc(DIALOGUE)?;
        assert_eq!(doc.previous.turns[0].attachments, names);
        assert!(read(&home, &doc.previous, "a").is_err());
        assert_eq!(doc.previous.inbox.len(), 1);
        assert!(doc.previous.inbox[0].trashed_ms.is_some());
        let fresh = doc.previous.index()?.stamp.clone();
        store.manage_inbox(DIALOGUE, "", &fresh, &other, InboxAction::Purge)?;
        assert!(!path.exists());
        doc = store.doc(DIALOGUE)?;
        assert!(doc.previous.inbox.is_empty());
        let p = prepare(&mut doc.previous, vec![upload("a")])?;
        assert_eq!(p[0].0.name, "(2) a");
        Ok(())
    }

    #[test]
    fn stale_or_busy_delete_now_preserves_the_live_item() -> Result<()> {
        let root = tempfile::tempdir()?;
        let home = root.path().join("history");
        let mut store = Store::open(root.path(), &home)?;
        let mut doc = Document::default();
        let names = vec!["a".into()];
        let p = prepare(&mut doc.previous, vec![upload("a")])?;
        persist(&home, &doc.previous, p)?;
        let base = doc.previous.index()?.stamp.clone();
        store.commit(DIALOGUE, doc)?;
        store.manage_inbox(
            DIALOGUE,
            "",
            &base,
            &names,
            InboxAction::Set(Retention::Minutes(30)),
        )?;
        assert!(store
            .manage_inbox(DIALOGUE, "", &base, &names, InboxAction::DeleteNow)
            .is_err());
        let mut doc = store.doc(DIALOGUE)?;
        doc.previous.turns.push(Turn::default());
        store.commit(DIALOGUE, doc)?;
        let busy = store.doc(DIALOGUE)?.previous.index()?.stamp.clone();
        assert!(store
            .manage_inbox(DIALOGUE, "", &busy, &names, InboxAction::DeleteNow)
            .is_err());
        let mut doc = store.doc(DIALOGUE)?;
        read(&home, &doc.previous, "a")?;
        doc.previous.turns[0].phase = Phase::Done;
        store.commit(DIALOGUE, doc)?;
        let settled = store.doc(DIALOGUE)?.previous.index()?.stamp.clone();
        store.manage_inbox(DIALOGUE, "", &settled, &names, InboxAction::DeleteNow)?;
        assert!(!home.join("inbox").join(stamp(b"abc")).exists());
        Ok(())
    }

    #[test]
    fn stale_change_and_shared_content_across_rooms() -> Result<()> {
        let root = tempfile::tempdir()?;
        let home = root.path().join("history");
        let mut store = Store::open(root.path(), &home)?;
        let mut doc = Document::default();
        let p = prepare(&mut doc.previous, vec![upload("a")])?;
        persist(&home, &doc.previous, p)?;
        let mut other = Document::default();
        prepare(other.room_mut("book")?, vec![upload("b")])?;
        store.commit("other.yu", other)?;
        let base = doc.previous.index()?.stamp.clone();
        store.commit(DIALOGUE, doc)?;
        let names = vec!["a".into()];
        store.manage_inbox(DIALOGUE, "", &base, &names, InboxAction::Trash)?;
        assert!(store
            .manage_inbox(DIALOGUE, "", &base, &names, InboxAction::Purge)
            .is_err());
        let newer = store.doc(DIALOGUE)?.previous.index()?.stamp.clone();
        store.manage_inbox(DIALOGUE, "", &newer, &names, InboxAction::Purge)?;
        let other = store.doc("other.yu")?;
        read(&home, other.room("other.yu", "book").unwrap(), "b")?;
        Ok(())
    }
}
