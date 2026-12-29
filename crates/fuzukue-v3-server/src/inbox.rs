//! Conversation metadata is the access list. The byte store is immutable and
//! content-addressed, so neither a user filename nor a tool argument is a path.
use crate::store::{now_ms, Conversation};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use fuzukue_v3::{
    stamp, InboxItem, Reply, Retention, Upload, INBOX_MINUTES, UPLOAD_COUNT, UPLOAD_LIMIT,
};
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

pub(super) fn deadline(policy: Retention, now: u64) -> Result<Option<u64>> {
    if let Retention::Minutes(n) = policy {
        ensure!(INBOX_MINUTES.contains(&n), "未対応の保存期間です");
        Ok(Some(
            now.checked_add(u64::from(n) * 60_000)
                .context("期限が不正です")?,
        ))
    } else {
        Ok(None)
    }
}

pub(super) fn limits(doc: &Conversation) -> Result<()> {
    let mut live = 0;
    let mut size = 0usize;
    let mut total = 0usize;
    for i in &doc.inbox {
        total = total.saturating_add(i.bytes);
        if i.trashed_ms.is_none() {
            live += 1;
            size = size.saturating_add(i.bytes);
        }
    }
    ensure!(
        live <= 512 && size <= 512 * 1024 * 1024,
        "inbox は 512 件、合計 512 MiB までです"
    );
    ensure!(
        doc.inbox.len() <= 1024 && total <= 1024 * 1024 * 1024,
        "ゴミ箱を含めた上限です。不要な添付を完全に削除してください"
    );
    Ok(())
}

#[cfg(test)]
pub fn prepare(doc: &mut Conversation, uploads: Vec<Upload>) -> Result<Pending> {
    prepare_request(doc, uploads, None)
}

pub fn prepare_request(
    doc: &mut Conversation,
    uploads: Vec<Upload>,
    retry: Option<Vec<String>>,
) -> Result<Pending> {
    ensure!(uploads.len() <= UPLOAD_COUNT, "添付は一度に 8 件までです");
    if let Some(names) = &retry {
        ensure!(
            names.len() == uploads.len(),
            "再送する添付の件数が異なります"
        );
    }
    let mut left = UPLOAD_LIMIT;
    let mut pending = vec![];
    let now = now_ms();
    for Upload {
        name,
        data,
        retention,
    } in uploads
    {
        let policy = retention.unwrap_or(doc.inbox_default);
        let expires_ms = deadline(policy, now)?;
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
        // A retried delivery uses the original binding, never a second timer.
        if let Some(names) = &retry {
            let saved = &names[pending.len()];
            let item = doc
                .inbox
                .iter()
                .find(|i| &i.name == saved && i.sha256 == sha256)
                .context("再送する添付が削除または変更されました")?;
            ensure!(
                item.name == name
                    || item
                        .name
                        .split_once(") ")
                        .is_some_and(|(n, suffix)| suffix == name
                            && n.strip_prefix('(')
                                .is_some_and(|v| v.parse::<usize>().is_ok())),
                "再送する添付の名前が異なります"
            );
            pending.push((item.clone(), bytes));
            continue;
        }
        let mut alias = name.clone();
        let mut index = 1;
        // An upload with a different policy must never arm an existing file.
        // Reserve retired aliases so old transcript links cannot name new bytes.
        let item = loop {
            if let Some(old) = doc.inbox.iter().find(|i| i.name == alias) {
                if old.sha256 == sha256
                    && old.retention == policy
                    && expires_ms.is_none()
                    && old.visible_at(now)
                {
                    break old.clone();
                }
            } else if !doc.turns.iter().any(|t| {
                t.attachments.contains(&alias)
                    || t.supplements.iter().any(|s| s.attachments.contains(&alias))
            }) {
                let item = InboxItem {
                    name: alias,
                    sha256,
                    bytes: bytes.len(),
                    mime: mime(&bytes).into(),
                    added_ms: now,
                    retention: policy,
                    expires_ms,
                    trashed_ms: None,
                };
                doc.inbox.push(item.clone());
                break item;
            }
            index += 1;
            alias = format!("({index}) {name}");
        };
        pending.push((item, bytes));
    }
    limits(doc)?;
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
    let now = now_ms();
    doc.inbox
        .iter()
        .filter(|i| i.visible_at(now))
        .map(|i| {
            Ok((
                format!("inbox/{}", i.name),
                InboxFile {
                    text: Default::default(),
                    path: blob(home, i)?,
                    mime: i.mime.clone(),
                    bytes: i.bytes,
                    sha256: i.sha256.clone(),
                    expires_ms: i.expires_ms,
                },
            ))
        })
        .collect()
}

pub fn read(home: &Path, doc: &Conversation, name: &str) -> Result<Reply> {
    let item = doc
        .inbox
        .iter()
        .find(|i| i.name == name && i.visible_at(now_ms()))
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
