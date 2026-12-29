//! One live handoff to the coordinator. There is no backlog. Dropping a
//! receiver makes a late submission fail even if the next turn has started.
use anyhow::{bail, Context, Result};
use fuzukue_v3::{InboxItem, Supplement};
use std::{
    sync::{mpsc, Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::sync::oneshot;

#[derive(Clone, Default)]
pub struct Steering {
    next: Arc<Mutex<Option<oneshot::Sender<Delivery>>>>,
    accepted: Arc<Mutex<Vec<String>>>,
    files: Arc<OnceLock<TempDir>>,
    published: Arc<Mutex<usize>>,
}

#[derive(Debug)]
pub struct Delivery {
    pub note: Supplement,
    pub uploads: Vec<(InboxItem, Vec<u8>)>,
    files: Option<TempDir>,
    unavailable: bool,
    pub(crate) submitted: Instant,
    receipt: mpsc::Sender<Result<(), &'static str>>,
}

impl PartialEq for Delivery {
    fn eq(&self, other: &Self) -> bool {
        self.note == other.note
    }
}
impl Eq for Delivery {}

impl Steering {
    pub(crate) fn listen(&self) -> oneshot::Receiver<Delivery> {
        let (tx, rx) = oneshot::channel();
        *self.next.lock().unwrap() = Some(tx);
        rx
    }

    // A private directory shared only by the MCP children of this turn.
    // Each accepted group appears as a single rename. The display names
    // never take part in a filesystem path.
    pub(crate) fn directory(&self) -> Result<&std::path::Path> {
        if self.files.get().is_none() {
            let _ = self
                .files
                .set(tempfile::Builder::new().prefix("fz3-add-").tempdir()?);
        }
        Ok(self.files.get().context("Missing turn directory")?.path())
    }

    pub(crate) fn remember(&self, delivery: &mut Delivery) {
        if let Some(dir) = delivery.files.take() {
            let mut n = self.published.lock().unwrap();
            let dest = dir.path().parent().unwrap().join(n.to_string());
            if std::fs::rename(dir.path(), dest).is_ok() {
                let _ = dir.keep();
                *n += 1;
            } else {
                delivery.unavailable = true;
            }
        }
        self.accepted.lock().unwrap().push(delivery.note.input());
    }

    // Review mode can plan, investigate and synthesize in independent
    // processes. Preserve accepted corrections across that boundary.
    pub(crate) fn extend(&self, message: &mut String) {
        for text in self.accepted.lock().unwrap().iter() {
            message.push_str("\n\n");
            message.push_str(text);
        }
    }

    /// Called on a connection thread, with no store or turn locks held.
    pub fn deliver(
        &self,
        id: String,
        message: String,
        uploads: Vec<(InboxItem, Vec<u8>)>,
    ) -> Result<()> {
        let files = if uploads.is_empty() {
            None
        } else {
            let scope = self
                .files
                .get()
                .context("この作業にはファイルを添付できません")?;
            let dir = TempDir::new_in(scope.path())?;
            let items = uploads.iter().map(|(i, _)| i).collect::<Vec<_>>();
            std::fs::write(dir.path().join("items.json"), serde_json::to_vec(&items)?)?;
            for (i, (_, bytes)) in uploads.iter().enumerate() {
                std::fs::write(dir.path().join(i.to_string()), bytes)?;
            }
            Some(dir)
        };
        let sender = self
            .next
            .lock()
            .unwrap()
            .take()
            .context("この作業は現在、補足を受け付けていません。送信していません。")?;
        let (receipt, rx) = mpsc::channel();
        let note = Delivery {
            note: Supplement {
                id,
                message,
                attachments: uploads.iter().map(|(i, _)| i.name.clone()).collect(),
                after: 0,
            },
            uploads,
            files,
            unavailable: false,
            submitted: Instant::now(),
            receipt,
        };
        if sender.send(note).is_err() {
            bail!("作業が終了したため、補足は送信していません。");
        }
        match rx.recv_timeout(Duration::from_secs(12)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(reason)) => bail!(reason),
            Err(_) => bail!("補足の受信を確認できません。再送する前に履歴を確認してください。"),
        }
    }
}

impl Delivery {
    pub fn recorded(self, saved: bool) {
        let _ = self.receipt.send(if self.unavailable {
            Err("本文は届きましたが、作業中の Codex から添付を開けません。")
        } else if saved {
            Ok(())
        } else {
            Err("Codex に補足が届きましたが、履歴を保存できませんでした。")
        });
    }

    pub(crate) fn speed_error(self, message: &'static str) {
        let _ = self.receipt.send(Err(message));
    }

    pub(crate) fn rejected(self) {
        let _ = self
            .receipt
            .send(Err("進行中の作業に補足を送れませんでした。"));
    }
}
