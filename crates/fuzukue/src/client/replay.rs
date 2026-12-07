use std::{
    fs,
    io::{BufReader, BufWriter, Write},
    net::SocketAddr,
    path::PathBuf,
};

use fuzukue_server_protocol::Thread;
use sha2::{Digest, Sha256};

/// The applied cursor is the last event in this checkpoint. Restoring the
/// transcript and its cursor together allows a cold client to resume safely.
pub(super) struct ReplayCache {
    path: PathBuf,
}

impl ReplayCache {
    pub(super) fn for_thread(address: SocketAddr, thread: &str) -> Option<Self> {
        let key = Sha256::digest(format!("{address}/{thread}"));
        let directory = super::client_profile()
            .or_else(|| dirs::cache_dir().map(|path| path.join("fuzukue-client")))?;
        Some(Self { path: directory.join("replay-v2").join(format!("{key:x}.json")) })
    }

    pub(super) async fn load(&self, thread: &str) -> Option<Thread> {
        let path = self.path.clone();
        let thread = thread.to_owned();
        smol::unblock(move || {
            let file = fs::File::open(path).ok()?;
            let checkpoint: Thread = serde_json::from_reader(BufReader::new(file)).ok()?;
            (checkpoint.id == thread
                && checkpoint
                    .events
                    .first()
                    .is_none_or(|event| event.cursor > 0)
                && checkpoint
                    .events
                    .windows(2)
                    .all(|pair| pair[0].cursor < pair[1].cursor))
            .then_some(checkpoint)
        })
        .await
    }

    pub(super) async fn save(&self, thread: &Thread) {
        let path = self.path.clone();
        let thread = thread.clone();
        // Cache failures fall back to fetching the authoritative server snapshot.
        let _ = smol::unblock(move || -> anyhow::Result<()> {
            let directory = path.parent().expect("replay cache directory");
            fs::create_dir_all(directory)?;
            let file = tempfile::NamedTempFile::new_in(directory)?;
            {
                let mut writer = BufWriter::new(file.as_file());
                serde_json::to_writer(&mut writer, &thread)?;
                writer.flush()?;
            }
            file.as_file().sync_all()?;
            file.persist(&path)?;
            #[cfg(unix)]
            fs::File::open(directory)?.sync_all()?;
            Ok(())
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_restores_history_and_cursor_after_reopening() {
        smol::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("thread.json");
            let cache = ReplayCache { path: path.clone() };
            let checkpoint: Thread = serde_json::from_value(serde_json::json!({
                "id": "thread-fixture", "title": "Replay", "active": true, "pending": null,
                "events": [{"cursor": 3, "type": "reply_delta", "text": "received"}]
            }))
            .unwrap();
            cache.save(&checkpoint).await;
            let reopened = ReplayCache { path };
            let restored = reopened.load(&checkpoint.id).await.unwrap();
            assert_eq!(restored.events.last().unwrap().cursor, 3);
            assert!(restored.active);
            assert!(reopened.load("thread-other").await.is_none());
        });
    }
}
