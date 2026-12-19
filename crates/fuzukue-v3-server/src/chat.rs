use super::{store::Store, Server};
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{stamp, Phase, Reply, Turn, Worker};
use fuzukue_v3_chat::{self as chat, Event, Input, Output};
#[cfg(test)]
use std::collections::BTreeMap;

impl Server {
    pub fn ask(
        &self,
        file: String,
        app: Option<String>,
        message: String,
        id: String,
    ) -> Result<Reply> {
        ensure!(
            !id.is_empty()
                && id.len() <= 128
                && !message.trim().is_empty()
                && message.len() <= 16384,
            "依頼または識別子が不正です"
        );
        let mut store = self.store.lock().unwrap();
        store.source(&file)?;
        ensure!(
            app.as_ref().is_none_or(|s| s.len() <= 256 * 1024),
            "アプリの定義が大きすぎます"
        );
        let base = app.as_ref().map(stamp).unwrap_or_default();
        let mut doc = store.doc(&file)?;
        if let Some(t) = doc.turns.iter().find(|t| t.id == id) {
            ensure!(
                t.base == base && t.message == message,
                "同じ識別子の依頼が存在します"
            );
            return Ok(Reply::Accepted);
        }
        ensure!(!doc.active(), "この原稿では別の依頼を処理中です");
        let permit = self
            .jobs
            .clone()
            .try_acquire_owned()
            .context("依頼が集中しています")?;
        let mut remaining = 96 * 1024usize;
        let mut history = doc
            .turns
            .iter()
            .rev()
            .filter(|t| t.phase != Phase::Failed)
            .take(10)
            .take_while(|t| {
                let len = t.message.len() + t.reply.len();
                if len > remaining {
                    return false;
                }
                remaining -= len;
                true
            })
            .map(|t| (t.message.clone(), t.reply.clone()))
            .collect::<Vec<_>>();
        history.reverse();
        doc.turns.push(Turn {
            id: id.clone(),
            base,
            message: message.clone(),
            ..Default::default()
        });
        store.commit(&file, doc)?;
        drop(store);
        let input = Input {
            message,
            history,
            documents: app.into_iter().map(|s| ("app.yu".to_string(), s)).collect(),
        };
        let owner = self.clone();
        self.runtime.spawn(async move {
            let _permit = permit;
            let (tx, mut rx) = tokio::sync::mpsc::channel(16);
            let (input, memory) = if owner.demo {
                (input, String::new())
            } else {
                let home = owner.home.clone();
                tokio::task::spawn_blocking(move || {
                    let memory =
                        fuzukue_v3::memory::context(&home, &input.message).unwrap_or_default();
                    (input, memory)
                })
                .await
                .expect("memory search")
            };
            let runner = tokio::spawn(chat::run(owner.chat.clone().with_memory(memory), input, tx));
            while let Some(event) = rx.recv().await {
                if let Err(e) = progress(&mut owner.store.lock().unwrap(), &file, &id, event) {
                    eprintln!("chat progress: {e:#}");
                }
            }
            let result = runner.await.map_err(anyhow::Error::from).and_then(|r| r);
            let mut store = owner.store.lock().unwrap();
            if let Err(e) = finish(&mut store, &file, &id, result) {
                eprintln!("chat: {e:#}");
                let _ = finish(&mut store, &file, &id, Err(e));
            } else if let Ok(doc) = store.doc(&file) {
                drop(store);
                if let Some(turn) = doc.turns.last() {
                    if let Err(e) = fuzukue_v3::memory::remember(&owner.home, &file, turn) {
                        eprintln!("memory: {e:#}");
                    }
                }
            }
        });
        Ok(Reply::Accepted)
    }
}
fn progress(store: &mut Store, file: &str, id: &str, event: Event) -> Result<()> {
    let mut doc = store.doc(file)?;
    let t = doc
        .turns
        .last_mut()
        .filter(|t| t.id == id && t.phase.active())
        .context("inactive turn")?;
    match event {
        Event::Plan(tasks) => {
            t.tasks = tasks
                .into_iter()
                .map(|task| Worker {
                    task,
                    ..Default::default()
                })
                .collect();
            t.phase = Phase::Running;
        }
        Event::Started(i) => t.tasks.get_mut(i).context("unknown worker")?.started = true,
        Event::Finished(i, s) => t.tasks.get_mut(i).context("unknown worker")?.report = Some(s),
        Event::Synthesizing => t.phase = Phase::Synthesizing,
    }
    store.commit(file, doc)
}
fn finish(store: &mut Store, file: &str, id: &str, result: Result<Output>) -> Result<()> {
    let mut doc = store.doc(file)?;
    let t = doc
        .turns
        .last_mut()
        .filter(|t| t.id == id && t.phase.active())
        .context("inactive turn")?;
    match result {
        Err(e) => {
            t.phase = Phase::Failed;
            t.reply = format!("{e:#}");
        }
        Ok(out) => {
            ensure!(
                out.edits
                    .keys()
                    .all(|k| !t.base.is_empty() && k == "app.yu"),
                "変更先が依頼の範囲外です"
            );
            t.reply = out.reply;
            t.phase = if let Some(edit) = out.edits.get("app.yu") {
                store.keep(file, id, edit)?;
                Phase::Proposed
            } else {
                Phase::Done
            }
        }
    }
    store.commit(file, doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Document;
    #[test]
    fn human_change_survives_the_final_merge() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut store = Store::open(d.path(), &d.path().join("history"))?;
        let file = "a.yu";
        store.save(file, None, "first")?;
        let mut doc = Document::default();
        doc.turns.push(Turn {
            id: "ask".into(),
            base: stamp("first"),
            ..Default::default()
        });
        store.commit(file, doc)?;
        store.save(file, Some(&stamp("first")), "second")?;
        let edit = || {
            Ok(Output {
                reply: "ok".into(),
                edits: BTreeMap::from([("app.yu".into(), "suggested".into())]),
            })
        };
        finish(&mut store, file, "ask", edit())?;
        assert_eq!(store.source(file)?, "second");
        assert_eq!(store.doc(file)?.turns[0].phase, Phase::Proposed);
        assert_eq!(
            std::fs::read_to_string(store.proposal(file, "ask"))?,
            "suggested"
        );
        assert!(finish(&mut store, file, "ask", edit()).is_err());
        Ok(())
    }
}
