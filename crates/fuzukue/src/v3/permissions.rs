//! Local chat permissions are pinned when a request is queued. A model
//! response, a project file or a remote conversation cannot select a mode.
use super::*;
use anyhow::ensure;
use fuzukue_v3::PermissionMode;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use std::{collections::BTreeMap, path::Path};

pub(super) type Choices = BTreeMap<String, PermissionMode>;
const FILE: &str = "chat-permissions.json";

pub(super) fn load(profile: &Path) -> Choices {
    std::fs::read(profile.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn labels(mode: PermissionMode) -> (&'static str, &'static str) {
    use PermissionMode::*;
    match mode {
        Confirm => (
            tr!("v3-permission-confirm"),
            tr!("v3-permission-confirm-detail"),
        ),
        AcceptEdits => (
            tr!("v3-permission-edits"),
            tr!("v3-permission-edits-detail"),
        ),
        Plan => (tr!("v3-permission-plan"), tr!("v3-permission-plan-detail")),
        Auto => (tr!("v3-permission-auto"), tr!("v3-permission-auto-detail")),
        AllowAll => (tr!("v3-permission-full"), tr!("v3-permission-full-detail")),
    }
}

impl Desk {
    /// App settings and skill files live on the initiating desktop.
    /// Consume grants once. Reopening or synchronizing someone else's
    /// conversation must never replay a change.
    pub(super) fn finish_automatic_turn(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.busy() || self.automatic_turns.is_empty() {
            return;
        }
        let Some(turn) = self
            .chat
            .iter()
            .find(|t| !t.phase.active() && self.automatic_turns.contains(&t.id))
        else {
            return;
        };
        self.automatic_turns.remove(&turn.id);
        let local = turn.phase == fuzukue_v3::Phase::Proposed && !turn.document_edit;
        let mut actions = Vec::new();
        for suggestion in &turn.suggestions {
            if let fuzukue_v3::Suggestion::Call {
                token,
                name,
                arguments,
            } = suggestion
            {
                let Ok(bytes) = serde_json::to_vec(suggestion) else {
                    continue;
                };
                actions.push((
                    stamp(bytes),
                    self.auto_action(token, name.clone(), arguments.clone(), cx),
                ));
            }
        }
        if !local && actions.is_empty() {
            return;
        }
        let id = turn.id.clone();
        let skill = turn.skill_edit;
        let base = skill
            .and_then(|k| turn.skill_bases.get(&k).cloned())
            .unwrap_or_else(|| turn.base.clone());
        let file = self.file.clone();
        let room = self.room_key();
        let app_id = self.apps[self.active].key.clone();
        let checkout = local_apps::selected(&self.config.profile);
        let app_name = self.editable_app().map(str::to_owned);
        let original = if is_dialogue(&file) && !self.research_thread() {
            self.apps[0].source.clone()
        } else {
            self.apps[self.active].source.clone()
        };
        let profile = self.config.profile.clone();
        let origin = self.apps[0].origin.clone();
        let endpoint = self.config.endpoint.clone();
        self.exporting = true;
        cx.spawn_in(w, async move |desk, cx| {
            let result = smol::unblock(move || -> Result<Option<PathBuf>> {
                let mut remote = endpoint.connection();
                let receipt = |revision, action| Request::AppliedLocal {
                    file: file.clone(),
                    app_id: app_id.clone(),
                    id: id.clone(),
                    revision,
                    action,
                };
                let mut installed = None;
                if local {
                    ensure!(
                        local_apps::selected(&profile) == checkout,
                        tr!("v3-proposal-stale")
                    );
                    let proposal = remote.call(Request::Proposal {
                        file: file.clone(),
                        app_id: app_id.clone(),
                        id: id.clone(),
                    })?;
                    let revision = match (skill, proposal) {
                        (Some(key), Reply::SkillProposal { source }) => {
                            app_skills::approve(&profile, key, origin.as_ref(), &base, &source)?;
                            stamp(&source)
                        }
                        (None, Reply::Proposal { source }) => {
                            ensure!(stamp(&original) == base, tr!("v3-proposal-stale"));
                            if let (Some(root), Some(key)) = (&checkout, &app_name) {
                                local_apps::save(&profile, root, key, &base, &source)?;
                            } else {
                                installed =
                                    Some(catalog::install(&profile, tr!("v3-app"), &source)?);
                            }
                            stamp(&source)
                        }
                        _ => bail!(tr!("v3-proposal-stale")),
                    };
                    remote.call(receipt(revision, false))?;
                }
                for (revision, apply) in actions {
                    apply?()?;
                    remote.call(receipt(revision, true))?;
                }
                Ok(installed)
            })
            .await;
            let _ = desk.update_in(cx, |s, w, cx| {
                s.exporting = false;
                s.next_sync = Instant::now();
                s.status = match result {
                    Ok(Some(path)) if s.room_key() == room => {
                        match Application::load(&s.config.profile, &path) {
                            Ok(app) => {
                                s.apps.push(app);
                                s.select_app(s.apps.len() - 1, w, cx);
                                tr!("v3-task-saved").into()
                            }
                            Err(e) => e.to_string(),
                        }
                    }
                    Ok(_) => match s.refresh_local() {
                        Ok(_) => tr!("v3-task-saved").into(),
                        Err(e) => e.to_string(),
                    },
                    Err(e) => e.to_string(),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn permission_key(&self, room: &str) -> String {
        fuzukue_v3::stamp(format!(
            "{}\0{}",
            self.servers.name(self.servers.current),
            room
        ))
    }

    pub(super) fn chat_permission(&self) -> Option<PermissionMode> {
        let native = self.tabs.chat_permissions?;
        Some(
            self.permissions
                .get(&self.permission_key(&self.room_key()))
                .copied()
                .filter(|p| !p.commands() || native)
                .unwrap_or_default(),
        )
    }

    fn persist_choices(&mut self, choices: Choices) {
        let save = || -> Result<()> {
            let mut temp = tempfile::NamedTempFile::new_in(&self.config.profile)?;
            serde_json::to_writer(&mut temp, &choices)?;
            temp.persist(self.config.profile.join(FILE))?;
            Ok(())
        };
        if let Err(error) = save() {
            self.status = error.to_string();
        }
        self.permissions = choices;
    }

    // Inherit only at creation on this launcher. Opening or restoring a
    // thread (including a legacy development thread) never expands its grant.
    pub(super) fn inherit_dialogue_permission(&mut self, thread: &str) {
        if roots::key(&self.config.endpoint).is_none() || self.tabs.chat_permissions != Some(true) {
            return;
        }
        let mut choices = load(&self.config.profile);
        let key = self.permission_key(thread);
        if choices.get(&self.permission_key("@new-dialogue")) == Some(&PermissionMode::AllowAll)
            && !choices.contains_key(&key)
        {
            choices.insert(key, PermissionMode::AllowAll);
            self.persist_choices(choices);
        }
    }

    pub(super) fn choose_permission(&mut self, mode: PermissionMode, cx: &mut Cx) {
        if mode.commands() && self.tabs.chat_permissions != Some(true) {
            return;
        }
        let mut choices = load(&self.config.profile);
        choices.insert(self.permission_key(&self.room_key()), mode);
        if self.tab_app().is_empty() && roots::key(&self.config.endpoint).is_some() {
            let key = self.permission_key("@new-dialogue");
            if mode == PermissionMode::AllowAll {
                choices.insert(key, mode);
            } else {
                choices.remove(&key);
            }
        }
        self.persist_choices(choices);
        cx.notify();
    }

    pub(super) fn permission_menu(&self, current: PermissionMode, cx: &Cx) -> impl IntoElement {
        let owner = cx.weak_entity();
        let native = self.tabs.chat_permissions == Some(true);
        let (label, detail) = labels(current);
        Button::new("chat-permission")
            .ghost()
            .h(px(28.))
            .label(format!("{label}  ▾"))
            .tooltip(detail)
            .accessibility_label(format!("{} · {label}", tr!("v3-chat-permissions")))
            .dropdown_menu_with_anchor(gpui_kit::Anchor::BottomRight, move |mut menu, _, _| {
                menu = menu.label(tr!("v3-chat-permissions").to_owned());
                for mode in PermissionMode::LEVELS {
                    if !native && mode.commands() {
                        continue;
                    }
                    let (label, detail) = labels(mode);
                    let desk = owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("{label}　{detail}"))
                            .checked(current == mode)
                            .on_click(move |_, _, cx| {
                                let _ = desk.update(cx, |s, cx| s.choose_permission(mode, cx));
                            }),
                    );
                }
                menu
            })
    }
}
