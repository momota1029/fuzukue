//! Read the message table from a committed Thunderbird Mork summary.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};

use super::{open_path, unchanged, ENTRY, EXPUNGED, IMAP_DELETED};

const MAX_INDEX: u64 = 32 * 1024 * 1024;
const OFFLINE: u32 = 0x80;
const MAX_INDEX_ITEMS: usize = 500_000;

pub(super) struct Index {
    path: PathBuf,
    metadata: std::fs::Metadata,
    records: BTreeMap<Vec<u8>, Record>,
}

pub(super) struct Record {
    pub(super) flags: u32,
    pub(super) message_id: Vec<u8>,
    pub(super) minimum_size: usize,
}

impl Index {
    pub(super) fn read(store: &Path, imap: bool, mbox: bool) -> Result<Self> {
        let mut path = store.as_os_str().to_owned();
        path.push(".msf");
        let path = PathBuf::from(path);
        let file = open_path(&path, ENTRY).context("Thunderbird の .msf を開けない")?;
        let metadata = file.metadata()?;
        ensure!(metadata.is_file() && metadata.len() <= MAX_INDEX,
            "Thunderbird の .msf は 32 MiB 以下の通常ファイルが必要");
        let mut bytes = Vec::new();
        (&file).take(MAX_INDEX + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == metadata.len() && unchanged(&metadata, &file.metadata()?),
            "Thunderbird の .msf が更新された。検索し直す");
        let mut parser = Parser::default();
        parser.read(&bytes).context("Thunderbird の .msf を解釈できない。同期後に検索し直す")?;
        let records = parser.records(imap, mbox)?;
        Ok(Self { path, metadata, records })
    }

    pub(super) fn verify(&self) -> Result<()> {
        let current = open_path(&self.path, ENTRY)?.metadata()?;
        ensure!(unchanged(&self.metadata, &current), "Thunderbird の .msf が更新された。検索し直す");
        Ok(())
    }

    pub(super) fn get(&self, token: &[u8]) -> Option<&Record> {
        self.records.get(token)
    }
}

const COLUMN_NAMES: [&[u8]; 5] = [b"flags", b"storeToken", b"msgOffset", b"message-id", b"offlineMsgSize"];
const SCOPE_NAME: &[u8] = b"ns:msg:db:row:scope:msgs:all";
const TABLE_NAME: &[u8] = b"ns:msg:db:table:kind:msgs";
type Cells<'a> = [Option<&'a [u8]>; COLUMN_NAMES.len()];

#[derive(Default)]
struct Parser<'a> {
    scope: Option<u32>,
    table_kind: Option<u32>,
    columns: [Option<u32>; COLUMN_NAMES.len()],
    atoms: BTreeMap<u32, &'a [u8]>,
    rows: BTreeMap<u32, Cells<'a>>,
    live: BTreeSet<u32>,
}

impl<'a> Parser<'a> {
    fn read(&mut self, bytes: &'a [u8]) -> Result<()> {
        let (header, contents) = bytes.split_at(bytes.iter().position(|&b| b == b'\n')
            .context("Thunderbird .msf のヘッダーが不明")? + 1);
        let signature = b"<mdb:mork:z v=\"1.4\"";
        ensure!(header.windows(signature.len()).any(|part| part == signature),
            "Thunderbird .msf は Mork 1.4 が必要");
        self.content(&mut Input(contents), false)
    }

    fn content(&mut self, input: &mut Input<'a>, in_group: bool) -> Result<()> {
        while let Some(next) = input.peek() {
            match next {
                b'<' => self.dictionary(input)?,
                b'{' => self.table(input)?,
                b'[' => self.row(input, None, false, false, false)?,
                b'@' if !in_group => {
                    if let Some(content) = input.group()? {
                        self.content(&mut Input(content), true)?;
                    }
                }
                _ => bail!("Thunderbird .msf の構文が不明"),
            }
        }
        Ok(())
    }

    fn dictionary(&mut self, input: &mut Input<'a>) -> Result<()> {
        input.expect(b'<')?;
        let columns = input.consume(b'<');
        if columns {
            while input.peek() == Some(b'(') {
                input.cell()?;
            }
            input.expect(b'>')?;
        }
        while input.peek() == Some(b'(') {
            let (id, value) = split(input.cell()?, b'=').context("Thunderbird .msf の辞書が不正")?;
            let id = hex(id)?;
            if columns {
                if value == SCOPE_NAME {
                    self.scope = Some(id);
                } else if value == TABLE_NAME {
                    self.table_kind = Some(id);
                } else if let Some(i) = COLUMN_NAMES.iter().position(|name| *name == value) {
                    self.columns[i] = Some(id);
                }
            } else {
                self.atoms.insert(id, value);
                ensure!(self.atoms.len() <= MAX_INDEX_ITEMS, "Thunderbird .msf の辞書が大きすぎる");
            }
        }
        input.expect(b'>')
    }

    fn table(&mut self, input: &mut Input<'a>) -> Result<()> {
        input.expect(b'{')?;
        let reset = input.consume(b'-');
        let (id, scope, meta) = input.oid()?;
        ensure!(!meta, "Thunderbird .msf のテーブルが不正");
        let mut main = id == 1 && scope.is_some() && scope == self.scope;
        if input.consume(b'{') {
            while input.peek() != Some(b'}') {
                match input.peek() {
                    Some(b'(') => {
                        if let Some(kind) = input.cell()?.strip_prefix(b"k^") {
                            let id = split(kind, b':').map_or(kind, |(id, _)| id);
                            main &= Some(hex(id)?) == self.table_kind;
                        }
                    }
                    Some(b'[') => self.row(input, scope, true, false, false)?,
                    Some(b) if b.is_ascii_hexdigit() => { input.oid()?; }
                    _ => bail!("Thunderbird .msf のテーブルメタデータが不正"),
                }
            }
            input.expect(b'}')?;
        }
        if main && reset {
            self.live.clear();
        }
        while input.peek() != Some(b'}') {
            let remove = input.consume(b'-');
            self.row(input, scope, true, main, remove)?;
        }
        input.expect(b'}')
    }

    fn row(&mut self, input: &mut Input<'a>, default_scope: Option<u32>, in_table: bool,
           main: bool, remove: bool) -> Result<()> {
        let full = input.consume(b'[');
        ensure!(full || in_table, "Thunderbird .msf の行が不正");
        let reset = full && input.consume(b'-');
        let (id, scope, meta) = input.oid()?;
        let message = !meta && self.scope.is_some() && scope.or(default_scope) == self.scope;
        if main && message {
            if remove {
                self.live.remove(&id);
            } else {
                self.live.insert(id);
                ensure!(self.live.len() <= MAX_INDEX_ITEMS, "Thunderbird .msf のテーブルが大きすぎる");
            }
        }
        if full {
            let mut cells = if message && !reset {
                self.rows.get(&id).copied().unwrap_or_default()
            } else {
                Cells::default()
            };
            while input.peek() != Some(b']') {
                let remove_cell = input.consume(b'-');
                if input.consume(b'[') {
                    while input.peek() == Some(b'(') {
                        input.cell()?;
                    }
                    input.expect(b']')?;
                    continue;
                }
                let cell = input.cell()?;
                if !message {
                    continue;
                }
                let cell = cell.strip_prefix(b"^").context("Thunderbird .msf のメッセージ列が不明")?;
                let end = cell.iter().position(|b| !b.is_ascii_hexdigit()).unwrap_or(cell.len());
                let column = hex(&cell[..end])?;
                let Some(i) = self.columns.iter().position(|token| *token == Some(column)) else {
                    continue;
                };
                let value = &cell[end..];
                cells[i] = if remove_cell {
                    None
                } else if let Some(value) = value.strip_prefix(b"=") {
                    Some(value)
                } else if let Some(alias) = value.strip_prefix(b"^") {
                    Some(*self.atoms.get(&hex(alias)?).context("Thunderbird .msf の辞書参照が不正")?)
                } else {
                    ensure!(value.is_empty(), "Thunderbird .msf のメッセージ列が不明");
                    None
                };
            }
            input.expect(b']')?;
            if message {
                self.rows.insert(id, cells);
                ensure!(self.rows.len() <= MAX_INDEX_ITEMS, "Thunderbird .msf のテーブルが大きすぎる");
            }
        }
        if input.consume(b'!') {
            input.hex()?;
        }
        Ok(())
    }

    fn records(self, imap: bool, mbox: bool) -> Result<BTreeMap<Vec<u8>, Record>> {
        ensure!(self.scope.is_some() && self.columns[0].is_some(),
            "Thunderbird .msf にメッセージ列がない");
        let mut records = BTreeMap::new();
        for id in self.live {
            let [flags, token, offset, message_id, offline_size] = self.rows.get(&id).copied().unwrap_or_default();
            let Some(flags) = flags else { continue };
            let flags = hex(&decode(flags)?)?;
            if flags & (EXPUNGED | IMAP_DELETED) != 0 || (imap && flags & OFFLINE == 0) {
                continue;
            }
            let token = match token.filter(|token| !token.is_empty()) {
                Some(token) => decode(token)?,
                None if mbox => match offset {
                    Some(offset) => u64::from_str_radix(std::str::from_utf8(&decode(offset)?)?, 16)?
                        .to_string().into_bytes(),
                    None => continue,
                },
                None => continue,
            };
            if mbox {
                std::str::from_utf8(&token)?.parse::<u64>()?;
            }
            let message_id = message_id.map(decode).transpose()?.unwrap_or_default();
            let minimum_size = match offline_size.filter(|size| imap && !size.is_empty()) {
                Some(size) => hex(&decode(size)?)? as usize,
                None => 0,
            };
            let record = Record { flags, message_id, minimum_size };
            ensure!(records.insert(token, record).is_none(),
                "Thunderbird .msf の保存位置が重複している");
        }
        Ok(records)
    }
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn peek(&mut self) -> Option<u8> {
        loop {
            self.0 = self.0.trim_ascii_start();
            if self.0.starts_with(b"//") {
                self.0 = self.0.iter().position(|&b| b == b'\n').map_or(&[], |i| &self.0[i + 1..]);
            } else {
                return self.0.first().copied();
            }
        }
    }

    fn consume(&mut self, expected: u8) -> bool {
        if self.peek() == Some(expected) {
            self.0 = &self.0[1..];
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: u8) -> Result<()> {
        ensure!(self.consume(expected), "Thunderbird .msf の区切りが不正");
        Ok(())
    }

    fn hex(&mut self) -> Result<u32> {
        self.peek();
        let end = self.0.iter().take_while(|b| b.is_ascii_hexdigit()).count();
        let result = hex(&self.0[..end])?;
        self.0 = &self.0[end..];
        Ok(result)
    }

    fn oid(&mut self) -> Result<(u32, Option<u32>, bool)> {
        let id = self.hex()?;
        if !self.consume(b':') {
            return Ok((id, None, false));
        }
        if self.consume(b'^') {
            Ok((id, Some(self.hex()?), false))
        } else {
            ensure!(self.consume(b'm'), "Thunderbird .msf の行スコープが不明");
            Ok((id, None, true))
        }
    }

    fn cell(&mut self) -> Result<&'a [u8]> {
        self.expect(b'(')?;
        let start = self.0;
        let mut escaped = false;
        for (i, &byte) in start.iter().enumerate() {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b')' {
                self.0 = &start[i + 1..];
                return Ok(start[..i].trim_ascii_start());
            }
        }
        bail!("Thunderbird .msf のセルが途中で終わっている")
    }

    fn group(&mut self) -> Result<Option<&'a [u8]>> {
        let start = self.0.strip_prefix(b"@$$".as_slice())
            .and_then(|body| body.strip_prefix(b"{")).context("Thunderbird .msf の更新が不正")?;
        let end_header = start.windows(2).position(|part| part == b"{@")
            .context("Thunderbird .msf の更新ヘッダーが不正")?;
        let id = hex(&start[..end_header])?;
        let body = &start[end_header + 2..];
        let end = body.windows(4).position(|part| part == b"@$$}")
            .context("Thunderbird の .msf を更新中。検索し直す")?;
        let trailer = &body[end + 4..];
        let end_trailer = trailer.windows(2).position(|part| part == b"}@")
            .context("Thunderbird の .msf を更新中。検索し直す")?;
        self.0 = &trailer[end_trailer + 2..];
        let trailer = &trailer[..end_trailer];
        if trailer == b"~~" {
            return Ok(None);
        }
        ensure!(hex(trailer)? == id, "Thunderbird .msf の更新番号が不一致");
        Ok(Some(&body[..end]))
    }
}

fn split(bytes: &[u8], separator: u8) -> Option<(&[u8], &[u8])> {
    let i = bytes.iter().position(|&b| b == separator)?;
    Some((&bytes[..i], &bytes[i + 1..]))
}

fn hex(bytes: &[u8]) -> Result<u32> {
    Ok(u32::from_str_radix(std::str::from_utf8(bytes.trim_ascii())?, 16)?)
}

fn decode(mut encoded: &[u8]) -> Result<Vec<u8>> {
    let mut value = Vec::with_capacity(encoded.len());
    while let Some((&byte, rest)) = encoded.split_first() {
        encoded = rest;
        match byte {
            b'\\' => match encoded {
                [b'\r', b'\n', rest @ ..] | [b'\n', rest @ ..] => encoded = rest,
                [escaped, rest @ ..] => {
                    value.push(*escaped);
                    encoded = rest;
                }
                [] => bail!("Thunderbird .msf のエスケープが不正"),
            },
            b'$' => {
                ensure!(encoded.len() >= 2, "Thunderbird .msf のエスケープが不正");
                value.push(u8::try_from(hex(&encoded[..2])?)?);
                encoded = &encoded[2..];
            }
            _ => value.push(byte),
        }
    }
    Ok(value)
}
