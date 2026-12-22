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
        let original = if is_dialogue(&file) && !self.research_thread() {
            include_str!("studio.yu").to_string()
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
                            installed = Some(catalog::install(&profile, tr!("v3-app"), &source)?);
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
                    Ok(_) => tr!("v3-task-saved").into(),
                    Err(e) => e.to_string(),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn permission_key(&self) -> String {
        fuzukue_v3::stamp(format!(
            "{}\0{}",
            self.servers.name(self.servers.current),
            self.room_key()
        ))
    }

    pub(super) fn chat_permission(&self) -> Option<PermissionMode> {
        let native = self.tabs.chat_permissions?;
        let default = if self.development().is_some() {
            PermissionMode::Auto
        } else {
            PermissionMode::AcceptEdits
        };
        Some(
            self.permissions
                .get(&self.permission_key())
                .copied()
                .filter(|p| !p.commands() || native)
                .unwrap_or(default),
        )
    }

    fn choose_permission(&mut self, mode: PermissionMode, cx: &mut Cx) {
        let mut choices = load(&self.config.profile);
        choices.insert(self.permission_key(), mode);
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
        cx.notify();
    }

    pub(super) fn permission_menu(&self, current: PermissionMode, cx: &Cx) -> impl IntoElement {
        let owner = cx.weak_entity();
        let native = self.tabs.chat_permissions == Some(true);
        let development = self.development().is_some();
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
                    if (!native && mode.commands()) || (development && !mode.commands()) {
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
