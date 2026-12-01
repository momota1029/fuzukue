//! Portable checkpoint deltas for single-file threads. The Markdown base stays
//! unchanged until the regular checkpoint path folds in the append log.

use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

use super::*;

const MAGIC: &[u8; 8] = b"FUZAPP01";
const MAX_HEADER: usize = 4096;
const MAX_FRAME: usize = 8 * 1024 * 1024;
const MAX_LOG: u64 = 16 * 1024 * 1024;
pub(super) const MIN_BASE: u64 = 4 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    device: u64,
    inode: u64,
    length: u64,
    modified: SystemTime,
    changed: (i64, i64),
}

impl Stamp {
    fn new(meta: Metadata) -> Result<Self> {
        ensure!(meta.is_file(), "thread append path is not a regular file");
        Ok(Self {
            device: meta.dev(), inode: meta.ino(), length: meta.len(),
            modified: meta.modified()?, changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Header {
    session: String,
    base: Stamp,
    digest: String,
    generation: String,
}

#[derive(Clone)]
pub(super) struct Head {
    header: Header,
    base: Stamp,
    log: Stamp,
    end: u64,
    next: u64,
}

impl Head {
    pub(super) fn checkpoint(&self) -> &str {
        &self.header.generation
    }
}

#[derive(Serialize, Deserialize)]
struct Change {
    sequence: u64,
    front: Front,
    count: usize,
    entries: Vec<(usize, String)>,
}

fn path_for(path: &Path) -> PathBuf {
    let mut name = path.file_name().expect("thread filename").to_os_string();
    name.push(".fuzukue-log");
    path.with_file_name(name)
}

fn open_log(path: &Path, write: bool) -> std::io::Result<File> {
    use rustix::fs::OFlags;
    File::options().read(true).write(write).custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32).open(path)
}

fn base_digest(file: &File) -> Result<String> {
    let mut digest = Sha256::new();
    let mut input = BufReader::new(file);
    let position = input.stream_position()?;
    input.seek(SeekFrom::Start(0))?;
    std::io::copy(&mut input, &mut digest)?;
    input.seek(SeekFrom::Start(position))?;
    Ok(format!("{:x}", digest.finalize()))
}

fn frame(data: &[u8], output: &mut impl Write) -> Result<()> {
    output.write_all(&(data.len() as u32).to_le_bytes())?;
    output.write_all(data)?;
    output.write_all(&Sha256::digest(data))?;
    Ok(())
}

/// A short final frame was interrupted before its checksum could be read.
fn read_frame(
    input: &mut BufReader<&File>, end: u64, limit: usize,
) -> Result<Option<Vec<u8>>> {
    let left = end.checked_sub(input.stream_position()?).context("thread append log shrank")?;
    if left < 4 {
        return Ok(None);
    }
    let mut length = [0; 4];
    input.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    ensure!(length > 0 && length <= limit, "invalid thread append frame size");
    if left < (4 + length + 32) as u64 {
        return Ok(None);
    }
    let mut data = vec![0; length];
    let mut checksum = [0; 32];
    input.read_exact(&mut data)?;
    input.read_exact(&mut checksum)?;
    ensure!(Sha256::digest(&data)[..] == checksum, "invalid thread append checksum");
    Ok(Some(data))
}

fn read_header(input: &mut BufReader<&File>, stamp: &Stamp) -> Result<Header> {
    let mut magic = [0; MAGIC.len()];
    input.read_exact(&mut magic)?;
    ensure!(&magic == MAGIC, "unsupported thread append format");
    let data = read_frame(input, stamp.length, MAX_HEADER)?.context("incomplete thread append header")?;
    Ok(serde_json::from_slice(&data)?)
}

fn scan(
    input: &mut BufReader<&File>, limit: u64, session: &str,
    mut apply: impl FnMut(Change) -> Result<()>,
) -> Result<(u64, u64)> {
    let mut committed = input.stream_position()?;
    let mut next = 1;
    while let Some(data) = read_frame(input, limit, MAX_FRAME)? {
        let change: Change = serde_json::from_slice(&data)?;
        ensure!(change.front.id == session, "thread ID in append log differs from Markdown");
        ensure!(change.sequence == next, "thread append sequence is out of order");
        apply(change)?;
        committed = input.stream_position()?;
        next += 1;
    }
    Ok((committed, next))
}

pub(super) fn inspect(
    path: &Path, base_file: &File, front: &mut Front,
) -> Result<Option<Head>> {
    let log_path = path_for(path);
    let file = match open_log(&log_path, false) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let base = Stamp::new(base_file.metadata()?)?;
    let log = Stamp::new(file.metadata()?)?;
    let mut input = BufReader::new(&file);
    let header = read_header(&mut input, &log)?;
    ensure!(header.session == front.id, "append log is for a different thread");
    if front.append_checkpoint.as_ref() == Some(&header.generation) {
        return Ok(None);
    }
    ensure!(log.length <= MAX_LOG, "thread append log exceeds its size limit");
    ensure!(base == header.base || header.digest == base_digest(base_file)?,
        "Markdown changed while its thread append log still holds updates");
    let session = front.id.clone();
    let (end, next) = scan(&mut input, log.length, &session, |change| {
        *front = change.front;
        Ok(())
    })?;
    ensure!(Stamp::new(fs::symlink_metadata(path)?)? == base
        && Stamp::new(fs::symlink_metadata(log_path)?)? == log,
        "thread changed while reading append log");
    Ok(Some(Head { header, base, log, end, next }))
}

pub(super) fn apply(path: &Path, head: &Head, mut transcript: Transcript) -> Result<Transcript> {
    verify(path, Some(head), None)?;
    let log_path = path_for(path);
    let file = open_log(&log_path, false)?;
    ensure!(Stamp::new(file.metadata()?)? == head.log, "thread append log changed before loading");
    let mut input = BufReader::new(&file);
    read_header(&mut input, &head.log)?;
    let (end, next) = scan(&mut input, head.end, &head.header.session, |change| {
        transcript.items.truncate_append(change.count);
        let mut previous = None;
        for (position, data) in change.entries {
            ensure!(position < change.count && previous.is_none_or(|old| position > old),
                "invalid thread append entry position");
            ensure!(!data.as_bytes().contains(&0), "NUL bytes in append entry");
            let part = data.strip_prefix(ENTRY).and_then(|raw| raw.strip_suffix("\n\n"))
                .context("invalid thread append entry")?;
            let mut entry = Transcript::decode_entry(part)?;
            ensure!(can_append(&entry), "thread append entry requires a checkpoint");
            if let Some(tool) = &mut entry.meta.tool {
                if let Some(output) = tool.output.as_mut().filter(|_| tool.payloads.output.is_some() && tool.name != "delegate") {
                    *output = payloads::output_preview(output, false);
                }
            }
            transcript.items.put_append(position, entry)?;
            previous = Some(position);
        }
        ensure!(transcript.items.len() == change.count, "incomplete thread append entries");
        Ok(())
    })?;
    ensure!(end == head.end && next == head.next, "thread append log lost a checkpoint");
    verify(path, Some(head), None)?;

    let mut recovered = Transcript::default();
    for entry in transcript.items.into_vec() {
        recovered.push(entry);
    }
    ensure!(recovered.index.len() == recovered.items.len(), "duplicate thread append entries");
    Ok(recovered)
}

/// Called under the existing thread save directory lock on writes. A stale
/// server must never truncate another writer's frames or fold an older view.
pub(super) fn verify(path: &Path, head: Option<&Head>, checkpoint: Option<&str>) -> Result<()> {
    let log_path = path_for(path);
    if let Some(head) = head {
        let base = Stamp::new(fs::symlink_metadata(path)?)?;
        if base != head.base {
            // Creating a previous-generation hard link may change ctime
            // before a checkpoint that fails to publish.
            ensure!(base.inode == head.base.inode && base.device == head.base.device
                && base.length == head.base.length && base.modified == head.base.modified
                && base_digest(&File::open(path)?)? == head.header.digest
                && Stamp::new(fs::symlink_metadata(path)?)? == base, "thread Markdown changed on disk");
        }
        ensure!(Stamp::new(fs::symlink_metadata(log_path)?)? == head.log, "thread append log changed on disk");
    } else {
        match open_log(&log_path, false) {
            Ok(file) => {
                let stamp = Stamp::new(file.metadata()?)?;
                let header = read_header(&mut BufReader::new(&file), &stamp)?;
                ensure!(Some(header.generation.as_str()) == checkpoint, "thread append log appeared on disk");
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn can_append(entry: &Entry) -> bool {
    entry.meta.tool.as_ref().is_none_or(|tool| {
        tool.input_source.is_none() && tool.output_source.is_none()
            && (tool.payloads.input.is_some() || tool.input.as_ref().and_then(payloads::oversized_input).is_none())
            && (tool.payloads.output.is_some() || tool.output.as_deref().is_none_or(|text| !payloads::needs_output_preview(text)))
    })
}

pub(super) fn append(
    path: &Path, front: &Front, items: &Entries, expected: &FileVersion, current: Option<&Head>,
) -> Result<Option<Head>> {
    let Some(positions) = items.append_positions() else { return Ok(None) };
    verify(path, current, front.append_checkpoint.as_deref())?;
    let base_file = File::open(path)?;
    let meta = base_file.metadata()?;
    ensure!(&FileVersion::read(meta.clone())? == expected, "thread Markdown changed on disk");
    let base = Stamp::new(meta)?;
    let mut entries = Vec::new();
    let mut bytes = 0;
    for position in positions {
        if !can_append(&items[position]) {
            return Ok(None);
        }
        let mut data = Vec::new();
        Transcript::write_entry(&items[position], &mut data)?;
        ensure!(!data.contains(&0), "NUL bytes in append entry");
        bytes += data.len();
        if bytes > MAX_FRAME { return Ok(None); }
        entries.push((position, String::from_utf8(data)?));
    }
    let sequence = current.map_or(1, |head| head.next);
    let data = serde_json::to_vec(&Change { sequence, front: front.clone(), count: items.len(), entries })?;
    if data.len() > MAX_FRAME {
        return Ok(None);
    }
    ensure!(Stamp::new(fs::symlink_metadata(path)?)? == base, "thread Markdown changed while saving");
    let log_path = path_for(path);
    let frame_size = (4 + data.len() + 32) as u64;
    let (header, end) = if let Some(head) = current {
        if head.end + frame_size > MAX_LOG {
            return Ok(None);
        }
        let mut file = open_log(&log_path, true)?;
        ensure!(Stamp::new(file.metadata()?)? == head.log, "thread append log changed while opening");
        if head.end != head.log.length {
            // Only an incomplete suffix seen at load time can be removed.
            file.set_len(head.end)?;
        }
        file.seek(SeekFrom::Start(head.end))?;
        frame(&data, &mut file)?;
        file.sync_data()?;
        (head.header.clone(), head.end + frame_size)
    } else {
        let header = Header {
            session: front.id.clone(),
            base: base.clone(),
            digest: base_digest(&base_file)?,
            generation: format!("{:032x}", rand::random::<u128>()),
        };
        ensure!(Stamp::new(fs::symlink_metadata(path)?)? == base, "thread Markdown changed during append migration");
        let encoded = serde_json::to_vec(&header)?;
        ensure!(encoded.len() <= MAX_HEADER, "thread append header too large");
        durable::write(&log_path, |output| {
            output.write_all(MAGIC)?;
            frame(&encoded, output)?;
            frame(&data, output)
        })?;
        let end = (MAGIC.len() + 4 + encoded.len() + 32) as u64 + frame_size;
        (header, end)
    };
    let log = Stamp::new(fs::symlink_metadata(&log_path)?)?;
    ensure!(log.length == end && Stamp::new(fs::symlink_metadata(path)?)? == base,
        "thread changed during append");
    tracing::debug!(session = front.id, bytes = frame_size, "appended thread checkpoint");
    Ok(Some(Head { header, base, log, end, next: sequence + 1 }))
}

pub(super) fn remove_folded(path: &Path, checkpoint: &str) -> Result<()> {
    verify(path, None, Some(checkpoint))?;
    match fs::remove_file(path_for(path)) {
        Ok(()) => durable::sync_dir(path.parent().expect("thread directory"))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        project: tempfile::TempDir,
        state: tempfile::TempDir,
        id: String,
        markdown: PathBuf,
    }

    impl Fixture {
        fn load(&self) -> Store {
            Store::load(self.project.path(), self.state.path(), &Default::default())
        }

        fn load_writer(&self) -> Store {
            let mut store = self.load();
            store.threads.get_mut(&self.id).unwrap().transcript.source.as_mut().unwrap().track_appends = true;
            store
        }

        fn new(bytes: usize) -> Result<Self> {
            let project = tempfile::tempdir()?;
            let state = tempfile::tempdir()?;
            let mut store = Store::load(project.path(), state.path(), &Default::default());
            let id = store.create(None)?;
            let thread = store.threads.get_mut(&id).unwrap();
            let markdown = thread.path.clone();
            let chunks = bytes.div_ceil(64 * 1024);
            for index in 0..chunks {
                thread.transcript.observe(&ServerEvent::TextDelta {
                    session: id.clone(), item: format!("seed-{index}"), actor: Actor::System,
                    text: "x".repeat(64 * 1024),
                });
            }
            thread.save("synthetic")?;
            Ok(Self { project, state, id, markdown })
        }

        fn prompt(&self, store: &mut Store, item: &str, text: &str, to_worker: bool) -> Result<bool> {
            store.observe(&ServerEvent::UserPrompt {
                session: self.id.clone(), item: item.into(), text: text.into(),
                paths: vec!["synthetic.txt".into()], to_worker,
            }, false)
        }

        fn end(&self, store: &mut Store) -> Result<bool> {
            store.observe(&ServerEvent::TurnEnded { session: self.id.clone(), actor: Actor::Claude }, true)
        }
    }

    #[test]
    fn portable_changes_survive_restart_and_fold_to_legacy_markdown() -> Result<()> {
        let fixture = Fixture::new(MIN_BASE as usize)?;
        let original = fs::read(&fixture.markdown)?;
        let mut store = fixture.load_writer();
        assert!(fixture.prompt(&mut store, "user-1", "Synthetic title", false)?);
        store.observe(&ServerEvent::TextDelta {
            session: fixture.id.clone(), item: "seed-0".into(), actor: Actor::System,
            text: " changed earlier entry".into(),
        }, false)?;
        assert!(!fixture.prompt(&mut store, "worker-1", "Synthetic instruction", true)?);
        assert!(fixture.end(&mut store)?);
        let log_path = path_for(&fixture.markdown);
        let log = fs::read(&log_path)?;
        assert_eq!(fs::read(&fixture.markdown)?, original);
        assert!(log.len() < original.len() / 10);
        assert!(!fixture.load().threads[&fixture.id].transcript.dirty.get());
        drop(store);

        // The updated state travels with the Markdown and its append log,
        // without the local timeline or inode identity.
        let another = tempfile::tempdir()?;
        let copied = another.path().join("copy.md");
        fs::copy(&fixture.markdown, &copied)?;
        fs::copy(&log_path, path_for(&copied))?;
        let thread = Thread::read_lazy(copied, &state::Timeline::open(another.path()), false)?;
        assert_eq!(thread.front.title, "Synthetic title");
        assert_eq!(thread.front.completed_partner_turns, Some(1));
        thread.transcript.check()?;
        assert!(thread.transcript.items[0].text.ends_with(" changed earlier entry"));
        let position = thread.transcript.index["worker-1"];
        assert_eq!(thread.transcript.items[position].meta.attachments, ["synthetic.txt"]);
        assert_eq!(thread.transcript.items[position].meta.turn_ends, [Actor::Claude]);

        let mut store = fixture.load();
        assert!(store.threads[&fixture.id].transcript.loaded.get().is_none());
        store.flush_dirty_transcripts("shutdown_flush", |_| false)?;
        assert!(!log_path.exists());
        let folded = Thread::read(fixture.markdown.clone())?;
        assert_eq!(folded.front.title, "Synthetic title");
        assert_eq!(folded.transcript.items.len(), thread.transcript.items.len());

        // Crash after Markdown publication and before unlinking the log.
        fs::write(&log_path, log)?;
        let reopened = fixture.load();
        assert!(reopened.threads[&fixture.id].transcript.source.as_ref().unwrap().append.is_none());
        assert_eq!(reopened.threads[&fixture.id].transcript.items.len(), folded.transcript.items.len());
        Ok(())
    }

    #[test]
    fn torn_final_frame_is_ignored_and_next_append_repairs_it() -> Result<()> {
        let fixture = Fixture::new(MIN_BASE as usize)?;
        let mut store = fixture.load_writer();
        fixture.prompt(&mut store, "first", "First", true)?;
        let log_path = path_for(&fixture.markdown);
        let committed = log_path.metadata()?.len() as usize;
        fixture.prompt(&mut store, "second", "Second", true)?;
        let all = fs::read(&log_path)?;
        drop(store);

        for cut in [committed + 2, committed + 20, all.len() - 1] {
            fs::write(&log_path, &all[..cut])?;
            let mut reopened = fixture.load_writer();
            let transcript = &reopened.threads[&fixture.id].transcript;
            transcript.check()?;
            assert!(transcript.index.contains_key("first"));
            assert!(!transcript.index.contains_key("second"));
            fixture.prompt(&mut reopened, "retry", "Retry", true)?;
            drop(reopened);
            let checked = fixture.load();
            assert!(checked.threads[&fixture.id].transcript.index.contains_key("retry"));
        }

        // A complete, corrupt frame must fail closed, even at EOF.
        let mut corrupt = all;
        *corrupt.last_mut().unwrap() ^= 1;
        fs::write(&log_path, corrupt)?;
        let reopened = fixture.load();
        assert!(!reopened.threads.contains_key(&fixture.id));
        assert!(!reopened.damaged_files.is_empty());
        Ok(())
    }

    #[test]
    fn workspace_journal_replays_over_the_append_checkpoint() -> Result<()> {
        let fixture = Fixture::new(MIN_BASE as usize)?;
        let mut writer = state::TimelineWriter::open(fixture.state.path())?;
        let mut store = Store::load_indexed(fixture.project.path(), fixture.state.path(),
            fixture.project.path(), &Default::default(), writer.timeline());
        store.threads.get_mut(&fixture.id).unwrap().transcript.source.as_mut().unwrap().track_appends = true;
        let prompt = ServerEvent::UserPrompt {
            session: fixture.id.clone(), item: "prompt".into(), text: "Synthetic prompt".into(),
            paths: Vec::new(), to_worker: false,
        };
        let reply = |text: &str| ServerEvent::TextDelta {
            session: fixture.id.clone(), item: "reply".into(), actor: Actor::Claude, text: text.into(),
        };
        let end = ServerEvent::TurnEnded { session: fixture.id.clone(), actor: Actor::Claude };
        for (seq, event) in [(1, prompt), (2, reply("Synthetic")), (3, reply(" reply")), (4, end)] {
            store.prepare_event(&event);
            writer.append(&fuzukue_proto::Envelope { workspace: None, seq, event: event.clone() });
            store.observe(&event, seq == 4)?;
        }
        assert!(path_for(&fixture.markdown).exists());
        // Simulate a crash after the journal sync for a later stream delta.
        writer.append(&fuzukue_proto::Envelope { workspace: None, seq: 5, event: reply(" suffix") });
        drop((writer, store));
        let reopened = fixture.load();
        let transcript = &reopened.threads[&fixture.id].transcript;
        transcript.check()?;
        let entry = &transcript.items[transcript.index["reply"]];
        assert_eq!(entry.text, "Synthetic reply suffix");
        assert_eq!(entry.meta.turn_ends, [Actor::Claude]);
        Ok(())
    }

    #[test]
    fn another_writer_or_an_external_markdown_edit_cannot_be_overwritten() -> Result<()> {
        let fixture = Fixture::new(MIN_BASE as usize)?;
        let mut first = fixture.load_writer();
        let mut stale = fixture.load_writer();
        stale.threads[&fixture.id].transcript.check()?;
        fixture.prompt(&mut first, "first", "First", true)?;
        let path = path_for(&fixture.markdown);
        let committed = fs::read(&path)?;
        assert!(fixture.prompt(&mut stale, "stale", "Stale", true).is_err());
        assert!(stale.flush_dirty_transcripts("shutdown_flush", |_| false).is_err());
        assert_eq!(fs::read(&path)?, committed);

        let mut file = File::options().append(true).open(&fixture.markdown)?;
        file.write_all(b"external change\n\n")?;
        assert!(fixture.prompt(&mut first, "changed", "Changed", true).is_err());
        assert_eq!(fs::read(&path)?, committed);
        let reopened = fixture.load();
        assert!(!reopened.threads.contains_key(&fixture.id));
        Ok(())
    }

    #[test]
    #[ignore = "synthetic performance measurement"]
    fn measure_append_save_volume() -> Result<()> {
        for append in [false, true] {
            let fixture = Fixture::new(32 * 1024 * 1024)?;
            let mut store = if append { fixture.load_writer() } else { fixture.load() };
            let base_bytes = fixture.markdown.metadata()?.len();
            store.threads[&fixture.id].transcript.check()?;
            let now = Instant::now();
            let mut written = 0;
            for i in 0..12 {
                fixture.prompt(&mut store, &format!("prompt-{i}"), &"synthetic text ".repeat(64), true)?;
                if !append {
                    written += fixture.markdown.metadata()?.len();
                }
            }
            if append {
                written = path_for(&fixture.markdown).metadata()?.len();
                assert_eq!(fixture.markdown.metadata()?.len(), base_bytes);
            }
            eprintln!("append={append} base_bytes={base_bytes} save_count=12 written_bytes={written} elapsed_ms={}",
                now.elapsed().as_millis());
            if append {
                let now = Instant::now();
                store.flush_dirty_transcripts("shutdown_flush", |_| false)?;
                let folded = fixture.markdown.metadata()?.len();
                eprintln!("fold_bytes={folded} total_written_bytes={} fold_ms={}", written + folded, now.elapsed().as_millis());
            }
        }
        Ok(())
    }
}
