//! A copy is independent of naming a draft. The original conversation, notes,
//! unsent selections and server-side files stay with their original key.
use super::*;
use anyhow::ensure;
use base64::{engine::general_purpose::STANDARD, Engine};
use fuzukue_v3::{InboxItem, Upload};

struct Copy {
    app_id: String,
    origin: Endpoint,
    file: String,
    revision: String,
    source: String,
    files: Vec<InboxItem>,
}

impl Copy {
    fn save(self, to: Endpoint, path: String) -> Result<String> {
        let mut reader = self.origin.connection();
        let mut writer = to.connection();
        let dest = format!("{path}/main.yu");
        let start = writer.call(Request::StartFolder {
            path,
            source: self.source,
            count: self.files.len(),
        })?;
        ensure!(matches!(start, Reply::Accepted), tr!("v3-copy-error"));
        for item in &self.files {
            let Reply::Material { bytes } = reader.call(Request::ReadInbox {
                app_id: self.app_id.clone(),
                file: self.file.clone(),
                name: item.name.clone(),
            })?
            else {
                bail!(tr!("v3-source-read"))
            };
            let data = STANDARD.decode(&bytes)?;
            ensure!(
                data.len() == item.bytes && stamp(&data) == item.sha256,
                tr!("v3-open-changed")
            );
            let added = writer.call(Request::AddToFolder {
                upload: Upload {
                    name: item.name.clone(),
                    data: bytes,
                    retention: None,
                },
            })?;
            ensure!(matches!(added, Reply::Accepted), tr!("v3-copy-error"));
        }
        // Confirm the source revision and attachment list once more before
        // making the destination visible. Other clients can edit either.
        let Reply::Snapshot(current) = reader.call(Request::Sync {
            file: self.file,
            app_id: self.app_id,
            known: Known {
                source: self.revision.clone(),
                ..Default::default()
            },
        })?
        else {
            bail!(tr!("v3-save-retry"))
        };
        ensure!(
            current.known.source == self.revision && current.inbox.as_ref() == Some(&self.files),
            tr!("v3-save-retry")
        );
        ensure!(
            matches!(writer.call(Request::FinishFolder)?,Reply::Saved{revision} if revision==self.revision),
            tr!("v3-copy-error")
        );
        Ok(dest)
    }
}

impl Desk {
    pub(super) fn copy_folder(&mut self, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() || !self.can_close(cx) {
            return;
        }
        if !self.uploads.supported || !self.online || self.known.source.is_empty() {
            self.status = tr!("v3-await-load").into();
            return;
        }
        let servers = self.servers.clone();
        let copy = Copy {
            app_id: self.tab_app().to_owned(),
            origin: self.config.endpoint.clone(),
            file: self.file.clone(),
            revision: self.known.source.clone(),
            source: self.base.clone(),
            files: self.uploads.items.clone(),
        };
        let prompt = file_dialog::copy_folder(servers.clone(), w, cx);
        self.exporting = true;
        cx.spawn_in(w, async move |desk, cx| {
            let result = async {
                let Ok(file_dialog::Choice::Server { server, path, .. }) = prompt.await else {
                    return Ok::<_, anyhow::Error>(None);
                };
                let to = servers.endpoint(server)?.clone();
                desk.update(cx, |s, cx| {
                    ensure!(
                        s.file == copy.file
                            && s.tab_app() == copy.app_id
                            && s.known.source == copy.revision
                            && !s.dirty(cx)
                            && s.uploads.items == copy.files,
                        tr!("v3-save-retry")
                    );
                    s.status = tr!("v3-copy-progress").into();
                    cx.notify();
                    Ok::<_, anyhow::Error>(())
                })??;
                let file = smol::unblock(move || copy.save(to, path)).await?;
                Ok(Some((server, file)))
            }
            .await;
            let _ = desk.update_in(cx, |s, w, cx| {
                s.exporting = false;
                s.status.clear();
                match result {
                    Ok(Some((server, file))) => s.visit_copy(server, file, w, cx),
                    Ok(None) => {}
                    Err(e) => s.status = format!("{} · {e:#}", tr!("v3-copy-error")),
                }
                cx.notify()
            });
        })
        .detach();
    }
}
