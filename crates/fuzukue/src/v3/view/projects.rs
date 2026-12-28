//! Shared library selection and review of actions from the standalone chat.
use super::*;
mod batch;
mod cards;
pub(crate) use cards::WritingCards;
mod math;
mod review;
use anyhow::ensure;
pub(crate) use batch::Migration;
use fuzukue_v3::{Suggestion, TabTools};
use gpui_kit::{
    component::input::{Input as Search, InputEvent as SearchEvent, InputState},
    uniform_list,
};
use review::Review;

pub(crate) struct Library {
    path: String,
    keys: Vec<String>,
    filter: Entity<InputState>,
}

impl Library {
    pub(super) fn render(&self, desk: &Desk, cx: &mut Cx) -> AnyElement {
        let selected = desk.references.get(&desk.room_key());
        let can_register = roots::key(&desk.config.endpoint).is_some();
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let items = self
            .keys
            .iter()
            .filter(|name| query.is_empty() || name.to_lowercase().contains(&query))
            .map(|name| {
                let key = format!("{}/{name}", self.path);
                let chosen = selected.is_some_and(|v| v.contains(&key));
                (key, chosen)
            })
            .collect::<Vec<_>>();
        let owner = cx.weak_entity();
        let list = uniform_list("library-keys", items.len(), move |range, _, _| {
            range
                .map(|i| {
                    let (key, chosen) = items[i].clone();
                    let owner = owner.clone();
                    h_flex()
                        .id(("ref", i))
                        .w_full()
                        .h(px(34.))
                        .gap_2()
                        .px_3()
                        .rounded_md()
                        .cursor_pointer()
                        .when(chosen, |d| {
                            d.bg(rgb(SOFT)).text_color(rgb(GREEN)).font_semibold()
                        })
                        .when(!chosen, |d| d.hover(|d| d.bg(rgb(0xedf3f0))))
                        .child(if chosen { "✓" } else { "＋" })
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .child(fuzukue_v3::leaf(&key).to_string()),
                        )
                        .on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |s, cx| {
                                let items = s.references.entry(s.room_key()).or_default();
                                if items.contains(&key) {
                                    items.retain(|k| k != &key)
                                } else if items.len() < 64 {
                                    items.push(key.clone())
                                }
                                cx.notify()
                            });
                        })
                })
                .collect::<Vec<_>>()
        })
        .flex_1()
        .min_h_0()
        .h_full();
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .gap_1()
                    .child(div().flex_1().truncate().font_semibold().child(format!(
                        "{}  /  {}",
                        desk.servers.name(desk.servers.current),
                        tr!("v3-reference-library")
                    )))
                    .when(can_register, |d| {
                        d.child(btn(
                            "bind-library",
                            tr!("v3-bind-library"),
                            false,
                            cx,
                            |s, w, cx| s.pick_folder(true, w, cx),
                        ))
                    })
                    .when(can_register && !self.path.is_empty(), |d| {
                        d.child(btn(
                            "clear-library",
                            tr!("v3-unregister"),
                            false,
                            cx,
                            |s, w, cx| s.load_library(Some(String::new()), w, cx),
                        ))
                    })
                    .child(btn("library-back", tr!("v3-back"), true, cx, |s, w, cx| {
                        s.library = None;
                        w.blur(cx)
                    })),
            )
            .child(label(if self.path.is_empty() {
                tr!("v3-no-library").to_string()
            } else {
                self.path.clone()
            }))
            .child(label(tr!("v3-selected-only")).whitespace_normal())
            .child(
                h_flex()
                    .gap_2()
                    .h(px(38.))
                    .child(div().flex_1().min_w_0().child(Search::new(&self.filter)))
                    .when(selected.is_some_and(|s| !s.is_empty()), |d| {
                        d.child(btn(
                            "clear-refs",
                            tr!("v3-clear-references"),
                            false,
                            cx,
                            |s, _, _| {
                                s.references.remove(&s.room_key());
                            },
                        ))
                    }),
            )
            .child(list)
            .into_any_element()
    }
}

fn conversion_counts(source: &str, map: &Value) -> String {
    let mut counts = tr!(
        "v3-tex-counts",
        literal = source.matches(r"\literal(").count() + source.matches(r"\tex_literal(").count(),
        pending = map["project"]["pending"].as_array().map_or(0, Vec::len)
    )
    .to_string();
    if let Some(keys) = map["unresolved_references"]
        .as_array()
        .filter(|v| !v.is_empty())
    {
        counts.push_str("  ·  ");
        counts.push_str(&tr!("v3-tex-unresolved", count = keys.len()));
    }
    counts
}

// Display the generated notation at a placeholder in the normalized snapshot.
// The saved snapshot stays byte-identical for --check-map.
fn expanded_preview(value: &str, map: &Value) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some((prefix, after)) = rest.split_once('\u{e000}') {
        let Some((id, tail)) = after.split_once('\u{e001}') else {
            break;
        };
        let Some(token) = id
            .parse::<usize>()
            .ok()
            .and_then(|index| map["project"]["tokens"][index].as_str())
        else {
            break;
        };
        out.push_str(prefix);
        out.push('⟦');
        out.push_str(token);
        out.push('⟧');
        rest = tail;
    }
    out.push_str(rest);
    out
}

// Keep the serialized record for inspection, but lead with the text a person
// can actually compare, in section order and with the original identifiers.
fn migration_review(source: &str, map: &Value, w: &mut Window, cx: &mut Cx) -> Review {
    use std::fmt::Write;
    let items = map["items"].as_array().map_or(&[][..], Vec::as_slice);
    let flagged = items
        .iter()
        .filter(|i| i["review"].as_array().is_some_and(|v| !v.is_empty()))
        .count();
    let path = map["draft"]["path"].as_str().unwrap_or("main.yu");
    let mut preview = format!(
        "{}  →  {}\n{}\n",
        map["project"]["entry"]
            .as_str()
            .or_else(|| map["origin"]["path"].as_str())
            .unwrap_or("TeX"),
        path,
        tr!("v3-tex-pending", count = items.len(), flagged = flagged),
    );
    let _ = writeln!(preview, "{}", conversion_counts(source, map));
    if let Some(commands) = map["literal_commands"]["commands"]
        .as_array()
        .filter(|v| !v.is_empty())
    {
        let total = map["literal_commands"]["total"]
            .as_u64()
            .unwrap_or_default();
        let _ = writeln!(preview, "{}", tr!("v3-tex-commands", count = total));
        let mut order = commands.iter().collect::<Vec<_>>();
        order.sort_by_key(|row| std::cmp::Reverse(row["count"].as_u64().unwrap_or_default()));
        for row in order.into_iter().take(6) {
            if let (Some(name), Some(count), Some(item)) = (
                row["name"].as_str(),
                row["count"].as_u64(),
                row["items"][0].as_u64(),
            ) {
                let _ = writeln!(
                    preview,
                    "  · \\{name}  {}",
                    tr!(
                        "v3-tex-command-locations",
                        count = count,
                        item = item.saturating_add(1)
                    )
                );
            }
        }
        if commands.len() > 6 {
            let _ = writeln!(
                preview,
                "  {}",
                tr!("v3-tex-more-commands", count = commands.len() - 6)
            );
        }
    }
    if let Some(keys) = map["unresolved_references"]
        .as_array()
        .filter(|v| !v.is_empty())
    {
        let _ = writeln!(preview, "{}", tr!("v3-tex-unresolved-help"));
        for key in keys.iter().filter_map(Value::as_str) {
            let _ = writeln!(preview, "  · {key}");
        }
    }
    let reference = &map["reference_pdf"];
    if let Some(note) = conversation::reference_text(
        reference["status"].as_str().unwrap_or_default(),
        reference["pages"].as_u64().unwrap_or(0) as u32,
    ) {
        let _ = writeln!(
            preview,
            "{note} {}",
            reference["path"].as_str().unwrap_or_default()
        );
    }
    for note in map["project"]["notes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let _ = writeln!(preview, "  · {note}");
    }
    cards::reading_review(&mut preview, map);
    if let Some(files) = map["project"]["inputs"].as_object() {
        let snapshot = map["origin"]["path"].as_str().unwrap_or("");
        let mut sidecars = vec![snapshot.to_owned()];
        if map["project"]["bibliography"] == true {
            sidecars.push(if snapshot.ends_with(".yu.tex.snapshot") {
                format!("{path}.bib")
            } else {
                "refs.bib".to_owned()
            });
        }
        if let Some(images) = map["project"]["media_outputs"].as_array() {
            sidecars.extend(images.iter().filter_map(|s| s.as_str()).map(str::to_owned));
        }
        let mut inputs = files.keys().cloned().collect::<Vec<_>>();
        if let Some(images) = map["project"]["media"].as_object() {
            inputs.extend(images.keys().cloned());
        }
        let _ = writeln!(
            preview,
            "{}\n{}",
            tr!("v3-tex-inputs", files = sidecars.join(", ")),
            inputs.join("\n")
        );
    }
    for (n, original) in map["project"]["pending"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .enumerate()
    {
        let _ = writeln!(
            preview,
            "\n{}\n{original}",
            tr!("v3-tex-review-block", number = n + 1)
        );
    }
    math::append(&mut preview, source, map, items);
    let overview = std::mem::take(&mut preview);
    for (index, item) in items.iter().enumerate() {
        let offset = |key: &str| item[key].as_u64().and_then(|n| usize::try_from(n).ok());
        let converted = offset("yu_start")
            .zip(offset("yu_end"))
            .and_then(|(lo, hi)| source.get(lo..hi));
        let _ = writeln!(
            preview,
            "\n{}. {}  ·  TeX {}–{}  →  Yumark {}–{}",
            index + 1,
            item["kind"].as_str().unwrap_or(""),
            item["start"],
            item["end"],
            item["yu_start"],
            item["yu_end"]
        );
        for warning in item["review"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let reason = match warning {
                "unnumbered heading" => tr!("v3-tex-unnumbered").to_string(),
                "literal TeX" => tr!("v3-tex-literal").to_string(),
                "bibliography placeholder" => tr!("v3-tex-bib").to_string(),
                "font style" => tr!("v3-tex-style").to_string(),
                "unresolved label" => tr!("v3-tex-label").to_string(),
                "comment" => tr!("v3-tex-comment").to_string(),
                _ => warning.to_string(),
            };
            let _ = writeln!(preview, "   !  {reason}");
        }
        for link in item["tojihimo"].as_array().into_iter().flatten() {
            let _ = writeln!(
                preview,
                "   Tojihimo {} / {}  ·  Kyogo {}",
                link["artifact"].as_str().unwrap_or(""),
                link["unit"].as_str().unwrap_or(""),
                link["groups"]
            );
        }
        let _ = writeln!(
            preview,
            "   TeX\n{}\n   Yumark\n{}",
            expanded_preview(item["original"].as_str().unwrap_or("").trim_end(), map),
            converted.unwrap_or("—").trim_end()
        );
    }
    Review::new(
        w,
        cx,
        [
            (tr!("v3-review-overview").into(), overview),
            (tr!("v3-review-blocks").into(), preview),
            (tr!("v3-review-manuscript").into(), source.to_owned()),
            (
                tr!("v3-review-map").into(),
                serde_json::to_string_pretty(map).expect("JSON value"),
            ),
        ],
    )
}

fn edit_review(workspace: &str, edit: &fuzukue_v3::ProjectEdit, lines: &[usize]) -> String {
    use std::fmt::Write;
    let mut preview = format!("{workspace}/{}\n{}\n", edit.path, edit.revision);
    if let Some(card) = &edit.card {
        let _ = writeln!(preview, "\n{}  ·  {}", card.id, tr!("v3-card-recovery"));
        if let (Some(old), Some(new)) = (&card.old_status, &card.status) {
            let _ = writeln!(preview, "{old} → {new}");
        }
        if card.fact_changed {
            let _ = writeln!(
                preview,
                "{}",
                tr!("v3-card-impact", count = card.explanations.len())
            );
            for (label, refs) in [
                (tr!("v3-card-uses"), &card.used_by),
                (tr!("v3-card-prose"), &card.explanations),
            ] {
                if !refs.is_empty() {
                    let _ = writeln!(preview, "{label}  {}", refs.join(", "));
                }
            }
        }
        if !card.warnings.is_empty() {
            let _ = writeln!(preview, "{}", card.warnings.join(" · "));
        }
    }
    for (index, change) in edit.replacements.iter().enumerate() {
        let line = lines.get(index).copied().unwrap_or_default();
        let _ = writeln!(preview, "\n@@ {} @@", tr!("v3-edit-line", line = line));
        for (mark, text) in [("-", &change.before), ("+", &change.after)] {
            for line in text.split('\n') {
                let _ = writeln!(
                    preview,
                    "{mark} {}",
                    line.replace('\r', "␍").replace('\t', "⇥")
                );
            }
        }
    }
    preview
}
pub(crate) struct TaskReview {
    title: String,
    body: Review,
    request: Request,
    ticket: Option<String>,
}

impl TaskReview {
    pub(super) fn render(&self, cx: &mut Cx) -> AnyElement {
        v_flex()
            .size_full()
            .gap_2()
            .p_3()
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        div()
                            .font_semibold()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.title.clone()),
                    )
                    .child(btn("cancel-task", tr!("v3-back"), false, cx, |s, _, _| {
                        s.task = None
                    }))
                    .when(
                        matches!(&self.request, Request::SaveMigration { key: None, .. }),
                        |d| {
                            d.child(btn(
                                "save-and-write",
                                tr!("v3-save-open-studio"),
                                false,
                                cx,
                                |s, w, cx| s.commit_task(true, w, cx),
                            ))
                        },
                    )
                    .child(btn(
                        "apply-task",
                        if matches!(
                            &self.request,
                            Request::SaveMigration {
                                previous: Some(_),
                                ..
                            }
                        ) {
                            tr!("v3-tex-overwrite")
                        } else if self.ticket.is_some()
                            || matches!(&self.request, Request::ApplyProjectEdit { .. })
                        {
                            tr!("v3-apply-action")
                        } else {
                            tr!("v3-save-new")
                        },
                        true,
                        cx,
                        |s, w, cx| s.commit_task(false, w, cx),
                    )),
            )
            .when(
                matches!(
                    &self.request,
                    Request::SaveMigration {
                        previous: Some(_),
                        ..
                    }
                ),
                |d| d.child(label(tr!("v3-tex-overwrite-detail")).whitespace_normal()),
            )
            .child(self.body.render(|s| Some(&mut s.task.as_mut()?.body), cx))
            .into_any_element()
    }
}

struct Target {
    server: Endpoint,
    title: String,
    file: String,
    app_id: String,
    source: String,
    base: String,
}

impl Target {
    fn preview(self, name: String, arguments: Value) -> Result<(String, String, Request)> {
        let mut conn = self.server.connection();
        let Reply::Snapshot(snapshot) = conn.call(Request::Sync {
            file: self.file.clone(),
            app_id: self.app_id.clone(),
            known: Known::default(),
        })?
        else {
            bail!(tr!("v3-tab-expired"))
        };
        ensure!(snapshot.known.app == self.base, tr!("v3-tab-expired"));
        // Use a fresh VM. The live tab and the server are untouched until approval.
        let mut vm = AppEngine::default();
        let before = vm.run(engine::resume(
            &self.source,
            &snapshot.app.unwrap_or_default(),
        ))?;
        let tool = before
            .tools
            .iter()
            .find(|tool| tool["name"] == name)
            .ok_or_else(|| anyhow::anyhow!(tr!("v3-tab-expired")))?;
        let after = vm.run(
            json!({"op":"call","revision":before.revision,"name":name,"arguments":arguments}),
        )?;
        let mut detail = format!(
            "{}\n\n{} {}",
            tool["description"].as_str().unwrap_or_default(),
            name,
            serde_json::to_string_pretty(&arguments)?
        );
        // App state is an ordered list, not a map of editor IDs. Preserve slot
        // numbers and distinguish a missing entry from the empty string.
        let value = |slot: Option<&String>| match slot {
            Some(text) => serde_json::to_string(text).unwrap(),
            None => "—".to_string(),
        };
        ensure!(before.state != after.state, tr!("v3-no-state-change"));
        for i in 0..before.state.len().max(after.state.len()) {
            let old = before.state.get(i);
            let new = after.state.get(i);
            if old != new {
                detail.push_str(&format!(
                    "\n\n{}\n\n{}   {}\n{}   {}",
                    tr!("v3-state-entry", number = i + 1),
                    tr!("v3-state-before"),
                    value(old),
                    tr!("v3-state-after"),
                    value(new)
                ));
            }
        }
        Ok((
            self.title,
            detail,
            Request::CommitAction {
                file: self.file,
                app_id: self.app_id,
                source: snapshot.known.source,
                base: self.base,
                state: after.state,
            },
        ))
    }
}

impl Desk {
    pub(crate) fn notebook(&self) -> &str {
        self.threads
            .iter()
            .find(|t| t.key == self.file && t.research)
            .map_or("", |t| &t.notebook)
    }
    pub(super) fn choose_notebook(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.research_thread() || !self.can_close(cx) {
            return;
        }
        let picker = file_dialog::open_manuscript(
            file_dialog::Servers {
                current: 0,
                items: vec![self.servers.items[self.servers.current].clone()],
            },
            w,
            cx,
        );
        let key = self.file.clone();
        let previous = self.notebook().to_owned();
        cx.spawn_in(w, async move |desk, cx| {
            if let Ok(file_dialog::Choice::Server { path, .. }) = picker.await {
                let _ = desk.update(cx, |s, cx| {
                    if s.file == key {
                        s.schedule(
                            sync::Operation::SetNotebook {
                                previous,
                                notebook: fuzukue_v3::document_key(&path).to_owned(),
                            },
                            cx,
                        );
                    }
                });
            }
        })
        .detach()
    }
    fn project_target(&self, name: &str, cx: &Cx) -> Option<(usize, String)> {
        if name.is_empty() {
            return None;
        }
        if name == self.project()
            || self
                .tabs
                .desktop_projects
                .as_ref()
                .is_some_and(|roots| roots.iter().any(|r| r == name))
        {
            return Some((self.servers.current, name.to_owned()));
        }
        let (peer, alias) = name.split_once(':')?;
        self.tabs.desktop_projects.as_ref()?;
        let id = self.servers.items.iter().position(|(n, _)| n == peer)?;
        if id == self.servers.current {
            return None;
        }
        let host = self.workspace.upgrade()?;
        let desk = host.read(cx).desks.get(id)?.read(cx);
        desk.tabs
            .desktop_projects
            .as_ref()?
            .iter()
            .any(|r| r == alias)
            .then(|| (id, alias.into()))
    }
    pub(crate) fn project(&self) -> &str {
        self.threads
            .iter()
            .find(|t| t.key == self.file)
            .map_or("", |t| &t.project)
    }
    pub(super) fn choose_project(&mut self, w: &mut Window, cx: &mut Cx) {
        self.pick_folder(false, w, cx)
    }
    pub(super) fn bind_project(&mut self, project: String, cx: &mut Cx) {
        self.schedule(
            sync::Operation::BindProject {
                previous: self.project().into(),
                project,
            },
            cx,
        )
    }
    fn pick_folder(&mut self, library: bool, w: &mut Window, cx: &mut Cx) {
        if self.busy() || w.has_marked_text(cx) {
            return;
        }
        let picker = file_dialog::project(&self.servers, library, w, cx);
        let room = self.room_key();
        cx.spawn_in(w, async move |desk, cx| {
            let Ok(file_dialog::Choice::Server { path, .. }) = picker.await else {
                return;
            };
            let _ = desk.update_in(cx, |s, w, cx| {
                if s.room_key() != room {
                    return;
                }
                if library {
                    s.load_library(Some(path), w, cx)
                } else {
                    s.bind_project(path, cx)
                }
            });
        })
        .detach()
    }
    pub(super) fn load_library(&mut self, path: Option<String>, w: &mut Window, cx: &mut Cx) {
        if self.busy() || w.has_marked_text(cx) {
            return;
        }
        let endpoint = self.config.endpoint.clone();
        let request = if let Some(path) = path {
            let Some(key) = roots::key(&endpoint) else {
                return;
            };
            Request::BindLibrary { key, path }
        } else {
            Request::Library
        };
        self.exporting = true;
        cx.spawn_in(w, async move |desk, cx| {
            let result = smol::unblock(move || endpoint.connection().call(request)).await;
            let _ = desk.update_in(cx, |s, w, cx| {
                s.exporting = false;
                match result {
                    Ok(Reply::Library { path, keys }) => {
                        for refs in s.references.values_mut() {
                            refs.retain(|r| {
                                r.rsplit_once('/')
                                    .is_some_and(|(p, k)| p == path && keys.iter().any(|n| n == k))
                            })
                        }

                        let filter =
                            cx.new(|cx| InputState::new(w, cx).placeholder(tr!("v3-key-search")));
                        cx.subscribe(&filter, |_, _, _: &SearchEvent, cx| cx.notify())
                            .detach();
                        s.library = Some(Library { path, keys, filter });
                        s.status.clear();
                        w.blur(cx);
                    }
                    Err(e) => s.status = e.to_string(),
                    _ => s.status = tr!("v3-action-failed").into(),
                }
                cx.notify()
            });
        })
        .detach()
    }
    pub(crate) fn remember_tools(&mut self) {
        if is_dialogue(&self.file) || self.file.is_empty() {
            return;
        }
        let app = &self.apps[self.active];
        let key = (app.key.clone(), self.file.clone());
        // An unchanged tab is still the same target after switching away and back.
        if self.tabs.tools.get(&key).is_some_and(|(old, version)| {
            version == &self.known.app && old.tools == self.frame.tools
        }) {
            return;
        }
        let tab = TabTools {
            token: format!("{:032x}", rand::random::<u128>()),
            app: app.name.clone(),
            server: self.servers.name(self.servers.current).into(),
            file: self.file.clone(),
            tools: self.frame.tools.clone(),
        };
        if !tab.tools.is_empty() {
            self.tabs.tools.insert(key, (tab, self.known.app.clone()));
        } else {
            self.tabs.tools.remove(&key);
        }
    }
    fn each_desk(&self, cx: &Cx, mut visit: impl FnMut(&Desk)) {
        let Some(host) = self.workspace.upgrade() else {
            return;
        };
        for (server, d) in host.read(cx).desks.iter().enumerate() {
            visit(if server == self.servers.current {
                self
            } else {
                d.read(cx)
            });
        }
    }
    pub(crate) fn open_tools(&self, cx: &Cx) -> Vec<TabTools> {
        let mut result = vec![];
        self.each_desk(cx, |desk| {
            result.extend(desk.tabs.tools.values().map(|(t, _)| t.clone()))
        });
        result.sort_by(|a, b| (&a.server, &a.app, &a.file).cmp(&(&b.server, &b.app, &b.file)));
        result
    }
    pub(crate) fn auto_action(
        &self,
        token: &str,
        name: String,
        arguments: Value,
        cx: &Cx,
    ) -> Result<impl FnOnce() -> Result<()> + Send + 'static + use<>> {
        let target = self.target(token, cx).context(tr!("v3-tab-expired"))?;
        let server = target.server.clone();
        Ok(move || {
            let (_, _, request) = target.preview(name, arguments)?;
            ensure!(
                matches!(server.connection().call(request)?, Reply::Saved { .. }),
                tr!("v3-changed-since-review")
            );
            Ok(())
        })
    }
    fn target(&self, token: &str, cx: &Cx) -> Option<Target> {
        let mut result = None;
        self.each_desk(cx, |desk| {
            for ((app_id, file), (tab, base)) in &desk.tabs.tools {
                if tab.token != token {
                    continue;
                }
                let Some(app) = desk.apps.iter().find(|a| a.key == *app_id) else {
                    continue;
                };
                if desk.file == *file
                    && desk.tab_app() == app_id
                    && (desk.dirty(cx)
                        || desk.busy()
                        || desk.app_dirty(cx).is_some()
                        || desk.vm.is_none())
                {
                    continue;
                }
                result = Some(Target {
                    server: desk.config.endpoint.clone(),
                    title: format!("{}  /  {}  /  {}", tab.server, tab.app, file),
                    file: file.clone(),
                    app_id: app_id.clone(),
                    source: app.source.clone(),
                    base: base.clone(),
                });
            }
        });
        result
    }
    pub(crate) fn inspect_task(&mut self, id: String, index: usize, w: &mut Window, cx: &mut Cx) {
        if !is_dialogue(&self.file) || self.busy() || w.has_marked_text(cx) {
            return;
        }
        let Some(action) = self
            .chat
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.suggestions.get(index))
            .cloned()
        else {
            return;
        };
        match action {
            Suggestion::Open {
                project,
                path,
                revision,
                app,
                title,
            } => {
                if !self.apps.iter().any(|a| a.key == app && a.name == title) {
                    self.status = tr!("v3-tab-expired").into();
                    cx.notify();
                    return;
                }
                self.open_project_document(project, path, revision, app, w, cx);
            }
            Suggestion::Edit {
                project,
                edit,
                lines,
            } => {
                let Some((server, workspace)) = self.project_target(&project, cx) else {
                    self.status = tr!("v3-tab-expired").into();
                    cx.notify();
                    return;
                };
                let key = if project == self.project() {
                    None
                } else {
                    let Some(key) = roots::key(&self.servers.items[server].1) else {
                        self.status = tr!("v3-tab-expired").into();
                        cx.notify();
                        return;
                    };
                    Some(key)
                };
                let preview = edit_review(&workspace, &edit, &lines);
                self.task = Some(TaskReview {
                    title: format!(
                        "{}  /  {workspace}/{}",
                        self.servers.name(server),
                        edit.path
                    ),
                    body: Review::plain(w, cx, preview),
                    request: Request::ApplyProjectEdit {
                        file: self.file.clone(),
                        key,
                        workspace,
                        edit,
                    },
                    ticket: None,
                });
                cx.notify()
            }
            Suggestion::Migration {
                project,
                folder,
                source,
                map,
                previous,
            } => {
                let Some((server, workspace)) = self.project_target(&project, cx) else {
                    self.status = tr!("v3-tab-expired").into();
                    cx.notify();
                    return;
                };
                let key = if project == self.project() {
                    None
                } else {
                    let Some(key) = roots::key(&self.servers.items[server].1) else {
                        self.status = tr!("v3-tab-expired").into();
                        cx.notify();
                        return;
                    };
                    Some(key)
                };
                let preview = migration_review(&source, &map, w, cx);
                self.task = Some(TaskReview {
                    title: format!(
                        "{}  /  {workspace}/{}",
                        self.servers.name(server),
                        map["draft"]["path"].as_str().unwrap_or("main.yu")
                    ),
                    body: preview,
                    request: Request::SaveMigration {
                        file: self.file.clone(),
                        key,
                        previous,
                        workspace,
                        folder,
                        source,
                        map,
                    },
                    ticket: None,
                });
                cx.notify()
            }
            Suggestion::Manuscript {
                project,
                name,
                source,
            } => {
                let Some((server, root)) = self.project_target(&project, cx) else {
                    self.status = tr!("v3-tab-expired").into();
                    cx.notify();
                    return;
                };
                let request = if project == self.project() {
                    Request::SaveProject {
                        file: self.file.clone(),
                        project,
                        name: name.clone(),
                        source: source.clone(),
                    }
                } else {
                    let Some(key) = roots::key(&self.servers.items[server].1) else {
                        return;
                    };
                    Request::SaveWorkspace {
                        key,
                        workspace: root.clone(),
                        name: name.clone(),
                        source: source.clone(),
                    }
                };
                self.task = Some(TaskReview {
                    title: format!("{}  /  {root}/{name}", self.servers.name(server)),
                    body: Review::plain(w, cx, source),
                    request,
                    ticket: None,
                });
                cx.notify()
            }
            Suggestion::Call {
                token,
                name,
                arguments,
            } => {
                let Some(target) = self.target(&token, cx) else {
                    self.status = tr!("v3-tab-expired").into();
                    cx.notify();
                    return;
                };
                self.exporting = true;
                self.status = tr!("v3-loading").into();
                cx.spawn_in(w, async move |desk, cx| {
                    let result = smol::unblock(move || target.preview(name, arguments)).await;
                    let _ = desk.update_in(cx, |s, w, cx| {
                        s.exporting = false;
                        match result {
                            Ok((title, detail, request)) => {
                                s.status.clear();
                                s.task = Some(TaskReview {
                                    title,
                                    body: Review::plain(w, cx, detail),
                                    request,
                                    ticket: Some(token),
                                })
                            }
                            Err(e) => s.status = e.to_string(),
                        }
                        cx.notify();
                    });
                })
                .detach()
            }
        }
    }
    fn open_project_document(
        &mut self,
        project: String,
        path: String,
        revision: String,
        app: String,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some((server, root)) = self.project_target(&project, cx) else {
            self.status = tr!("v3-tab-expired").into();
            cx.notify();
            return;
        };
        if !path.ends_with(".yu")
            || !path
                .split('/')
                .all(|n| !n.is_empty() && n != "." && n != ".." && !n.contains(['\\', ':']))
        {
            self.status = tr!("v3-tab-expired").into();
            cx.notify();
            return;
        }
        let endpoint = self.servers.items[server].1.clone();
        let thread = self.file.clone();
        let document = format!("{root}/{path}");
        let key = fuzukue_v3::document_key(&document).to_owned();
        self.exporting = true;
        cx.spawn_in(w, async move |desk, cx| {
            let check = smol::unblock(move || {
                endpoint
                    .connection()
                    .call(Request::CheckDestination { path: document })
            })
            .await;
            let _ = desk.update_in(cx, |s, w, cx| {
                s.exporting = false;
                let unchanged = matches!(
                    check,
                    Ok(Reply::Destination { current: Some(digest) }) if digest == revision
                );
                if s.file == thread
                    && s.project_target(&project, cx) == Some((server, root))
                    && unchanged
                {
                    s.open_as(server, app, key, w, cx);
                } else {
                    s.status = tr!("v3-tab-expired").into();
                }
                cx.notify()
            });
        })
        .detach()
    }

    fn commit_task(&mut self, open: bool, w: &mut Window, cx: &mut Cx) {
        if self.busy() {
            return;
        }
        let Some(task) = self.task.take() else { return };
        let endpoint = match &task.ticket {
            Some(token) => match self.target(token, cx) {
                Some(target) => target.server,
                None => {
                    self.status = tr!("v3-tab-expired").into();
                    cx.notify();
                    return;
                }
            },
            None => match &task.request {
                Request::SaveWorkspace { key, .. }
                | Request::ApplyProjectEdit { key: Some(key), .. }
                | Request::SaveMigration { key: Some(key), .. } => {
                    let Some((_, endpoint)) = self
                        .servers
                        .items
                        .iter()
                        .find(|(_, s)| roots::key(s).as_ref() == Some(key))
                    else {
                        self.status = tr!("v3-tab-expired").into();
                        cx.notify();
                        return;
                    };
                    endpoint.clone()
                }
                _ => self.config.endpoint.clone(),
            },
        };
        let manuscript = match &task.request {
            Request::SaveMigration {
                key: None,
                file,
                workspace,
                map,
                ..
            } if open => map["draft"]["path"]
                .as_str()
                .map(|p| (file.clone(), workspace.clone(), p.to_owned())),
            _ => None,
        };
        self.exporting = true;
        cx.spawn_in(w, async move |desk, cx| {
            let result = smol::unblock(move || endpoint.connection().call(task.request)).await;
            let _ = desk.update_in(cx, |s, w, cx| {
                s.exporting = false;
                s.status = match result {
                    Ok(Reply::Saved { revision }) => {
                        if let Some((thread, project, path)) = manuscript {
                            if s.foreground && s.file == thread && s.project() == project {
                                s.status = tr!("v3-task-saved").into();
                                s.open_project_document(
                                    project,
                                    path,
                                    revision,
                                    "studio".into(),
                                    w,
                                    cx,
                                );
                                cx.notify();
                                return;
                            }
                        }
                        tr!("v3-task-saved").into()
                    }
                    Ok(Reply::Conflict) => tr!("v3-changed-since-review").into(),
                    Err(e) => e.to_string(),
                    _ => tr!("v3-action-failed").into(),
                };
                cx.notify()
            });
        })
        .detach()
    }
}
