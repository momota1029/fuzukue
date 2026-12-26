//! Local chat permissions are pinned when a request is sent. A model
//! response, a project file or a remote conversation cannot select a mode.
use super::*;
use anyhow::ensure;
use fuzukue_v3::PermissionMode;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
};
use std::{collections::BTreeMap, path::Path};

pub(super) type Choices = BTreeMap<String, PermissionMode>;
const FILE: &str = "chat-permissions.json";
// Room keys are hex digests. A named key cannot alias an imported thread.
const LOCAL_DEFAULT: &str = "default";

fn resolve(choices: &Choices, key: &str, scope: &str, native: bool) -> PermissionMode {
    choices
        .get(key)
        .or_else(|| choices.get(scope))
        .copied()
        .filter(|mode| native || !mode.commands())
        .unwrap_or_default()
}

pub(super) fn load(profile: &Path) -> Choices {
    std::fs::read(profile.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub(super) fn labels(mode: PermissionMode) -> (&'static str, &'static str) {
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

// Every picker shows all five modes. Availability affects this request,
// never the stored default or a conversation's own override.
#[derive(Clone, Copy)]
pub(super) struct Modes {
    native: Option<bool>,
    dialogue_commands: bool,
    text_only: bool,
    question: bool,
}

impl Modes {
    fn server(native: Option<bool>) -> Self {
        Self {
            native,
            dialogue_commands: true,
            text_only: false,
            question: false,
        }
    }

    fn for_agents(mut self, agents: Option<&fuzukue_v3::AgentRun>) -> Self {
        self.text_only = agents.is_some_and(|run| run.workers == 0 && run.dedicated());
        self
    }

    pub(super) fn office(
        native: Option<bool>,
        dialogue_commands: bool,
        agents: Option<&fuzukue_v3::AgentRun>,
        question: bool,
    ) -> Self {
        Self {
            dialogue_commands,
            question,
            ..Self::server(native)
        }
        .for_agents(agents)
    }

    pub(super) fn restriction(self, mode: PermissionMode) -> Option<&'static str> {
        if self.native.is_none() {
            Some(tr!("v3-permission-upgrade"))
        } else if self.question && mode != PermissionMode::Plan {
            Some(tr!("v3-permission-question"))
        } else if mode.commands() && self.native == Some(false) {
            Some(tr!("v3-permission-shared"))
        } else if mode.commands() && !self.dialogue_commands {
            Some(tr!("v3-permission-upgrade"))
        } else if self.text_only && mode.automatic() {
            Some(tr!("v3-permission-text"))
        } else {
            None
        }
    }

    pub(super) fn effective(self, mode: PermissionMode) -> PermissionMode {
        if self.question {
            PermissionMode::Plan
        } else if self.text_only && mode != PermissionMode::Plan {
            PermissionMode::Confirm
        } else {
            mode
        }
    }

    pub(super) fn items(
        self,
        mut menu: PopupMenu,
        current: Option<PermissionMode>,
        owner: &gpui_kit::WeakEntity<Desk>,
        select: impl Fn(&mut Desk, PermissionMode, &mut Cx) + Copy + 'static,
    ) -> PopupMenu {
        for mode in PermissionMode::LEVELS {
            let (name, detail) = labels(mode);
            let reason = self.restriction(mode);
            let explanation = reason.unwrap_or(detail);
            let desk = owner.clone();
            menu = menu.item(
                PopupMenuItem::new(format!("{name}　{explanation}"))
                    .checked(current == Some(mode))
                    .disabled(reason.is_some())
                    .on_click(move |_, w, cx| {
                        if reason.is_none() && !w.has_marked_text(cx) {
                            let _ = desk.update(cx, |s, cx| select(s, mode, cx));
                        }
                    }),
            );
        }
        menu
    }
}

impl Desk {
    pub(super) fn chat_modes(&self) -> Modes {
        Modes::server(self.tabs.chat_permissions).for_agents(self.agent_choice())
    }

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

    pub(super) fn office_permission(&self, file: &str) -> PermissionMode {
        resolve(
            &self.permissions,
            &self.permission_key(file),
            &self.default_scope(),
            self.tabs.chat_permissions == Some(true),
        )
    }

    pub(super) fn chat_permission(&self) -> Option<PermissionMode> {
        let native = self.tabs.chat_permissions?;
        Some(self.chat_modes().effective(resolve(
            &self.permissions,
            &self.permission_key(&self.room_key()),
            &self.default_scope(),
            native,
        )))
    }

    // A local desktop selection applies across its projects and apps. Each
    // external connection has an independent default on the same device.
    fn default_scope(&self) -> String {
        if roots::key(&self.config.endpoint).is_some() {
            LOCAL_DEFAULT.into()
        } else {
            format!("default:{}", self.permission_key("@default"))
        }
    }

    pub(super) fn permission_defaults(&self, cx: &Cx) -> impl IntoElement {
        let owner = cx.weak_entity();
        let scope = self.default_scope();
        let modes = Modes::server(self.tabs.chat_permissions);
        let current = modes
            .native
            .map(|native| resolve(&self.permissions, &scope, &scope, native));
        let (label, detail) = current.map(labels).unwrap_or((
            tr!("v3-permission-unavailable"),
            tr!("v3-permission-upgrade"),
        ));
        let caption = if scope == LOCAL_DEFAULT {
            tr!("v3-permission-default-local")
        } else {
            tr!("v3-permission-default-server")
        };
        gpui_kit::component::h_flex()
            .w_full()
            .gap_3()
            .child(caption)
            .child(
                Button::new("permission-default")
                    .label(format!("{label}  ▾"))
                    .accessibility_label(format!("{caption} · {label}"))
                    .dropdown_menu_with_anchor(gpui_kit::Anchor::TopLeft, move |menu, _, _| {
                        modes.items(
                            menu.label(caption.to_owned()),
                            current,
                            &owner,
                            Desk::choose_default,
                        )
                    }),
            )
            .child(gpui_kit::div().flex_1().min_w_0().text_sm().child(format!(
                "{}　{}",
                detail,
                tr!("v3-permission-default-hint")
            )))
    }

    fn choose_default(&mut self, mode: PermissionMode, cx: &mut Cx) {
        if Modes::server(self.tabs.chat_permissions)
            .restriction(mode)
            .is_some()
        {
            return;
        }
        let mut choices = load(&self.config.profile);
        choices.insert(self.default_scope(), mode);
        choices.remove(&self.permission_key("@new-dialogue"));
        self.persist_choices(choices);
        cx.notify();
    }

    fn reset_permission(&mut self, cx: &mut Cx) {
        if self.tabs.chat_permissions.is_none() {
            return;
        }
        let mut choices = load(&self.config.profile);
        choices.remove(&self.permission_key(&self.room_key()));
        self.persist_choices(choices);
        cx.notify();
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
            return;
        }
        self.permissions = choices;
    }

    // Compatibility with the old "new dialogue" pin. Once the user picks
    // a default, unpinned threads follow it without copying it into a room.
    pub(super) fn inherit_dialogue_permission(&mut self, thread: &str) {
        if roots::key(&self.config.endpoint).is_none() || self.tabs.chat_permissions != Some(true) {
            return;
        }
        let mut choices = load(&self.config.profile);
        let key = self.permission_key(thread);
        if !choices.contains_key(&self.default_scope())
            && choices.get(&self.permission_key("@new-dialogue")) == Some(&PermissionMode::AllowAll)
            && !choices.contains_key(&key)
        {
            choices.insert(key, PermissionMode::AllowAll);
            self.persist_choices(choices);
        }
    }

    pub(super) fn choose_permission(&mut self, mode: PermissionMode, cx: &mut Cx) {
        if self.chat_modes().restriction(mode).is_some() {
            return;
        }
        let mut choices = load(&self.config.profile);
        choices.insert(self.permission_key(&self.room_key()), mode);
        if !choices.contains_key(&self.default_scope())
            && self.tab_app().is_empty()
            && roots::key(&self.config.endpoint).is_some()
        {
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

    pub(super) fn permission_menu(&self, cx: &Cx) -> impl IntoElement {
        let owner = cx.weak_entity();
        let modes = self.chat_modes();
        let current = self.chat_permission();
        let (label, detail) = current.map(labels).unwrap_or((
            tr!("v3-permission-unavailable"),
            tr!("v3-permission-upgrade"),
        ));
        let scope = self.default_scope();
        let inherited = !self
            .permissions
            .contains_key(&self.permission_key(&self.room_key()));
        let default = modes
            .native
            .map_or(tr!("v3-permission-unavailable"), |native| {
                labels(modes.effective(resolve(&self.permissions, &scope, &scope, native))).0
            });
        Button::new("chat-permission")
            .ghost()
            .h(px(28.))
            .label(format!("{label}  ▾"))
            .tooltip(detail)
            .accessibility_label(format!("{} · {label}", tr!("v3-chat-permissions")))
            .dropdown_menu_with_anchor(gpui_kit::Anchor::BottomRight, move |mut menu, _, _| {
                menu = menu.label(tr!("v3-chat-permissions").to_owned());
                let desk = owner.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!("{}　{default}", tr!("v3-permission-inherit")))
                        .checked(inherited && current.is_some())
                        .disabled(current.is_none())
                        .on_click(move |_, _, cx| {
                            let _ = desk.update(cx, |s, cx| s.reset_permission(cx));
                        }),
                );
                modes.items(
                    menu,
                    current.filter(|_| !inherited),
                    &owner,
                    Desk::choose_permission,
                )
            })
    }
}

#[test]
fn defaults_follow_settings_for_open_and_new_threads_but_respect_overrides() {
    use PermissionMode::*;
    let mut choices = Choices::new();
    let read = |c: &Choices, k: &str| resolve(c, k, LOCAL_DEFAULT, true);
    assert_eq!(read(&choices, "old"), AcceptEdits);
    choices.insert("locked".into(), Plan);
    for mode in PermissionMode::LEVELS {
        choices.insert(LOCAL_DEFAULT.into(), mode);
        assert_eq!(read(&choices, "old"), mode);
        assert_eq!(read(&choices, "new"), mode);
        assert_eq!(read(&choices, "locked"), Plan);
        assert_eq!(
            resolve(&choices, "remote", "default:other", true),
            AcceptEdits
        );
    }
    choices.insert(LOCAL_DEFAULT.into(), AllowAll);
    assert_eq!(resolve(&choices, "old", LOCAL_DEFAULT, false), AcceptEdits);
    choices.remove("locked");
    assert_eq!(read(&choices, "locked"), AllowAll);
}

#[test]
fn command_permissions_require_server_support_and_an_execution_model() {
    use PermissionMode::*;
    for mode in PermissionMode::LEVELS {
        assert!(Modes::server(Some(true)).restriction(mode).is_none());
        assert_eq!(
            Modes::server(Some(false)).restriction(mode).is_some(),
            mode.commands()
        );
        assert!(Modes::server(None).restriction(mode).is_some());
        assert_eq!(
            Modes::office(Some(true), false, None, false)
                .restriction(mode)
                .is_some(),
            mode.commands()
        );
        assert_eq!(
            Modes::office(Some(true), true, None, true)
                .restriction(mode)
                .is_none(),
            mode == Plan
        );
    }
    for (front, model) in [
        ("claude:sonnet", ""),
        ("", "openrouter:vendor/model"),
        ("", "claude:sonnet"),
    ] {
        let mut run = fuzukue_v3::AgentRun {
            front: front.into(),
            model: model.into(),
            ..Default::default()
        };
        let text = Modes::office(Some(true), true, Some(&run), false);
        for mode in [Auto, AllowAll] {
            assert!(text.restriction(mode).is_some());
            assert_eq!(text.effective(mode), Confirm);
        }
        assert_eq!(text.effective(Plan), Plan);
        run.workers = 1;
        let git = Modes::office(Some(true), true, Some(&run), false);
        for mode in [Auto, AllowAll] {
            assert!(git.restriction(mode).is_none());
            assert_eq!(git.effective(mode), mode);
        }
    }
}

#[test]
fn restrictions_do_not_replace_stored_defaults_or_overrides() {
    use PermissionMode::*;
    let choices = Choices::from([(LOCAL_DEFAULT.into(), Auto), ("room".into(), AllowAll)]);
    let text = Modes {
        text_only: true,
        ..Modes::server(Some(true))
    };
    for (key, expected) in [("room", AllowAll), ("other", Auto)] {
        assert_eq!(resolve(&choices, key, LOCAL_DEFAULT, false), AcceptEdits);
        assert_eq!(
            text.effective(resolve(&choices, key, LOCAL_DEFAULT, true)),
            Confirm
        );
        assert_eq!(resolve(&choices, key, LOCAL_DEFAULT, true), expected);
    }
}
