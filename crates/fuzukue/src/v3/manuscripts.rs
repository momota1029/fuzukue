//! Opening a manuscript never uploads it to another server. An explicit
//! Save As copies the .yu source, except when naming a draft on its own server.
//! In that case the document, notes and history move together.
use super::*;
use anyhow::ensure;
use file_dialog::{Choice, Servers};
use fuzukue_v3::{document_key, leaf};

pub(super) fn servers(
    name: Option<String>,
    endpoint: Endpoint,
    names: Vec<String>,
    tls: Vec<String>,
) -> Result<Servers> {
    let name = name.unwrap_or_else(|| {
        if endpoint.address().ip().is_loopback() {
            tr!("v3-local").to_owned()
        } else {
            endpoint.address().to_string()
        }
    });
    let valid = |name: &str| {
        !name.trim().is_empty()
            && name == name.trim()
            && name.chars().count() <= 64
            && !name.chars().any(char::is_control)
    };
    ensure!(valid(&name), tr!("v3-endpoint-name"));
    let mut items = vec![(name, endpoint)];
    let mut certs = HashMap::new();
    for pair in &tls {
        let (name, dir) = pair.split_once('=').context("--server-tls NAME=DIR")?;
        ensure!(
            certs.insert(name, std::path::Path::new(dir)).is_none(),
            tr!("v3-duplicate-cert")
        );
    }
    for pair in names {
        let (name, target) = pair.split_once('=').context("--server NAME=IP:PORT")?;
        ensure!(
            valid(name) && !items.iter().any(|(n, _)| n == name),
            tr!("v3-endpoint-invalid")
        );
        let endpoint = Endpoint::new(target.parse()?, certs.remove(name))?;
        items.push((name.to_owned(), endpoint));
    }
    ensure!(certs.is_empty(), tr!("v3-tls-endpoint"));
    Ok(Servers { items, current: 0 })
}

impl Desk {
    pub(super) fn open_workspace(&mut self, id: usize, alias: &str, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() || !self.can_close(cx) {
            return;
        }
        let mut servers = self.servers.clone();
        servers.current = id;
        let prompt = file_dialog::in_workspace(servers, alias, w, cx);
        self.handle_manuscript_choice(
            false,
            self.apps[self.active].key.clone(),
            async move { prompt.await.ok() },
            w,
            cx,
        );
    }

    pub(super) fn choose_manuscript(&mut self, save: bool, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx)
            || self.paper.read(cx).composing()
            || !(if save {
                self.can_close(cx)
            } else {
                self.can_leave_tab(cx)
            })
        {
            return;
        }
        if save && (self.known.source.is_empty() || self.file.is_empty() || is_dialogue(&self.file))
        {
            self.status = tr!("v3-await-load").into();
            return;
        }
        let servers = self.servers.clone();
        let prompt = if save {
            file_dialog::save_manuscript(
                servers.clone(),
                if is_draft(&self.file) && self.article.as_ref().is_some_and(view::Article::journal)
                {
                    "post.yu"
                } else {
                    leaf(&self.file)
                },
                is_draft(&self.file),
                w,
                cx,
            )
        } else {
            file_dialog::open_manuscript(servers.clone(), w, cx)
        };
        self.handle_manuscript_choice(
            save,
            self.apps[self.active].key.clone(),
            async move { prompt.await.ok() },
            w,
            cx,
        );
    }

    pub(super) fn open_from_tree(&mut self, path: String, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() || !self.can_leave_tab(cx) {
            return;
        }
        let choice = Choice::Server {
            server: self.servers.current,
            path,
            base: None,
        };
        self.handle_manuscript_choice(
            false,
            self.apps[self.active].key.clone(),
            std::future::ready(Some(choice)),
            w,
            cx,
        )
    }

    pub(super) fn from_template(&mut self, app: String, w: &mut Window, cx: &mut Cx) {
        if !self.can_close(cx) || w.has_marked_text(cx) {
            return;
        }
        let prompt = file_dialog::open_manuscript(self.servers.clone(), w, cx);
        self.handle_manuscript_choice(false, app, async move { prompt.await.ok() }, w, cx);
    }
    fn handle_manuscript_choice(
        &mut self,
        save: bool,
        app: String,
        prompt: impl std::future::Future<Output = Option<Choice>> + 'static,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let servers = self.servers.clone();
        let original = self.file.clone();
        let revision = self.known.source.clone();
        self.exporting = true;
        cx.spawn_in(w, async move |desk, cx| {
            let result = async {
                let Some(choice) = prompt.await else {
                    return Ok(None);
                };
                let Choice::Server {
                    server, ref path, ..
                } = choice
                else {
                    bail!(tr!("v3-select-host"))
                };
                let file = document_key(path).to_string();
                let endpoint = servers.endpoint(server)?.clone();
                if save {
                    let source = desk.update_in(cx, |this, w, cx| {
                        ensure!(
                            this.file == original
                                && this.known.source == revision
                                && !this.dirty(cx)
                                && !this.uploads.loading(&this.room_key())
                                && !this.paper.read(cx).composing()
                                && !w.has_marked_text(cx),
                            tr!("v3-save-retry")
                        );
                        Ok::<_, anyhow::Error>(this.base.clone())
                    })??;
                    if server == servers.current && is_draft(&original) {
                        let destination = path.clone();
                        smol::unblock(move || {
                            match endpoint.connection().call(Request::NameDraft {
                                file: original,
                                base: revision,
                                destination,
                            })? {
                                Reply::Saved { .. } => Ok(()),
                                Reply::Conflict => bail!(tr!("v3-review-retry")),
                                _ => bail!(tr!("v3-draft-name")),
                            }
                        })
                        .await?;
                        return Ok(Some((server, file, true)));
                    }
                    smol::unblock(move || choice.save(&servers, source.as_bytes())).await?;
                }
                // Save may have succeeded even when a concurrent change or a
                // sidecar prevents opening the new project. Keep the old desk.
                let key = file.clone();
                let opened = smol::unblock(move || {
                    let Reply::Snapshot(_) = endpoint.connection().call(Request::Sync {
                        file: key,
                        app_id: String::new(),
                        known: Default::default(),
                    })?
                    else {
                        bail!(tr!("v3-open-error"))
                    };
                    Ok::<_, anyhow::Error>(())
                })
                .await;
                if save {
                    opened.context(tr!("v3-open-after-save"))?;
                } else {
                    opened?;
                }
                Ok::<_, anyhow::Error>(Some((server, file, false)))
            }
            .await;
            let _ = desk.update_in(cx, |s, w, cx| {
                s.exporting = false;
                s.status.clear();
                match result {
                    Ok(None) => {}
                    Ok(Some((_, file, true))) => {
                        // Keep the live editors and undo stacks. Later local edits
                        // now autosave against the same revision at its new key.
                        let old = std::mem::replace(&mut s.file, file.clone());
                        let key = s.room_key();
                        let before = s.key_for(&old, s.active);
                        if let Some(refs) = s.references.remove(&before) {
                            s.references.insert(key.clone(), refs);
                        }
                        s.uploads.rename(&before, &key);
                        if let Some((home, _)) = &s.recall {
                            s.comments
                                .bind_document(&s.config.profile, home, &file, &key, true);
                        }
                        s.tabs.rename(&old, &file);
                        s.tabs.activate(&s.apps[s.active].key, &file);
                        s.remember_tools();
                        s.next_sync = Instant::now();
                        s.invalidate();
                    }
                    Ok(Some((server, file, false))) => {
                        s.open_as(server, app, file, w, cx);
                    }
                    Err(error) => s.status = format!("{error:#}"),
                }
                cx.notify()
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loopback_peers_have_distinct_names_and_explicit_roots() -> Result<()> {
        let endpoint = Endpoint::new("127.0.0.1:4201".parse()?, None)?;
        let list = servers(
            None,
            endpoint.clone(),
            vec!["WSL=127.0.0.1:4202".into()],
            vec![],
        )?;
        assert_eq!(list.name(0), "手元");
        assert_eq!(list.name(1), "WSL");
        assert_eq!(document_key("原稿/原稿.yu"), "原稿.yu");
        assert_eq!(document_key("研究/原稿.yu"), "研究/原稿.yu");
        assert_eq!(document_key("原稿/章/原稿.yu"), "原稿/章/原稿.yu");
        assert!(servers(
            None,
            endpoint.clone(),
            vec!["手元=127.0.0.1:4202".into()],
            vec![]
        )
        .is_err());
        assert!(servers(
            None,
            endpoint,
            vec!["別の場所=192.0.2.1:4203".into()],
            vec![]
        )
        .is_err());
        Ok(())
    }
}
