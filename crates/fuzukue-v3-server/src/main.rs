//! Named document roots with independent conversations and layout sessions.
mod bulletin;
mod chat;
mod continuity;
mod development;
mod folders;
mod inbox;
mod local_codex;
mod office;
mod preview;
mod reception;
mod session;
mod store;
mod tex_package;
mod tex_sync;
mod workspaces;
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use fuzukue_v3::{wire, Reply, Request};
use fuzukue_v3_chat::Config;
use std::{
    net::{SocketAddr, TcpListener},
    path::PathBuf,
    sync::{Arc, Mutex},
};
use store::Store;
use tokio::{runtime::Handle, sync::Semaphore};

// A topic waiting for a model permit still owns a cancellable turn.
const MAX_JOBS: usize = 24;

#[derive(Clone)]
struct Server {
    memory: Arc<Mutex<fuzukue_v3::memory::Index>>,
    running: chat::Running,
    office: Arc<office::Office>,
    tickets: workspaces::Tickets,
    address: SocketAddr,
    local_rpc: bool,
    desktop: Option<String>,
    store: Arc<Mutex<Store>>,
    previews: preview::Library,
    home: PathBuf,
    space: String,
    demo: bool,
    development: bool,
    manage_workspaces: bool,
    chat: Config,
    runtime: Handle,
    jobs: Arc<Semaphore>,
}
impl Server {
    fn folders(&self) -> folders::Folders {
        self.store.lock().unwrap().folders.clone()
    }
    fn selected_project(&self, file: &str, project: &str) -> Result<fuzukue_v3_chat::Project> {
        let store = self.store.lock().unwrap();
        ensure!(
            !project.is_empty() && store.thread(file)?.project == project,
            "プロジェクトが変更されました"
        );
        store.folders.project(project)
    }

    fn process(
        &self,
        reader: &mut preview::Reader,
        r: Request,
        relay: &mut Option<workspaces::Relay>,
    ) -> Result<Reply> {
        match r {
            Request::Router {
                key,
                file,
                revision,
                action,
            } => {
                // A loopback connection alone is not proof of ownership.
                // --manage-workspaces is only accepted with mutual TLS.
                let shared = self.desktop.is_none();
                let manage = self.desktop.as_ref() == Some(&key)
                    || (shared && self.manage_workspaces && self.development && key.is_empty());
                if !file.is_empty() {
                    ensure!(fuzukue_v3::is_dialogue(&file), "OpenRouter: invalid chat");
                    self.store.lock().unwrap().thread(&file)?;
                }
                let state = self
                    .chat
                    .router_settings(&file, manage, shared, &revision, action)?;
                Ok(Reply::Router {
                    state: Box::new(state),
                })
            }
            Request::Office { key, action } => self.office(&key, action),
            Request::DevelopmentDiff {
                key,
                file,
                workspace,
            } => self.development_diff(key, file, workspace),
            Request::ProjectCards {
                file,
                project,
                query,
            } => {
                let root = self.selected_project(&file, &project)?;
                Ok(Reply::Cards {
                    page: Box::new(root.cards(&query)?),
                })
            }
            Request::SyncTex {
                file,
                base,
                command,
            } => {
                // Importing can take time. Release the store before reading
                // dependencies so chat, editing and preview stay available.
                let folders = self.folders();
                let physical = folders.manuscript(&file)?;
                let (area, path) = file.split_once('/').unwrap_or((fuzukue_v3::PRIMARY, &file));
                let project = folders.project(area)?;
                ensure!(
                    project.root.join(path) == physical && path.ends_with(".yu"),
                    "公開された原稿を開いてください"
                );
                Ok(Reply::TexSync {
                    report: project
                        .sync_manuscript(path, &base, command, || self.store.lock().unwrap())?,
                })
            }
            Request::ListMigration { file, project } => {
                let root = self.selected_project(&file, &project)?;
                Ok(Reply::MigrationFiles {
                    paths: root.migration_files()?,
                })
            }
            Request::PreviewMigration {
                file,
                project,
                path,
                overwrite,
            } => {
                let root = self.selected_project(&file, &project)?;
                let ((folder, source, map), previous) = root.prepare_document(&path, overwrite)?;
                Ok(Reply::MigrationDraft {
                    previous,
                    folder,
                    source,
                    map,
                })
            }
            Request::ModelCatalog => {
                // No store lock while waiting for the host CLI.
                let options = self.runtime.block_on(self.chat.refresh_models(true))?;
                Ok(Reply::ModelCatalog { options })
            }
            Request::Library => self.folders().library(),
            Request::BindLibrary { key, path } => {
                ensure!(
                    self.desktop.as_ref() == Some(&key),
                    "資料庫の登録は起動した端末に限られます"
                );
                self.store.lock().unwrap().folders.bind_library(&path)
            }
            Request::DesktopIdle { key } => {
                ensure!(self.desktop.as_ref() == Some(&key), "desktop only");
                ensure!(self.idle(), "work in progress");
                Ok(Reply::Accepted)
            }
            Request::DesktopFolders { key, action } => {
                ensure!(
                    self.desktop.as_ref() == Some(&key)
                        || (self.manage_workspaces && key.is_empty()),
                    "この接続ではワークスペースを登録できません"
                );
                if let fuzukue_v3::FolderAction::Browse { path } = action {
                    return self.folders().desktop_browse(&path);
                }
                self.store.lock().unwrap().folders.change(action)
            }
            Request::Roots => Ok(Reply::Roots {
                roots: self.folders().names(),
            }),
            Request::Browse { path } => self.folders().browse(&path),
            Request::ReadMaterial { path } => self.folders().material(&path),
            Request::CheckDestination { path } => self.folders().check(&path),
            Request::MemorySpace => Ok(Reply::MemorySpace {
                key: self.space.clone(),
            }),
            Request::MemoryIds => Ok(Reply::MemoryIds {
                ids: fuzukue_v3::memory::ids(&self.home)?,
            }),
            Request::MemoryExport { ids } => Ok(Reply::Records {
                records: fuzukue_v3::memory::export(&self.home, &ids)?,
            }),
            Request::MemoryImport { records } => {
                fuzukue_v3::memory::import(&self.home, &records)?;
                Ok(Reply::Accepted)
            }
            Request::ManageInbox {
                file,
                app_id,
                base,
                names,
                action,
            } => {
                let room = if fuzukue_v3::is_dialogue(&file) {
                    ""
                } else {
                    &app_id
                };
                ensure!(
                    fuzukue_v3::is_dialogue(&file) || !room.is_empty(),
                    "以前の対話は読み取り専用です"
                );
                let mut store = self.store.lock().unwrap();
                store.check_target(&file)?;
                store.manage_inbox(&file, room, &base, &names, action)
            }
            Request::ReadInbox { file, name, app_id } => {
                let mut store = self.store.lock().unwrap();
                store.check_target(&file)?;
                let doc = store.doc(&file)?;
                drop(store);
                inbox::read(
                    &self.home,
                    doc.room(&file, &app_id)
                        .context("添付ファイルが見つかりません")?,
                    &name,
                )
            }
            Request::Steer {
                file,
                app_id,
                id,
                key,
                note_id,
                message,
                attachments,
            } => self.steer(file, app_id, id, key, note_id, message, attachments),
            Request::CancelTurn { file, app_id, id } => {
                let room = if fuzukue_v3::is_dialogue(&file) {
                    String::new()
                } else {
                    app_id
                };
                self.stop_turn((file, room, id), false)?;
                Ok(Reply::Accepted)
            }
            Request::WorkspaceQuery { key, query } => self.workspace_page(key, query),
            Request::Ask {
                read_workers,
                agents,
                permission,
                commands,
                skills,
                development,
                desktop,
                open_apps,
                notebook,
                references,
                project,
                tabs,
                attachments,
                file,
                app,
                scope,
                message,
                id,
            } => {
                let mode = permission.unwrap_or(if development.is_some() {
                    fuzukue_v3::PermissionMode::Auto
                } else {
                    fuzukue_v3::PermissionMode::Confirm
                });
                if let Some(run) = &agents {
                    run.validate()?;
                    ensure!(
                        !self.demo
                            && fuzukue_v3::is_dialogue(&file)
                            && scope.is_none()
                            && development.is_none()
                            && !self.store.lock().unwrap().thread(&file)?.research,
                        "モデル・分担の指定は通常の対話でのみ使えます"
                    );
                    ensure!(run.tools.is_empty() ||
                        desktop.as_ref().is_some_and(|d|self.desktop.as_ref()==Some(&d.key)) ||
                        (self.development && self.manage_workspaces && desktop.as_ref().is_none_or(|d| d.key.is_empty())),
                        "担当の追加ツールには起動元の端末または作業先を管理できる開発接続が必要です");
                    if run.workers > 0 {
                        ensure!(
                            mode.commands()
                                && commands
                                    .as_ref()
                                    .is_some_and(|c| c.workspaces.len() == 1 && c.apps.is_none()),
                            "並列開発には自動または全て許可と、Git の作業先が 1 つ必要です"
                        );
                    } else if run.dedicated() {
                        ensure!(
                            !mode.commands() && commands.is_none(),
                            "開発には Git の並列数を指定してください"
                        );
                    }
                    if run.dedicated() {
                        ensure!(
                            attachments.is_empty()
                                && project.is_empty()
                                && tabs.is_empty()
                                && references.is_empty()
                                && open_apps.is_empty()
                                && skills.is_empty()
                                && app.is_none()
                                && desktop.as_ref().is_none_or(|d| d.peers.is_empty()),
                            "このモードには添付やアプリの資料を追加できません"
                        );
                    }
                }
                if mode.commands() || development.is_some() {
                    self.authorize_development(desktop.as_ref().map_or("", |d| d.key.as_str()))?;
                }
                // An authenticated desktop can run a local turn before it
                // has registered any folders. An empty MCP catalogue is not
                // an indication that the client is a remote peer.
                let local_cli = commands.is_some()
                    && mode == fuzukue_v3::PermissionMode::AllowAll
                    && desktop
                        .as_ref()
                        .is_some_and(|d| self.desktop.as_ref() == Some(&d.key));
                if let Some(context) = &commands {
                    ensure!(
                        mode.commands() && development.is_none() && fuzukue_v3::is_dialogue(&file),
                        "この依頼ではコマンドを実行できません"
                    );
                    if context.apps.is_some() {
                        ensure!(
                            local_cli,
                            "ローカルアプリの編集には起動元の端末で全て許可を選んでください"
                        );
                    }
                }
                if let Some(roots) = &development {
                    ensure!(!roots.is_empty(), "作業先を選んでください");
                }
                let direct = development.is_some() || !fuzukue_v3::is_dialogue(&file);
                if direct && desktop.as_ref().is_some_and(|d| !d.peers.is_empty()) {
                    bail!("この対話には別の作業先を指定できません");
                }
                let access = if direct {
                    None
                } else {
                    self.workspace_access(desktop, relay, mode, &file, &project)?
                };
                self.ask(
                    read_workers,
                    agents,
                    mode,
                    commands,
                    local_cli,
                    development,
                    access,
                    file,
                    app,
                    message,
                    id,
                    scope,
                    attachments,
                    project,
                    tabs,
                    references,
                    open_apps,
                    notebook,
                    skills,
                    None,
                )
            }
            Request::Export {
                file,
                base,
                inputs,
                format,
            } => {
                // Store::layout checks the source token under the lock. Check the
                // companion files from that same snapshot before starting the host.
                let (source, files, map) = {
                    let store = self.store.lock().unwrap();
                    let (source, files) = store.layout(&file, &base)?;
                    let map = if matches!(format.as_str(), "tex" | "zip") {
                        store.tex_map(&file)
                    } else {
                        None
                    };
                    (source, files, map)
                };
                ensure!(
                    store::key(&files)? == inputs,
                    "組版用ファイルが更新されました"
                );
                let bytes = reader.export(&self.previews, &file, &base, &inputs, |composer| {
                    if matches!(format.as_str(), "tex" | "zip") {
                        let names = map
                            .as_deref()
                            .map(|data| fuzukue_v3::layout::tex_names(data, &file, &base))
                            .unwrap_or_default();
                        if format == "zip" {
                            let (tex, figures) =
                                composer.export_tex_package(&file, &source, &files, &names)?;
                            let images = {
                                let store = self.store.lock().unwrap();
                                let (_, current) = store.layout(&file, &base)?;
                                ensure!(
                                    store::key(&current)? == inputs,
                                    "組版用ファイルが更新されました"
                                );
                                store.figure_buffers(&file, &figures)?
                            };
                            return tex_package::build(&tex, &images);
                        }
                        return composer.export_tex_with_names(&file, &source, &files, &names);
                    }
                    composer.export_with_images(&file, &source, &files, &format, |names| {
                        // The request for images comes after compilation. Verify
                        // the manuscript and companion files again under the lock.
                        let store = self.store.lock().unwrap();
                        let (_, current) = store.layout(&file, &base)?;
                        ensure!(
                            store::key(&current)? == inputs,
                            "組版用ファイルが更新されました"
                        );
                        store.export_images(&file, names)
                    })
                })?;
                if format == "pdf" && bytes.len() > fuzukue_v3::INLINE_FILE_BYTES {
                    Ok(Reply::ExportPdf {
                        bytes: wire::Pdf::new(bytes)?,
                    })
                } else if format == "zip" && bytes.len() > fuzukue_v3::INLINE_FILE_BYTES {
                    Ok(Reply::ExportTexZip {
                        bytes: wire::TexZip::new(bytes)?,
                    })
                } else {
                    Ok(Reply::Export {
                        bytes: STANDARD.encode(bytes),
                    })
                }
            }
            Request::Place {
                file,
                base,
                revision,
                page,
                panel,
                x,
                y,
            } => {
                let (source, inputs) = self.store.lock().unwrap().layout(&file, &base)?;
                Ok(Reply::View(reader.place(revision, |composer| {
                    composer.place(&file, &source, &inputs, revision, page, panel, x, y)
                })?))
            }
            Request::Locate {
                file,
                base,
                current,
                offset,
            } => Ok(reader
                .locate(&self.previews, &file, &base, current, offset)?
                .map_or(Reply::ViewExpired, |site| Reply::Located { site })),
            Request::View {
                file,
                base,
                page,
                previous,
                current,
            } => {
                if let Some(revision) = current {
                    // Keep scrolling the displayed snapshot even if a file
                    // changes on disk. Sync will explicitly request the new one.
                    return Ok(reader
                        .page(&self.previews, &file, &base, revision, page, previous)?
                        .map_or(Reply::ViewExpired, Reply::View));
                }
                let (source, inputs) = self.store.lock().unwrap().layout(&file, &base)?;
                Ok(Reply::View(reader.view(
                    &self.previews,
                    &file,
                    &base,
                    &source,
                    &inputs,
                    page,
                    previous,
                )?))
            }
            r => {
                if matches!(r, Request::List) {
                    if let Err(error) = self.archive_due(store::now_ms()) {
                        // Keep listing the last persisted state and retry next time.
                        eprintln!("thread archive: {error:#}");
                    }
                }
                let mut s = self.store.lock().unwrap();
                match r {
                    Request::Models => s.models(true),
                    Request::ModelPreferences => s.models(false),
                    Request::SetModelPreferences {
                        base,
                        models,
                        fast_mode,
                        routing,
                    } => s.set_models(&base, models, false, fast_mode, routing),
                    Request::SetModels { base, models } => {
                        s.set_models(&base, models, true, None, None)
                    }
                    Request::WriteFile { path, base, bytes } => s.folders.write(&path, base, bytes),
                    Request::WritePdf { path, base, bytes } => {
                        s.folders.write_pdf(&path, base, bytes)
                    }
                    Request::WriteTexZip { path, base, bytes } => {
                        s.folders.write_tex_zip(&path, base, bytes)
                    }
                    Request::List => {
                        let (drafts, draft_apps) = s.drafts()?;
                        let mut threads = s.threads();
                        {
                            let active = self.running.lock().unwrap();
                            for thread in &mut threads {
                                thread.running = s.thread_active(&thread.key)
                                    || active.keys().any(|(key, _, _)| key == &thread.key);
                            }
                        }
                        Ok(Reply::Files {
                            max_workers: (!self.demo).then_some(fuzukue_v3::MAX_WORKERS),
                            supports_read_workers: self.chat.supports_read_workers(),
                            office: self.desktop.is_some(),
                            agents: !self.demo,
                            dialogue_commands: true,
                            chat_permissions: Some(self.desktop.is_some() || self.development),
                            manage_workspaces: self.manage_workspaces,
                            journal: true,
                            thread_settings: true,
                            thread_archive: true,
                            app_skills: true,
                            desktop_projects: self
                                .desktop
                                .as_ref()
                                .map(|_| s.folders.readable_workspaces()),
                            workspaces: s.folders.workspaces(),
                            files: s.files()?,
                            drafts,
                            draft_apps,
                            threads,
                            demo: self.demo,
                        })
                    }
                    Request::CreateDraft {
                        slides,
                        source,
                        app_id,
                    } => s.create_draft(slides, &source, &app_id),
                    Request::NameDraft {
                        file,
                        base,
                        destination,
                    } => s.name_draft(&file, &base, &destination),
                    Request::ApplyProjectEdit {
                        file,
                        key,
                        workspace,
                        edit,
                    } => {
                        if let Some(key) = key {
                            ensure!(
                                self.desktop.as_ref() == Some(&key)
                                    && s.folders.workspaces().contains(&workspace),
                                "ワークスペースが変更されました"
                            );
                        } else {
                            ensure!(
                                !workspace.is_empty() && s.thread(&file)?.project == workspace,
                                "プロジェクトが変更されました"
                            );
                        }
                        s.folders.apply_project_edit(&workspace, &edit)
                    }
                    Request::SaveMigration {
                        file,
                        key,
                        workspace,
                        previous,
                        folder,
                        source,
                        map,
                    } => {
                        if let Some(key) = key {
                            ensure!(
                                self.desktop.as_ref() == Some(&key)
                                    && s.folders.workspaces().contains(&workspace),
                                "ワークスペースが変更されました"
                            );
                        } else {
                            ensure!(
                                !workspace.is_empty() && s.thread(&file)?.project == workspace,
                                "プロジェクトが変更されました"
                            );
                        }
                        s.folders.save_migration(
                            &workspace,
                            &folder,
                            &source,
                            &map,
                            previous.as_ref(),
                        )
                    }
                    Request::SaveWorkspace {
                        key,
                        workspace,
                        name,
                        source,
                    } => {
                        ensure!(
                            self.desktop.as_ref() == Some(&key)
                                && s.folders.workspaces().contains(&workspace),
                            "ワークスペースが変更されました"
                        );
                        s.folders.project(&workspace)?;
                        ensure!(
                            fuzukue_v3_chat::project_component(&name) && !source.trim().is_empty(),
                            "原稿のファイル名を確認してください"
                        );
                        store::manuscript(&name)?;
                        s.folders.write(
                            &format!("{workspace}/{name}"),
                            None,
                            STANDARD.encode(source),
                        )
                    }
                    Request::SaveProject {
                        file,
                        project,
                        name,
                        source,
                    } => {
                        ensure!(
                            !project.is_empty() && s.thread(&file)?.project == project,
                            "プロジェクトが変更されました"
                        );
                        s.folders.project(&project)?;
                        ensure!(
                            fuzukue_v3_chat::project_component(&name) && !source.trim().is_empty(),
                            "原稿のファイル名を確認してください"
                        );
                        store::manuscript(&name)?;
                        s.folders
                            .write(&format!("{project}/{name}"), None, STANDARD.encode(source))
                    }
                    Request::BindProject {
                        file,
                        previous,
                        project,
                    } => s.bind_project(&file, &previous, project),
                    Request::CommitAction {
                        file,
                        app_id,
                        source,
                        base,
                        state,
                    } => {
                        if fuzukue_v3::stamp(s.source(&file)?) != source {
                            Ok(Reply::Conflict)
                        } else {
                            s.state(&file, &base, state, app_id)
                        }
                    }
                    Request::CreateThread => s.create_thread(false, false),
                    Request::UndoRecord { file, id } => chat::undo_record(&mut s, &file, &id),
                    Request::CreateResearch => s.create_thread(true, false),
                    Request::CreateDevelopment => s.create_thread(false, true),
                    Request::Develop {
                        key,
                        file,
                        previous,
                        workspaces,
                    } => {
                        self.authorize_development(&key)?;
                        s.develop(&file, previous, workspaces)
                    }
                    Request::SetNotebook {
                        file,
                        previous,
                        notebook,
                    } => s.set_notebook(&file, &previous, notebook),
                    Request::ArchiveThread { file, archived } => s.archive_thread(&file, archived),
                    Request::CloseThread {
                        file,
                        after_minutes,
                    } => s.close_thread(&file, after_minutes),
                    Request::RenameThread {
                        file,
                        previous,
                        title,
                    } => s.rename_thread(file, &previous, &title),
                    Request::Create { file, source } => s.save(&file, None, &source),
                    Request::Sync {
                        file,
                        known,
                        app_id,
                    } => s.sync(&file, known, &app_id),
                    Request::ChatHistory {
                        file,
                        app_id,
                        before,
                        revision,
                    } => s.history(&file, &app_id, before, &revision),
                    Request::Save { file, base, source } => s.save(&file, Some(&base), &source),
                    Request::State {
                        file,
                        base,
                        state,
                        app_id,
                    } => s.state(&file, &base, state, app_id),
                    Request::Proposal { file, id, app_id } => {
                        s.check_target(&file)?;
                        let source = std::fs::read_to_string(s.proposal(&file, &app_id, &id))?;
                        let is_skill = s
                            .doc(&file)?
                            .room(&file, &app_id)
                            .and_then(|r| r.turns.iter().find(|t| t.id == id))
                            .is_some_and(|t| t.skill_edit.is_some());
                        Ok(if is_skill {
                            Reply::SkillProposal { source }
                        } else {
                            Reply::Proposal { source }
                        })
                    }
                    Request::AppliedLocal {
                        file,
                        app_id,
                        id,
                        revision,
                        action,
                    } => {
                        s.check_target(&file)?;
                        let room = if fuzukue_v3::is_dialogue(&file) {
                            ""
                        } else {
                            &app_id
                        };
                        let mut doc = s.doc(&file)?;
                        let turn = doc
                            .room_mut(room)?
                            .turns
                            .iter_mut()
                            .find(|t| t.id == id && t.permission.is_some_and(|p| p.automatic()))
                            .context("Unknown automatic edit")?;
                        if action {
                            let i = turn
                                .suggestions
                                .iter()
                                .position(|s| {
                                    matches!(s, fuzukue_v3::Suggestion::Call { .. })
                                        && store::key(s).is_ok_and(|d| d == revision)
                                })
                                .context("Unknown app action")?;
                            turn.suggestions.remove(i);
                        } else {
                            ensure!(
                                turn.phase == fuzukue_v3::Phase::Proposed
                                    && !turn.document_edit
                                    && fuzukue_v3::stamp(std::fs::read(
                                        s.proposal(&file, room, &id)
                                    )?) == revision,
                                "Proposal changed"
                            );
                            turn.phase = fuzukue_v3::Phase::Done;
                        }
                        s.commit(&file, doc)?;
                        Ok(Reply::Accepted)
                    }
                    Request::Image { file, name } => s.image(&file, &name),
                    Request::Import { file, name, bytes } => s.import(&file, &name, &bytes),
                    _ => unreachable!(),
                }
            }
        }
    }
    fn serve(&self, mut connection: session::Connection, mut r: Request) -> Result<()> {
        let mut layout = preview::Reader::default();
        let mut copy: Option<folders::FolderCopy> = None;
        loop {
            let mut relay = None;
            let reply = (|| -> Result<Reply> {
                match r {
                    Request::StartFolder {
                        path,
                        source,
                        count,
                    } => {
                        ensure!(copy.is_none(), "保存処理が進行中です");
                        copy = Some(self.folders().start_copy(path, source, count)?);
                        Ok(Reply::Accepted)
                    }
                    Request::AddToFolder { upload } => {
                        copy.as_mut()
                            .context("保存先を選択してください")?
                            .add(upload)?;
                        Ok(Reply::Accepted)
                    }
                    Request::FinishFolder => {
                        let pending = copy.take().context("保存先を選択してください")?;
                        pending.finish(&self.store.lock().unwrap().folders)
                    }
                    _ => self.process(&mut layout, r, &mut relay),
                }
            })()
            .unwrap_or_else(|e| {
                copy = None;
                Reply::Error {
                    message: format!("{e:#}"),
                }
            });
            wire::write_reply(&mut connection.pipe, &reply)?;
            if let Some(calls) = relay {
                return workspaces::relay(&mut connection.pipe, calls);
            }
            r = connection.next(copy.is_some())?;
        }
    }
}
fn main() -> Result<()> {
    let mut reply = session::Announcement::default();
    let result = run(&mut reply);
    if let Err(error) = &result {
        if reply.0.is_some() {
            reply.send(&format!("ERROR {error:#}"))?;
        }
    }
    result
}

fn run(reply: &mut session::Announcement) -> Result<()> {
    match std::env::args_os()
        .nth(1)
        .and_then(|a| a.into_string().ok())
        .as_deref()
    {
        Some("--session-status" | "--stop-session") => return session::probe(),
        Some("--tex-sync") => return tex_sync::run(),
        Some("--tex-preview") => return tex_sync::preview(),
        _ => {}
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--measure-tex-pdf")) {
        return fuzukue_v3_chat::serve_tex_pdf();
    }
    if let Some(mode @ ("--tex-figure-inputs" | "--tex-copy-inputs")) =
        std::env::args().nth(1).as_deref()
    {
        let args = std::env::args().skip(2).collect::<Vec<_>>();
        let [folder, entry] = args.as_slice() else {
            bail!("Usage: fuzukue-v3-server {mode} COPY ENTRY")
        };
        let root = std::fs::canonicalize(folder)?;
        let project = fuzukue_v3_chat::Project {
            label: String::new(),
            private: root.join(".state"),
            root,
            library: None,
        };
        let figures = project.tex_figure_inputs(entry);
        if mode == "--tex-copy-inputs" {
            // Resolve only names here. The launcher validates each component
            // in the original before copying into this isolated workspace.
            let references = fuzukue_v3_chat::Project::tex_reference_inputs(entry);
            serde_json::to_writer(
                std::io::stdout(),
                &serde_json::json!({"figures":figures.ok(), "references":references}),
            )?;
        } else {
            serde_json::to_writer(std::io::stdout(), &figures?)?;
        }
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--copy-cards")) {
        let args = std::env::args_os().skip(2).collect::<Vec<_>>();
        let [source, destination] = args.as_slice() else {
            anyhow::bail!("Usage: fuzukue-v3-server --copy-cards SOURCE NEW_DIRECTORY")
        };
        let (decks, cards) =
            fuzukue_v3_chat::Project::copy_cards(source.as_ref(), destination.as_ref())?;
        println!("Verified {cards} cards in {decks} manuscripts. No Git metadata, history, generated outputs or external files copied.");
        return Ok(());
    }
    let mut args = std::env::args().skip(1);
    let probe = std::env::args().nth(1);
    if matches!(probe.as_deref(), Some("--check-codex" | "--check-agents")) {
        let external = probe.as_deref() == Some("--check-agents")
            && (fuzukue_v3_chat::claude_path().is_some()
                || std::env::var("OPENROUTER_API_KEY").is_ok_and(|v| !v.trim().is_empty())
                || (std::env::args().nth(2).as_deref() == Some("--home")
                    && std::env::args_os().nth(3).is_some_and(|p| {
                        fuzukue_v3_chat::router::configured(std::path::Path::new(&p))
                    })));
        println!(
            "{}",
            if external || local_codex::find().is_some() {
                "local"
            } else {
                "missing"
            }
        );
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("workspace-mcp") {
        return fuzukue_v3_chat::serve_workspace();
    }
    let mst = std::env::args()
        .nth(1)
        .filter(|arg| matches!(arg.as_str(), "memory-mcp" | "memory-sync"));
    if mst.is_some() {
        args.next();
    }
    let mut addr: SocketAddr = "127.0.0.1:39741".parse()?;
    let (mut root, mut home, mut tls, mut codex, mut demo) = (None, None, None, None, false);
    let mut extra = Vec::new();
    let mut desktop = None;
    let mut reuse = false;
    let mut keep_alive = false;
    let mut client_tls = None;
    let mut development = false;
    let mut manage_workspaces = false;
    let mut agents = false;
    while let Some(option) = args.next() {
        let mut path = || args.next().map(PathBuf::from).context("expected path");
        match option.as_str() {
            "--development"=>development=true,
            "--manage-workspaces"=>manage_workspaces=true,
            "--reuse" => reuse = true,
            "--ready-file" => reply.0 = Some(path()?),
            "--client-tls" => client_tls = Some(path()?),
            "--keep-alive" => keep_alive = true,
            "--desktop" => desktop=Some(format!("{:032x}",rand::random::<u128>())),
            "--folder" => extra.push(args.next().context("--folder NAME=DIR")?),
            "--root" => root = Some(path()?),
            "--home" => home = Some(path()?),
            "--tls" => tls = Some(path()?),
            "--codex" => codex = Some(path()?),
            "--agents" => agents = true,
            "--local-codex" => codex = Some(local_codex::find().context("No local Codex CLI. Set FUZUKUE_SERVER_CODEX to the full executable path.")?),
            "--demo" => demo = true,
            "--connect" | "--listen" => addr = args.next().context("expected ip:port")?.parse()?,
            _ => bail!("usage: fuzukue-v3-server --root DIR [--folder NAME=DIR ...] --home DIR [--listen IP:PORT] [--tls DIR] [--keep-alive | --desktop [--reuse [--client-tls DIR]]] [--development] [--manage-workspaces] (--demo | --agents | --codex EXE | --local-codex)"),
        }
    }
    let home = home.context("--home DIR")?;
    if let Some(mode) = mst {
        if mode == "memory-mcp" {
            return fuzukue_v3::memory::serve(&home);
        }
        let endpoint = wire::Endpoint::new(addr, tls.as_deref())?;
        return fuzukue_v3::replica::sync(&mut endpoint.connection(), &home);
    }
    ensure!(
        desktop.is_none() || (addr.ip().is_loopback() && addr.port() == 0 && tls.is_none()),
        "--desktop requires a private ephemeral loopback listener"
    );
    ensure!(
        !manage_workspaces || tls.is_some(),
        "--manage-workspaces requires --tls DIR"
    );
    let listener = wire::Listener::new(addr, tls.as_deref())?;
    ensure!(
        !development || addr.ip().is_loopback() || tls.is_some(),
        "Remote development requires TLS"
    );
    ensure!(
        u8::from(demo) + u8::from(codex.is_some()) + u8::from(agents) == 1,
        "choose --demo, --agents or --codex EXE"
    );
    if agents {
        codex = local_codex::find();
    }
    ensure!(!reuse || desktop.is_some(), "--reuse requires --desktop");
    ensure!(reply.0.is_none() || reuse, "--ready-file requires --reuse");
    ensure!(
        client_tls.is_none() || reuse,
        "--client-tls requires --reuse"
    );
    ensure!(
        !keep_alive || desktop.is_none(),
        "--keep-alive is for standalone servers"
    );
    let root = root.context("--root DIR")?;
    let Some(lock) = session::acquire(&home, &root, reuse, demo, client_tls.as_deref(), reply)?
    else {
        return Ok(());
    };
    let chat = if let Some(path) = codex {
        ensure!(
            path.is_absolute() && path.is_file(),
            "--codex needs an absolute executable path"
        );
        Config::codex(path)
    } else if agents {
        Config::external_only()
    } else {
        Config::demo()
    };
    let chat = match std::env::var("FUZUKUE_AGENT_SLOTS") {
        Ok(value) if !demo => {
            chat.with_slots(value.parse().context("FUZUKUE_AGENT_SLOTS must be 1..16")?)?
        }
        _ => chat,
    };
    let owner = same_file::Handle::from_file(lock.try_clone()?)?;
    let mut store = Store::open_locked(&root, &home, lock)?;
    store.folders.register(extra)?;
    if desktop.is_some() || manage_workspaces {
        store.folders.restore_workspaces(manage_workspaces)?;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;
    // An address may later be reused by an unrelated server. Never use it
    // alone as the identity of an automatically synchronized memory store.
    let identity = home.join("space");
    if !identity.try_exists()? {
        let mut tmp = tempfile::NamedTempFile::new_in(&home)?;
        std::io::Write::write_all(
            &mut tmp,
            format!("{:032x}", rand::random::<u128>()).as_bytes(),
        )?;
        tmp.persist_noclobber(&identity)?;
    }
    let space = std::fs::read_to_string(identity)?;
    ensure!(
        space.len() == 32 && space.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid memory space"
    );
    let socket = TcpListener::bind(addr)?;
    let chat = chat.with_router(&home, &space);
    let server = Server {
        memory: Default::default(),
        office: Arc::new(office::Office::open(&store.home)),
        running: Default::default(),
        tickets: Default::default(),
        address: socket.local_addr()?,
        local_rpc: addr.ip().is_loopback() && tls.is_none(),
        desktop,
        space,
        store: Arc::new(Mutex::new(store)),
        previews: Default::default(),
        home,
        demo,
        development,
        manage_workspaces,
        chat,
        runtime: runtime.handle().clone(),
        jobs: Arc::new(Semaphore::new(MAX_JOBS)),
    };
    if !server.demo
        && server.store.lock().unwrap().routing.family != fuzukue_v3::routing::Family::Fixed
    {
        let warm = server.chat.clone();
        runtime.spawn(async move {
            let _ = warm.refresh_models(false).await;
        });
    }
    let published = session::publish(&server, tls.is_some(), reply, owner)?;
    let inbox_store = Arc::downgrade(&server.store);
    runtime.spawn(async move {
        loop {
            let Some(store) = inbox_store.upgrade() else {
                break;
            };
            let result =
                tokio::task::spawn_blocking(move || store.lock().unwrap().sweep_inboxes()).await;
            match result {
                Ok(Ok(())) => {}
                Ok(Err(e)) => eprintln!("inbox cleanup: {e:#}"),
                Err(e) => eprintln!("inbox cleanup: {e}"),
            }
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });
    if server.desktop.is_some() {
        server.start_office();
    }
    runtime.block_on(session::listen(
        &server, socket, listener, keep_alive, &published,
    ))
}
