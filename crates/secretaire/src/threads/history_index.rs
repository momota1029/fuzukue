//! Seekable, disposable ordinal index for completed single-file transcripts.
//! An index is published only after comparing every stored entry with the
//! recovered transcript. Any source revision change requires a new comparison.

use std::os::unix::fs::{FileExt, MetadataExt};

use super::*;

const MAGIC: &[u8; 8] = b"FUZIDX01";
const MIN_SOURCE_BYTES: u64 = 1024 * 1024;
const MAX_HEADER_BYTES: usize = 4096;
const ROW_BYTES: usize = 8 + 8 + 1 + 32;
const DIGEST_BYTES: usize = 32;

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    history: HistoryRevision,
    device: u64,
    inode: u64,
    changed: (i64, i64),
    generation: u64,
    projection: u8,
}

impl Stamp {
    fn new(store: &Store, thread: &Thread) -> Option<Self> {
        let source = thread.transcript.source.as_ref()?;
        if thread.segmented || thread.active || !thread.front.archived
            || source.conflict.is_some() || thread.transcript.dirty.get()
        {
            return None;
        }
        let meta = fs::symlink_metadata(&thread.path).ok()?;
        let version = FileVersion::read(meta.clone()).ok()?;
        if !meta.is_file() || version.length < MIN_SOURCE_BYTES
            || thread.file_version.borrow().as_ref() != Some(&version)
        {
            return None;
        }
        let history = thread.history_revision()?;
        (history.modified == version.modified && history.length == version.length).then(|| Self {
            history,
            device: meta.dev(),
            inode: meta.ino(),
            changed: (meta.ctime(), meta.ctime_nsec()),
            generation: store.history_generation(&thread.front.id).unwrap_or(0),
            projection: TAIL_PROJECTION_VERSION,
        })
    }

    fn matches(&self, file: &File) -> Result<bool> {
        let meta = file.metadata()?;
        Ok(meta.dev() == self.device && meta.ino() == self.inode
            && (meta.ctime(), meta.ctime_nsec()) == self.changed
            && meta.len() == self.history.length && meta.modified()? == self.history.modified)
    }
}

#[derive(Serialize, Deserialize)]
struct Header {
    stamp: Stamp,
    count: usize,
    latest_user: Option<usize>,
    latest_partner: Option<usize>,
}

pub(super) struct Index {
    file: File,
    markdown: Arc<File>,
    rows_start: u64,
    header: Header,
    #[cfg(test)]
    range_bytes: Cell<u64>,
}

fn digest(bytes: &[u8]) -> [u8; DIGEST_BYTES] {
    Sha256::digest(bytes).into()
}

fn row(position: usize, first: u64, end: u64, visible: bool) -> [u8; ROW_BYTES] {
    let mut data = [0; ROW_BYTES];
    data[..8].copy_from_slice(&first.to_le_bytes());
    data[8..16].copy_from_slice(&end.to_le_bytes());
    data[16] = u8::from(visible);
    let mut seal = Sha256::new();
    seal.update((position as u64).to_le_bytes());
    seal.update(&data[..17]);
    data[17..].copy_from_slice(&seal.finalize());
    data
}

fn index_path(store: &Store, thread: &Thread) -> PathBuf {
    store.state_dir.join("thread-history-index-v1")
        .join(format!("{:x}.idx", Sha256::digest(thread.front.id.as_bytes())))
}

fn supported_entry(entry: &Entry) -> bool {
    entry.meta.tool.as_ref().is_none_or(|tool| {
        !entry.meta.item.starts_with(fuzukue_proto::DELEGATE_JOB) && tool.input_source.is_none()
            && tool.output_source.is_none()
    }) && fuzukue_proto::delegate_job_id(&entry.meta.item, &entry.meta.actor).is_none()
        && (!crate::routing::is_partner(&entry.meta.actor)
            || (entry.meta.attachments.is_empty() && !entry.meta.to_worker))
}

fn project(id: &str, entry: &Entry, restore_tool: &impl Fn(ServerEvent) -> ServerEvent) -> Vec<ServerEvent> {
    let mut projection = Transcript::default();
    if entry.is_blank_partner_reply() {
        projection.hidden_replies.insert(entry.meta.item.clone());
    }
    projection.page_events(id, entry, true, restore_tool)
}

fn sparse_role(entry: &Entry, events: &[ServerEvent]) -> (bool, bool) {
    let present = entry.meta.tool.is_none() && events.iter().any(conversation_event);
    (present && entry.meta.actor == Actor::User, present && crate::routing::is_partner(&entry.meta.actor))
}

impl Index {
    pub(super) fn read<T>(store: &Store, thread: &Thread, read: impl FnOnce(&Self) -> Result<T>) -> Option<T> {
        let stamp = Stamp::new(store, thread)?;
        let index = Self::open(store, thread, stamp).ok()?;
        let result = read(&index).ok()?;
        (index.header.stamp.matches(&index.markdown).ok()?
            && Stamp::new(store, thread)? == index.header.stamp).then_some(result)
    }

    fn open(store: &Store, thread: &Thread, stamp: Stamp) -> Result<Self> {
        let mut file = File::open(index_path(store, thread))?;
        let mut magic = [0; MAGIC.len()];
        let mut len = [0; 4];
        file.read_exact(&mut magic)?;
        file.read_exact(&mut len)?;
        let len = u32::from_le_bytes(len) as usize;
        ensure!(&magic == MAGIC && len <= MAX_HEADER_BYTES, "invalid history index header");
        let mut data = vec![0; len];
        let mut saved_digest = [0; DIGEST_BYTES];
        file.read_exact(&mut data)?;
        file.read_exact(&mut saved_digest)?;
        ensure!(digest(&data) == saved_digest, "invalid history index checksum");
        let header: Header = serde_json::from_slice(&data)?;
        ensure!(header.stamp == stamp, "stale history index");
        ensure!([header.latest_user, header.latest_partner].into_iter().flatten().all(|position|
            position < header.count), "invalid sparse history position");
        let rows_start = (MAGIC.len() + 4 + len + DIGEST_BYTES) as u64;
        let rows_len = (header.count as u64).checked_mul(ROW_BYTES as u64).context("history index too large")?;
        ensure!(rows_start.checked_add(rows_len) == Some(file.metadata()?.len()), "invalid history index length");
        let markdown = Arc::new(File::open(&thread.path)?);
        ensure!(stamp.matches(&markdown)?, "thread changed while opening history index");
        Ok(Self {
            file, markdown, rows_start, header,
            #[cfg(test)]
            range_bytes: Cell::new(0),
        })
    }

    fn entry(&self, position: usize) -> Result<Option<Entry>> {
        ensure!(position < self.header.count, "history position outside index");
        let mut data = [0; ROW_BYTES];
        self.file.read_exact_at(&mut data, self.rows_start + position as u64 * ROW_BYTES as u64)?;
        #[cfg(test)]
        self.range_bytes.set(self.range_bytes.get() + ROW_BYTES as u64);
        let first = u64::from_le_bytes(data[..8].try_into().unwrap());
        let end = u64::from_le_bytes(data[8..16].try_into().unwrap());
        let visible = data[16] == 1;
        ensure!(first < end && end <= self.header.stamp.history.length && data == row(position, first, end, visible),
            "invalid indexed history range");
        if !visible {
            return Ok(None);
        }
        let mut bytes = vec![0; usize::try_from(end - first)?];
        self.markdown.read_exact_at(&mut bytes, first)?;
        #[cfg(test)]
        self.range_bytes.set(self.range_bytes.get() + bytes.len() as u64);
        let part = std::str::from_utf8(&bytes)?.strip_prefix(ENTRY)
            .and_then(|raw| raw.strip_suffix("\n\n")).context("invalid indexed history entry")?;
        let header = part.find('\n').context("missing indexed entry header")?;
        let record = Record { file: self.markdown.clone(), offset: first, len: ENTRY.len() + header + 1 };
        let entry = Transcript::decode_buffered_entry(part, record)?;
        ensure!(supported_entry(&entry), "unsupported indexed history entry");
        Ok(Some(entry))
    }

    fn events(
        &self, id: &str, position: usize, restore_tool: &impl Fn(ServerEvent) -> ServerEvent,
    ) -> Result<Vec<ServerEvent>> {
        Ok(self.entry(position)?.map_or_else(Vec::new, |entry| project(id, &entry, restore_tool)))
    }

    pub(super) fn count(&self) -> usize {
        self.header.count
    }

    pub(super) fn before(
        &self, id: &str, before: usize, restore_tool: &impl Fn(ServerEvent) -> ServerEvent,
    ) -> Result<(Vec<ServerEvent>, usize)> {
        let (mut page, first) = reverse_history(before, true, |position| self.events(id, position, restore_tool))?;
        if before == self.count() {
            let (needs_user, needs_partner) = missing_conversation(&page);
            let mut sparse: Vec<_> = [
                self.header.latest_user.filter(|_| needs_user),
                self.header.latest_partner.filter(|_| needs_partner),
            ].into_iter().flatten().filter(|&position| position < first).collect();
            sparse.sort_unstable_by(|a, b| b.cmp(a));
            for position in sparse {
                page.extend(self.events(id, position, restore_tool)?.into_iter().rev());
            }
        }
        page.reverse();
        Ok((page, first))
    }

    pub(super) fn from(&self, id: &str, start: usize) -> Result<(Vec<ServerEvent>, Option<u64>)> {
        forward_history(start, self.count(), true, |position| {
            self.events(id, position, &bound_history_tool)
        })
    }
}

pub(super) fn learn(store: &Store, thread: &Thread, source: &TranscriptSource) -> Result<Option<Transcript>> {
    let Some(stamp) = Stamp::new(store, thread) else { return Ok(None) };
    // Validate the Markdown against the same journal state checked on reads.
    let mut measure = timing::Load::start("history_index");
    let file = Arc::new(File::open(&thread.path)?);
    ensure!(stamp.matches(&file)?, "thread changed before indexing");
    let mut input = BufReader::new(file.as_ref());
    let (front, layout, mut offset) = read_front(&mut input)?;
    ensure!(front.id == thread.front.id && layout.is_none(), "unexpected indexed thread");
    let mut transcript = Transcript::default();
    let mut originals = Vec::new();
    let mut eligible = true;
    Transcript::read_entries(&mut input, &file, offset, |entry, raw| {
        let end = offset + (ENTRY.len() + raw.len()) as u64;
        if eligible && (!supported_entry(&entry) || transcript.index.contains_key(&entry.meta.item)) {
            eligible = false;
            originals.clear();
        }
        if eligible {
            // Compare canonical entries even when the original formatting differs.
            originals.push((offset, end, entry_digest(&entry)));
        }
        offset = end;
        transcript.push(entry);
    })?;
    ensure!(offset == stamp.history.length, "incomplete history index");
    measure.markdown_read(offset);
    let recovered = source.replay(transcript, measure);
    if eligible && recovered.items.len() == originals.len() && recovered.index.len() == originals.len()
        && stamp.matches(&file)? && Stamp::new(store, thread).as_ref() == Some(&stamp)
    {
        if let Err(error) = publish(store, thread, stamp, &recovered, originals) {
            tracing::debug!(%error, session = front.id, "could not publish history index");
        }
    }
    Ok(Some(recovered))
}

fn publish(
    store: &Store, thread: &Thread, stamp: Stamp, recovered: &Transcript,
    originals: Vec<(u64, u64, Result<entries::Digest>)>,
) -> Result<()> {
    let mut rows = Vec::new();
    let mut latest_user = None;
    let mut latest_partner = None;
    for (position, (entry, (first, end, original))) in recovered.items.iter().zip(originals).enumerate() {
        if !supported_entry(entry) || entry_digest(entry)? != original? {
            return Ok(());
        }
        let events = recovered.page_events(&thread.front.id, entry, true, &bound_history_tool);
        let (user, partner) = sparse_role(entry, &events);
        if user { latest_user = Some(position); }
        if partner { latest_partner = Some(position); }
        rows.extend_from_slice(&row(position, first, end, !events.is_empty()));
    }
    let header = serde_json::to_vec(&Header { stamp, count: recovered.items.len(), latest_user, latest_partner })?;
    ensure!(header.len() <= MAX_HEADER_BYTES, "history index header too large");
    durable::write(&index_path(store, thread), |output| {
        output.write_all(MAGIC)?;
        output.write_all(&(header.len() as u32).to_le_bytes())?;
        output.write_all(&header)?;
        output.write_all(&digest(&header))?;
        output.write_all(&rows)?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::FileExt;

    fn fixture(store: &mut Store, count: usize, bytes: usize) -> Result<String> {
        let id = store.create(None)?;
        let thread = store.threads.get_mut(&id).unwrap();
        for position in 0..count {
            let actor = match position {
                0 => Actor::User,
                1 => Actor::Claude,
                2 => Actor::Claude,
                _ => Actor::System,
            };
            let text = if position == 2 { String::new() } else {
                format!("synthetic-{position}\n{ENTRY} not a boundary\n{}", "x".repeat(bytes))
            };
            thread.transcript.observe(&ServerEvent::TextDelta {
                session: id.clone(), item: format!("item-{position}"), actor, text,
            });
        }
        thread.transcript.observe(&ServerEvent::ToolCall {
            session: id.clone(), item: "ordinary-tool".into(), actor: Actor::Claude, name: "Read".into(),
            input: serde_json::json!({"path":"synthetic.txt"}),
        });
        thread.transcript.observe(&ServerEvent::ToolResult {
            session: id.clone(), item: "ordinary-tool".into(), ok: true, output: "Synthetic tool result".into(), images: Vec::new(),
        });
        thread.front.archived = true;
        thread.save("test")?;
        Ok(id)
    }

    #[test]
    fn range_reads_match_full_projection_and_corruption_falls_back() -> Result<()> {
        let project = tempfile::tempdir()?;
        let state_dir = tempfile::tempdir()?;
        let load = || Store::load(project.path(), state_dir.path(), &Default::default());
        let mut store = load();
        let count = 3 * INITIAL_HISTORY_ENTRIES + 1;
        let id = fixture(&mut store, count, 1800)?;
        drop(store);

        let store = load();
        let workers = BTreeSet::new();
        assert!(store.job_summaries(&id).is_empty());
        let (tail, sparse, before) = store.history_tail(&id, &workers, true, bound_history_tool).unwrap();
        let version = store.threads[&id].history_revision().unwrap();
        let before = before.unwrap();
        let generation = store.history_generation(&id).unwrap();
        let back = store.scoped_history_page(&id, before, Some(generation), true).unwrap();
        let forward = store.history_from(&id, 0, generation).unwrap();
        let path = index_path(&store, &store.threads[&id]);
        assert!(path.is_file());
        fs::remove_file(store.checkpoint_path(&id))?;
        fs::remove_file(store.job_checkpoint_path(&id))?;
        drop(store);

        let store = load();
        assert!(store.job_summaries(&id).is_empty());
        assert!(store.threads[&id].transcript.loaded.get().is_none());
        let indexed = store.history_tail(&id, &workers, true, bound_history_tool).unwrap();
        assert_eq!(serde_json::to_vec(&indexed)?, serde_json::to_vec(&(tail, sparse, Some(before)))?);
        assert_eq!(serde_json::to_vec(&store.scoped_history_page(&id, before, Some(generation), true).unwrap())?,
            serde_json::to_vec(&back)?);
        assert_eq!(serde_json::to_vec(&store.history_from(&id, 0, generation).unwrap())?, serde_json::to_vec(&forward)?);
        let thread = &store.threads[&id];
        assert!(thread.transcript.loaded.get().is_none());
        assert!(thread.history_revision() == Some(version));
        let range_bytes = Index::read(&store, thread, |index| {
            index.before(&id, index.count(), &bound_history_tool)?;
            Ok(index.range_bytes.get())
        }).unwrap();
        assert!(range_bytes < thread.path.metadata()?.len() / 2);
        fs::remove_file(store.checkpoint_path(&id))?;
        let corrupt = File::options().read(true).write(true).open(path)?;
        let last = corrupt.metadata()?.len() - 1;
        let mut checksum = [0];
        corrupt.read_exact_at(&mut checksum, last)?;
        corrupt.write_all_at(&[checksum[0] ^ 1], last)?;
        drop(store);

        let store = load();
        assert!(store.history_tail(&id, &workers, true, bound_history_tool).is_some());
        assert!(store.threads[&id].transcript.loaded.get().is_some());
        fs::remove_file(store.checkpoint_path(&id))?;
        let original = store.threads[&id].path.clone();
        let replacement = original.with_extension("tmp");
        fs::copy(&original, &replacement)?;
        fs::rename(replacement, original)?;
        assert!(Index::read(&store, &store.threads[&id], |_| Ok(())).is_none());
        Ok(())
    }

    #[test]
    fn new_journal_event_for_an_old_item_invalidates_the_index() -> Result<()> {
        let project = tempfile::tempdir()?;
        let state_dir = tempfile::tempdir()?;
        let load = || Store::load(project.path(), state_dir.path(), &Default::default());
        let mut store = load();
        let id = fixture(&mut store, 600, 1900)?;
        drop(store);
        let store = load();
        let workers = BTreeSet::new();
        assert!(store.history_tail(&id, &workers, true, bound_history_tool).is_some());
        assert!(Index::read(&store, &store.threads[&id], |_| Ok(())).is_some());
        drop(store);

        let mut writer = state::TimelineWriter::open(state_dir.path())?;
        writer.append(&fuzukue_proto::Envelope {
            workspace: None,
            seq: 1,
            event: ServerEvent::TextDelta {
                session: id.clone(), item: "item-0".into(), actor: Actor::User,
                text: format!("synthetic-0\n{ENTRY} not a boundary\n{} journal update", "x".repeat(1900)),
            },
        });
        drop(writer);
        let store = load();
        assert!(Index::read(&store, &store.threads[&id], |_| Ok(())).is_none());
        let (events, _, _) = store.history_tail(&id, &workers, true, bound_history_tool).unwrap();
        assert!(events.iter().any(|event| matches!(event, ServerEvent::TextDelta { text, .. }
            if text.ends_with("journal update"))));
        assert!(store.threads[&id].transcript.loaded.get().is_some());
        Ok(())
    }

    #[test]
    #[ignore = "synthetic performance measurement"]
    fn measure_indexed_tail_and_pages() -> Result<()> {
        let project = tempfile::tempdir()?;
        let state_dir = tempfile::tempdir()?;
        let load = || Store::load(project.path(), state_dir.path(), &Default::default());
        let mut store = load();
        let id = fixture(&mut store, 32_768, 1024)?;
        let markdown = store.threads[&id].path.metadata()?.len();
        drop(store);
        let store = load();
        let mut before = None;
        let mut full_times = Vec::new();
        for _ in 0..5 {
            let now = Instant::now();
            let full = store.threads[&id].transcript.source.as_ref().unwrap().read("measurement")?;
            let tail = std::hint::black_box(full.tail(&id, None, true, &bound_history_tool));
            before = tail.2;
            full_times.push(now.elapsed().as_micros());
        }
        full_times.sort_unstable();
        let full_median_us = full_times[2];
        let now = Instant::now();
        store.learn_history_index(&store.threads[&id]);
        let build_ms = now.elapsed().as_millis();
        let index_bytes = index_path(&store, &store.threads[&id]).metadata()?.len();
        drop(store);
        let store = load();
        let thread = &store.threads[&id];
        let median = |cursor: Option<u64>| {
            let mut times: Vec<_> = (0..9).map(|_| {
                let now = Instant::now();
                let bytes = Index::read(&store, thread, |index| {
                    std::hint::black_box(index.before(&id, cursor.map_or_else(|| index.count(), |value| value as usize),
                        &bound_history_tool)?);
                    Ok(index.range_bytes.get())
                }).unwrap();
                (now.elapsed().as_micros(), bytes)
            }).collect();
            times.sort_unstable();
            times[4]
        };
        let (tail_median_us, tail_bytes) = median(None);
        let (back_median_us, back_bytes) = median(before);
        eprintln!("markdown_bytes={markdown} index_bytes={index_bytes} full_median_us={full_median_us} build_ms={build_ms} tail_median_us={tail_median_us} tail_bytes={tail_bytes} back_median_us={back_median_us} back_bytes={back_bytes}");
        assert!(thread.transcript.loaded.get().is_none());
        Ok(())
    }
}
