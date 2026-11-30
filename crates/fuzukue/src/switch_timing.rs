use std::{
    cell::Cell,
    fs::{File, OpenOptions},
    io::Write,
    sync::{Mutex, OnceLock},
    time::Instant,
};

use fuzukue_proto::{ClientMsg, GitRequest, ServerEvent};

enum Output {
    Stderr,
    File(Mutex<File>),
}

fn output() -> Option<&'static Output> {
    static OUTPUT: OnceLock<Option<Output>> = OnceLock::new();
    OUTPUT.get_or_init(|| {
        let destination = std::env::var_os("FUZUKUE_WORKSPACE_SWITCH_TIMING")?;
        if destination == "1" {
            return Some(Output::Stderr);
        }
        let file = OpenOptions::new().create(true).append(true).open(destination).ok()?;
        Some(Output::File(Mutex::new(file)))
    }).as_ref()
}

pub(super) fn enabled() -> bool {
    output().is_some()
}

fn record(fields: std::fmt::Arguments<'_>) {
    static START: OnceLock<Instant> = OnceLock::new();
    let elapsed = START.get_or_init(Instant::now).elapsed().as_micros();
    match output() {
        Some(Output::Stderr) => eprintln!("workspace_switch t_us={elapsed} {fields}"),
        Some(Output::File(file)) => {
            let _ = writeln!(file.lock().unwrap(), "workspace_switch t_us={elapsed} {fields}");
        }
        None => {}
    }
}

pub(super) struct Switch {
    started: Instant,
    first_body: Cell<bool>,
}

impl Switch {
    pub(super) fn start() -> Option<Self> {
        enabled().then(|| {
            let timing = Self { started: Instant::now(), first_body: Cell::new(false) };
            timing.mark("workspace_switch_requested");
            timing
        })
    }

    pub(super) fn mark(&self, name: &'static str) {
        phase(name, self.started);
    }

    pub(super) fn awaiting_body(&self) -> bool {
        !self.first_body.get()
    }

    pub(super) fn body(&self) {
        if !self.first_body.replace(true) {
            self.mark("first_source_card_layout");
        }
    }
}

pub(super) fn phase(name: &'static str, started: Instant) {
    record(format_args!("phase={name} elapsed_us={}", started.elapsed().as_micros()));
}

pub(super) fn sent(event: &ClientMsg, started: Instant) {
    let (name, request) = match event {
        ClientMsg::OpenWorkspace { .. } | ClientMsg::SwitchWorkspace { .. } => ("workspace_request", 0),
        ClientMsg::ResolveTex { request, .. } => ("tex_resolve_request", *request),
        ClientMsg::OpenSourceCards { request, .. } => ("source_cards_open_request", *request),
        ClientMsg::ReadSourceCards { request, .. } => ("source_cards_page_request", *request),
        ClientMsg::Git { id, request: GitRequest::Status } => ("git_status_request", *id),
        _ => return,
    };
    record(format_args!("phase={name} request={request} elapsed_us={}", started.elapsed().as_micros()));
}

pub(super) fn received(event: &ServerEvent, bytes: usize, started: Instant) {
    let (name, request) = match event {
        ServerEvent::WorkspaceSelected { .. } => ("workspace_selected_received", 0),
        ServerEvent::Threads { .. } => ("threads_received", 0),
        ServerEvent::ThreadSync { .. } => ("thread_sync_received", 0),
        ServerEvent::Workspace { .. } => ("workspace_decks_received", 0),
        ServerEvent::Artifacts { .. } => ("workspace_artifacts_received", 0),
        ServerEvent::SidebarRows { .. } => ("sidebar_rows_received", 0),
        ServerEvent::HistoryChanged { .. } => ("history_received", 0),
        ServerEvent::TexResolved { request, .. } => ("tex_resolved_received", *request),
        ServerEvent::SourceCards { request, .. } => ("source_cards_received", request.unwrap_or_default()),
        ServerEvent::GitResult { id, .. } => ("git_result_received", *id),
        _ => return,
    };
    record(format_args!("phase={name} request={request} bytes={bytes} decode_us={}", started.elapsed().as_micros()));
}
