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
        scope: Option<fuzukue_v3::Scope>,
    ) -> Result<Reply> {
        ensure!(
            !id.is_empty()
                && id.len() <= 128
                && !message.trim().is_empty()
                && message.len() <= 16384,
            "依頼または識別子が不正です"
        );
        let mut store = self.store.lock().unwrap();
        let mut documents = std::collections::BTreeMap::new();
        let mut manuscript = String::new();
        let references = if let Some(scope) = scope {
            ensure!(
                !fuzukue_v3::is_dialogue(&file) && scope.selected.len() <= 64,
                "資料を指定できません"
            );
            let (text, mut inputs) = store.layout(&file, &scope.known.source)?;
            let notes = store
                .doc(&file)?
                .apps
                .get(&scope.app_id)
                .cloned()
                .unwrap_or_default();
            ensure!(
                super::store::key(&notes)? == scope.known.app,
                "ノートが更新されました"
            );
            let mut materials = std::collections::BTreeMap::new();
            let mut size = 0;
            for selected in scope.selected {
                let name = selected.name;
                ensure!(
                    !name.is_empty()
                        && name.len() <= 512
                        && !name.contains(['/', '\\'])
                        && !name.chars().any(char::is_control),
                    "資料名が不正です"
                );
                let content = if let Some(attached) = selected.attachment {
                    ensure!(
                        !inputs.contains_key(&name)
                            && name != file
                            && attached.len() <= 1024 * 1024,
                        "添付資料の名前か容量を確認してください"
                    );
                    attached
                } else {
                    inputs
                        .remove(&name)
                        .context("選択した材料が見つかりません")?
                };
                ensure!(
                    stamp(&content) == selected.sha256,
                    "材料の版が変わりました。選び直してください"
                );
                let (label, value) = if let Some([start, end]) = selected.bytes {
                    ensure!(start < end, "範囲が空です");
                    (
                        format!("{name} [{start}..{end}]"),
                        content
                            .get(start..end)
                            .context("引用範囲が不正です")?
                            .to_owned(),
                    )
                } else {
                    (name, content)
                };
                size += value.len();
                ensure!(
                    size <= 4 * 1024 * 1024 && materials.insert(label, value).is_none(),
                    "材料が重複、または合計 4 MiB を超えています"
                );
            }
            manuscript = scope.known.source;
            documents.insert("manuscript.yu".into(), text);
            let skill = app
                .as_deref()
                .unwrap_or_default()
                .lines()
                .map_while(|line| line.strip_prefix("-- skill: "))
                .collect::<Vec<_>>()
                .join("\n");
            Some(chat::References {
                kind: scope.app_id,
                notes,
                materials,
                skill,
            })
        } else {
            store.check_target(&file)?;
            None
        };
        ensure!(
            app.as_ref().is_none_or(|s| s.len() <= 256 * 1024),
            "アプリの定義が大きすぎます"
        );
        let base = app.as_ref().map(stamp).unwrap_or_default();
        let mut doc = store.doc(&file)?;
        if let Some(t) = doc.turns.iter().find(|t| t.id == id) {
            ensure!(
                t.base == base && t.message == message && t.manuscript == manuscript,
                "同じ識別子の依頼が存在します"
            );
            return Ok(Reply::Accepted);
        }
        ensure!(!doc.active(), "この対話では別の依頼を処理中です");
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
            demo: Some(self.demo),
            id: id.clone(),
            base,
            manuscript,
            message: message.clone(),
            ..Default::default()
        });
        store.commit(&file, doc)?;
        let app_id = references
            .as_ref()
            .map_or(fuzukue_v3::DIALOGUE, |r| r.kind.as_str());
        let config = store.configured(self.chat.clone(), app_id);
        drop(store);
        if let Some(app) = app {
            documents.insert("app.yu".into(), app);
        }
        let input = Input {
            message,
            history,
            documents,
            references,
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
            let runner = tokio::spawn(chat::run(config.with_memory(memory), input, tx));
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
        Event::Model(model) => t.model = model,
        Event::Effort(effort) => t.effort = effort,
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
                out.edits.len() <= 1
                    && out
                        .edits
                        .keys()
                        .all(|k| (!t.base.is_empty() && k == "app.yu")
                            || (!t.manuscript.is_empty() && k == "manuscript.yu")),
                "変更先が依頼の範囲外です"
            );
            ensure!(out.reply.len() <= 512 * 1024, "返答が長すぎます");
            ensure!(
                out.edits
                    .get("app.yu")
                    .is_none_or(|t| t.len() <= 256 * 1024),
                "アプリの変更案は 256 KiB までです"
            );
            ensure!(
                out.edits
                    .get("manuscript.yu")
                    .is_none_or(|t| t.len() <= 1024 * 1024),
                "原稿の変更案は 1 MiB までです"
            );
            t.reply = out.reply;
            t.document_edit = out.edits.contains_key("manuscript.yu");
            t.phase = if let Some(edit) = out.edits.values().next() {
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
