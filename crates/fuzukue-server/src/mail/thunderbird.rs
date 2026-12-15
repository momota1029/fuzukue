//! Explicitly selected Thunderbird offline folders. All store handles are read-only.

mod index;
mod profile;
mod service;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use anyhow::{ensure, Context, Result};
use regex::Regex;
use rustix::fs::{open, openat, Dir, Mode, OFlags};
use rustix::io::Errno;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{draft, ensure_review_allowed, mime, validate_name, validate_user, Filter, Folder, Found,
    Header, MailSource};

const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const ENTRY: OFlags = OFlags::RDONLY
    .union(OFlags::NONBLOCK)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const MAX_MESSAGE: usize = 48 * 1024 * 1024;
const MAX_HEADER: usize = 64 * 1024;
const MAX_FOLDERS: usize = 64;
pub(super) const JOURNAL_LIMIT: usize = 500;
const EXPUNGED: u32 = 0x0000_0008;
const IMAP_DELETED: u32 = 0x0020_0000;
const PARTIAL: u32 = 0x0000_0400;
const HAS_ATTACHMENT: u32 = 0x1000_0000;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Thunderbird,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Account {
    kind: Kind,
    pub(super) name: String,
    pub(super) user: String,
    profile: PathBuf,
    store: PathBuf,
    #[serde(default)]
    folders: BTreeMap<String, PathBuf>,
}

impl Account {
    pub(super) fn validate(&self) -> Result<()> {
        let Kind::Thunderbird = self.kind;
        validate_name(&self.name)?;
        validate_user(&self.user)?;
        ensure!(absolute_path(&self.profile), "Thunderbird の profile は絶対パスで指定する");
        let mut parts = self.store.components();
        ensure!(
            relative_path(&self.store)
                && matches!(parts.next(), Some(Component::Normal(p)) if p == "ImapMail" || p == "Mail")
                && parts.count() == 1,
            "Thunderbird の store は ImapMail または Mail 直下のアカウントを指定する"
        );
        ensure!(self.folders.len() <= MAX_FOLDERS, "Thunderbird の許可フォルダーが多すぎる");
        let mut paths = BTreeSet::new();
        for (name, path) in &self.folders {
            ensure!(
                !name.is_empty() && name.len() <= 1024 && !name.chars().any(char::is_control),
                "Thunderbird のフォルダー名が不正"
            );
            ensure!(relative_path(path), "Thunderbird のフォルダーパスが不正");
            let mut components = path.components().peekable();
            while let Some(Component::Normal(part)) = components.next() {
                let part = part.to_str().context("Thunderbird のフォルダーパスが不正")?;
                ensure!(
                    if components.peek().is_some() {
                        part.ends_with(".sbd")
                    } else {
                        !part.starts_with('.') && !part.ends_with(".msf") && !part.ends_with(".sbd")
                    },
                    "Thunderbird のフォルダーパスはフォルダーの保存ファイルまたはディレクトリーを指定する"
                );
            }
            ensure!(paths.insert(path), "Thunderbird のフォルダーパスが重複している");
        }
        Ok(())
    }

    pub(super) fn folder(&self, name: &str) -> Result<(&str, &Path)> {
        let result = if name.eq_ignore_ascii_case("inbox") {
            self.folders.get_key_value(name).or_else(|| self.folders.get_key_value("INBOX"))
        } else {
            self.folders.get_key_value(name)
        };
        result.map(|(name, path)| (name.as_str(), path.as_path()))
            .context("指定した Thunderbird フォルダーは許可されていない")
    }

    pub(super) fn folder_names(&self) -> impl Iterator<Item = &str> + Clone {
        self.folders.keys().map(String::as_str)
    }

    fn path(&self, folder: &Path) -> PathBuf {
        self.profile.join(&self.store).join(folder)
    }
}

fn absolute_path(path: &Path) -> bool {
    path.is_absolute() && path.parent().is_some()
        && path.components().skip(1).all(|c| matches!(c, Component::Normal(_)))
}

fn relative_path(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

// Open each path component relative to the preceding descriptor. In particular, a
// symlink inside the profile cannot redirect a selected folder to a different store.
fn open_path(path: &Path, flags: OFlags) -> io::Result<File> {
    if !absolute_path(path) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut dir = open("/", DIRECTORY, Mode::empty())?;
    let mut components = path.components().skip(1).peekable();
    while let Some(Component::Normal(name)) = components.next() {
        if components.peek().is_none() {
            return Ok(openat(&dir, name, flags, Mode::empty())?.into());
        }
        dir = openat(&dir, name, DIRECTORY, Mode::empty())?;
    }
    Err(io::Error::from(io::ErrorKind::InvalidInput))
}

fn open_entry(dir: &File, name: &OsStr, flags: OFlags) -> io::Result<File> {
    Ok(openat(dir, name, flags, Mode::empty())?.into())
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

fn unchanged(a: &Metadata, b: &Metadata) -> bool {
    same_file(a, b) && a.len() == b.len()
        && a.mtime() == b.mtime() && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime() && a.ctime_nsec() == b.ctime_nsec()
}

struct Message<'a> {
    bytes: &'a [u8],
    headers: &'a [u8],
    flags: u32,
}

impl<'a> Message<'a> {
    fn parse(bytes: &'a [u8], flags: u32) -> Option<Self> {
        let mut lines = bytes.split_inclusive(|&c| c == b'\n');
        let mut size = 0;
        let mut separated = false;
        for line in &mut lines {
            size += line.len();
            if size > MAX_HEADER {
                return None;
            }
            if blank(line) {
                separated = true;
                break;
            }
        }
        if !separated {
            return None;
        }
        let headers = &bytes[..size];
        let (parsed, _) = mailparse::parse_headers(headers).ok()?;
        if parsed.is_empty() {
            return None;
        }
        let flags = parsed.iter().try_fold(flags, |flags, header| {
            let key = header.get_key_ref();
            if key.eq_ignore_ascii_case("X-Mozilla-Status") || key.eq_ignore_ascii_case("X-Mozilla-Status2") {
                let value = header.get_value();
                let bits = u32::from_str_radix(value.trim(), 16).ok()?;
                Some(flags | bits)
            } else {
                Some(flags)
            }
        })?;
        if flags & (EXPUNGED | IMAP_DELETED | PARTIAL) != 0 {
            return None;
        }
        Some(Self { bytes, headers, flags })
    }

    fn indexed(bytes: &'a [u8], record: &index::Record) -> Option<Self> {
        if bytes.len() < record.minimum_size {
            return None;
        }
        let mut message = Self::parse(bytes, record.flags)?;
        if !record.message_id.is_empty() {
            let fields = mime::Headers::parse(message.headers).ok()?;
            let id = fields.message_id.trim()
                .strip_prefix('<').and_then(|id| id.strip_suffix('>'))
                .unwrap_or(fields.message_id.trim());
            if id.as_bytes() != record.message_id
                && !(id.is_empty() && record.message_id.starts_with(b"md5:"))
            {
                return None;
            }
        }
        // Read/unread state belongs to the live index, even when a local header
        // still carries the earlier status bit.
        message.flags = (message.flags & !1) | (record.flags & 1);
        Some(message)
    }

    fn id(&self, scope: &Sha256) -> String {
        let mut hash = scope.clone();
        let mut mutable = false;
        for line in self.headers.split_inclusive(|&c| c == b'\n') {
            if !line.starts_with(b" ") && !line.starts_with(b"\t") {
                mutable = line.split(|&c| c == b':').next().is_some_and(|name| {
                    [b"X-Mozilla-Status".as_slice(), b"X-Mozilla-Status2", b"X-Mozilla-Keys"]
                        .iter().any(|key| name.eq_ignore_ascii_case(key))
                });
            }
            if !mutable {
                hash.update(line);
            }
        }
        hash.update(&self.bytes[self.headers.len()..]);
        format!("{:x}", hash.finalize())
    }

    fn seen(&self) -> bool {
        self.flags & 1 != 0
    }
}

fn blank(line: &[u8]) -> bool {
    line == b"\n" || line == b"\r\n"
}

// Keep excess lines bounded too. read_until would allocate for a gigabyte-long line
// before the caller had a chance to reject the message.
fn next_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<(bool, bool, u64)> {
    line.clear();
    let mut overflow = false;
    let mut consumed = 0;
    loop {
        let bytes = reader.fill_buf()?;
        if bytes.is_empty() {
            return Ok((consumed > 0, overflow, consumed));
        }
        let newline = bytes.iter().position(|&b| b == b'\n');
        let used = newline.map_or(bytes.len(), |i| i + 1);
        if !overflow && line.len() + used <= MAX_MESSAGE {
            line.extend_from_slice(&bytes[..used]);
        } else {
            overflow = true;
        }
        reader.consume(used);
        consumed += used as u64;
        if newline.is_some() {
            return Ok((true, overflow, consumed));
        }
    }
}

fn mbox(
    file: &File,
    metadata: &Metadata,
    index: &index::Index,
    mut visit: impl FnMut(Message<'_>) -> Result<bool>,
) -> Result<()> {
    let mut reader = BufReader::new(file.take(metadata.len()));
    let (mut line, mut message) = (Vec::new(), Vec::new());
    let (mut offset, mut record) = (0u64, None);
    let (mut last_blank, mut in_headers) = (0, true);
    loop {
        let start = offset;
        let (present, overflow, consumed) = next_line(&mut reader, &mut line)?;
        offset += consumed;
        let delimiter = present && line.starts_with(b"From ");
        if !present || delimiter {
            // The index proves the writer published the record. Require the
            // closing line as well, so a torn or truncated store is skipped.
            if let Some(record) = record.filter(|_| last_blank > 0) {
                message.truncate(message.len() - last_blank);
                if let Some(message) = Message::indexed(&message, record) {
                    if !visit(message)? {
                        break;
                    }
                }
            }
            if !present {
                break;
            }
            record = if overflow || !line.ends_with(b"\n") {
                None
            } else {
                index.get(start.to_string().as_bytes())
            };
            last_blank = 0;
            in_headers = true;
            message.clear();
            continue;
        }
        if record.is_none() {
            continue;
        }
        if overflow || message.len() + line.len() > MAX_MESSAGE {
            record = None;
            continue;
        }
        last_blank = if blank(&line) { line.len() } else { 0 };
        let mut bytes = line.as_slice();
        if in_headers {
            in_headers = last_blank == 0;
        } else if line.starts_with(b">") {
            let start = line.iter().take_while(|&&c| c == b'>').count();
            if line[start..].starts_with(b"From ") {
                bytes = &line[1..];
            }
        }
        message.extend_from_slice(bytes);
    }
    Ok(())
}

fn maildir(dir: &File, index: &index::Index, mut visit: impl FnMut(Message<'_>) -> Result<bool>) -> Result<()> {
    let missing = |err: &io::Error| err.kind() == io::ErrorKind::NotFound;
    let cur = match open_entry(dir, OsStr::new("cur"), DIRECTORY) {
        Ok(cur) => cur,
        Err(err) if missing(&err) => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    let before_cur = cur.metadata()?;
    let mut bytes = Vec::new();
    for entry in Dir::read_from(&cur)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        let flags = name.as_encoded_bytes().rsplit(|&b| b == b':').next()
            .and_then(|tail| tail.strip_prefix(b"2,")).unwrap_or_default();
        if name.as_encoded_bytes().starts_with(b".") || flags.contains(&b'T') {
            continue;
        }
        let Some(record) = index.get(name.as_encoded_bytes()) else {
            continue;
        };
        let file = match open_entry(&cur, name, ENTRY) {
            Ok(file) => file,
            Err(err) if missing(&err) || err.raw_os_error() == Some(Errno::LOOP.raw_os_error()) => continue,
            Err(err) => return Err(err.into()),
        };
        let before = file.metadata()?;
        if !before.is_file() || before.len() > MAX_MESSAGE as u64 {
            continue;
        }
        bytes.clear();
        (&file).take(MAX_MESSAGE as u64 + 1).read_to_end(&mut bytes)?;
        let Ok(current) = open_entry(&cur, name, ENTRY).and_then(|current| current.metadata()) else {
            continue;
        };
        if bytes.len() as u64 != before.len() || !unchanged(&before, &current)
            || !unchanged(&before, &file.metadata()?)
        {
            continue;
        }
        if let Some(message) = Message::indexed(&bytes, record) {
            if !visit(message)? {
                break;
            }
        }
    }
    let after_cur = open_entry(dir, OsStr::new("cur"), DIRECTORY)?.metadata()?;
    ensure!(unchanged(&before_cur, &after_cur),
        "Thunderbird の Maildir が読み取り中に更新された。検索し直す");
    Ok(())
}

#[derive(Clone)]
pub(super) struct Source {
    pub(super) account: Account,
    pub(super) review: Regex,
}

impl Source {
    pub(super) fn new(account: Account, review: Regex) -> Self {
        Self { account, review }
    }

    fn scan(&self, folder: &str, visit: impl FnMut(Message<'_>) -> Result<bool>) -> Result<()> {
        let (_, folder) = self.account.folder(folder)?;
        let path = self.account.path(folder);
        let file = match open_path(&path, ENTRY) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e).context("Thunderbird の保存先を開けない"),
        };
        let before = file.metadata()?;
        ensure!(before.is_dir() || before.is_file(),
            "Thunderbird の保存先は通常ファイルまたはディレクトリーが必要");
        if before.is_file() && before.len() == 0 {
            return Ok(());
        }
        let imap = self.account.store.starts_with("ImapMail");
        let index = index::Index::read(&path, imap, before.is_file())?;
        if before.is_file() {
            mbox(&file, &before, &index, visit)?;
        } else {
            maildir(&file, &index, visit)?;
        }
        index.verify()?;
        let after = open_path(&path, ENTRY).and_then(|file| file.metadata())
            .context("Thunderbird の保存先が読み取り中に移動した。検索し直す")?;
        ensure!(
            if before.is_file() { unchanged(&before, &after) } else { same_file(&before, &after) },
            "Thunderbird の保存先が読み取り中に更新された。検索し直す"
        );
        Ok(())
    }

    fn scope(&self, folder: &str) -> Result<Sha256> {
        let (folder, path) = self.account.folder(folder)?;
        let mut hash = Sha256::new();
        hash.update(b"fuzukue/thunderbird/v1\0");
        hash.update(self.account.name.as_bytes());
        hash.update(b"\0");
        hash.update(folder.as_bytes());
        hash.update(b"\0");
        hash.update(self.account.path(path).as_os_str().as_encoded_bytes());
        hash.update(b"\0");
        Ok(hash)
    }

    fn read_blocking(&self, folder: &str, id: &str, review: &Regex) -> Result<(Vec<u8>, bool)> {
        self.lookup(folder, id, |message| {
            ensure_review_allowed(review, &mime::Headers::parse(message.headers)?.subject)?;
            Ok((message.bytes.to_vec(), message.seen()))
        })
    }

    pub(super) fn header(&self, folder: &str, uid: String) -> Result<Header<String>> {
        self.lookup(folder, &uid, |message| Ok(Header {
            uid: uid.clone(),
            seen: message.seen(),
            bytes: message.headers.to_vec(),
            has_attachment: None,
        }))
    }

    fn lookup<T>(&self, folder: &str, id: &str, mut select: impl FnMut(Message<'_>) -> Result<T>) -> Result<T> {
        let scope = self.scope(folder)?;
        let mut selected = None;
        self.scan(folder, |message| {
            if message.id(&scope) != id {
                return Ok(true);
            }
            selected = Some(select(message)?);
            Ok(false)
        })?;
        selected.context("指定した Thunderbird メールが見つからない。検索し直す")
    }

    pub(super) fn visit_ids(
        &self, folder: &str, ids: &BTreeSet<&str>, mut visit: impl FnMut(&str, &[u8], bool) -> Result<()>,
    ) -> Result<usize> {
        let scope = self.scope(folder)?;
        let mut missing = ids.clone();
        self.scan(folder, |message| {
            let id = message.id(&scope);
            if missing.remove(id.as_str()) {
                visit(&id, message.bytes, message.seen())?;
            }
            Ok(!missing.is_empty())
        })?;
        Ok(ids.len() - missing.len())
    }

    pub(super) fn search_blocking(
        &self, folder: &str, filters: &[Filter], attachment: Option<bool>, limit: usize,
    ) -> Result<Found<String>> {
        let (folder, _) = self.account.folder(folder)?;
        let scope = self.scope(folder)?;
        let mut matches = BTreeMap::new();
        let mut truncated = false;
        self.scan(folder, |message| {
            let Ok(fields) = mime::Headers::parse(message.headers) else {
                return Ok(true);
            };
            let review = self.review.is_match(&fields.subject);
            let mut has_attachment = (message.flags & HAS_ATTACHMENT != 0).then_some(true);
            if !filters.iter().all(|f| matches_filter(f, &fields, &message, review)) {
                return Ok(true);
            }
            if attachment.is_some() && has_attachment.is_none() && !review {
                has_attachment = mime::has_attachment(message.bytes).ok();
            }
            if attachment.is_some() && attachment != has_attachment {
                return Ok(true);
            }
            let uid = message.id(&scope);
            let key = (fields.when(), uid.clone());
            if matches.contains_key(&key) {
                return Ok(true);
            }
            if matches.len() == limit {
                truncated = true;
                if matches.first_key_value().is_none_or(|(oldest, _)| &key <= oldest) {
                    return Ok(true);
                }
                matches.pop_first();
            }
            matches.insert(key, Header {
                uid,
                seen: message.seen(),
                bytes: message.headers.to_vec(),
                has_attachment,
            });
            Ok(true)
        })?;
        Ok(Found { folder: folder.into(), validity: 0,
            headers: matches.into_values().rev().collect(), truncated })
    }
}

fn matches_filter(filter: &Filter, fields: &mime::Headers, message: &Message<'_>, review: bool) -> bool {
    let contains = |text: &str, query: &str| text.to_lowercase().contains(&query.to_lowercase());
    match filter {
        Filter::Since(date) => fields.when().is_some_and(|when| when.date_naive() >= *date),
        Filter::Before(date) => fields.when().is_some_and(|when| when.date_naive() < *date),
        Filter::From(query) => contains(&fields.display_from(), query),
        Filter::FromAny(queries) => queries.iter().any(|q| contains(&fields.display_from(), q)),
        Filter::Subject(query) => contains(&fields.subject, query),
        Filter::Text(query) => mime::header_contains(message.headers, query)
            || (!review && mime::body_text(message.bytes).is_ok_and(|body| contains(&body, query))),
        Filter::Unseen => !message.seen(),
        Filter::GmailRaw(_) => false,
        Filter::ThreadIds(ids) => [&fields.message_id, &fields.in_reply_to, &fields.references]
            .into_iter().flat_map(|text| draft::msgids(text)).any(|id| ids.contains(&id)),
    }
}

impl MailSource for Source {
    type Id = String;

    async fn folders(&mut self) -> Result<Vec<Folder>> {
        Ok(self.account.folders.keys().map(|name| Folder {
            name: name.clone(), wire: name.clone(), special_use: Vec::new(),
        }).collect())
    }

    async fn search(&mut self, folder: &str, filters: &[Filter], attachment: Option<bool>, limit: usize)
        -> Result<Found<Self::Id>>
    {
        let (source, folder, filters) = (self.clone(), folder.to_owned(), filters.to_vec());
        tokio::task::spawn_blocking(move || source.search_blocking(&folder, &filters, attachment, limit)).await?
    }

    async fn read(&mut self, folder: &str, uid: Self::Id, _: u32, review: &Regex) -> Result<(Vec<u8>, bool)> {
        let (source, folder, review) = (self.clone(), folder.to_owned(), review.clone());
        tokio::task::spawn_blocking(move || source.read_blocking(&folder, &uid, &review)).await?
    }
}

pub(super) use service::cli;

#[cfg(test)]
mod tests;
