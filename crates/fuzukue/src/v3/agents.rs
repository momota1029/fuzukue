//! A thread-local override for the *next* request. Running jobs, supplements
//! and synced history keep the provider chosen when their request started.
mod defaults;
mod router;

use super::*;
use crate::appearance::rgb;
use fuzukue_v3::{AgentRun, ModelOption, DEFAULT_READ_WORKERS, MAX_WORKERS};
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input as Field, InputState, Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex, WindowExt as _,
    },
    div, WeakEntity,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Provider {
    Codex,
    Claude,
    OpenRouter,
}

impl Provider {
    fn split(id: &str) -> (Self, &str) {
        if let Some(model) = id.strip_prefix("claude:") {
            (Self::Claude, model)
        } else if let Some(model) = id.strip_prefix("openrouter:") {
            (Self::OpenRouter, model)
        } else {
            (Self::Codex, id)
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::OpenRouter => "OpenRouter",
        }
    }

    fn model(self, id: &str) -> Result<String> {
        let id = id.trim();
        // Never allow text in the Codex field (including a catalog item)
        // to silently change which provider receives the conversation.
        anyhow::ensure!(!AgentRun::external(id), tr!("v3-agent-prefix"));
        Ok(match self {
            Self::Codex => id.to_owned(),
            Self::Claude => format!("claude:{id}"),
            Self::OpenRouter => format!("openrouter:{id}"),
        })
    }
}

pub(super) fn provider(model: &str) -> &'static str {
    Provider::split(model).0.name()
}

pub(super) fn responder(run: &AgentRun) -> &str {
    if run.front.is_empty() {
        &run.model
    } else {
        &run.front
    }
}

fn responder_name(run: Option<&AgentRun>) -> String {
    let fast = run.is_some_and(|r| {
        if r.front.is_empty() {
            r.fast
        } else {
            r.front_fast
        }
    });
    models::model_label(&short_name(run.map_or("", responder)), "", fast)
}

pub(super) fn turn_model(turn: &Turn) -> &str {
    if turn.model.is_empty() {
        turn.agents.as_ref().map_or("", responder)
    } else {
        &turn.model
    }
}

pub(super) fn model_name(turn: &Turn) -> &str {
    Provider::split(turn_model(turn)).1
}

pub(super) fn has_front(turn: &Turn) -> bool {
    turn.agents
        .as_ref()
        .is_some_and(|run| !run.front.is_empty())
}

// A configured processor is only a candidate. A direct answer has no
// workers, and a delegated answer can use a different model for each task.
pub(super) fn processors(turn: &Turn) -> Option<String> {
    if !has_front(turn) {
        return None;
    }
    let mut models = Vec::new();
    for worker in &turn.tasks {
        let name = worker.model.as_str();
        if !name.is_empty() && !models.contains(&name) {
            models.push(name);
        }
    }
    (!models.is_empty()).then(|| format!("{}  {}", tr!("v3-agent-processor"), models.join(", ")))
}

fn short_name(id: &str) -> String {
    let (provider, model) = Provider::split(id);
    if provider == Provider::OpenRouter {
        if let Some(label) = router::priority_name(model) {
            return format!("OpenRouter · {label}");
        }
    }
    if model.is_empty() {
        return format!("{} · {}", provider.name(), tr!("v3-agent-auto"));
    }
    let mut short = model.chars().take(16).collect::<String>();
    if short.len() < model.len() {
        short.push('…');
    }
    format!("{} · {short}", provider.name())
}

impl Desk {
    pub(super) fn router_settings(&self, cx: &Cx) -> impl IntoElement {
        Button::new("router-settings")
            .label("OpenRouter")
            .tooltip(tr!("v3-router-connection"))
            .on_click(cx.listener(|desk, _, w, cx| {
                if !w.has_marked_text(cx) {
                    router::Scope::new(desk, true).open(None, w, cx);
                }
            }))
    }

    pub(super) fn offers_agents(&self) -> bool {
        self.tabs.agents && self.tab_app().is_empty()
    }

    fn max_workers(&self) -> u8 {
        self.tabs.max_workers.unwrap_or(DEFAULT_READ_WORKERS)
    }

    pub(super) fn offers_read_workers(&self) -> bool {
        self.tabs.agents
            && self.tabs.supports_read_workers
            && self.max_workers() > DEFAULT_READ_WORKERS
            && !self.agent_choice().is_some_and(AgentRun::dedicated)
    }

    pub(super) fn read_worker_limit(&self) -> Option<u8> {
        if !self.offers_read_workers()
            || self.chat_permission() != Some(fuzukue_v3::PermissionMode::Confirm)
        {
            return None;
        }
        self.tabs
            .read_workers
            .get(&self.room_key())
            .copied()
            .filter(|&n| n <= self.max_workers())
    }

    pub(super) fn read_worker_menu(&self, id: &'static str, cx: &Cx) -> gpui_kit::AnyElement {
        let button = Button::new(id)
            .ghost()
            .h(px(28.))
            .tooltip(tr!("v3-read-workers-help"));
        if self.chat_permission() != Some(fuzukue_v3::PermissionMode::Confirm) {
            return button
                .label(tr!("v3-read-workers-confirm"))
                .disabled(true)
                .into_any_element();
        }
        let owner = cx.weak_entity();
        let room = self.room_key();
        let max = self.max_workers();
        let n = self.read_worker_limit().unwrap_or(DEFAULT_READ_WORKERS);
        button
            .label(format!("{}  ▾", tr!("v3-read-workers", count = n)))
            .dropdown_menu_with_anchor(gpui_kit::Anchor::BottomRight, move |mut menu, _, _| {
                menu = menu.label(tr!("v3-read-workers-title").to_owned());
                for count in [DEFAULT_READ_WORKERS, 8, MAX_WORKERS] {
                    if count > max {
                        continue;
                    }
                    let owner = owner.clone();
                    let room = room.clone();
                    let title = if count == DEFAULT_READ_WORKERS {
                        tr!("v3-read-workers-default", count = count)
                    } else {
                        tr!("v3-read-workers-max", count = count)
                    };
                    menu = menu.item(PopupMenuItem::new(title).checked(n == count).on_click(
                        move |_, w, cx| {
                            if !w.has_marked_text(cx) {
                                let _ = owner.update(cx, |s, cx| {
                                    if s.room_key() != room
                                        || !s.offers_read_workers()
                                        || s.chat_permission()
                                            != Some(fuzukue_v3::PermissionMode::Confirm)
                                        || count > s.max_workers()
                                    {
                                        return;
                                    }
                                    if count == DEFAULT_READ_WORKERS {
                                        s.tabs.read_workers.remove(&room);
                                    } else {
                                        s.tabs.read_workers.insert(room.clone(), count);
                                    }
                                    cx.notify();
                                });
                            }
                        },
                    ));
                }
                menu
            })
            .into_any_element()
    }

    pub(super) fn agent_choice(&self) -> Option<&AgentRun> {
        self.offers_agents()
            .then(|| self.tabs.agent_choice(&self.file))
            .flatten()
    }

    fn local_agents(&self) -> bool {
        roots::key(&self.config.endpoint).is_some()
    }

    pub(super) fn reload_agent_choices(&mut self) -> bool {
        if self.tabs.agents && self.tabs.reload_agents(self.local_agents()).is_err() {
            self.status = tr!("v3-agent-unreadable").into();
            return false;
        }
        true
    }

    pub(super) fn confirm_agent_choice(&mut self, shown: Option<&AgentRun>) -> bool {
        if !self.offers_agents() {
            return true;
        }
        if !self.reload_agent_choices() {
            return false;
        }
        if self.agent_choice() != shown {
            self.status = tr!("v3-agent-changed").into();
            return false;
        }
        true
    }

    pub(super) fn agent_defaults(&self, cx: &Cx) -> impl IntoElement {
        let current = self.tabs.agent_default.as_ref();
        let name = responder_name(current);
        let caption = if self.local_agents() {
            tr!("v3-agent-default-local")
        } else {
            tr!("v3-agent-default-server")
        };
        h_flex()
            .gap_3()
            .w_full()
            .child(caption)
            .child(
                Button::new("agent-defaults")
                    .label(format!("{name}  ▸"))
                    .accessibility_label(format!("{caption} · {name}"))
                    .on_click(cx.listener(|s, _, w, cx| s.edit_agents(true, w, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .child(tr!("v3-agent-default-help")),
            )
    }

    pub(super) fn check_agents(&self, run: &AgentRun, attachments: bool) -> Result<()> {
        run.validate()?;
        anyhow::ensure!(
            run.workers <= self.max_workers(),
            tr!("v3-agent-workers-upgrade")
        );
        anyhow::ensure!(!run.dedicated() || !attachments, tr!("v3-agent-no-files"));
        if run.workers > 0 {
            anyhow::ensure!(
                self.tabs.dialogue_commands
                    && self.chat_permission().is_some_and(|mode| mode.commands())
                    && self.development().is_some_and(|repos| repos.len() == 1),
                tr!("v3-agent-required")
            );
        }
        Ok(())
    }

    pub(super) fn agent_button(&self, cx: &Cx) -> impl IntoElement {
        let choice = self.agent_choice();
        let mut label = if let Some(run) = choice.filter(|a| !a.front.is_empty()) {
            format!("{}  {}", tr!("v3-agent-front"), responder_name(Some(run)))
        } else {
            responder_name(choice)
        };
        let tooltip = match choice.filter(|run| !run.front.is_empty()) {
            Some(run) => format!(
                "{}  {}  ·  {}  {}",
                tr!("v3-agent-front"),
                run.front,
                tr!("v3-agent-processor"),
                short_name(&run.model)
            ),
            None => tr!("v3-agent-title").to_owned(),
        };
        if let Some(run) = choice.filter(|a| a.workers > 0) {
            label.push_str(&format!(" · Git ×{}", run.workers));
        }
        if choice.is_some() {
            let scope = if self.tabs.agent_choices.contains_key(&self.file) {
                tr!("v3-agent-individual")
            } else {
                tr!("v3-agent-common")
            };
            label = format!("{scope} · {label}");
        }
        Button::new("chat-agents")
            .ghost()
            .h(px(28.))
            .label(format!("{label}  ▾"))
            .tooltip(tooltip)
            .accessibility_label(format!("{} · {label}", tr!("v3-agent-title")))
            .on_click(cx.listener(|s, _, w, cx| s.edit_agents(false, w, cx)))
    }

    pub(super) fn edit_agents(&mut self, common: bool, w: &mut Window, cx: &mut Cx) {
        self.agent_dialog(common, None, w, cx);
    }

    fn agent_dialog(
        &mut self,
        common: bool,
        selection: Option<(Provider, String)>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !self.tabs.agents || (!common && !self.offers_agents()) || w.has_marked_text(cx) {
            return;
        }
        let previous = self.tabs.agent_default.clone();
        if !self.reload_agent_choices() {
            cx.notify();
            return;
        }
        if selection.is_some() && previous != self.tabs.agent_default {
            self.status = tr!("v3-agent-changed").into();
            cx.notify();
            return;
        }
        let owner = cx.weak_entity();
        let title = if !common {
            tr!("v3-agent-title")
        } else if self.local_agents() {
            tr!("v3-agent-default-local")
        } else {
            tr!("v3-agent-default-server")
        };
        let panel = cx.new(|cx| Panel::new(self, owner, common, w, cx));
        let content = panel.clone();
        w.open_dialog(cx, move |dialog, w, _| {
            dialog
                .title(title)
                .w((w.viewport_size().width - px(40.)).min(px(650.)))
                .on_ok(|_, _, _| false)
                .child(content.clone())
        });
        if let Some((provider, model)) = selection {
            panel.update(cx, |s, cx| {
                let role = if s.use_front {
                    Role::Front
                } else {
                    Role::Processor
                };
                if provider == Provider::OpenRouter {
                    s.switch(role, provider, w, cx);
                } else {
                    s.pick(Picker::Role(role), provider, &model, w, cx);
                }
            });
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Front,
    Processor,
    Reviewer,
}

impl Role {
    fn label(self) -> &'static str {
        match self {
            Self::Front => tr!("v3-agent-front"),
            Self::Processor => tr!("v3-agent-processor"),
            Self::Reviewer => tr!("v3-agent-reviewer"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Picker {
    Role(Role),
    Candidate,
}

impl Picker {
    fn label(self) -> &'static str {
        match self {
            Self::Role(role) => role.label(),
            Self::Candidate => tr!("v3-agent-candidate"),
        }
    }
}

struct ModelField {
    provider: Provider,
    model: Entity<InputState>,
    effort: String,
    fast: bool,
}

impl ModelField {
    fn new(
        role: Role,
        id: &str,
        effort: String,
        fast: bool,
        w: &mut Window,
        cx: &mut Context<Panel>,
    ) -> Self {
        let (provider, name) = Provider::split(id);
        let model = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(tr!("v3-model-name"))
                .validate(|text, _| !text.contains("sk-or-"))
                .default_value(name.to_owned())
        });
        cx.subscribe(&model, move |panel, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                panel.field_mut(role).reset_tuning();
                panel.error.clear();
                cx.notify();
            }
        })
        .detach();
        Self {
            provider,
            model,
            effort,
            fast,
        }
    }

    fn reset_tuning(&mut self) {
        self.effort.clear();
        self.fast = false;
    }

    fn id(&self, cx: &Context<Panel>) -> Result<String> {
        self.provider.model(&self.model.read(cx).value())
    }
}

struct Panel {
    owner: WeakEntity<Desk>,
    router: router::Scope,
    file: Option<String>,
    can_reset: bool,
    processor: ModelField,
    front: ModelField,
    use_front: bool,
    reviewer: ModelField,
    use_reviewer: bool,
    tools: Vec<String>,
    verify: bool,
    economy: bool,
    guidance: Entity<TextareaState>,
    workers: u8,
    max_workers: u8,
    candidates: Entity<InputState>,
    catalog: Vec<ModelOption>,
    git_available: bool,
    error: String,
}

fn candidate_ids(value: &str, workers: u8) -> Vec<String> {
    if workers == 0 {
        return vec![];
    }
    value
        .split([',', ' ', '\n', '\t'])
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Panel {
    fn field(&self, role: Role) -> &ModelField {
        match role {
            Role::Front => &self.front,
            Role::Processor => &self.processor,
            Role::Reviewer => &self.reviewer,
        }
    }

    fn field_mut(&mut self, role: Role) -> &mut ModelField {
        match role {
            Role::Front => &mut self.front,
            Role::Processor => &mut self.processor,
            Role::Reviewer => &mut self.reviewer,
        }
    }

    fn new(
        desk: &Desk,
        owner: WeakEntity<Desk>,
        common: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = if common {
            desk.tabs.agent_default.as_ref()
        } else {
            desk.agent_choice()
        }
        .cloned()
        .unwrap_or_default();
        let processor = ModelField::new(
            Role::Processor,
            &initial.model,
            initial.effort,
            initial.fast,
            w,
            cx,
        );
        let front = ModelField::new(
            Role::Front,
            &initial.front,
            initial.front_effort,
            initial.front_fast,
            w,
            cx,
        );
        let reviewer = ModelField::new(
            Role::Reviewer,
            &initial.reviewer,
            initial.reviewer_effort,
            initial.reviewer_fast,
            w,
            cx,
        );
        let guidance = cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder(tr!("v3-agent-guidance-example"))
                .default_value(initial.guidance)
        });
        let candidates = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(tr!("v3-agent-candidates-hint"))
                .validate(|text, _| !text.contains("sk-or-"))
                .default_value(initial.candidates.join(", "))
        });
        cx.subscribe(&guidance, |s, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                s.error.clear();
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&candidates, |s, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                s.error.clear();
                cx.notify();
            }
        })
        .detach();

        let endpoint = desk.config.endpoint.clone();
        cx.spawn(async move |panel, cx| {
            let result =
                smol::unblock(move || endpoint.connection().call(Request::ModelCatalog)).await;
            if let Ok(Reply::ModelCatalog { options }) = result {
                let _ = panel.update(cx, |s, cx| {
                    s.catalog = options;
                    cx.notify();
                });
            }
        })
        .detach();
        Self {
            owner,
            router: router::Scope::new(desk, common),
            file: (!common).then(|| desk.file.clone()),
            can_reset: if common {
                desk.tabs.agent_default.is_some()
            } else {
                desk.tabs.agent_choices.contains_key(&desk.file)
            },
            processor,
            front,
            use_front: !initial.front.is_empty(),
            reviewer,
            use_reviewer: !initial.reviewer.is_empty(),
            tools: initial.tools,
            verify: initial.verify,
            economy: initial.economy,
            guidance,
            workers: initial.workers,
            max_workers: desk.max_workers(),
            candidates,
            catalog: vec![],
            git_available: desk.tabs.dialogue_commands && desk.tabs.chat_permissions == Some(true),
            error: String::new(),
        }
    }

    fn save(&mut self, reset: bool, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_marked_text(cx) {
            return;
        }
        let form = || -> Result<AgentRun> {
            let mut run = AgentRun {
                model: self.processor.id(cx)?,
                effort: self.processor.effort.clone(),
                fast: self.processor.fast,
                workers: self.workers,
                candidates: candidate_ids(&self.candidates.read(cx).value(), self.workers),
                ..Default::default()
            };
            if self.use_front {
                anyhow::ensure!(
                    !self.front.model.read(cx).value().trim().is_empty(),
                    tr!("v3-agent-front-required")
                );
                run.front = self.front.id(cx)?;
                run.front_effort.clone_from(&self.front.effort);
                run.front_fast = self.front.fast;
                run.guidance = self.guidance.read(cx).value().to_string();
            }
            if run.workers > 0 {
                if self.use_reviewer {
                    anyhow::ensure!(
                        !self.reviewer.model.read(cx).value().trim().is_empty(),
                        tr!("v3-agent-reviewer-required")
                    );
                    run.reviewer = self.reviewer.id(cx)?;
                    run.reviewer_effort.clone_from(&self.reviewer.effort);
                    run.reviewer_fast = self.reviewer.fast;
                }
                run.tools.clone_from(&self.tools);
                run.verify = self.verify;
                run.economy = self.economy;
            }
            run.validate()?;
            anyhow::ensure!(
                run.workers <= self.max_workers,
                tr!("v3-agent-workers-upgrade")
            );
            Ok(run)
        };
        let run = if reset { Ok(None) } else { form().map(Some) };
        let result = run.and_then(|run| {
            self.owner.update(cx, |desk, cx| {
                anyhow::ensure!(
                    desk.tabs.agents
                        && self
                            .file
                            .as_ref()
                            .is_none_or(|file| desk.offers_agents() && &desk.file == file),
                    tr!("v3-busy")
                );
                desk.tabs
                    .save_agents(desk.local_agents(), self.file.as_deref(), run)?;
                desk.status.clear();
                cx.notify();
                Ok(())
            })?
        });
        match result {
            Ok(()) => w.close_dialog(cx),
            Err(e) => {
                self.error = e.to_string();
                cx.notify();
            }
        }
    }

    fn switch(&mut self, role: Role, next: Provider, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_marked_text(cx) {
            return;
        }
        if next == Provider::OpenRouter {
            // Cancelling the picker must leave the previous provider and
            // model untouched, especially for the optional roles.
            self.router
                .open(Some((cx.weak_entity(), Picker::Role(role))), w, cx);
            return;
        }
        if role == Role::Front {
            self.use_front = true;
        } else if role == Role::Reviewer {
            self.use_reviewer = true;
        }
        self.error.clear();
        let field = self.field_mut(role);
        let changed = field.provider != next;
        if changed {
            field.provider = next;
            field.reset_tuning();
        }
        field.model.update(cx, |e, cx| {
            if changed {
                e.set_value("", w, cx);
            }
            e.focus(w, cx);
        });
        cx.notify();
    }

    fn choices(&self, role: Role, effort: bool, cx: &Context<Self>) -> Vec<(String, String)> {
        let field = self.field(role);
        let name = field.model.read(cx).value();
        if effort {
            let mut options = vec![(String::new(), models::effort_label(""))];
            if name.trim().is_empty() {
                return options;
            }
            if let Some(option) = self
                .catalog
                .iter()
                .find(|m| field.provider == Provider::Codex && m.model == name.as_str())
            {
                options.extend(
                    option
                        .efforts
                        .iter()
                        .map(|id| (id.clone(), models::effort_label(id))),
                );
            } else {
                let levels: &[&str] = match field.provider {
                    Provider::Claude => &["low", "medium", "high", "xhigh", "max"],
                    _ => &["none", "minimal", "low", "medium", "high", "xhigh", "max"],
                };
                options.extend(
                    levels
                        .iter()
                        .map(|id| (id.to_string(), models::effort_label(id))),
                );
            }
            return options;
        }
        Self::model_choices(&self.catalog, field.provider, role == Role::Processor)
    }

    fn model_choices(
        catalog: &[ModelOption],
        provider: Provider,
        allow_auto: bool,
    ) -> Vec<(String, String)> {
        match provider {
            Provider::Codex => allow_auto
                .then(|| (String::new(), tr!("v3-agent-auto").to_owned()))
                .into_iter()
                .chain(
                    catalog
                        .iter()
                        .filter(|m| {
                            !m.model.is_empty()
                                && !AgentRun::external(&m.model)
                                && !m.model.contains("sk-or-")
                        })
                        .map(|m| {
                            let label = if m.label.is_empty() {
                                &m.model
                            } else {
                                &m.label
                            };
                            (m.model.clone(), label.clone())
                        }),
                )
                .collect(),
            Provider::Claude => ["Haiku", "Sonnet", "Opus"]
                .map(|s| (s.to_ascii_lowercase(), s.to_owned()))
                .into(),
            Provider::OpenRouter => vec![],
        }
    }

    fn pick(
        &mut self,
        target: Picker,
        provider: Provider,
        id: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if w.has_marked_text(cx) {
            return;
        }
        self.error.clear();
        match target {
            Picker::Role(role) => {
                match role {
                    Role::Front => self.use_front = true,
                    Role::Reviewer => self.use_reviewer = true,
                    Role::Processor => (),
                }
                let field = self.field_mut(role);
                if field.provider != provider || field.model.read(cx).value().as_str() != id {
                    field.provider = provider;
                    field.reset_tuning();
                    field
                        .model
                        .update(cx, |e, cx| e.set_value(id.to_owned(), w, cx));
                }
            }
            Picker::Candidate => {
                let mut ids = candidate_ids(&self.candidates.read(cx).value(), self.workers);
                let Ok(model) = provider.model(id) else {
                    return;
                };
                if ids.contains(&model) || self.processor.id(cx).ok().as_ref() == Some(&model) {
                    self.error = tr!("v3-agent-candidate-used").into();
                } else if ids.len() < 8 && self.workers > 0 {
                    ids.push(model);
                    self.candidates
                        .update(cx, |e, cx| e.set_value(ids.join(", "), w, cx));
                }
            }
        }
        cx.notify();
    }

    fn picker_menu(
        &self,
        target: Picker,
        provider: Provider,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let options = Self::model_choices(&self.catalog, provider, false);
        let owner = cx.weak_entity();
        let (key, label, checked, full) = match target {
            Picker::Role(role) => {
                let field = self.field(role);
                let active = match role {
                    Role::Front => self.use_front,
                    Role::Reviewer => self.use_reviewer,
                    Role::Processor => true,
                };
                let selected = (active && provider == field.provider)
                    .then(|| field.id(cx).ok())
                    .flatten()
                    .into_iter()
                    .collect::<Vec<_>>();
                (
                    format!("agent-{role:?}-{provider:?}"),
                    format!("{} ▾", provider.name()),
                    selected,
                    false,
                )
            }
            Picker::Candidate => {
                let mut ids = candidate_ids(&self.candidates.read(cx).value(), self.workers);
                let full = ids.len() >= 8;
                ids.extend(self.processor.id(cx).ok());
                (
                    format!("agent-candidate-{provider:?}"),
                    format!("+ {} ▾", provider.name()),
                    ids,
                    full,
                )
            }
        };
        Button::new(key)
            .label(label)
            .when(
                matches!(target, Picker::Role(_)) && !checked.is_empty(),
                |b| b.primary(),
            )
            .disabled(full || options.is_empty())
            .dropdown_menu(move |mut menu, _, _| {
                for (id, label) in &options {
                    let owner = owner.clone();
                    let value = id.clone();
                    let selected = provider.model(id).is_ok_and(|m| checked.contains(&m));
                    menu = menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(selected)
                            .on_click(move |_, w, cx| {
                                let _ = owner
                                    .update(cx, |s, cx| s.pick(target, provider, &value, w, cx));
                            }),
                    );
                }
                menu
            })
    }

    fn menu(&self, role: Role, effort: bool, cx: &Context<Self>) -> impl IntoElement {
        let options = self.choices(role, effort, cx);
        let current = if effort {
            self.field(role).effort.clone()
        } else {
            self.field(role).model.read(cx).value().to_string()
        };
        let owner = cx.weak_entity();
        let label = if effort {
            models::effort_label(&current)
        } else {
            tr!("v3-model-choose").to_owned()
        };
        Button::new(format!(
            "agent-{role:?}-{}",
            if effort { "effort" } else { "catalog" }
        ))
        .label(format!("{label}  ▾"))
        .disabled(
            options.is_empty()
                || (options.len() == 1 && options[0].0.is_empty() && current.is_empty()),
        )
        .dropdown_menu(move |mut menu, _, _| {
            for (id, label) in &options {
                let owner = owner.clone();
                let value = id.clone();
                menu = menu.item(
                    PopupMenuItem::new(label.clone())
                        .checked(current == *id)
                        .on_click(move |_, w, cx| {
                            let _ = owner.update(cx, |s, cx| {
                                if w.has_marked_text(cx) {
                                    return;
                                }
                                let field = s.field_mut(role);
                                if effort {
                                    field.effort.clone_from(&value);
                                } else if field.model.read(cx).value().as_str() != value {
                                    field.reset_tuning();
                                    field
                                        .model
                                        .update(cx, |e, cx| e.set_value(value.clone(), w, cx));
                                }
                                s.error.clear();
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        })
    }
    fn role_fields(&self, role: Role, cx: &Context<Self>) -> impl IntoElement {
        let field = self.field(role);
        let priority = (field.provider == Provider::OpenRouter)
            .then(|| router::priority_name(&field.model.read(cx).value()))
            .flatten();
        let active = match role {
            Role::Front => self.use_front,
            Role::Reviewer => self.use_reviewer,
            Role::Processor => true,
        };
        let mut providers = h_flex()
            .gap_1()
            .flex_wrap()
            .child(div().font_semibold().mr_2().child(role.label()));
        if role != Role::Processor {
            providers = providers.child(
                Button::new(if role == Role::Front {
                    "agent-front-off"
                } else {
                    "agent-reviewer-off"
                })
                .label(tr!("v3-agent-front-off"))
                .when(!active, |b| b.primary())
                .on_click(cx.listener(move |panel, _, w, cx| {
                    if !w.has_marked_text(cx) {
                        if role == Role::Front {
                            panel.use_front = false;
                        } else {
                            panel.use_reviewer = false;
                        }
                        panel.error.clear();
                        cx.notify();
                    }
                })),
            );
        }
        for p in [Provider::Codex, Provider::Claude, Provider::OpenRouter] {
            if p == Provider::Claude {
                providers = providers.child(self.picker_menu(Picker::Role(role), p, cx));
                continue;
            }
            providers = providers.child(
                Button::new(format!("agent-{role:?}-{p:?}"))
                    .label(p.name())
                    .when(active && field.provider == p, |button| button.primary())
                    .on_click(cx.listener(move |s, _, w, cx| s.switch(role, p, w, cx))),
            );
        }
        v_flex().gap_1().child(providers).when(active, |panel| {
            panel.child(
                h_flex()
                    .gap_2()
                    .child(if let Some(label) = priority {
                        div().flex_1().min_w_0().child(
                            Button::new(format!("agent-{role:?}-priority"))
                                .label(format!("{} · {label} ▾", tr!("v3-agent-auto")))
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.switch(role, Provider::OpenRouter, w, cx);
                                })),
                        )
                    } else {
                        div().flex_1().min_w_0().child(
                            Field::new(&field.model)
                                .id(match role {
                                    Role::Front => "agent-front-model",
                                    Role::Processor => "agent-model",
                                    Role::Reviewer => "agent-reviewer-model",
                                })
                                .aria_label(format!("{} · {}", role.label(), tr!("v3-model-name"))),
                        )
                    })
                    .when(field.provider == Provider::OpenRouter, |row| {
                        row.child(
                            Button::new(format!("agent-{role:?}-router"))
                                .label(tr!("v3-router-models"))
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.switch(role, Provider::OpenRouter, w, cx);
                                })),
                        )
                    })
                    .when(field.provider != Provider::OpenRouter, |row| {
                        row.child(self.menu(role, false, cx))
                    })
                    .when(
                        field.provider == Provider::Codex
                            && (field.fast
                                || models::supports_fast(
                                    &self.catalog,
                                    &field.model.read(cx).value(),
                                )),
                        |row| {
                            row.child(
                                models::fast_button(format!("agent-{role:?}-fast"), field.fast)
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        let field = s.field(role);
                                        if !w.has_marked_text(cx)
                                            && field.provider == Provider::Codex
                                        {
                                            let next = !field.fast
                                                && models::supports_fast(
                                                    &s.catalog,
                                                    &field.model.read(cx).value(),
                                                );
                                            s.field_mut(role).fast = next;
                                            cx.notify();
                                        }
                                    })),
                            )
                        },
                    )
                    .child(hint(tr!("v3-model-effort")))
                    .child(self.menu(role, true, cx)),
            )
        })
    }
    fn candidate_fields(&self, cx: &Context<Self>) -> impl IntoElement {
        let count = candidate_ids(&self.candidates.read(cx).value(), self.workers).len();
        let mut row = h_flex().gap_1().child(
            div().min_w_0().flex_1().child(
                Field::new(&self.candidates)
                    .id("agent-candidates")
                    .aria_label(tr!("v3-agent-candidates")),
            ),
        );
        for (clear, label) in [
            (false, tr!("v3-agent-pop-candidate")),
            (true, tr!("v3-agent-clear-candidates")),
        ] {
            row = row.child(
                Button::new(if clear {
                    "agent-candidates-clear"
                } else {
                    "agent-candidates-pop"
                })
                .label(label)
                .disabled(count == 0)
                .on_click(cx.listener(move |s, _, w, cx| {
                    if w.has_marked_text(cx) {
                        return;
                    }
                    let mut ids = candidate_ids(&s.candidates.read(cx).value(), s.workers);
                    if clear {
                        ids.clear();
                    } else {
                        ids.pop();
                    }
                    s.candidates
                        .update(cx, |e, cx| e.set_value(ids.join(", "), w, cx));
                    s.error.clear();
                    cx.notify();
                })),
            );
        }
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(
                        div()
                            .font_semibold()
                            .mr_1()
                            .child(tr!("v3-agent-candidates")),
                    )
                    .child(self.picker_menu(Picker::Candidate, Provider::Codex, cx))
                    .child(self.picker_menu(Picker::Candidate, Provider::Claude, cx))
                    .child(
                        Button::new("agent-candidate-OpenRouter")
                            .label("+ OpenRouter")
                            .disabled(count >= 8)
                            .on_click(cx.listener(|s, _, w, cx| {
                                if !w.has_marked_text(cx) {
                                    s.router.open(
                                        Some((cx.weak_entity(), Picker::Candidate)),
                                        w,
                                        cx,
                                    );
                                }
                            })),
                    ),
            )
            .child(row)
    }
}

fn hint(text: &'static str) -> gpui_kit::Div {
    div()
        .text_size(px(13.))
        .text_color(rgb(0x657876))
        .whitespace_normal()
        .child(text)
}

impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let guidance_len = self.guidance.read(cx).value().chars().count();
        let too_long = self.use_front && guidance_len > 1024;
        let mut workers = h_flex().gap_1().flex_wrap();
        for n in 0..=self.max_workers {
            let label = if n == 0 {
                tr!("v3-agent-normal").to_owned()
            } else {
                n.to_string()
            };
            workers = workers.child(
                Button::new(format!("agent-workers-{n}"))
                    .label(label)
                    .when(n > 0, |button| button.w(px(32.)).px_0())
                    .when(self.workers == n, |button| button.primary())
                    .disabled(!self.git_available && n > 0)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.workers = n;
                        s.error.clear();
                        cx.notify();
                    })),
            );
        }
        let mut tools = h_flex().gap_1().flex_wrap();
        for (id, label, help) in [
            (
                "tests",
                tr!("v3-agent-tool-tests"),
                tr!("v3-agent-tool-tests-help"),
            ),
            (
                "browser",
                tr!("v3-agent-tool-browser"),
                tr!("v3-agent-tool-browser-help"),
            ),
            (
                "desktop",
                tr!("v3-agent-tool-desktop"),
                tr!("v3-agent-tool-desktop-help"),
            ),
            ("github", "GitHub", tr!("v3-agent-tool-github-help")),
            ("mcp", "MCP", tr!("v3-agent-tool-mcp-help")),
        ] {
            let enabled = self.tools.iter().any(|t| t == id);
            let caption = if enabled {
                format!("✓ {label}")
            } else {
                label.to_owned()
            };
            tools = tools.child(
                Button::new(format!("agent-tool-{id}"))
                    .accessibility_label(format!("{caption} · {help}"))
                    .label(caption)
                    .tooltip(help)
                    .when(enabled, |b| b.primary())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(index) = s.tools.iter().position(|t| t == id) {
                            s.tools.remove(index);
                        } else {
                            s.tools.push(id.to_owned());
                        }
                        s.error.clear();
                        cx.notify();
                    })),
            );
        }
        let fields = v_flex()
            .flex_none()
            .gap_2()
            .child(self.role_fields(Role::Front, cx))
            .child(hint(tr!("v3-agent-front-help")))
            .when(self.use_front, |panel| {
                panel
                    .child(
                        h_flex()
                            .justify_between()
                            .child(hint(tr!("v3-agent-guidance")))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(if too_long { 0xa2372b } else { 0x657876 }))
                                    .child(format!("{guidance_len} / 1024")),
                            ),
                    )
                    .child(
                        div().id("agent-guidance").flex_none().h(px(68.)).child(
                            Textarea::new(&self.guidance)
                                .aria_label(tr!("v3-agent-guidance"))
                                .h_full(),
                        ),
                    )
            })
            .child(div().h(px(1.)).bg(rgb(0xdfe6e3)).flex_none())
            .child(self.role_fields(Role::Processor, cx))
            .child(hint(match self.processor.provider {
                Provider::Codex => tr!("v3-agent-codex"),
                Provider::Claude => tr!("v3-agent-claude"),
                Provider::OpenRouter => tr!("v3-agent-openrouter"),
            }))
            .when(
                self.use_front
                    && self.front.provider == Provider::OpenRouter
                    && self.processor.provider != Provider::OpenRouter,
                |panel| panel.child(hint(tr!("v3-agent-openrouter"))),
            )
            .when(self.git_available || self.workers > 0, |panel| {
                panel.child(
                    v_flex()
                        .gap_1()
                        .child(div().font_semibold().child(tr!("v3-agent-workers")))
                        .child(workers),
                )
            })
            .when(self.workers > 0, |panel| {
                panel
                    .child(hint(tr!("v3-agent-required")))
                    .child(hint(tr!("v3-agent-merge")))
                    .child(self.candidate_fields(cx))
                    .child(hint(tr!("v3-agent-routing")))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("agent-economy")
                                    .label(tr!("v3-agent-economy"))
                                    .when(self.economy, |b| b.primary())
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.economy = !s.economy;
                                        s.error.clear();
                                        cx.notify();
                                    })),
                            )
                            .child(hint(tr!("v3-agent-economy-help")).flex_1().min_w_0()),
                    )
                    .child(div().h(px(1.)).bg(rgb(0xdfe6e3)).flex_none())
                    .child(self.role_fields(Role::Reviewer, cx))
                    .child(hint(tr!("v3-agent-reviewer-help")))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("agent-verify")
                                    .label(if self.verify {
                                        tr!("v3-agent-verify-on")
                                    } else {
                                        tr!("v3-agent-verify-off")
                                    })
                                    .when(self.verify, |b| b.primary())
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.verify = !s.verify;
                                        s.error.clear();
                                        cx.notify();
                                    })),
                            )
                            .child(hint(tr!("v3-agent-verify-help")).flex_1().min_w_0()),
                    )
                    .child(div().h(px(1.)).bg(rgb(0xdfe6e3)).flex_none())
                    .child(div().font_semibold().child(tr!("v3-agent-tools")))
                    .child(tools)
                    .child(hint(tr!("v3-agent-tools-help")))
                    .when(self.tools.iter().any(|id| id == "tests"), |panel| {
                        panel.child(hint(tr!("v3-agent-tool-tests-help")))
                    })
            })
            .when(
                (self.use_front || self.processor.provider != Provider::Codex) && self.workers == 0,
                |panel| panel.child(hint(tr!("v3-agent-text-only"))),
            )
            .when(
                self.use_front || self.processor.provider != Provider::Codex || self.workers > 0,
                |panel| {
                    panel.child(
                        div()
                            .bg(rgb(0xeff6f4))
                            .rounded_md()
                            .p_2()
                            .child(hint(tr!("v3-agent-sharing"))),
                    )
                },
            );
        v_flex()
            .gap_2()
            .child(
                v_flex()
                    .id("agent-fields")
                    .max_h((w.viewport_size().height - px(226.)).max(px(150.)))
                    .overflow_y_scroll()
                    .child(fields),
            )
            .when(!self.error.is_empty(), |panel| {
                panel.child(
                    div()
                        .whitespace_normal()
                        .text_color(rgb(0xa2372b))
                        .child(self.error.clone()),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .when(self.can_reset, |row| {
                        row.child(
                            Button::new("agent-reset")
                                .ghost()
                                .label(if self.file.is_some() {
                                    tr!("v3-agent-inherit")
                                } else {
                                    tr!("v3-agent-reset")
                                })
                                .on_click(cx.listener(|s, _, w, cx| s.save(true, w, cx))),
                        )
                    })
                    .when(!self.can_reset && self.file.is_some(), |row| {
                        row.child(hint(tr!("v3-agent-inheriting")))
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("agent-cancel")
                            .label(tr!("v3-cancel"))
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("agent-save")
                            .disabled(too_long)
                            .primary()
                            .label(if self.file.is_some() {
                                tr!("v3-agent-save")
                            } else {
                                tr!("v3-agent-save-common")
                            })
                            .on_click(cx.listener(|s, _, w, cx| s.save(false, w, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_choices_skip_default_and_cross_provider_ids() {
        let catalog =
            ["worker", "claude:sonnet", "openrouter:org/model", ""].map(|model| ModelOption {
                model: model.into(),
                label: String::new(),
                is_default: false,
                ultrafast: false,
                modalities: vec![],
                upgrade: None,
                efforts: vec![],
                supports_fast: false,
            });
        assert_eq!(
            Panel::model_choices(&catalog, Provider::Codex, false),
            vec![("worker".to_owned(), "worker".to_owned())]
        );
        assert!(Panel::model_choices(&catalog, Provider::Codex, true)[0]
            .0
            .is_empty());
        let aliases = Panel::model_choices(&catalog, Provider::Claude, false);
        assert_eq!(
            aliases
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>(),
            ["haiku", "sonnet", "opus"]
        );
    }

    #[test]
    fn provider_is_explicit_and_worker_candidates_are_opt_in() -> Result<()> {
        for (provider, id, wire) in [
            (Provider::Codex, "", ""),
            (Provider::Codex, "custom", "custom"),
            (Provider::Claude, "sonnet", "claude:sonnet"),
            (
                Provider::OpenRouter,
                "org/model:free",
                "openrouter:org/model:free",
            ),
        ] {
            assert_eq!(provider.model(id)?, wire);
            assert_eq!(Provider::split(wire), (provider, id));
            let mut run = AgentRun {
                model: wire.to_owned(),
                ..Default::default()
            };
            assert_eq!(run.dedicated(), provider != Provider::Codex);
            run.workers = 1;
            assert!(run.dedicated());
        }
        assert!(Provider::Codex.model("claude:sonnet").is_err());
        assert!(Provider::Codex.model(" openrouter:org/model ").is_err());
        let names = "claude:haiku, openrouter:org/model,  custom";
        assert!(candidate_ids(names, 0).is_empty());
        assert_eq!(
            candidate_ids(names, 3),
            ["claude:haiku", "openrouter:org/model", "custom"]
        );
        Ok(())
    }

    #[test]
    fn turn_display_uses_actual_model_then_pinned_selection() {
        let mut turn = Turn {
            agents: Some(AgentRun {
                model: "claude:sonnet".to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(provider(turn_model(&turn)), "Claude");
        assert_eq!(model_name(&turn), "sonnet");
        turn.model = "openrouter:org/model".to_owned();
        assert_eq!(provider(turn_model(&turn)), "OpenRouter");
        assert_eq!(model_name(&turn), "org/model");
    }

    #[test]
    fn direct_responses_do_not_credit_unused_processors() {
        let mut turn = Turn {
            agents: Some(AgentRun {
                front: "claude:sonnet".into(),
                model: "default-processor".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(turn.agents.as_ref().unwrap().dedicated());
        assert_eq!(provider(turn_model(&turn)), "Claude");
        assert!(processors(&turn).is_none());
        for model in ["codex-a", "openrouter:org/b", "codex-a"] {
            turn.tasks.push(fuzukue_v3::Worker {
                task: "Review".into(),
                model: model.to_owned(),
                ..Default::default()
            });
        }
        assert!(processors(&turn)
            .unwrap()
            .ends_with("codex-a, openrouter:org/b"));
    }
}
