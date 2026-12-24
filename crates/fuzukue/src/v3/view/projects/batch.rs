//! Convert each selected entry independently. Automatic modes publish a
//! verified pair as soon as the entry is ready, including incomplete drafts.
use super::*;

struct Row {
    path: String,
    selected: bool,
    draft: Option<(String, Value)>,
    previous: Option<fuzukue_v3::MigrationBase>,
    folder: String,
    destination: String,
    error: Option<String>,
    saved: bool,
}

pub(crate) struct Migration {
    pub(crate) project: String,
    automatic: bool,
    overwrite: bool,
    rows: Vec<Row>,
    filter: Entity<InputState>,
    review: Option<Review>,
    prepared: bool,
    progress: Option<(usize, usize)>,
    stop: bool,
}

impl Migration {
    pub(crate) fn render(&self, cx: &mut Cx) -> AnyElement {
        let panel = v_flex().size_full().gap_2().p_3();
        if let Some(body) = &self.review {
            return panel
                .child(btn(
                    "back-batch",
                    tr!("v3-back-list"),
                    false,
                    cx,
                    |s, w, cx| {
                        if let Some(batch) = &mut s.migration {
                            batch.review = None;
                            w.blur(cx);
                        }
                    },
                ))
                .child(body.render(|s| s.migration.as_mut()?.review.as_mut(), cx))
                .into_any_element();
        }
        if self.rows.is_empty() {
            return panel.child(label(tr!("v3-tex-empty"))).into_any_element();
        }
        let query = if self.prepared {
            String::new()
        } else {
            self.filter.read(cx).value().trim().to_lowercase()
        };
        let mut count = 0;
        let mut saved = 0;
        let mut errors = 0;
        let mut visible = Vec::new();
        let mut items = Vec::new();
        let busy = self.progress.is_some();
        for (id, row) in self.rows.iter().enumerate() {
            count += usize::from(row.selected);
            saved += usize::from(row.saved);
            errors += usize::from(row.error.is_some());
            if !query.is_empty() && !row.path.to_lowercase().contains(&query) {
                continue;
            }
            let enabled = !busy && (!self.prepared || row.draft.is_some());
            if enabled {
                visible.push(id);
            }
            let note = if let Some(e) = &row.error {
                e.clone()
            } else if row.saved {
                format!("{}  ·  {}", tr!("v3-tex-pair-saved"), row.destination)
            } else {
                row.draft
                    .as_ref()
                    .map_or_else(String::new, |(source, map)| {
                        format!("{}  ·  {}", conversion_counts(source, map), row.destination)
                    })
            };
            let note = if let Some(base) = &row.previous {
                let status = if row.saved {
                    tr!("v3-tex-archived")
                } else if base.edited {
                    tr!("v3-tex-edited")
                } else {
                    tr!("v3-tex-overwrite")
                };
                format!("{status}  ·  {note}")
            } else {
                note
            };
            items.push((
                id,
                row.path.clone(),
                note,
                row.selected,
                enabled,
                row.draft.is_some(),
                row.saved,
            ));
        }
        let owner = cx.weak_entity();
        let list = uniform_list("tex-files", items.len(), move |range, _, _| {
            range
                .map(|i| {
                    let (id, path, note, selected, enabled, inspect, saved) = items[i].clone();
                    let select = owner.clone();
                    let compare = owner.clone();
                    let chat = owner.clone();
                    h_flex()
                        .id(("tex-row", id))
                        .h(px(54.))
                        .gap_2()
                        .px_2()
                        .w_full()
                        .rounded_md()
                        .when(selected, |d| d.bg(rgb(SOFT)).text_color(rgb(GREEN)))
                        .child(
                            h_flex()
                                .id(("tex-check", id))
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .gap_2()
                                .when(enabled, |d| {
                                    d.cursor_pointer().hover(|d| d.bg(rgb(0xedf3f0))).on_click(
                                        move |_, _, cx| {
                                            let _ = select.update(cx, |s, cx| {
                                                if let Some(row) = s
                                                    .migration
                                                    .as_mut()
                                                    .and_then(|m| m.rows.get_mut(id))
                                                {
                                                    row.selected = !row.selected;
                                                    cx.notify()
                                                }
                                            });
                                        },
                                    )
                                })
                                .child(if selected {
                                    "✓"
                                } else if enabled {
                                    "□"
                                } else {
                                    "·"
                                })
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(div().truncate().child(path))
                                        .when(!note.is_empty(), |d| {
                                            d.child(label(note).truncate())
                                        }),
                                ),
                        )
                        .when(!busy && saved, |d| {
                            d.child(
                                div()
                                    .id(("tex-chat", id))
                                    .cursor_pointer()
                                    .rounded_md()
                                    .px_2()
                                    .py_1()
                                    .text_color(rgb(GREEN))
                                    .hover(|d| d.bg(rgb(0xedf3f0)))
                                    .child(tr!("v3-tex-chat"))
                                    .on_click(move |_, w, cx| {
                                        let _ = chat.update(cx, |s, cx| {
                                            let Some(row) =
                                                s.migration.as_ref().and_then(|m| m.rows.get(id))
                                            else {
                                                return;
                                            };
                                            let prompt = tr!(
                                                "v3-tex-edit-prompt",
                                                path = row.destination.clone(),
                                                original = row.path.clone()
                                            )
                                            .to_string();
                                            s.migration = None;
                                            s.compose_request(&prompt, w, cx);
                                            cx.notify();
                                        });
                                    }),
                            )
                        })
                        .when(!busy && inspect, |d| {
                            d.child(
                                div()
                                    .id(("tex-compare", id))
                                    .cursor_pointer()
                                    .rounded_md()
                                    .px_2()
                                    .py_1()
                                    .text_color(rgb(GREEN))
                                    .hover(|d| d.bg(rgb(0xedf3f0)))
                                    .child(tr!("v3-tex-inspect"))
                                    .on_click(move |_, w, cx| {
                                        let _ = compare.update(cx, |s, cx| {
                                            let Some(batch) = &mut s.migration else {
                                                return;
                                            };
                                            if let Some((source, map)) =
                                                batch.rows.get(id).and_then(|r| r.draft.as_ref())
                                            {
                                                batch.review =
                                                    Some(migration_review(source, map, w, cx));
                                                cx.notify()
                                            }
                                        });
                                    }),
                            )
                        })
                })
                .collect::<Vec<_>>()
        })
        .flex_1()
        .min_h_0()
        .h_full();
        let prepared = self.prepared;
        panel
            .child(
                label(if self.overwrite {
                    tr!("v3-tex-overwrite-detail")
                } else if self.automatic {
                    tr!("v3-tex-automatic")
                } else if prepared {
                    tr!("v3-tex-review-pairs")
                } else {
                    tr!("v3-tex-select")
                })
                .whitespace_normal(),
            )
            .child(
                h_flex()
                    .gap_1()
                    .h(px(36.))
                    .when(!prepared, |d| {
                        d.child(div().flex_1().min_w_0().child(Search::new(&self.filter)))
                    })
                    .when(!busy, |d| {
                        d.child(btn(
                            "tex-all",
                            tr!("v3-select-all-notes"),
                            false,
                            cx,
                            move |s, _, _| {
                                if let Some(m) = &mut s.migration {
                                    for &i in &visible {
                                        m.rows[i].selected = true;
                                    }
                                }
                            },
                        ))
                        .child(btn(
                            "tex-clear",
                            tr!("v3-clear-references"),
                            false,
                            cx,
                            |s, _, _| {
                                if let Some(m) = &mut s.migration {
                                    for row in &mut m.rows {
                                        row.selected = false;
                                    }
                                }
                            },
                        ))
                    }),
            )
            .child(list)
            .child(
                h_flex()
                    .gap_2()
                    .when(!prepared && !busy, |d| {
                        d.child(btn(
                            "tex-overwrite",
                            if self.overwrite {
                                tr!("v3-tex-overwrite-on")
                            } else {
                                tr!("v3-tex-overwrite")
                            },
                            self.overwrite,
                            cx,
                            |s, _, _| {
                                if let Some(m) = &mut s.migration {
                                    m.overwrite = !m.overwrite;
                                }
                            },
                        ))
                    })
                    .when(prepared, |d| {
                        d.child(label(tr!("v3-tex-total", saved = saved, errors = errors)))
                    })
                    .child(div().flex_1())
                    .when_some(self.progress, |d, (i, n)| {
                        d.child(format!("{i} / {n}")).when(!self.stop, |d| {
                            d.child(btn("stop-tex", tr!("v3-tex-stop"), false, cx, |s, _, _| {
                                if let Some(m) = &mut s.migration {
                                    m.stop = true
                                }
                            }))
                        })
                    })
                    .when(!busy && count > 0, |d| {
                        d.child(btn(
                            "tex-run",
                            if self.overwrite && (prepared || self.automatic) {
                                tr!("v3-tex-replace-pairs", count = count)
                            } else if prepared {
                                tr!("v3-tex-save-pairs", count = count)
                            } else if self.automatic {
                                tr!("v3-tex-convert-save", count = count)
                            } else {
                                tr!("v3-tex-prepare", count = count)
                            },
                            true,
                            cx,
                            |s, w, cx| s.run_migration(w, cx),
                        ))
                    }),
            )
            .into_any_element()
    }
}

impl Desk {
    pub(crate) fn list_migration(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.busy() || self.special() || self.project().is_empty() || w.has_marked_text(cx) {
            return;
        }
        let project = self.project().to_owned();
        let room = self.room_key();
        let request = Request::ListMigration {
            file: self.file.clone(),
            project: project.clone(),
        };
        let endpoint = self.config.endpoint.clone();
        self.exporting = true;
        self.status = tr!("v3-loading").into();
        cx.spawn_in(w, async move |desk, cx| {
            let reply = smol::unblock(move || endpoint.connection().call(request)).await;
            let _ = desk.update_in(cx, |s, w, cx| {
                s.exporting = false;
                if s.room_key() == room && s.project() == project {
                    match reply {
                        Ok(Reply::MigrationFiles { paths }) => {
                            let filter =
                                cx.new(|cx| InputState::new(w, cx).placeholder(tr!("v3-tex-find")));
                            cx.subscribe(&filter, |_, _, _: &SearchEvent, cx| cx.notify())
                                .detach();
                            s.migration = Some(Migration {
                                automatic: s.chat_permission().is_some_and(|p| p.automatic()),
                                overwrite: false,
                                project,
                                filter,
                                prepared: false,
                                review: None,
                                progress: None,
                                stop: false,
                                rows: paths
                                    .into_iter()
                                    .map(|path| Row {
                                        path,
                                        selected: false,
                                        draft: None,
                                        previous: None,
                                        folder: String::new(),
                                        destination: String::new(),
                                        error: None,
                                        saved: false,
                                    })
                                    .collect(),
                            });
                            w.blur(cx);
                            s.status.clear();
                        }
                        Err(e) => s.status = e.to_string(),
                        _ => s.status = tr!("v3-action-failed").into(),
                    }
                }
                cx.notify();
            });
        })
        .detach()
    }

    fn run_migration(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.busy() || w.has_marked_text(cx) {
            return;
        }
        let room = self.room_key();
        let project = self.project().to_owned();
        let Some(m) = &mut self.migration else { return };
        if m.project != project {
            self.status = tr!("v3-tab-expired").into();
            return;
        }
        let save = m.prepared;
        let automatic = m.automatic && !save;
        if !save {
            m.rows.retain(|r| r.selected);
            m.filter.update(cx, |input, cx| input.set_value("", w, cx));
        }
        let ids = m
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.selected.then_some(i))
            .collect::<Vec<_>>();
        let n = ids.len();
        if n == 0 {
            return;
        }
        m.stop = false;
        m.progress = Some((0, n));
        let endpoint = self.config.endpoint.clone();
        self.exporting = true;
        cx.spawn_in(w, async move |desk, cx| {
            for (index, id) in ids.into_iter().enumerate() {
                let req = desk.update_in(cx, |s, _, _| {
                    if s.room_key() != room || s.project() != project {
                        return None;
                    }
                    let m = s.migration.as_ref()?;
                    if m.stop {
                        return None;
                    }
                    let row = m.rows.get(id)?;
                    let file = s.file.clone();
                    Some(if save {
                        let (source, map) = row.draft.as_ref()?;
                        Request::SaveMigration {
                            file,
                            previous: row.previous.clone(),
                            key: None,
                            workspace: project.clone(),
                            folder: row.folder.clone(),
                            source: source.clone(),
                            map: map.clone(),
                        }
                    } else {
                        Request::PreviewMigration {
                            file,
                            project: project.clone(),
                            path: row.path.clone(),
                            overwrite: m.overwrite,
                        }
                    })
                });
                let Ok(Some(req)) = req else { break };
                let server = endpoint.clone();
                let mut reply = smol::unblock(move || server.book_connection().call(req)).await;
                let mut destination = None;
                let mut archived = None;
                if automatic {
                    if let Ok(Reply::MigrationDraft {
                        folder,
                        source,
                        map,
                        previous,
                    }) = &reply
                    {
                        let Ok(Some(file)) = desk.update_in(cx, |s, _, _| {
                            (s.room_key() == room
                                && s.project() == project
                                && s.migration.as_ref().is_some_and(|batch| !batch.stop))
                            .then(|| s.file.clone())
                        }) else {
                            break;
                        };
                        destination = map["draft"]["path"].as_str().map(str::to_owned);
                        archived = previous.clone();
                        let request = Request::SaveMigration {
                            file,
                            previous: previous.clone(),
                            key: None,
                            workspace: project.clone(),
                            folder: folder.clone(),
                            source: source.clone(),
                            map: map.clone(),
                        };
                        let server = endpoint.clone();
                        reply = smol::unblock(move || server.book_connection().call(request)).await;
                    }
                }
                let _ = desk.update_in(cx, |s, _, cx| {
                    if s.room_key() != room {
                        return;
                    }
                    let Some(m) = &mut s.migration else { return };
                    let row = &mut m.rows[id];
                    row.error = None;
                    match reply {
                        Ok(Reply::MigrationDraft {
                            folder,
                            source,
                            map,
                            previous,
                        }) if !save => {
                            row.previous = previous;
                            row.destination = map["draft"]["path"]
                                .as_str()
                                .unwrap_or("main.yu")
                                .to_owned();
                            row.folder = folder;
                            row.draft = Some((source, map));
                        }
                        Ok(Reply::Saved { .. }) if save || automatic => {
                            if let Some(path) = destination {
                                row.destination = path;
                                row.previous = archived;
                            }
                            row.saved = true;
                            row.draft = None;
                            row.selected = false;
                        }
                        Err(e) => row.error = Some(e.to_string()),
                        _ => row.error = Some(tr!("v3-action-failed").into()),
                    }
                    if row.error.is_some() {
                        row.selected = false
                    }
                    m.progress = Some((index + 1, n));
                    cx.notify()
                });
            }
            let _ = desk.update_in(cx, |s, _, cx| {
                s.exporting = false;
                if let Some(m) = &mut s.migration {
                    m.progress = None;
                    m.prepared = true;
                    if !save {
                        m.rows
                            .retain(|r| r.saved || r.draft.is_some() || r.error.is_some());
                    }
                }
                cx.notify()
            });
        })
        .detach()
    }
}
