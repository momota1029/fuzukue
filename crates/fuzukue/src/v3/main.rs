//! fuzukue v3. GPUI owns the editors and the local application VM.
#![cfg_attr(windows, windows_subsystem = "windows")]

macro_rules! tr {
    ($key:literal) => {
        $crate::i18n::current().text($key)
    };
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {{
        let mut args = fuzukue_i18n::FluentArgs::new();
        $(args.set(stringify!($name), ($value).to_string());)+
        $crate::i18n::current().format($key, &args)
    }};
}

mod agents;
mod app_skills;
mod appearance;
mod catalog;
mod chat_input;
mod chat_start;
#[path = "../chat_ui.rs"]
#[allow(dead_code)]
mod chat_ui;
mod claude_import;
mod codex_import;
mod compared;
mod forge;
#[path = "../i18n.rs"]
#[allow(dead_code)]
mod i18n;
mod imports;
mod indent;
mod local_apps;
#[path = "../markdown_editor.rs"]
#[allow(dead_code)]
mod markdown_editor;
mod market;
mod materials;
#[path = "../math/render.rs"]
#[allow(dead_code, unused_imports)]
mod math_render;
mod roots;
mod rows;
#[allow(dead_code)]
mod sizes;
mod starter;
mod submission;
mod tabs;
#[cfg(test)]
#[path = "../test_app.rs"]
#[allow(dead_code)]
mod test_app;
#[cfg(all(test, target_os = "linux", feature = "headless-shot"))]
mod typing;
mod update;
mod uploads;

mod connections;
mod conversation;
mod desktop;
mod engine;
mod export;
mod file_dialog;
mod folder_copy;
mod language;
mod manuscripts;
use fuzukue_v3::merge;
mod models;
mod office;
mod paper;
mod permissions;
mod picture;
mod recall;
mod steer;
mod sync;
mod view;
mod waypoints;
mod workspace;
use anyhow::{bail, Context as _, Result};
use engine::{AppEngine, Frame, Node, Renderer};
use fuzukue_v3::{
    is_dialogue, is_draft, stamp, wire::Endpoint, Files, Known, Reply, Request, Thread, Turn,
    DIALOGUE,
};
use gpui_kit::{
    component::{
        input::{EditorState, InputEvent},
        Theme, ThemeMode,
    },
    prelude::*,
    px, size, Bounds, Context, Entity, Window, WindowBounds, WindowOptions,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    time::{Duration, Instant},
};
use workspace::Workspace;

#[derive(Clone)]
struct Settings {
    launch: connections::Launch,
    servers: file_dialog::Servers,
    endpoint: Endpoint,
    profile: PathBuf,
    app: Option<PathBuf>,
    file: String,
    local: bool,
    addr: SocketAddr,
}
struct Application {
    name: String,
    source: String,
    key: String,
    origin: Option<catalog::Origin>,
}
const STARTERS: [(&str, &str, &str); 4] = [
    ("studio", "v3-writing", include_str!("studio.yu")),
    ("reading", "v3-reading", include_str!("apps/reading.yu")),
    ("book", "v3-book", include_str!("apps/book.yu")),
    ("research", "v3-research", include_str!("apps/research.yu")),
];

impl Application {
    fn load(profile: &std::path::Path, path: &std::path::Path) -> Result<Self> {
        let source = std::fs::read_to_string(path)?;
        let name = path
            .file_stem()
            .context(tr!("v3-unknown-app"))?
            .to_string_lossy()
            .into_owned();
        let origin = catalog::origin(profile, path)?;
        let mut name = origin
            .as_ref()
            .map(|o| {
                o.file
                    .split('/')
                    .next_back()
                    .unwrap_or(&o.file)
                    .trim_end_matches(".yu")
                    .to_owned()
            })
            .unwrap_or_else(|| name.trim_start_matches("app-").to_owned());
        if origin.as_ref().is_some_and(|o| o.fork.is_some()) {
            name = format!("{name} · Fork");
        }
        Ok(Self {
            key: stamp(&source),
            name,
            source,
            origin,
        })
    }
}
fn main() -> Result<()> {
    if desktop::start()? {
        return Ok(());
    }
    roots::init();
    if let Ok(tag) = std::env::var("FUZUKUE_V3_LANGUAGE") {
        i18n::apply(&tag);
    }
    let mut args = std::env::args().skip(1);
    let mut addr = "127.0.0.1:39741".parse()?;
    let (mut tls, mut app, mut file, mut local) = (None, None, String::new(), false);
    let mut profile = dirs::data_local_dir()
        .context("profile directory")?
        .join("fuzukue-v3");
    let mut launch = connections::Launch::default();
    let mut explicit_profile = false;
    let mut names = Vec::new();
    let mut identities = Vec::new();
    let mut name = None;
    let mut fetch = None;
    let mut enable = None;
    while let Some(key) = args.next() {
        let mut arg = || {
            args.next()
                .with_context(|| format!("missing value for {key}"))
        };
        match key.as_str() {
            "--choose-chat" => {
                let status = arg()?;
                if explicit_profile {
                    if let Some(choice) = connections::remembered(&profile, &status) {
                        println!("FUZUKUE_CHAT={choice}");
                        return Ok(());
                    }
                }
                return chat_start::choose(&status);
            }
            "--remember-start" => launch.choice = Some(arg()?),
            "--wsl-dir" => launch.wsl = Some(PathBuf::from(arg()?)),
            "--github-login" => {
                let result = std::process::Command::new(forge::cli_path())
                    .args(["auth", "login", "--hostname", "github.com", "--web"])
                    .status()?;
                if !result.success() {
                    bail!("GitHub login failed")
                }
                return Ok(());
            }
            "--name" => name = Some(arg()?),
            "--server" => names.push(arg()?),
            "--server-tls" => identities.push(arg()?),
            "--connect" => addr = arg()?.parse()?,
            "--tls" => tls = Some(PathBuf::from(arg()?)),
            "--local" => local = true,
            "--file" => file = arg()?,
            "--app" => app = Some(PathBuf::from(arg()?)),
            "--profile" => {
                profile = arg()?.into();
                explicit_profile = true;
            }
            "--fetch" => fetch = Some(arg()?),
            "--enable" => enable = Some((arg()?, arg()?)),
            _ => bail!(concat!(
                "fuzukue-v3-client [--connect IP:PORT] [--tls DIR] [--profile DIR] ",
                "[--name NAME] [--server NAME=IP:PORT] [--server-tls NAME=DIR] ",
                "[--local] [--file NAME] [--app PATH] [--github-login] ",
                "[--fetch OWNER/REPO | --enable OWNER/REPO FILE]"
            )),
        }
    }
    std::fs::create_dir_all(&profile)?;
    if let Some(slug) = fetch {
        for f in catalog::fetch(&profile, &slug)? {
            println!("{f}")
        }
        return Ok(());
    }
    if let Some((slug, path)) = enable {
        println!("{}", catalog::enable(&profile, &slug, &path)?.display());
        return Ok(());
    }
    let endpoint = Endpoint::new(addr, tls.as_deref())?;
    let servers = manuscripts::servers(name, endpoint.clone(), names, identities)?;
    let config = Settings {
        launch,
        servers,
        endpoint,
        profile,
        app,
        file,
        local,
        addr,
    };
    // Some local launchers stop the server as soon as this process exits.
    // Keep its private pipe alive after the last window closes.
    let launched = roots::key(&config.endpoint).map(|key| (config.endpoint.clone(), key));
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            math_render::init(cx);
            cx.set_quit_mode(gpui_kit::QuitMode::LastWindowClosed);
            open_desk(config, cx).expect("open v3 window");
        });
    if let Some((endpoint, key)) = launched {
        roots::drain(&endpoint, key);
    }
    Ok(())
}

fn open_desk(config: Settings, cx: &mut gpui_kit::App) -> Result<()> {
    let bounds = Bounds::centered(None, size(px(1360.), px(866.)), cx);
    gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_decorations: Some(gpui_kit::WindowDecorations::Client),
            ..gpui_kit::component::TitleBar::window_options()
        },
        cx,
        move |window, cx| {
            window.set_window_title(&format!(
                "fuzukue  /  {}",
                config.servers.items[config.servers.current].0
            ));
            Theme::change(ThemeMode::Light, Some(window), cx);
            cx.new(|cx| Workspace::new(config, window, cx))
        },
    )?;
    Ok(())
}

type Input = Entity<EditorState>;
type Cx<'a> = Context<'a, Desk>;
struct Review {
    checkout: Option<PathBuf>,
    skill: Option<(fuzukue_v3::skills::Skill, String)>,
    id: String,
    source: Input,
    diff: Option<submission::Change>,
    full: bool,
    manuscript: Option<String>,
}
struct Desk {
    workspace: gpui_kit::WeakEntity<Workspace>,
    foreground: bool,
    method_open: bool,
    method: view::Method,
    servers: file_dialog::Servers,
    live: live_tabs::LiveTabs,
    tabs: tabs::Tabs,
    config: Settings,
    apps: Vec<Application>,
    active: usize,
    apps_open: bool,
    more_panels: bool,
    layout: view::Layout,
    comments: view::Comments,
    threads: Vec<Thread>,
    last_thread: String,
    rename: Option<(String, Input)>,
    file: String,
    known: Known,
    base: String,
    previous_source: Option<String>,
    saved_text: compared::Compared,
    inputs: Files,
    chat: Vec<Turn>,
    sent_turn: Option<String>,
    // None indicates a server without per-app transcripts.
    previous: Option<bool>,
    archive: Option<(Vec<Turn>, Vec<fuzukue_v3::InboxItem>)>,
    tree: view::Tree,
    uploads: uploads::Shelf,
    demo: bool,
    source: Input,
    language: language::Support,
    prompt: Entity<gpui_kit::component::input::TextareaState>,
    market: Option<Entity<market::Market>>,
    submission: Option<Entity<submission::Submission>>,
    github: starter::Panel,
    memory_status: String,
    recall: Option<(PathBuf, Entity<recall::Recall>)>,
    paper: Entity<paper::Paper>,
    navigator: view::Navigator,
    app_inputs: HashMap<String, Input>,
    frame: Frame,
    app_state: Vec<String>,
    vm: Option<AppEngine>,
    resume: bool,
    app_event: Option<Value>,
    render: Option<Renderer>,
    editor_options: view::EditorOptions,
    tex: view::TexState,
    source_jump: Option<view::SourceJump>,
    source_press: Option<(gpui_kit::Point<gpui_kit::Pixels>, (usize, usize, bool))>,
    source_pulse: Option<(Instant, usize)>,
    math_review: Option<(usize, usize, std::ops::Range<usize>)>,
    redraw: bool,
    draw_id: u64,
    page: usize,
    pages: usize,
    sheet: (f32, f32),
    remote: bool,
    panes: view::Panes,
    article: Option<view::Article>,
    chatting: bool,
    permissions: permissions::Choices,
    automatic_turns: std::collections::HashSet<String>,
    settings: bool,
    appearance: appearance::Style,
    style_open: bool,
    models: Option<Entity<models::Panel>>,
    office: office::Office,
    materials: Entity<materials::Materials>,
    attachments: HashMap<(String, usize), Entity<materials::Materials>>,
    last_app: usize,
    inbox: String,
    guide: fuzukue_v3::guide::Topic,
    insert_open: bool,
    composition_open: bool,
    reading_more: bool,
    research_more: bool,
    journal: bool,
    review: Option<Review>,
    task: Option<view::TaskReview>,
    dev_changes: Option<view::Changes>,
    library: Option<view::Library>,
    migration: Option<view::Migration>,
    writing_cards: Option<view::WritingCards>,
    references: HashMap<String, Vec<String>>,
    drafts: HashMap<String, String>,
    last_list: Instant,
    last_app_check: Instant,
    checking_apps: bool,
    local_apps_dir: Option<PathBuf>,
    next_sync: Instant,
    editing: Instant,
    sync_busy: bool,
    online: bool,
    status: String,
    layout_error: Option<view::PaperError>,
    app_error: String,
    supplements: HashMap<String, steer::Pending>,
    pending: Option<sync::Operation>,
    sending: bool,
    exporting: bool,
    unconfirmed: Option<String>,
    app_reply: Option<sync::AppReply>,
    retry_preview: Option<Instant>,
    conflicts: Vec<merge::Merge>,
    handle: Option<fuzukue_v3::wire::Remote>,
}
fn input(window: &mut Window, cx: &mut Cx, value: &str) -> Input {
    cx.new(|cx| {
        EditorState::new(window, cx)
            .soft_wrap(true)
            .line_number(false)
            .default_value(value.to_string())
    })
}
fn text(e: &Input, cx: &Cx) -> String {
    e.read(cx).text().to_string()
}
fn replace(e: &Input, value: &str, w: &mut Window, cx: &mut Cx) {
    if e.read(cx).text() != value {
        e.update(cx, |state, cx| state.set_value(value.to_string(), w, cx));
    }
}
mod live_tabs;
impl Desk {
    fn new_source(w: &mut Window, cx: &mut Cx) -> Input {
        let source = input(w, cx, "");
        source.update(cx, |editor, _| editor.set_editing_rules(indent::rules()));
        let mut selected = None;
        cx.observe_in(&source, w, move |this, input, w, cx| {
            if this.source != input {
                return;
            }
            let editor = input.read(cx);
            let r = editor.selected_range();
            if this
                .math_review
                .as_ref()
                .is_some_and(|(_, _, old)| *old != r)
            {
                this.math_review = None;
            }
            let next = (!r.is_empty()).then(|| (r, editor.cursor(), editor.scroll_offset()));
            if selected != next {
                selected = next;
                cx.notify();
                // Cursor geometry is finalized during prepaint.
                if selected.is_some() {
                    cx.on_next_frame(w, |_, _, cx| cx.notify());
                }
            }
        })
        .detach();
        cx.subscribe_in(&source, w, |this, editor, event: &InputEvent, w, cx| {
            if this.source == *editor && matches!(event, InputEvent::Change) {
                this.sync_article(false, w, cx);
                this.tex.modified(this.dirty(cx));
                this.edited();
                cx.notify();
            }
        })
        .detach();
        source
    }
    fn new_paper(source: &Input, w: &mut Window, cx: &mut Cx) -> Entity<paper::Paper> {
        let paper = cx.new(|cx| paper::Paper::new(source.clone(), w, cx));
        cx.subscribe_in(&paper, w, |this, paper, event: &paper::Action, w, cx| {
            if this.paper != *paper {
                return;
            }
            match event.clone() {
                paper::Action::SourceAt => {
                    this.source_jump = None;
                    this.pulse_source(cx);
                }
                paper::Action::Objects => {}
                paper::Action::Comments => this.open_comments(cx),
                paper::Action::Scrolled => {
                    this.reading_scrolled();
                    this.peek_scroll();
                }
                paper::Action::Peek(i, at, over) => this.peek_hover(i, Some(at), over, w, cx),
                paper::Action::OpenSource => this.panes = view::Panes::Both,
                paper::Action::Drawing(range) => this.open_drawing(Some(range), w, cx),
                paper::Action::SwitchPage(i) => this.go_page(i, w, cx),
                paper::Action::Visible(i) => this.page = i,
                paper::Action::Alongside(site) => this.open_alongside(site, w, cx),
                paper::Action::Inspect(site, write) => this.inspect_reference(site, write, w, cx),
                paper::Action::FollowedLink => {
                    this.close_peek();
                    this.record_route(cx);
                    this.source_jump = None;
                    this.draw_nearby(w, cx);
                }
                paper::Action::Drop { path, x, y, at } => this.drop_image(path, (x, y), at, w, cx),
            }
            cx.notify();
        })
        .detach();
        paper
    }
    fn new(
        config: Settings,
        workspace: gpui_kit::WeakEntity<Workspace>,
        foreground: bool,
        appearance: appearance::Style,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Self {
        let servers = config.servers.clone();
        Self::bind_chat(w, cx);
        let source = Self::new_source(w, cx);
        let language = language::Support::new(&source, cx);
        let prompt = cx.new(|cx| chat_input::new(4, w, cx));
        cx.observe(&prompt, |_, _, cx| cx.notify()).detach();
        let paper = Self::new_paper(&source, w, cx);
        let mut apps: Vec<_> = STARTERS
            .iter()
            .map(|&(key, name, source)| Application {
                key: key.into(),
                name: i18n::current().text(name).into(),
                source: source.into(),
                origin: None,
            })
            .collect();
        let mut status = String::new();
        if let Err(e) = starter::restore(&config.profile, &mut apps) {
            status = tr!("v3-links-error", e = e);
        }
        let local_apps_dir = local_apps::selected(&config.profile);
        if let Some(root) = &local_apps_dir {
            for app in &mut apps {
                match app_skills::local_app(root, &app.key) {
                    Ok(Some(source)) => app.source = source,
                    Ok(None) => (),
                    Err(e) => status = e.to_string(),
                }
            }
        }
        for path in catalog::list(&config.profile)
            .unwrap_or_default()
            .into_iter()
            .chain(config.app.clone())
        {
            match Application::load(&config.profile, &path) {
                Ok(a) => apps.push(a),
                Err(e) => status = e.to_string(),
            }
        }
        let active = if config.app.is_some() {
            apps.len() - 1
        } else {
            0
        };
        // Inactive endpoints only list tabs. Start the local memory replica
        // when a tab on this server first enters the foreground.
        #[cfg(test)]
        let isolated = workspace.upgrade().is_none();
        #[cfg(not(test))]
        let isolated = false;
        let mut first_visit = true;
        cx.spawn_in(w, async move |entity, cx| loop {
            if isolated {
                break;
            }
            if entity
                .update_in(cx, |this, w, cx| {
                    if first_visit && this.foreground {
                        this.sync_memory(w, cx);
                        first_visit = false;
                    }
                    this.tick(w, cx);
                })
                .is_err()
            {
                break;
            }
            smol::Timer::after(Duration::from_millis(60)).await;
        })
        .detach();
        let materials = cx.new(|_| materials::Materials::new(servers.clone()));
        cx.observe(&materials, |_, _, cx| cx.notify()).detach();
        Self {
            workspace,
            foreground,
            method_open: false,
            method: Default::default(),
            servers,
            live: Default::default(),
            tabs: Default::default(),
            file: config.file.clone(),
            handle: Some(config.endpoint.connection()),
            render: Some(Renderer::new(config.endpoint.connection())),
            remote: !config.local
                && !(std::env::var_os("FUZUKUE_YUMARK_CANVAS")
                    .is_some_and(|p| PathBuf::from(p).is_file())
                    && std::env::var_os("YUMARK_FONTS").is_some_and(|p| PathBuf::from(p).is_dir())),
            appearance,
            style_open: false,
            layout: view::Layout::load(&config.profile),
            comments: view::Comments::default(),
            permissions: permissions::load(&config.profile),
            editor_options: view::EditorOptions::load(&config.profile),
            tex: Default::default(),
            source_jump: None,
            source_press: None,
            source_pulse: None,
            math_review: None,
            automatic_turns: Default::default(),
            config,
            apps,
            active,
            apps_open: false,
            more_panels: false,
            threads: vec![],
            last_thread: DIALOGUE.to_owned(),
            rename: None,
            known: Default::default(),
            base: String::new(),
            previous_source: None,
            saved_text: Default::default(),
            market: None,
            submission: None,
            github: Default::default(),
            memory_status: String::new(),
            recall: None,
            inputs: Default::default(),
            chat: vec![],
            sent_turn: None,
            previous: None,
            archive: None,
            tree: Default::default(),
            uploads: Default::default(),
            demo: true,
            source,
            language,
            prompt,
            paper,
            navigator: Default::default(),
            app_inputs: Default::default(),
            frame: Default::default(),
            app_state: vec![],
            vm: Some(Default::default()),
            resume: false,
            app_event: None,
            redraw: false,
            draw_id: 0,
            page: 0,
            pages: 0,
            sheet: (0., 0.),
            panes: view::Panes::Paper,
            article: None,
            chatting: false,
            settings: false,
            models: None,
            office: Default::default(),
            materials,
            attachments: Default::default(),
            last_app: active,
            inbox: "todo".into(),
            guide: Default::default(),
            insert_open: false,
            composition_open: false,
            reading_more: false,
            research_more: false,
            journal: false,
            review: None,
            task: None,
            dev_changes: None,
            library: None,
            migration: None,
            writing_cards: None,
            references: HashMap::new(),
            drafts: Default::default(),
            last_app_check: Instant::now() - Duration::from_secs(2),
            checking_apps: false,
            local_apps_dir,
            last_list: Instant::now() - Duration::from_secs(5),
            next_sync: Instant::now(),
            editing: Instant::now(),
            sync_busy: false,
            online: false,
            status,
            layout_error: None,
            app_error: String::new(),
            supplements: Default::default(),
            pending: None,
            sending: false,
            exporting: false,
            unconfirmed: None,
            app_reply: None,
            retry_preview: None,
            conflicts: vec![],
        }
    }
    fn sync_memory(&self, w: &Window, cx: &mut Cx) {
        let mut remote = self.config.endpoint.connection();
        let mut memory = self.config.profile.join("peers");
        cx.spawn_in(w, async move |entity, cx| loop {
            let (r, m, count) = smol::unblock(move || {
                let result = (|| -> Result<(PathBuf, usize)> {
                    let Reply::MemorySpace { key } = remote.call(Request::MemorySpace)? else {
                        bail!("missing memory space")
                    };
                    anyhow::ensure!(
                        key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()),
                        "invalid memory space"
                    );
                    let home = memory.join(key);
                    fuzukue_v3::replica::sync(&mut remote, &home)?;
                    let n = fuzukue_v3::memory::ids(&home)?.len();
                    Ok((home, n))
                })();
                (remote, memory, result)
            })
            .await;
            remote = r;
            if entity
                .update_in(cx, |s, w, cx| {
                    let current = match count {
                        Ok((home, n)) => {
                            if s.recall.as_ref().is_none_or(|(dir, _)| dir != &home) {
                                s.comments.bind_document(
                                    &s.config.profile,
                                    &home,
                                    &s.file,
                                    &s.room_key(),
                                    false,
                                );
                                let recall = cx.new(|cx| recall::Recall::new(home.clone(), w, cx));
                                cx.subscribe_in(
                                    &recall,
                                    w,
                                    |s, entity, q: &recall::Quote, w, cx| {
                                        if w.has_marked_text(cx)
                                            || !s.recall.as_ref().is_some_and(|(_, r)| {
                                                r.entity_id() == entity.entity_id()
                                            })
                                        {
                                            return;
                                        }
                                        s.settings = false;
                                        if is_dialogue(&s.file) {
                                            s.compose_request(&q.0, w, cx)
                                        } else if !s.file.is_empty() {
                                            s.comment_record(None, q.0.clone(), w, cx)
                                        }
                                    },
                                )
                                .detach();
                                s.recall = Some((home, recall));
                                cx.notify();
                            }
                            tr!("v3-memory-count", n = n)
                        }
                        Err(e) => {
                            eprintln!("memory sync: {e:#}");
                            tr!("v3-memory-offline").into()
                        }
                    };
                    if s.memory_status != current {
                        s.memory_status = current;
                        cx.notify()
                    }
                })
                .is_err()
            {
                break;
            }
            smol::Timer::after(Duration::from_secs(10)).await;
            memory = m;
        })
        .detach();
    }
    fn has_unsent_input(&self, cx: &gpui_kit::App) -> bool {
        self.unsaved_tab(cx).is_some()
            || self.paper.read(cx).composing()
            || self.prompt.read(cx).text().len() != 0
            || self.drafts.values().any(|draft| !draft.is_empty())
            || self.uploads.unsent()
            || self.office.unsent(cx)
            || self
                .supplements
                .values()
                .any(|pending| pending.error.is_none())
    }

    fn can_close(&mut self, cx: &mut Cx) -> bool {
        if self.reading_pending(cx) {
            self.show_reading_note(cx);
            return false;
        }
        if self.comments.pending(cx) {
            self.open_comments(cx);
            self.status = tr!("v3-save-note").into();
            cx.notify();
            return false;
        }
        if self.busy()
            || self.card_dirty(cx)
            || self.dirty(cx)
            || !self.conflicts.is_empty()
            || self.app_dirty(cx).is_some()
            || self.app_event.is_some()
            || self.vm.is_none()
        {
            self.status = tr!("v3-pending-changes").into();
            cx.notify();
            false
        } else {
            true
        }
    }
    fn busy(&self) -> bool {
        self.exporting
            || self.tex.writing
            || self.pending.is_some()
            || self.sending
            || self.unconfirmed.is_some()
            || self.app_reply.is_some()
    }
    fn edited(&mut self) {
        self.source_press = None;
        self.source_pulse = None;
        self.math_review = None;
        self.source_jump = None;
        self.editing = Instant::now();
        self.invalidate()
    }
    fn invalidate(&mut self) {
        self.retry_preview = None;
        self.redraw = true;
        self.draw_id += 1;
    }
    fn dirty(&self, cx: &Cx) -> bool {
        !self.known.source.is_empty()
            && !self
                .saved_text
                .matches(self.source.read(cx).text(), &self.base)
    }
    fn set_base(&mut self, source: String) {
        self.saved_text.clear();
        if source.is_empty() || self.base.is_empty() {
            self.previous_source = None;
        } else if source != self.base {
            self.previous_source = Some(std::mem::take(&mut self.base));
        }
        self.base = source;
    }
    fn room_key(&self) -> String {
        self.key_for(&self.file, self.active)
    }

    fn key_for(&self, file: &str, app: usize) -> String {
        if is_dialogue(file) {
            file.into()
        } else {
            format!("{}:{file}", self.apps[app].key)
        }
    }

    fn switch(&mut self, file: String, app: usize, w: &mut Window, cx: &mut Cx) {
        self.live.waiting = None;
        if (self.vm.is_none()
            || self.unconfirmed.is_some()
            || self.app_reply.is_some()
            || self.app_event.is_some()
            || self.app_dirty(cx).is_some())
            && self.online
            && !w.has_marked_text(cx)
            && !self.paper.read(cx).composing()
            && self.app_error.is_empty()
            && self.tabs.close_after_save.is_none()
            && !self.exporting
            && self.pending.is_none()
            && self.conflicts.is_empty()
        {
            self.live.waiting = Some((file, app));
            self.status = tr!("v3-saving").into();
            cx.notify();
            return;
        }
        if self.reading_pending(cx) {
            self.show_reading_note(cx);
            return;
        }
        if !self.live_tab() && self.comments.pending(cx) {
            self.open_comments(cx);
            self.status = tr!("v3-save-note").into();
            cx.notify();
            return;
        }
        if self.busy()
            || self.submission.is_some()
            || self.card_dirty(cx)
            || (!self.live_tab() && self.dirty(cx))
            || self.paper.read(cx).composing()
            || self.tabs.close_after_save.is_some()
            || self.vm.is_none()
            || self.app_event.is_some()
            || self.app_dirty(cx).is_some()
            || !self.conflicts.is_empty()
            || w.has_marked_text(cx)
        {
            self.status = tr!("v3-save-before-switch").into();
            cx.notify();
            return;
        }
        if self.file == file && self.active == app {
            self.chatting = false;
            self.leave_archive();
            self.tabs.show_history = false;
            self.apps_open = false;
            self.more_panels = false;
            self.library = None;
            self.migration = None;
            self.writing_cards = None;
            self.dev_changes = None;
            self.task = None;
            self.review = None;
            self.market = None;
            self.settings = false;
            if self.foreground {
                w.blur(cx);
            }
            cx.notify();
            return;
        }
        self.remember_reading(cx);
        let handoff = (file == self.file && self.live_tab()).then_some(self.page);
        self.park_tab(cx);
        let changed_app = self.active != app;
        self.drafts
            .insert(self.room_key(), self.prompt.read(cx).text().to_string());
        let prompt = self
            .drafts
            .remove(&self.key_for(&file, app))
            .unwrap_or_default();
        self.prompt.update(cx, |e, cx| e.set_value(prompt, w, cx));
        if !is_dialogue(&self.file) {
            self.last_app = self.active;
        }
        self.settings = false;
        self.chatting = false;
        self.research_more = false;
        // Keep unsent selections with the per-document prompt, including
        // handoffs from another app. Never attach them to a different file.
        if self.materials.read(cx).count() > 0 {
            self.attachments
                .insert((self.file.clone(), self.active), self.materials.clone());
        }
        self.materials = self
            .attachments
            .remove(&(file.clone(), app))
            .unwrap_or_else(|| {
                let shelf = cx.new(|_| materials::Materials::new(self.servers.clone()));
                cx.observe(&shelf, |_, _, cx| cx.notify()).detach();
                shelf
            });
        self.market = None;
        if self.foreground {
            w.blur(cx);
        }
        self.active = app;
        self.rename = None;
        let dialogue = is_dialogue(&file) && self.apps[app].key != "research";
        if dialogue {
            self.last_thread = file.clone();
        }
        self.tabs
            .activate(if dialogue { "" } else { &self.apps[app].key }, &file);
        self.archive = None;
        self.previous = None;
        self.comments = view::Comments::default();
        if let Some((home, _)) = &self.recall {
            self.comments.bind_document(
                &self.config.profile,
                home,
                &file,
                &self.key_for(&file, app),
                false,
            );
        }

        self.file = file;
        self.status.clear();
        self.apps_open = false;
        self.more_panels = false;
        self.insert_open = false;
        self.composition_open = false;
        self.known = Default::default();
        self.article = None;
        self.tex = Default::default();
        self.frame = Default::default();
        self.app_inputs.clear();
        self.app_state.clear();
        self.set_base(String::new());
        self.chat.clear();
        self.sent_turn = None;
        self.uploads.switch();
        self.inputs.clear();
        if !changed_app
            && self.inbox == "@tree"
            && !is_dialogue(&self.file)
            && !is_draft(&self.file)
            && !self.file.is_empty()
        {
            self.select_panel("@tree", cx);
        } else {
            self.inbox = match self.apps[self.active].key.as_str() {
                _ if is_dialogue(&self.file) => "@files",
                "reading" => "materials",
                "book" => "chapters",
                "research" => "materials",
                _ => "todo",
            }
            .into();
        }
        self.library = None;
        self.migration = None;
        self.writing_cards = None;
        self.dev_changes = None;
        self.task = None;
        self.review = None;
        self.resume = false;
        self.app_error.clear();
        self.layout_error = None;
        self.retry_preview = None;
        self.page = handoff.unwrap_or(0);
        self.pages = 0;
        self.source_jump = None;
        self.draw_id += 1;
        self.redraw = false;
        self.mount_tab(w, cx);
        if self.research() {
            self.chatting = true;
            if self.foreground {
                self.prompt.update(cx, |input, cx| input.focus(w, cx));
            }
        }
        self.next_sync = Instant::now();
        cx.notify();
    }
    fn research(&self) -> bool {
        self.apps[self.active].key == "research"
            && !self.file.is_empty()
            && !is_dialogue(&self.file)
    }
    fn select_app(&mut self, app: usize, w: &mut Window, cx: &mut Cx) {
        let file = self
            .tabs
            .last(&self.apps[app].key)
            .map(|(_, file)| file.clone())
            .unwrap_or_default();
        self.switch(file, app, w, cx);
    }
    fn schedule(&mut self, op: sync::Operation, cx: &mut Cx) {
        // An autosave may still be in flight when the user presses Send.
        let can_submit = matches!(op, sync::Operation::Ask { .. })
            && self.pending.is_none()
            && (!self.sending || self.unconfirmed.is_some());
        if can_submit || !self.busy() {
            self.pending = Some(op);
            self.next_sync = Instant::now();
            self.status.clear();
            cx.notify()
        } else {
            self.status = tr!("v3-busy").into();
            cx.notify()
        }
    }
    fn leave_archive(&mut self) {
        if self.archive.take().is_some() {
            self.uploads.close_preview();
        }
    }
    fn show_proposal(&mut self, id: String, index: Option<usize>, w: &mut Window, cx: &mut Cx) {
        if let Some(index) = index {
            self.inspect_task(id, index, w, cx);
            return;
        }
        self.schedule(sync::Operation::Proposal(id), cx);
    }
    fn acquire(&mut self, w: &mut Window, cx: &mut Cx) {
        let form = cx.new(|cx| market::Market::new(self.config.profile.clone(), w, cx));
        cx.subscribe_in(&form, w, |this, _, event: &market::Event, w, cx| {
            this.market = None;
            if let market::Event::Enabled(path) = event {
                match Application::load(&this.config.profile, path) {
                    Ok(app) => {
                        let i = this
                            .apps
                            .iter()
                            .position(|a| a.key == app.key && a.origin == app.origin)
                            .unwrap_or_else(|| {
                                this.apps.push(app);
                                this.apps.len() - 1
                            });
                        this.select_app(i, w, cx);
                    }
                    Err(e) => this.status = e.to_string(),
                }
            }
            cx.notify();
        })
        .detach();
        self.apps_open = false;
        self.more_panels = false;
        self.market = Some(form);
    }
    fn submit(&mut self, pr: bool, w: &mut Window, cx: &mut Cx) {
        if pr {
            if let Some(Review {
                skill: Some((key, base)),
                source,
                ..
            }) = &self.review
            {
                let Some(mut origin) = self.apps[0].origin.clone() else {
                    return;
                };
                let Ok(Some(original)) =
                    app_skills::published(&self.config.profile, *key, Some(&origin))
                else {
                    self.status = tr!("v3-app-revision").into();
                    return;
                };
                origin.file = key.path().to_owned();
                origin.digest = stamp(&original);
                if &origin.digest != base {
                    self.status = tr!("v3-skill-pr-base").into();
                    return;
                }
                self.open_submission(Some(origin), Some((original, text(source, cx))), w, cx);
                return;
            }
        }
        let app = &self.apps[self.active];
        let Some(origin) = app.origin.clone() else {
            return;
        };
        let change = if pr {
            let Some(Review {
                id,
                source: proposal,
                ..
            }) = &self.review
            else {
                return;
            };
            if !self
                .chat
                .iter()
                .any(|t| t.id == *id && t.base == origin.digest)
                || stamp(&app.source) != origin.digest
            {
                self.status = tr!("v3-app-revision").into();
                return;
            }
            Some((app.source.clone(), text(proposal, cx)))
        } else {
            None
        };
        self.open_submission(Some(origin), change, w, cx);
    }
    fn open_submission(
        &mut self,
        origin: Option<catalog::Origin>,
        change: Option<(String, String)>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let form = cx.new(|cx| submission::Submission::new(origin, change, w, cx));
        cx.subscribe(&form, |this, _, _: &submission::Close, cx| {
            this.submission = None;
            cx.notify();
        })
        .detach();
        self.submission = Some(form)
    }
    fn ask(&mut self, w: &mut Window, cx: &mut Cx) {
        let raw = self.prompt.read(cx).text().to_string();
        if w.has_marked_text(cx) {
            return;
        }
        let message = match self.targeted_message(&raw, cx) {
            Ok(m) => m,
            Err(e) => {
                self.status = e.to_string();
                cx.notify();
                return;
            }
        };
        self.dispatch_message(message, None, false, w, cx);
    }
    fn dispatch_message(
        &mut self,
        message: String,
        comment: Option<String>,
        readonly: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if w.has_marked_text(cx) {
            return;
        }

        if self.writing_cards.is_some() || self.archive.is_some() {
            return;
        }
        if !is_dialogue(&self.file) && self.previous.is_none() && !self.known.source.is_empty() {
            self.status = tr!("v3-chat-upgrade").into();
            cx.notify();
            return;
        }
        if comment.is_none() && self.open_from_prompt(&message, w, cx) {
            return;
        }
        if self.supplement_target().is_some() || self.supplement_sending() {
            self.send_supplement(message, comment, w, cx);
            return;
        }
        if !self.online || self.known.source.is_empty() || self.pending.is_some() || self.sending {
            self.status = tr!("v3-waiting").into();
            cx.notify();
            return;
        }
        if self.uploads.loading(&self.room_key()) {
            self.status = tr!("v3-loading-attachments").into();
            cx.notify();
            return;
        }
        if !self.uploads.supported && !self.uploads.pending(&self.room_key()).is_empty() {
            self.status = tr!("v3-attachment-upgrade").into();
            cx.notify();
            return;
        }
        let attachments = self
            .uploads
            .pending(&self.room_key())
            .iter()
            .map(|p| p.upload.clone())
            .collect::<Vec<_>>();
        if !w.has_marked_text(cx) && (!message.trim().is_empty() || !attachments.is_empty()) {
            let agents = self.agent_choice().cloned();
            if !self.confirm_agent_choice(agents.as_ref()) {
                cx.notify();
                return;
            }
            let dedicated = agents.as_ref().is_some_and(fuzukue_v3::AgentRun::dedicated);
            if let Some(run) = &agents {
                if let Err(e) = self.check_agents(run, !attachments.is_empty()) {
                    self.status = e.to_string();
                    cx.notify();
                    return;
                }
            }
            let selected = match self.materials.read(cx).selection() {
                Ok(s) => s,
                Err(e) => {
                    self.status = e.to_string();
                    cx.notify();
                    return;
                }
            };
            self.chatting = true;
            self.library = None;
            self.migration = None;
            self.writing_cards = None;
            self.dev_changes = None;
            self.task = None;
            self.review = None;
            let skills = if self.tabs.app_skills && !dedicated {
                match app_skills::request(
                    &self.config.profile,
                    self.tab_app(),
                    &message,
                    self.apps[0].origin.as_ref(),
                ) {
                    Ok(s) => s,
                    Err(e) => {
                        self.status = format!("SKILL.md · {e:#}");
                        cx.notify();
                        return;
                    }
                }
            } else {
                Default::default()
            };
            let mut permission = if readonly {
                Some(fuzukue_v3::PermissionMode::Plan)
            } else {
                self.chat_permission()
            };
            let text_only = dedicated && agents.as_ref().is_some_and(|run| run.workers == 0);
            if text_only && permission != Some(fuzukue_v3::PermissionMode::Plan) {
                permission = Some(fuzukue_v3::PermissionMode::Confirm);
            }
            let folders = self.development().cloned();
            let commands = (self.tabs.dialogue_commands
                && self.tab_app().is_empty()
                && permission.is_some_and(|p| p.commands()))
            .then(|| fuzukue_v3::CommandContext {
                workspaces: folders.clone().unwrap_or_default(),
                apps: if !dedicated && permission == Some(fuzukue_v3::PermissionMode::AllowAll) {
                    self.command_apps()
                } else {
                    None
                },
            });
            let bridge = !dedicated && !self.legacy_development();
            let op = sync::Operation::Ask {
                read_workers: self.read_worker_limit(),
                agents,
                permission,
                commands,
                skills,
                development: folders,
                desktop: if text_only {
                    None
                } else if dedicated {
                    self.direct_chat()
                } else {
                    self.desktop_chat(cx)
                },
                notebook: self.notebook().to_owned(),
                open_apps: if bridge
                    && self.tabs.thread_settings
                    && is_dialogue(&self.file)
                    && (!self.project().is_empty() || self.tabs.desktop_projects.is_some())
                {
                    self.apps
                        .iter()
                        .map(|a| (a.key.clone(), a.name.clone()))
                        .collect()
                } else {
                    Default::default()
                },
                tabs: if bridge && is_dialogue(&self.file) && self.previous.is_some() {
                    self.open_tools(cx)
                } else {
                    vec![]
                },
                project: if bridge {
                    self.project().to_owned()
                } else {
                    String::new()
                },
                references: if dedicated {
                    vec![]
                } else {
                    self.references
                        .get(&self.room_key())
                        .cloned()
                        .unwrap_or_default()
                },
                attachments,
                message,
                app: if dedicated {
                    None
                } else if self.tab_app().is_empty() {
                    Some(self.apps[0].source.clone())
                } else {
                    Some(self.apps[self.active].source.clone())
                },
                selected,
                id: comment.unwrap_or_else(|| format!("{:032x}", rand::random::<u128>())),
            };
            if dedicated && !text_only {
                self.inbox = "todo".into();
            }
            self.schedule(op, cx);
        }
    }
}
