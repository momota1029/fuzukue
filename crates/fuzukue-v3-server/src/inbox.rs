//! Conversation metadata is the access list. The byte store is immutable and
//! content-addressed, so neither a user filename nor a tool argument is a path.
use crate::store::Conversation;
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use fuzukue_v3::{stamp, InboxItem, Reply, Upload, UPLOAD_COUNT, UPLOAD_LIMIT};
use fuzukue_v3_chat::InboxFile;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

type Pending = Vec<(InboxItem, Vec<u8>)>;

fn mime(data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if data.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if data.starts_with(b"%PDF-") {
        "application/pdf"
    } else if !data.contains(&0) && std::str::from_utf8(data).is_ok() {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}

pub fn prepare(doc: &mut Conversation, uploads: Vec<Upload>) -> Result<Pending> {
    ensure!(uploads.len() <= UPLOAD_COUNT, "添付は一度に 8 件までです");
    let mut left = UPLOAD_LIMIT;
    let mut pending = vec![];
    for Upload { name, data } in uploads {
        ensure!(
            !name.is_empty()
                && name.len() <= 255
                && !matches!(name.as_str(), "." | "..")
                && !name.contains(['/', '\\'])
                && !name.chars().any(char::is_control),
            "添付名が不正です"
        );
        let bytes = STANDARD.decode(data).context("添付の形式が不正です")?;
        left = left
            .checked_sub(bytes.len())
            .context("添付は一度に 12 MiB までです")?;
        let sha256 = stamp(&bytes);
        let mut alias = name.clone();
        let mut index = 1;
        while let Some(item) = doc.inbox.iter().find(|i| i.name == alias) {
            if item.sha256 == sha256 {
                break;
            }
            index += 1;
            alias = format!("({index}) {name}");
        }
        let item = InboxItem {
            name: alias,
            sha256,
            bytes: bytes.len(),
            mime: mime(&bytes).into(),
        };
        if !doc.inbox.contains(&item) {
            doc.inbox.push(item.clone());
        }
        pending.push((item, bytes));
    }
    ensure!(
        doc.inbox.len() <= 512
            && doc.inbox.iter().map(|i| i.bytes).sum::<usize>() <= 512 * 1024 * 1024,
        "Inbox の上限は 512 件、合計 512 MiB です"
    );
    Ok(pending)
}

fn blob(home: &Path, item: &InboxItem) -> Result<PathBuf> {
    ensure!(
        item.sha256.len() == 64 && item.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
        "添付の識別子が不正です"
    );
    Ok(home.join("inbox").join(&item.sha256))
}

pub fn persist(
    home: &Path,
    doc: &Conversation,
    pending: Pending,
) -> Result<BTreeMap<String, InboxFile>> {
    let dir = home.join("inbox");
    if !pending.is_empty() {
        fs::create_dir_all(&dir)?;
    }
    for (item, bytes) in pending {
        let path = blob(home, &item)?;
        if !path.try_exists()? {
            let mut file = tempfile::NamedTempFile::new_in(&dir)?;
            file.write_all(&bytes)?;
            file.flush()?;
            file.persist_noclobber(&path)?;
        }
    }
    doc.inbox
        .iter()
        .map(|i| {
            Ok((
                format!("inbox/{}", i.name),
                InboxFile {
                    text: Default::default(),
                    path: blob(home, i)?,
                    mime: i.mime.clone(),
                    bytes: i.bytes,
                    sha256: i.sha256.clone(),
                },
            ))
        })
        .collect()
}

pub fn read(home: &Path, doc: &Conversation, name: &str) -> Result<Reply> {
    let item = doc
        .inbox
        .iter()
        .find(|i| i.name == name)
        .context("この対話に添付がありません")?;
    let path = blob(home, item)?;
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() == item.bytes as u64 && item.bytes <= UPLOAD_LIMIT,
        "添付の容量が変わりました"
    );
    let data = fs::read(path)?;
    ensure!(stamp(&data) == item.sha256, "添付が変更されました");
    Ok(Reply::Material {
        bytes: STANDARD.encode(data),
    })
}
