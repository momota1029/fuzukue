//! Read completed records on demand from the rollback-compatible queue file.

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::BTreeMap,
    fmt,
    fs::File,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    ops::Range,
};

use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;

use super::*;

// A slice lets serde borrow each raw record and find its byte range directly.
// Bound the temporary file buffer, then use the streaming decoder for larger files.
const MAX_BUFFERED_QUEUE_BYTES: u64 = 96 * 1024 * 1024;

pub(super) fn key(value: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

pub(super) fn operation_key(owner: &ApprovalOwner, action: &Action) -> u64 {
    key((&owner.thread, &owner.job, &owner.requester, action))
}

pub(super) struct AutomaticAudit {
    pub(super) tool: Box<str>,
    pub(super) events: Box<[(i64, usize)]>,
}

#[derive(PartialEq, Eq)]
pub(super) enum ToolItem {
    Unbound,
    Bound(u64),
    // The job and anchor identify candidates in the indexed thread.
    Bindable(u64),
}

pub(super) struct IndexedRecord {
    range: Range<u64>,
    pub(super) id: Box<str>,
    pub(super) operation: u64,
    pub(super) thread: u64,
    pub(super) tool_item: ToolItem,
    pub(super) has_receipt: bool,
    pub(super) automatic: Option<Box<AutomaticAudit>>,
    pub(super) live: Option<Box<Record>>,
}

impl IndexedRecord {
    fn new(mut record: Record, range: Range<u64>) -> Self {
        let events: Vec<_> = record.history.iter().enumerate().filter_map(|(index, entry)| {
            matches!(entry.event, AuditEvent::Granted { full_mode_id: Some(_), .. })
                .then_some((entry.at, index))
        }).collect();
        record.summary.automatic |= !events.is_empty();
        let tool_item = match (
            record.summary.tool_item.as_deref(),
            record.summary.anchor_item.as_deref(),
        ) {
            (Some(item), _) => ToolItem::Bound(key(item)),
            (None, Some(anchor))
                if record.summary.state == ApprovalState::Granted
                    && record.action.tool.starts_with("mcp/") =>
            {
                ToolItem::Bindable(key((record.summary.owner.job.as_str(), anchor)))
            }
            _ => ToolItem::Unbound,
        };
        Self {
            range,
            id: record.summary.approval_id.as_str().into(),
            operation: operation_key(&record.summary.owner, &record.action),
            thread: key(&record.summary.owner.thread),
            tool_item,
            has_receipt: matches!(record.summary.state, ApprovalState::Granted | ApprovalState::Denied),
            automatic: (!events.is_empty()).then(|| Box::new(AutomaticAudit {
                tool: record.summary.action.tool.as_str().into(),
                events: events.into_boxed_slice(),
            })),
            live: record.unstarted().then(|| Box::new(record)),
        }
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn heap_bytes(&self) -> usize {
        self.id.len()
            + self.automatic.as_ref().map_or(0, |audit| {
                size_of::<AutomaticAudit>() + audit.tool.len() + size_of_val(&*audit.events)
            })
            + self.live.as_ref().map_or(0, |record| size_of::<Record>() + record.heap_bytes())
    }
}

#[derive(Default)]
pub(super) struct Records {
    pub(super) index: Vec<IndexedRecord>,
    file: Option<RefCell<File>>,
}

impl Records {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    pub(super) fn heap_bytes(&self) -> usize {
        self.index.capacity() * size_of::<IndexedRecord>()
            + self.index.iter().map(IndexedRecord::heap_bytes).sum::<usize>()
    }

    pub(super) fn by_id(&self, id: &str) -> Option<usize> {
        self.index.iter().position(|record| &*record.id == id)
    }

    pub(super) fn live(&self) -> impl DoubleEndedIterator<Item = (usize, &Record)> {
        self.index.iter().enumerate().filter_map(|(index, entry)| {
            entry.live.as_deref().map(|record| (index, record))
        })
    }

    pub(super) fn get(&self, index: usize) -> Result<Cow<'_, Record>> {
        let entry = &self.index[index];
        if let Some(record) = &entry.live {
            return Ok(Cow::Borrowed(record));
        }
        let mut file = self.file.as_ref().context("missing approval history file")?.borrow_mut();
        file.seek(SeekFrom::Start(entry.range.start))?;
        let mut bytes = Vec::new();
        (&mut *file).take(entry.range.end - entry.range.start).read_to_end(&mut bytes)?;
        let mut record: Record = serde_json::from_slice(&bytes).context("could not decode approval history record")?;
        record.summary.automatic |= entry.automatic.is_some();
        Ok(Cow::Owned(record))
    }

    pub(super) fn matching(
        &self, filter: impl Fn(&IndexedRecord) -> bool,
    ) -> impl Iterator<Item = Result<(usize, Cow<'_, Record>)>> {
        self.index.iter().enumerate().filter(move |(_, entry)| filter(entry))
            .map(|(index, _)| Ok((index, self.get(index)?)))
    }

    pub(super) fn find_operation(
        &self, owner: &ApprovalOwner, action: &Action, filter: impl Fn(&Record) -> bool,
    ) -> Result<Option<(usize, Cow<'_, Record>)>> {
        let operation = operation_key(owner, action);
        for candidate in self.matching(|entry| entry.operation == operation) {
            let (index, record) = candidate?;
            // A hash match only locates candidates. Authorization uses exact equality.
            if record.same_operation(owner, action) && filter(&record) {
                return Ok(Some((index, record)));
            }
        }
        Ok(None)
    }
}

#[derive(Default)]
pub(super) struct Changes {
    pub(super) records: BTreeMap<usize, Record>,
    pub(super) added: Vec<Record>,
    pub(super) full_mode: Option<ModeState>,
    pub(super) folder_sweep: Option<Vec<FolderGrant>>,
}

impl Changes {
    pub(super) fn edit(&mut self, store: &Store, index: usize) -> Result<&mut Record> {
        use std::collections::btree_map::Entry;
        Ok(match self.records.entry(index) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let source = store.records.get(index)?;
                let start = Instant::now();
                let record = source.into_owned();
                tracing::debug!(clone_us = start.elapsed().as_micros() as u64, "approval queue record copy");
                entry.insert(record)
            }
        })
    }
}

// serde_json's reader reports bytes consumed from Read, one byte at a time.
// Capture the end of each raw JSON object before advancing to its separator.
struct PositionReader<'a, R> {
    input: R,
    position: &'a Cell<u64>,
}

impl<R: Read> Read for PositionReader<'_, R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let size = self.input.read(output)?;
        self.position.set(self.position.get() + size as u64);
        Ok(size)
    }
}

enum Offsets<'a> {
    Slice(&'a [u8]),
    Stream(&'a Cell<u64>),
}

struct FileSeed<'a> {
    workspace: &'a str,
    offsets: Offsets<'a>,
}

impl<'de> DeserializeSeed<'de> for FileSeed<'_> {
    type Value = Store;

    fn deserialize<D: serde::Deserializer<'de>>(self, de: D) -> Result<Store, D::Error> {
        de.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for FileSeed<'_> {
    type Value = Store;

    fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.write_str("an approval queue")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Store, M::Error> {
        let mut records = None;
        let mut full_mode = None;
        let mut folder_sweep = None;
        while let Some(field) = map.next_key::<String>()? {
            match field.as_str() {
                "records" if records.is_none() => records = Some(map.next_value_seed(RecordsSeed(&self))?),
                "full_mode" if full_mode.is_none() => full_mode = Some(map.next_value()?),
                "folder_sweep" if folder_sweep.is_none() => folder_sweep = Some(map.next_value()?),
                "records" => return Err(de::Error::duplicate_field("records")),
                "full_mode" => return Err(de::Error::duplicate_field("full_mode")),
                "folder_sweep" => return Err(de::Error::duplicate_field("folder_sweep")),
                _ => { map.next_value::<de::IgnoredAny>()?; }
            }
        }
        Ok(Store {
            records: Records {
                index: records.ok_or_else(|| de::Error::missing_field("records"))?,
                file: None,
            },
            full_mode: full_mode.flatten(),
            folder_sweep: folder_sweep.unwrap_or_default(),
            reload: false,
        })
    }
}

struct RecordsSeed<'a>(&'a FileSeed<'a>);

impl<'de> DeserializeSeed<'de> for RecordsSeed<'_> {
    type Value = Vec<IndexedRecord>;

    fn deserialize<D: serde::Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        de.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for RecordsSeed<'_> {
    type Value = Vec<IndexedRecord>;

    fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.write_str("approval queue records")
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Self::Value, S::Error> {
        let mut records = Vec::new();
        let mut index_record = |raw: &RawValue, start| -> Result<(), S::Error> {
            let record: Record = serde_json::from_str(raw.get()).map_err(de::Error::custom)?;
            if record.summary.workspace != self.0.workspace {
                return Err(de::Error::custom("approval queue belongs to another workspace"));
            }
            records.push(IndexedRecord::new(record, start..start + raw.get().len() as u64));
            Ok(())
        };
        match self.0.offsets {
            Offsets::Slice(bytes) => {
                while let Some(raw) = seq.next_element::<&RawValue>()? {
                    // serde's slice reader borrows RawValue from the input.
                    let start = raw.get().as_ptr() as usize - bytes.as_ptr() as usize;
                    index_record(raw, start as u64)?;
                }
            }
            Offsets::Stream(position) => {
                while let Some(raw) = seq.next_element::<Box<RawValue>>()? {
                    index_record(&raw, position.get() - raw.get().len() as u64)?;
                }
            }
        }
        Ok(records)
    }
}

pub(super) fn load(path: &Path, workspace: &str) -> Result<Store> {
    load_with_limit(path, workspace, MAX_BUFFERED_QUEUE_BYTES)
}

pub(super) fn load_with_limit(path: &Path, workspace: &str, buffered_limit: u64) -> Result<Store> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Store::default()),
        Err(error) => return Err(error).context("could not read the approval queue"),
    };
    let start = Instant::now();
    let length = file.metadata()?.len();
    let mut store = if length <= buffered_limit {
        let mut bytes = Vec::with_capacity(length as usize);
        (&mut file).take(buffered_limit.saturating_add(1)).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == length, "approval queue length changed while loading");
        let mut de = serde_json::Deserializer::from_slice(&bytes);
        let store = FileSeed { workspace, offsets: Offsets::Slice(&bytes) }.deserialize(&mut de)
            .context("could not decode the approval queue")?;
        de.end().context("could not finish decoding the approval queue")?;
        store
    } else {
        let position = Cell::new(0);
        let input = PositionReader { input: BufReader::new(&mut file), position: &position };
        let mut de = serde_json::Deserializer::from_reader(input);
        let store = FileSeed { workspace, offsets: Offsets::Stream(&position) }.deserialize(&mut de)
            .context("could not decode the approval queue")?;
        de.end().context("could not finish decoding the approval queue")?;
        store
    };
    tracing::debug!(queue_file_bytes = length, approval_records = store.records.index.len(),
        index_us = start.elapsed().as_micros() as u64, "approval queue indexed");
    store.records.file = Some(RefCell::new(file));
    Ok(store)
}

struct PositionedWriter<W> {
    output: W,
    offset: u64,
}

impl<W: Write> Write for PositionedWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let size = self.output.write(bytes)?;
        self.offset += size as u64;
        Ok(size)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

// One atomic replacement publishes the records, mode, and folder sweep together.
// Unchanged runs are byte copies of the existing legacy JSON. The only index
// changes before publication are local offsets describing the new file layout.
pub(super) fn save(path: &Path, store: &mut Store, changes: Changes) -> Result<()> {
    let count = store.records.index.len();
    let mut copied = Vec::new();
    let mut updated = Vec::new();
    let mut serialize_time = std::time::Duration::ZERO;
    let mut serialized_bytes = 0;
    let parent = path.parent().context("missing approval directory")?;
    crate::durable::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut output = PositionedWriter {
            output: BufWriter::new(temp.as_file_mut()),
            offset: 0,
        };
        output.write_all(br#"{"records":["#)?;
        let mut from = 0;
        for (index, record) in changes.records.iter().map(|(i, record)| (*i, record))
            .chain(changes.added.iter().enumerate().map(|(i, record)| (count + i, record)))
        {
            copy_run(&mut output, &store.records, from..index.min(count), &mut copied)?;
            if index != 0 {
                output.write_all(b",")?;
            }
            let start = output.offset;
            let timer = Instant::now();
            serde_json::to_writer(&mut output, record)?;
            serialize_time += timer.elapsed();
            serialized_bytes += output.offset - start;
            updated.push(start..output.offset);
            from = index + 1;
        }
        copy_run(&mut output, &store.records, from..count, &mut copied)?;
        output.write_all(b"],\"full_mode\":")?;
        serde_json::to_writer(&mut output, &changes.full_mode.as_ref().or(store.full_mode.as_ref()))?;
        output.write_all(b",\"folder_sweep\":")?;
        serde_json::to_writer(&mut output, changes.folder_sweep.as_ref().unwrap_or(&store.folder_sweep))?;
        output.write_all(b"}")?;
        output.flush()?;
    }
    tracing::debug!(records_serialized = updated.len(), serialized_bytes,
        serialize_us = serialize_time.as_micros() as u64, "approval queue serialization");
    let file = crate::durable::persist(temp, path)?;

    for (run, new_start) in copied {
        let records = &mut store.records.index[run];
        let old_start = records[0].range.start;
        for record in records {
            record.range = (new_start + (record.range.start - old_start))
                ..(new_start + (record.range.end - old_start));
        }
    }
    let Changes { records, added, full_mode, folder_sweep } = changes;
    let mut updated = updated.into_iter();
    for (index, record) in records {
        store.records.index[index] = IndexedRecord::new(record, updated.next().unwrap());
    }
    store.records.index.extend(added.into_iter().zip(updated).map(|(record, range)| {
        IndexedRecord::new(record, range)
    }));
    if let Some(mode) = full_mode {
        store.full_mode = Some(mode);
    }
    if let Some(sweep) = folder_sweep {
        store.folder_sweep = sweep;
    }
    store.records.file = Some(RefCell::new(file));
    Ok(())
}

fn copy_run(
    output: &mut PositionedWriter<impl Write>,
    records: &Records,
    run: Range<usize>,
    copied: &mut Vec<(Range<usize>, u64)>,
) -> Result<()> {
    if run.is_empty() {
        return Ok(());
    }
    let entries = &records.index[run.clone()];
    let start = entries[0].range.start;
    let length = entries.last().unwrap().range.end - start;
    if run.start != 0 {
        output.write_all(b",")?;
    }
    let offset = output.offset;
    let mut source = records.file.as_ref().context("missing approval history file")?.borrow_mut();
    source.seek(SeekFrom::Start(start))?;
    ensure!(io::copy(&mut (&mut *source).take(length), output)? == length, "approval history was truncated");
    copied.push((run, offset));
    Ok(())
}
