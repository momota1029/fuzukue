//! Bidirectional editor sync. The migration map is the shared base,
//! not a list of destinations. All inputs and editable byte ranges come
//! from a fresh import of the manuscript selected by the caller.
mod files;
mod patch;
mod positions;
mod preview;
mod project;
mod watch;
use super::{project_component, Outputs, Project, TexExport};
use anyhow::{bail, ensure, Context, Result};
use files::{sibling, Batch};
use fuzukue_v3::migration::{TexCommand, TexReport, TexSide as Side};
use fuzukue_v3::{
    leaf,
    merge::{self, Merge},
    stamp, MANUSCRIPT_BYTES, SOURCE_MAP_BYTES,
};
use project::{equivalent, Import};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    root: PathBuf,
    path: String,
    /// A save hook may follow a split source to an existing parent. It
    /// must never start a migration just because a file was saved.
    #[serde(default)]
    paired_only: bool,
    /// A file watcher only brings incoming changes to a draft. Saved
    /// local edits remain pending until an explicit bidirectional sync.
    #[serde(default)]
    follow: Option<String>,
    #[serde(default)]
    action: Action,
    #[serde(default)]
    position: Option<positions::Cursor>,
    #[serde(default)]
    choices: Vec<Side>,
    #[serde(default)]
    ticket: Option<String>,
    #[serde(default)]
    plan: Option<String>,
}

#[derive(Clone, Copy, Deserialize, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Action {
    #[default]
    Plan,
    Status,
    Positions,
    Apply,
    Sync,
}

fn ends(path: &str, suffix: &str) -> bool {
    path.to_ascii_lowercase().ends_with(suffix)
}

// An open included file can be synchronized from the parent map. Look
// only beside it and in its ancestors. Reconfirm actual membership below;
// the map cannot authorize editing another file.
fn entry(project: &Project, path: &str) -> Result<String> {
    if let Some(draft) = path
        .strip_suffix(".map.json")
        .filter(|d| d.ends_with(".yu"))
    {
        return entry(project, draft);
    }
    if let Some(stem) = path.strip_suffix(".yu") {
        let (dir, name) = stem.rsplit_once('/').unwrap_or(("", stem));
        let mut source = None;
        for file in fs::read_dir(project.resolve(dir)?)? {
            let file = file?;
            let Ok(s) = file.file_name().into_string() else {
                continue;
            };
            if ends(&s, ".tex") && s[..s.len() - 4] == *name && file.file_type()?.is_file() {
                ensure!(
                    source.is_none(),
                    "同名の TeX が複数あります。対象の TeX を開いてください"
                );
                source = Some(sibling(path, &s)?);
            }
        }
        return source
            .context("対応する TeX 原本がありません。最初は TeX を開いて同期してください");
    }
    ensure!(
        ends(path, ".tex"),
        "同期する .tex または .yu を開いてください"
    );
    let names = Outputs::new(path, "")?;
    if project.resolve(&names.draft).is_ok()
        || project
            .resolve(&format!("{}.map.json", names.draft))
            .is_ok()
        || super::book::Book::is_document(&project.tex(path)?)
    {
        return Ok(path.to_owned());
    }
    let mut dir = path.rsplit_once('/').map_or("", |p| p.0);
    let mut parents = Vec::new();
    let mut budget = 64usize << 20;
    loop {
        for file in fs::read_dir(project.resolve(dir)?)? {
            let file = file?;
            let Ok(name) = file.file_name().into_string() else {
                continue;
            };
            let Some(stem) = name.strip_suffix(".yu.map.json") else {
                continue;
            };
            if !project_component(&name) || !file.file_type()?.is_file() {
                continue;
            }
            let size = usize::try_from(file.metadata()?.len())?;
            if size > SOURCE_MAP_BYTES {
                continue;
            }
            budget = budget
                .checked_sub(size)
                .context("対応表が多いため親原稿から同期してください")?;
            let Ok(map) = serde_json::from_slice::<Value>(&fs::read(file.path())?) else {
                continue;
            };
            if let Some(old) = map["project"]["entry"].as_str() {
                let parent = leaf(old);
                if !ends(parent, ".tex")
                    || &parent[..parent.len() - 4] != stem
                    || !project_component(parent)
                {
                    continue;
                }
                let candidate = if dir.is_empty() {
                    parent.to_string()
                } else {
                    format!("{dir}/{parent}")
                };
                let key = match old.rsplit_once('/') {
                    None => path
                        .strip_prefix(dir)
                        .unwrap_or(path)
                        .trim_start_matches('/')
                        .to_owned(),
                    Some((d, _)) => format!(
                        "{d}/{}",
                        path.strip_prefix(dir)
                            .unwrap_or(path)
                            .trim_start_matches('/')
                    ),
                };
                // A standalone chapter reads its parent's other chapters
                // for counters and labels. Only actual inclusions make
                // this draft a candidate for syncing a different file.
                // Older maps without leaf data still get the fresh
                // membership check in synchronize().
                if map["project"]["inputs"].get(&key).is_some()
                    && map["sync"]["leaves"]
                        .as_array()
                        .is_none_or(|leaves| leaves.iter().any(|part| part["path"] == key))
                    && project.resolve(&candidate).is_ok()
                {
                    parents.push(candidate);
                }
            }
        }
        if dir.is_empty() {
            break;
        }
        dir = dir.rsplit_once('/').map_or("", |p| p.0);
    }
    ensure!(
        parents.len() <= 1,
        "親原稿が複数あります。同期する親を開いてください: {}",
        parents.join(", ")
    );
    Ok(parents.pop().unwrap_or_else(|| path.to_owned()))
}

fn resolve(parts: Vec<Merge>, choices: &[Side]) -> Result<(String, Vec<Value>)> {
    let mut merged = String::new();
    let mut conflicts = Vec::new();
    let mut at = 0;
    for (i, part) in parts.iter().enumerate() {
        match part {
            Merge::Clean(s) => merged.push_str(s),
            Merge::Conflict { local, remote } => {
                let context = merged
                    .chars()
                    .rev()
                    .take(64)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<String>();
                let tail = match parts.get(i + 1) {
                    Some(Merge::Clean(s)) => s.chars().take(64).collect::<String>(),
                    _ => String::new(),
                };
                if let Some(side) = choices.get(at) {
                    merged.push_str(match side {
                        Side::Tex => remote,
                        Side::Yumark => local,
                    });
                } else {
                    conflicts.push(
                        json!({"index":at,"left":context,"right":tail,"tex":remote,"yumark":local}),
                    );
                    merged.push_str(local);
                }
                at += 1;
            }
        }
    }
    ensure!(
        choices.len() <= at,
        "競合箇所が変わりました。もう一度同期してください"
    );
    Ok((merged, conflicts))
}

fn describe(batch: &Batch) -> Vec<Value> {
    batch
        .new
        .iter()
        .map(|(path, new)| {
            let old = batch.old.get(path);
            let mut file =
                json!({"path":path,"size":new.len(),"new":old.is_none(),"revision":stamp(new)});
            if ends(path, ".tex") || ends(path, ".yu") || ends(path, ".bib") {
                file["before"] = json!(old
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .unwrap_or_default());
                file["after"] = json!(std::str::from_utf8(new).unwrap_or_default());
            }
            file
        })
        .collect()
}

fn text<'a>(batch: &'a Batch, key: &str) -> Result<&'a str> {
    let bytes = batch.old.get(key).context("以前の対応表を読み取れません")?;
    Ok(std::str::from_utf8(bytes)?)
}

fn sidecars(
    project: &Project,
    entry: &str,
    previous: &Value,
    source: &str,
    mut result: Import,
    batch: &mut Batch,
) -> Result<()> {
    let names = Outputs::new(entry, "")?;
    let mut auxiliary = BTreeMap::new();
    for (name, bytes) in result.generated {
        let key = sibling(entry, &name)?;
        batch.watch(project, &key)?;
        let revision = stamp(&bytes);
        if let Some(old) = batch.old.get(&key) {
            let known = if name == leaf(&names.snapshot) {
                &previous["origin"]["revision"]
            } else {
                &previous["sync"]["generated"][&name]
            };
            ensure!(
                *old == bytes || known == &stamp(old),
                "同期が管理していない補助ファイルが変更されています: {key}"
            );
        }
        auxiliary.insert(name, revision);
        batch.put(project, &key, bytes)?;
    }
    let sync = &mut result.map["sync"];
    sync["generated"] = json!(auxiliary);
    sync["revision"] = json!(stamp(source));
    // Keep canonical offsets and the verified math correspondence valid
    // even when an editor uses CRLF or adds local Yumark comments.
    if result.source != source {
        sync["source"] = json!(source);
    }
    if result.map["draft"]["revision"] == previous["draft"]["revision"]
        && result.map["origin"]["revision"] == previous["origin"]["revision"]
        && result.map["layout_guide"].is_null()
        && result.map.get("reference_pdf").is_none()
    {
        for field in ["layout_guide", "reference_pdf"] {
            if let Some(value) = previous.get(field) {
                result.map[field] = value.clone();
            }
        }
    }
    // The chat importer writes indented JSON. A clean sync must not
    // reformat a contributor's map or create a backup on every import.
    if &result.map == previous {
        return Ok(());
    }
    let map = serde_json::to_vec(&result.map)?;
    ensure!(
        source.len() <= MANUSCRIPT_BYTES && map.len() <= SOURCE_MAP_BYTES,
        "同期後の原稿または対応表が大きすぎます"
    );
    batch.put(project, &format!("{}.map.json", names.draft), map)?;
    Ok(())
}

/// JSON API used by the local editor command and the LSP adapter. Neither
/// the TCP service nor a remote MCP tool exposes arbitrary filesystem roots.
pub fn tex_sync(request: Value) -> Result<Value> {
    if request["action"] == "preview" {
        return preview::preview(request);
    }
    let request: Request = serde_json::from_value(request)?;
    let root = request.root.canonicalize()?;
    ensure!(root.is_dir(), "作業フォルダではありません");
    let project = Project {
        label: String::new(),
        private: root.join(".state"),
        root,
        library: None,
    };
    synchronize(&project, request, None, || ())
}

impl Project {
    pub fn sync_manuscript<G>(
        &self,
        path: &str,
        base: &str,
        command: TexCommand,
        commit_guard: impl FnOnce() -> G,
    ) -> Result<TexReport> {
        ensure!(
            path.ends_with(".yu") && !path.contains('\\') && base.len() == 64,
            "同期する原稿を開き直してください"
        );
        let mut request = Request {
            root: self.root.clone(),
            path: path.into(),
            paired_only: true,
            action: Action::Sync,
            position: None,
            follow: None,
            choices: vec![],
            ticket: None,
            plan: None,
        };
        match command {
            TexCommand::Status => {
                request.action = Action::Status;
                return watch::cache::tracked(self, request, base);
            }
            TexCommand::Follow { version } => request.follow = Some(version),
            TexCommand::Sync { ticket, choices } => {
                request.ticket = ticket;
                request.choices = choices;
            }
        }
        Ok(serde_json::from_value(synchronize(
            self,
            request,
            Some(base),
            commit_guard,
        )?)?)
    }
}

fn synchronize<G>(
    project: &Project,
    request: Request,
    expected: Option<&str>,
    commit_guard: impl FnOnce() -> G,
) -> Result<Value> {
    let Request {
        root: _,
        path,
        paired_only,
        follow,
        action,
        position,
        ticket,
        choices,
        plan,
    } = request;
    ensure!(
        position.is_none() || action == Action::Positions,
        "対応位置の照会には positions を使ってください"
    );
    let path = path.replace('\\', "/");
    project.resolve(&path)?;
    if action == Action::Status
        && ends(&path, ".yu")
        && project.resolve(&format!("{path}.map.json")).is_err()
    {
        return Ok(json!({"status":"unpaired", "inputs":[], "files":[]}));
    }
    let entry = entry(&project, &path)?;
    project
        .resolve(&entry)
        .context("組になる TeX 原本を開けません")?;
    let names = Outputs::new(&entry, "")?;
    let sidecar = format!("{}.map.json", names.draft);
    if action == Action::Status && project.resolve(&sidecar).is_err() {
        return Ok(json!({"status":"unpaired", "inputs":[], "files":[]}));
    }
    if paired_only && project.resolve(&sidecar).is_err() {
        ensure!(action == Action::Plan, "保存中に対応表が変更されました");
        return Ok(json!({
            "status":"clean", "entry":entry, "draft":names.draft,
            "inputs":[], "files":[], "conflicts":[]
        }));
    }
    let (base, figures) = project.previous_migration(&entry)?;
    let mut batch = Batch::default();
    batch.watch(&project, &names.draft)?;
    batch.watch(&project, &sidecar)?;
    if let Some(base) = expected {
        ensure!(
            path == names.draft && batch.pins[&names.draft].as_deref() == Some(base),
            "原稿が更新されました。変更を読み込んでから同期してください"
        );
    }
    let previous = if let Some(base) = &base {
        for key in [&names.draft, &sidecar] {
            ensure!(
                base.files.get(leaf(key)) == batch.pins[key].as_ref(),
                "原稿の版が変わりました"
            );
        }
        serde_json::from_str::<Value>(text(&batch, &sidecar)?)?
    } else {
        ensure!(
            !batch.old.contains_key(&names.draft) && !batch.old.contains_key(&sidecar),
            "同名の原稿が作成されました"
        );
        Value::Null
    };
    if matches!(action, Action::Status | Action::Positions) || follow.is_some() {
        let status = watch::status(&project, &entry, &names.draft, &previous, &batch)?;
        if action == Action::Status {
            return Ok(status);
        }
        if action == Action::Positions {
            return positions::saved(
                &project,
                &path,
                text(&batch, &names.draft)?,
                &previous,
                &status,
                position,
            );
        }
        ensure!(
            paired_only
                && choices.is_empty()
                && (action != Action::Sync || expected.is_some())
                && status["version"].as_str() == follow.as_deref()
                && status["missing"] == json!([])
                && status["changed"] != json!([]),
            "確認後に原稿が変更されました。自動反映を中断しました"
        );
    }
    let incoming = Import::open(&project, &entry, &figures, &previous)?;
    incoming.capture(&project, &entry, &mut batch)?;
    if path != entry && ends(&path, ".tex") {
        ensure!(
            incoming.map["sync"]["leaves"]
                .as_array()
                .is_some_and(|leaves| leaves.iter().any(|v| v["path"] == path)),
            "選んだ節が現在の親原稿にありません"
        );
    }
    if base.is_some()
        && incoming.map["project"]["missing_inputs"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|missing| {
                !previous["project"]["missing_inputs"]
                    .as_array()
                    .is_some_and(|old| old.contains(missing))
            })
    {
        ensure!(
            watch::keeps_sources(&previous, &incoming.map, &entry),
            "以前読めた分割ファイルがありません。原稿を削らずに同期を中断しました"
        );
    }
    let local = if base.is_some() {
        text(&batch, &names.draft)?
    } else {
        &incoming.source
    };
    let crlf = local.contains("\r\n");
    // Keep the editor's byte order mark out of the first declaration.
    // Restore it only after merging, on both saved and incoming-only paths.
    let plain = local.trim_start_matches('\u{feff}');
    let bom = local[..local.len() - plain.len()].to_owned();
    let canonical = previous["draft"]["source"]
        .as_str()
        .unwrap_or(&incoming.source);
    // The checked printer can prove x/y and frac(x,y) print identically.
    // Remember the contributor's spelling as the base for the next edit.
    // Replay only new TeX edits over that spelling; a fresh TeX change
    // takes precedence over a previously verified spelling difference.
    let canonical = canonical
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n");
    let saved = if let Some(saved) = previous["sync"]["source"].as_str() {
        ensure!(
            previous["sync"]["revision"] == stamp(saved)
                && previous["sync"]["projection"] == previous["draft"]["revision"],
            "対応表の同期元が変更されています"
        );
        saved.trim_start_matches('\u{feff}').replace("\r\n", "\n")
    } else {
        canonical.clone()
    };
    let local = plain.replace("\r\n", "\n");
    let (canonical, saved, local) = if canonical != incoming.source
        && local != incoming.source
        && saved != incoming.source
        && (canonical != saved || saved != local)
    {
        super::normalize::Document::indented_versions(&previous, &canonical, &saved, &local)?
            .unwrap_or((canonical, saved, local))
    } else {
        (canonical, saved, local)
    };
    let remote = merge::manuscript_chunks(&canonical, &saved, &incoming.source)
        .into_iter()
        .map(|piece| match piece {
            Merge::Clean(s) => s,
            Merge::Conflict { remote, .. } => remote,
        })
        .collect::<String>();
    let parts = merge::manuscript_chunks(&saved, &local, &remote);
    let mut conflicts = Vec::new();
    for part in &parts {
        if let Merge::Conflict { local, remote } = part {
            conflicts.push((stamp(local), stamp(remote)));
        }
    }
    let revision = stamp(serde_json::to_vec(&(
        &entry,
        &batch.pins,
        &incoming.map["draft"]["revision"],
        conflicts,
    ))?);
    if !choices.is_empty() || action == Action::Apply || ticket.is_some() {
        ensure!(
            ticket.as_deref() == Some(&revision),
            "差分の確認後に原稿が変わりました。もう一度同期してください"
        );
    }
    let (target, conflicts) = resolve(parts, &choices)?;
    let mut response = json!({
        "root":project.root,"entry":entry,"draft":names.draft,
        "ticket":revision,"inputs":batch.pins.keys().collect::<Vec<_>>(),
        "conflicts":conflicts,"files":[],"status":"conflict",
    });
    if !conflicts.is_empty() {
        return Ok(response);
    }
    let result = if follow.is_some() || target == remote || equivalent(&target, &incoming.source) {
        incoming
    } else {
        let (fresh, changes) = incoming.project(&project, &entry, &batch, &target)?;
        for (path, bytes) in changes {
            batch.put(&project, &path, bytes)?;
        }
        fresh
    };
    // Pin only a freshly measured PDF. An older guide copied unchanged
    // from the map is not an input to an ordinary edit.
    let reference = result
        .map
        .get("reference_pdf")
        .filter(|v| v["status"] == "applied")
        .cloned();
    let ending = |s: String| {
        let mut text = if crlf { s.replace('\n', "\r\n") } else { s };
        text.insert_str(0, &bom);
        text
    };
    let target = ending(target);
    ensure!(
        target.len() <= MANUSCRIPT_BYTES,
        "同期後の原稿が大きすぎます"
    );
    // An incoming-only merge displays both sets of edits, but only the
    // remote text is now common. Marking the merged file itself as common
    // here would silently lose the local edits at the next manual sync.
    let common = if follow.is_some() {
        ending(remote)
    } else {
        target.clone()
    };
    response["outgoing"] = json!(target != common);
    batch.put(&project, &names.draft, target.into_bytes())?;
    sidecars(&project, &entry, &previous, &common, result, &mut batch)?;
    if follow.is_some() {
        ensure!(
            !batch.new.keys().any(|name| ends(name, ".tex")),
            "TeX 原本の書き換えには手動の同期が必要です"
        );
    }
    let files = describe(&batch);
    let digest = stamp(serde_json::to_vec(&(&revision, &batch.pins, &files))?);
    if action == Action::Apply {
        ensure!(
            plan.as_deref() == Some(&digest),
            "同期する内容が変わりました。もう一度差分を確認してください"
        );
    }
    response["plan"] = json!(digest);
    response["files"] = json!(files);
    response["status"] = if batch.new.is_empty() {
        json!("clean")
    } else if action == Action::Plan {
        json!("ready")
    } else {
        if let Some(reference) = reference {
            project.check_reference(&entry, &json!({"reference_pdf":reference}))?;
        }
        if let Some(path) = batch.apply(&project, &entry, commit_guard)? {
            response["backup"] = json!(path);
        }
        json!("applied")
    };
    Ok(response)
}
