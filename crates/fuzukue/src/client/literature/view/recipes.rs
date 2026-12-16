//! A recipe runs against published local indexes. Opening a result never runs the recipe.
mod advice;
use super::*;
use gpui_kit::base::Disableable as _;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const TEMPLATES: [(&str, &str); 3] = [
    ("review", "literature-recipe-review"),
    ("trace", "literature-recipe-trace"),
    ("reading", "literature-recipe-reading"),
];

#[derive(Deserialize)]
struct Step {
    id: String,
    depends_on: Vec<String>,
    state: String,
    unresolved: usize,
    count: usize,
}
#[derive(Deserialize)]
struct Item {
    key: String,
    title: String,
}
#[derive(Deserialize)]
struct Pending {
    id: String,
    task: String,
    candidates: Vec<Item>,
    basis: String,
    #[serde(skip)]
    selected: HashSet<String>,
}
#[derive(Deserialize)]
struct Revisions {
    main: String,
}
#[derive(Deserialize)]
struct Difference {
    added: Vec<String>,
    removed: Vec<String>,
    changed: Vec<String>,
    unchanged: usize,
}
#[derive(Deserialize)]
struct Plan {
    revisions: Revisions,
    since: Option<String>,
    diff: Option<Difference>,
    confirmation: Option<String>,
    limit: usize,
    over_limit: bool,
    blocked: bool,
    pending: Vec<Pending>,
    steps: Vec<Step>,
    items: Vec<Item>,
}
#[derive(Deserialize)]
struct Run {
    path: String,
    count: usize,
    confirmation: String,
}

enum Action {
    List,
    New(String, &'static str),
    Plan(String, Option<String>),
    Save(String, String, Option<String>),
    Decide {
        name: String,
        step: String,
        basis: String,
        keep: Vec<String>,
    },
    History(String),
}

enum Reply {
    List(Vec<String>),
    Created(String),
    Plan(Plan),
    Saved(String),
    History(Vec<Run>),
}

fn valid_name(name: &str) -> bool {
    name.len() <= 48
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
}

fn collection(name: &str, token: &str, path: &str) -> bool {
    valid_name(name)
        && token.len() == 64
        && token.bytes().all(|b| b.is_ascii_hexdigit())
        && path == format!("collections/{name}/{token}.md")
}

async fn local_corpus(address: SocketAddr, locator: DocumentLocator) -> Result<PathBuf> {
    let file = resolve(address, locator).await?;
    let path = file.locator.relative_path;
    let answer = crate::wire::command(
        address,
        &Request::ResolveEnvironmentPath {
            toryo_id: file.locator.toryo_id,
            path,
        },
    )
    .await?;
    let Response::EnvironmentPath {
        local_path: Some(path),
    } = answer
    else {
        anyhow::bail!("This literature corpus is on another host")
    };
    let config = Path::new(&path);
    ensure!(
        config.is_absolute() && config.file_name().is_some_and(|n| n == "harness.toml"),
        "Invalid corpus path"
    );
    Ok(config
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Missing corpus root"))?
        .to_owned())
}

fn run(root: PathBuf, action: Action, extra: &str, query: &str) -> Result<Reply> {
    let binary = std::env::current_exe()?.with_file_name(if cfg!(windows) {
        "fuzukue-server.exe"
    } else {
        "fuzukue-server"
    });
    ensure!(binary.is_file(), "Missing bundled fuzukue-server");
    let mut cmd = Command::new(binary);
    cmd.args(["research-harness", "literature", "--root"])
        .arg(&root)
        .arg("workflow")
        .stdin(Stdio::null());
    match &action {
        Action::List => cmd.arg("list"),
        Action::New(name, template) => cmd.args(["init", name, "--template", template]),
        Action::Plan(name, _) => cmd.args(["plan", name]),
        Action::History(name) => cmd.args(["history", name]),
        Action::Save(name, token, _) => cmd.args(["save", name, "--confirm", token]),
        Action::Decide {
            name,
            step,
            basis,
            keep,
        } => {
            cmd.args(["decide", name, step, "--basis", basis]);
            if keep.is_empty() {
                cmd.arg("--none")
            } else {
                ensure!(keep.iter().all(|k| !k.contains(',')), "Ambiguous selection");
                cmd.arg("--keep").arg(keep.join(","))
            }
        }
    };
    if let Action::Plan(_, Some(since)) | Action::Save(_, _, Some(since)) = &action {
        cmd.args(["--since", since]);
    }
    let scoped = matches!(
        action,
        Action::Plan(..) | Action::Save(..) | Action::Decide { .. }
    );
    if scoped && !query.is_empty() {
        ensure!(
            !query.starts_with('-') && !query.chars().any(char::is_control),
            "Invalid workflow query"
        );
        cmd.args(["--query", query]);
    }
    if scoped && !extra.trim().is_empty() {
        for field in extra.split(',').map(str::trim) {
            let Some((alias, dir)) = field.split_once('=') else {
                anyhow::bail!("Expected alias=Sibling");
            };
            ensure!(
                valid_name(alias) && super::super::relative(dir) && !dir.contains('/'),
                "Expected alias=Sibling"
            );
            cmd.args(["--also", field]);
        }
    }
    let output = cmd.output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
            .chars()
            .take(600)
            .collect::<String>()
    );
    #[derive(Deserialize)]
    struct List {
        workflows: Vec<String>,
    }
    #[derive(Deserialize)]
    struct History {
        runs: Vec<Run>,
    }
    #[derive(Deserialize)]
    struct File {
        path: String,
    }
    let bytes = &output.stdout;
    Ok(match action {
        Action::List => {
            let List { workflows } = serde_json::from_slice(bytes)?;
            ensure!(
                workflows.iter().all(|s| valid_name(s)),
                "Invalid workflow name"
            );
            Reply::List(workflows)
        }
        Action::New(name, _) => {
            let File { path } = serde_json::from_slice(bytes)?;
            ensure!(
                path == format!("workflows/{name}.toml"),
                "Unexpected recipe path"
            );
            Reply::Created(name)
        }
        Action::Plan(..) => Reply::Plan(serde_json::from_slice(bytes)?),
        // Recompute from the persisted decision before enabling any further action.
        Action::Decide { name, .. } => return run(root, Action::Plan(name, None), extra, query),
        Action::Save(name, token, _) => {
            let File { path } = serde_json::from_slice(bytes)?;
            ensure!(
                collection(&name, &token, &path),
                "Unexpected collection path"
            );
            Reply::Saved(path)
        }
        Action::History(name) => {
            let History { runs } = serde_json::from_slice(bytes)?;
            ensure!(
                runs.iter()
                    .all(|r| collection(&name, &r.confirmation, &r.path)),
                "Invalid workflow history"
            );
            Reply::History(runs)
        }
    })
}

pub(super) struct Recipes {
    pub(super) visible: bool,
    name: Entity<InputState>,
    extra: Entity<InputState>,
    query: Entity<InputState>,
    template: usize,
    choices: Vec<String>,
    selection: Option<String>,
    task: Option<Task<()>>,
    error: Option<String>,
    history: Option<Vec<Run>>,
    plan: Option<Plan>,
    saved: Option<String>,
    preview_advice: bool,
    advised: bool,
}

impl Recipes {
    pub(super) fn new(locale: Locale, window: &mut Window, cx: &mut Context<Literature>) -> Self {
        let name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale.text("literature-recipe-name"))
        });
        let extra = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale.text("literature-recipe-extra"))
        });
        let query = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale.text("literature-recipe-query"))
        });
        for input in [&extra, &query] {
            cx.subscribe(input, |this, _, e, cx| {
                if matches!(e, InputEvent::Change) {
                    this.recipes.clear_results();
                    cx.notify();
                }
            })
            .detach();
        }
        cx.subscribe(&name, |_, _, e, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            visible: false,
            name,
            extra,
            query,
            template: 0,
            choices: vec![],
            selection: None,
            task: None,
            error: None,
            history: None,
            plan: None,
            saved: None,
            preview_advice: false,
            advised: false,
        }
    }
    pub(super) fn busy(&self) -> bool {
        self.task.is_some()
    }
    fn clear_results(&mut self) {
        self.preview_advice = false;
        self.advised = false;
        self.plan = None;
        self.history = None;
        self.saved = None;
        self.error = None;
    }
    pub(super) fn reset(&mut self) {
        self.visible = false;
        self.clear_results();
    }
}

impl Literature {
    fn recipes_local(&self) -> bool {
        self.file.locator.root_id == ENVIRONMENT_DOCUMENT_ROOT
            && self.address.ip().is_loopback()
            && crate::remote_enrollment::configured().is_none()
    }

    pub(super) fn recipe_toggle(&self, cx: &Context<Self>) -> Option<Button> {
        (self.recipes_local() && matches!(self.manifest, Load::Ready(_))).then(|| {
            self.button("literature-workflows", "literature-recipes")
                .selected(self.recipes.visible)
                .disabled(self.recipes.busy())
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.recipes.busy() {
                        return;
                    }
                    this.recipes.visible = !this.recipes.visible;
                    if this.recipes.visible {
                        this.reference_task = None;
                        this.reference_failed = false;
                        let search = this.input.read(cx).value().to_string();
                        if !search.is_empty() && this.recipes.query.read(cx).value().is_empty() {
                            this.recipes
                                .query
                                .update(cx, |query, cx| query.set_value(search, window, cx));
                        }
                        this.recipe_action(Action::List, cx);
                    }
                    cx.notify();
                }))
        })
    }

    fn recipe_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if !self.recipes_local()
            || !self.recipes.visible
            || self.recipes.busy()
            || !self.is_active(cx)
        {
            return;
        }
        let Load::Ready((location, index)) = &self.manifest else {
            return;
        };
        let config = location.at(&format!("{}/harness.toml", location.project));
        let generation = index.generation.clone();
        let address = self.address;
        let extra = self.recipes.extra.read(cx).value().to_string();
        let query = self.recipes.query.read(cx).value().trim().to_owned();
        if !matches!(action, Action::Save(..)) {
            self.recipes.clear_results();
        }
        self.recipes.error = None;
        self.recipes.task = Some(cx.spawn(async move |view, cx| {
            let result = async {
                let root = timely(local_corpus(address, config)).await?;
                ensure!(
                    view.update(cx, |this, cx| this.is_active(cx)
                        && this.recipes.visible
                        && this.recipes_local())?,
                    "Workflow tab changed"
                );
                smol::unblock(move || run(root, action, &extra, &query)).await
            }
            .await;
            let _ = view.update(cx, |this, cx| {
                let r = &mut this.recipes;
                r.task = None;
                match result {
                    Ok(Reply::List(names)) => {
                        r.choices = names;
                        if !r.selection.as_ref().is_some_and(|s| r.choices.contains(s)) {
                            r.selection = r.choices.first().cloned();
                        }
                    }
                    Ok(Reply::Created(name)) => {
                        if !r.choices.contains(&name) {
                            r.choices.push(name.clone());
                            r.choices.sort();
                        }
                        r.selection = Some(name);
                    }
                    Ok(Reply::Plan(plan)) if plan.revisions.main == generation => {
                        r.plan = Some(plan)
                    }
                    Ok(Reply::Plan(_)) => {
                        r.error = Some(this.locale.text("literature-recipe-stale").into())
                    }
                    Ok(Reply::Saved(path)) => r.saved = Some(path),
                    Ok(Reply::History(runs)) => r.history = Some(runs),
                    Err(e) => {
                        r.plan = None;
                        r.error = Some(format!("{e:#}"));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn recipe_document(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.recipes.busy()
            || !self.recipes.visible
            || !self.recipes_local()
            || !super::super::relative(path)
        {
            return;
        }
        let Load::Ready((loc, _)) = &self.manifest else {
            return;
        };
        let locator = loc.at(&format!("{}/{path}", loc.project));
        let address = self.address;
        self.reference_failed = false;
        self.reference_task = Some(cx.spawn_in(window, async move |view, cx| {
            let reply = timely(resolve(address, locator)).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.reference_task = None;
                match reply {
                    Ok(file) if this.recipes.visible => {
                        let _ = this.client.update(cx, |client, cx| {
                            if client.literature_is_active(&this.file.id) {
                                client.open_document_id(file.id, window, cx);
                            }
                        });
                    }
                    Ok(_) => {}
                    Err(_) => this.reference_failed = true,
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn recipe_panel(&self, index: &Manifest, cx: &Context<Self>) -> AnyElement {
        let r = &self.recipes;
        let locale = self.locale;
        let busy = r.busy();
        let proposed = r.name.read(cx).value().trim().to_owned();
        let muted = cx.theme().muted_foreground;
        let box_style = || {
            v_flex()
                .gap_2()
                .p_3()
                .min_w_0()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
        };
        let create = box_style()
            .child(
                div()
                    .font_semibold()
                    .child(locale.text("literature-recipe-create")),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .children(TEMPLATES.iter().enumerate().map(|(i, &(key, title))| {
                        self.button(format!("recipe-template-{key}"), title)
                            .selected(r.template == i)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.recipes.template = i;
                                cx.notify();
                            }))
                    })),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&r.name)
                                .id("recipe-name")
                                .disabled(busy)
                                .aria_label(locale.text("literature-recipe-name")),
                        ),
                    )
                    .child(
                        touch_button("recipe-create")
                            .label(locale.text("literature-recipe-init"))
                            .disabled(
                                busy || !valid_name(&proposed) || r.choices.contains(&proposed),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.recipe_action(
                                    Action::New(
                                        proposed.clone(),
                                        TEMPLATES[this.recipes.template].0,
                                    ),
                                    cx,
                                );
                            })),
                    ),
            );
        let mut panel = v_flex()
            .id("literature-recipe-panel")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .p_3()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(locale.text("literature-recipe-hint")),
            )
            .child(create);
        if busy {
            panel = panel.child(self.status("recipe-busy", "literature-recipe-busy", cx));
        }
        if let Some(error) = &r.error {
            panel = panel.child(div().id("recipe-error").text_sm().child(error.clone()));
        }
        if self.reference_failed {
            panel = panel.child(self.status(
                "recipe-reference-error",
                "literature-reference-unavailable",
                cx,
            ));
        }
        let Some(name) = &r.selection else {
            return panel.into_any_element();
        };
        let toml = format!("workflows/{name}.toml");
        let preview = name.clone();
        let history = name.clone();
        panel = panel.child(
            box_style()
                .child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .child(
                            div()
                                .font_semibold()
                                .pr_2()
                                .child(self.count("literature-recipe-saved", r.choices.len())),
                        )
                        .children(r.choices.iter().enumerate().map(|(i, s)| {
                            let id = s.clone();
                            touch_button(("recipe-choice", i))
                                .ghost()
                                .label(s.clone())
                                .selected(name == s)
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.recipes.clear_results();
                                    this.recipes.selection = Some(id.clone());
                                    this.reference_task = None;
                                    cx.notify();
                                }))
                        })),
                )
                .child(
                    Input::new(&r.query)
                        .id("recipe-query")
                        .disabled(busy)
                        .aria_label(locale.text("literature-recipe-query")),
                )
                .child(
                    Input::new(&r.extra)
                        .id("recipe-extra")
                        .disabled(busy)
                        .aria_label(locale.text("literature-recipe-extra")),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            touch_button("recipe-preview")
                                .primary()
                                .label(locale.text("literature-recipe-plan"))
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.recipe_action(Action::Plan(preview.clone(), None), cx)
                                })),
                        )
                        .child(
                            self.button("recipe-edit", "literature-recipe-edit")
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.recipes.clear_results();
                                    this.recipe_document(&toml, window, cx)
                                })),
                        )
                        .child(
                            self.button("recipe-history", "literature-recipe-history")
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.recipe_action(Action::History(history.clone()), cx)
                                })),
                        ),
                ),
        );
        if let Some(runs) = &r.history {
            panel = panel
                .child(
                    div()
                        .id("recipe-runs")
                        .font_semibold()
                        .child(self.count("literature-recipe-history", runs.len())),
                )
                .children(runs.iter().enumerate().map(|(i, run)| {
                    let path = run.path.clone();
                    let prior = run.confirmation.clone();
                    let workflow = name.clone();
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .child(
                            touch_button(format!("recipe-run-{i}"))
                                .ghost()
                                .justify_start()
                                .label(format!(
                                    "{}…   ·   {}",
                                    &run.confirmation[..12],
                                    self.count("literature-recipe-result", run.count)
                                ))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.recipe_document(&path, window, cx)
                                })),
                        )
                        .child(
                            self.button(format!("recipe-diff-{i}"), "literature-recipe-compare")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.recipe_action(
                                        Action::Plan(workflow.clone(), Some(prior.clone())),
                                        cx,
                                    )
                                })),
                        )
                }));
        }
        let Some(plan) = &r.plan else {
            return panel.into_any_element();
        };
        let count = plan.steps.last().map_or(0, |s| s.count);
        let steps =
            h_flex()
                .id("recipe-steps")
                .flex_wrap()
                .gap_2()
                .children(plan.steps.iter().map(|s| {
                    let mut label = if s.depends_on.is_empty() {
                        s.id.clone()
                    } else {
                        format!("{} → {}", s.depends_on.join(" + "), s.id)
                    };
                    let state = match s.state.as_str() {
                        "skipped" => Some("literature-recipe-skipped"),
                        "waiting" | "pending" => Some("literature-recipe-blocked"),
                        "over_limit" => Some("literature-recipe-over"),
                        "resumed" => Some("literature-recipe-resumed"),
                        _ => None,
                    };
                    label.push_str(&format!("  ·  {}", s.count));
                    if let Some(key) = state {
                        label.push_str(&format!("  {}", locale.text(key)));
                    }
                    if s.unresolved > 0 {
                        label.push_str(&format!(
                            "  {}",
                            self.count("literature-recipe-missing", s.unresolved)
                        ));
                    }
                    div()
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .bg(cx.theme().muted)
                        .child(label)
                }));
        let mut bar = h_flex()
            .flex_wrap()
            .gap_2()
            .child(
                div()
                    .font_semibold()
                    .child(self.count("literature-recipe-result", count)),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(self.count("literature-recipe-limit", plan.limit)),
            );
        if plan.over_limit {
            bar = bar.child(locale.text("literature-recipe-over"));
        } else if plan.blocked {
            bar = bar.child(locale.text("literature-recipe-blocked"));
        } else if let Some(saved) = &r.saved {
            let saved = saved.clone();
            bar = bar.child(
                touch_button("recipe-open")
                    .primary()
                    .label(locale.text("literature-recipe-open"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.recipe_document(&saved, window, cx)
                    })),
            );
        } else {
            let selected = name.clone();
            let token = plan.confirmation.clone().unwrap_or_default();
            let since = plan.since.clone();
            bar = bar.child(
                touch_button("recipe-save")
                    .primary()
                    .label(locale.text("literature-recipe-save"))
                    .disabled(busy || token.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.recipes.selection.as_ref() == Some(&selected)
                            && this.recipes.plan.as_ref().is_some_and(|p| {
                                !p.blocked
                                    && !p.over_limit
                                    && !token.is_empty()
                                    && p.confirmation.as_ref() == Some(&token)
                            })
                        {
                            this.recipe_action(
                                Action::Save(selected.clone(), token.clone(), since.clone()),
                                cx,
                            )
                        }
                    })),
            );
        }
        let mut result = box_style().child(steps).child(bar);
        if let Some(diff) = &plan.diff {
            result = result.child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .id("recipe-diff")
                    .child(self.count("literature-recipe-added", diff.added.len()))
                    .child(self.count("literature-recipe-removed", diff.removed.len()))
                    .child(self.count("literature-recipe-changed", diff.changed.len()))
                    .child(self.count("literature-recipe-unchanged", diff.unchanged)),
            );
        }
        if !plan.pending.is_empty() && !plan.over_limit {
            result = result.child(self.recipe_advice(plan, cx));
        }
        for (i, pending) in plan.pending.iter().enumerate() {
            result = result.child(self.recipe_review(i, pending, cx));
        }
        for (i, item) in plan.items.iter().enumerate() {
            let row = h_flex()
                .gap_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .pt_1()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(item.title.clone()))
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .child(item.key.clone()),
                        ),
                );
            let ordinal = item.key.strip_prefix("main/").and_then(|id| {
                index
                    .evidence
                    .binary_search_by(|n| n.id.as_str().cmp(id))
                    .ok()
            });
            result = result.child(row.children(ordinal.map(|n| {
                self.button(format!("recipe-evidence-{i}"), "literature-evidence-title")
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.recipes.visible = false;
                        this.trace(n, cx);
                    }))
            })));
        }
        panel.child(result).into_any_element()
    }

    fn recipe_review(&self, i: usize, pending: &Pending, cx: &Context<Self>) -> AnyElement {
        let busy = self.recipes.busy();
        let mut page = v_flex()
            .gap_1()
            .min_w_0()
            .child(
                div()
                    .font_semibold()
                    .child(format!("{} · {}", pending.id, pending.task)),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.locale.text("literature-recipe-choice-hint")),
            );
        for (j, item) in pending.candidates.iter().enumerate() {
            let basis = pending.basis.clone();
            let key = item.key.clone();
            page = page.child(
                touch_button(format!("recipe-pick-{i}-{j}"))
                    .ghost()
                    .justify_start()
                    .selected(pending.selected.contains(&item.key))
                    .disabled(busy)
                    .label(format!("{} · {}", item.title, item.key))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.recipes.busy() {
                            return;
                        }
                        if let Some(gate) = this
                            .recipes
                            .plan
                            .as_mut()
                            .and_then(|p| p.pending.get_mut(i))
                            .filter(|g| g.basis == basis)
                        {
                            if !gate.selected.remove(&key) {
                                gate.selected.insert(key.clone());
                            }
                            cx.notify();
                        }
                    })),
            );
        }
        let basis = pending.basis.clone();
        let title = if pending.selected.is_empty() {
            self.locale.text("literature-recipe-skip").to_owned()
        } else {
            self.count("literature-recipe-keep", pending.selected.len())
        };
        page.child(
            h_flex().child(
                touch_button(format!("recipe-decide-{i}"))
                    .label(title)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let Some(gate) = this
                            .recipes
                            .plan
                            .as_ref()
                            .and_then(|p| p.pending.get(i))
                            .filter(|g| g.basis == basis)
                        else {
                            return;
                        };
                        let Some(name) = this.recipes.selection.clone() else {
                            return;
                        };
                        let keep = gate
                            .candidates
                            .iter()
                            .filter(|item| gate.selected.contains(&item.key))
                            .map(|item| item.key.clone())
                            .collect();
                        this.recipe_action(
                            Action::Decide {
                                name,
                                step: gate.id.clone(),
                                basis: basis.clone(),
                                keep,
                            },
                            cx,
                        )
                    })),
            ),
        )
        .into_any_element()
    }
}
