use std::time::Instant;

pub(crate) fn phase(phase: &'static str, started: Instant) {
    tracing::info!(target: "workspace_switch", phase, elapsed_us = started.elapsed().as_micros() as u64);
}

pub(crate) fn request(phase: &'static str, request: u64, started: Instant) {
    tracing::info!(target: "workspace_switch", phase, request, elapsed_us = started.elapsed().as_micros() as u64);
}

pub(crate) fn wire_kind(event: &fuzukue_proto::ServerEvent) -> Option<(&'static str, u64)> {
    use fuzukue_proto::ServerEvent;
    Some(match event {
        ServerEvent::WorkspaceSelected { .. } => ("workspace_selected", 0),
        ServerEvent::Threads { .. } => ("threads", 0),
        ServerEvent::ThreadSync { .. } => ("thread_sync", 0),
        ServerEvent::SidebarRows { .. } => ("sidebar_rows", 0),
        ServerEvent::Workspace { .. } => ("workspace", 0),
        ServerEvent::Artifacts { .. } => ("artifacts", 0),
        ServerEvent::TexResolved { request, .. } => ("tex_resolved", *request),
        ServerEvent::SourceCards { request, .. } => ("source_cards", request.unwrap_or_default()),
        _ => return None,
    })
}

pub(crate) struct Dispatch {
    kind: &'static str,
    started: Instant,
}

impl Dispatch {
    pub(crate) fn start(request: &fuzukue_proto::ClientMsg) -> Self {
        use fuzukue_proto::ClientMsg;
        let kind = match request {
            ClientMsg::OpenWorkspace { .. } | ClientMsg::SwitchWorkspace { .. } => "workspace_switch",
            ClientMsg::Git { .. } => "git",
            ClientMsg::History { .. } => "history",
            ClientMsg::GetThreadTail { .. } | ClientMsg::GetThreadHistory { .. } => "thread_tail_or_history",
            ClientMsg::ResolveTex { .. } => "tex_resolve",
            ClientMsg::OpenSourceCards { .. } | ClientMsg::ReadSourceCards { .. } => "source_cards",
            ClientMsg::SaveSource { .. } => "source_save",
            ClientMsg::ListFiles { .. } | ClientMsg::BrowseWorkspace { .. } => "file_list",
            _ => "other",
        };
        Self { kind, started: Instant::now() }
    }
}

impl Drop for Dispatch {
    fn drop(&mut self) {
        let elapsed = self.started.elapsed();
        if elapsed >= std::time::Duration::from_millis(100) {
            tracing::info!(target: "workspace_switch", phase = "slow_reader_request", kind = self.kind,
                elapsed_us = elapsed.as_micros() as u64);
        }
    }
}
