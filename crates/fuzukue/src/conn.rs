//! WebSocket 接続と、接続が必要になったときのサーバー起動。専用スレッドで動く。

use std::{
    collections::{BTreeMap, VecDeque},
    io,
    net::{IpAddr, SocketAddr, TcpStream},
    path::PathBuf,
    sync::{mpsc, Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use futures::channel::mpsc::UnboundedSender;
use fuzukue_proto::{Actor, CachedSession, ClientMsg, Envelope, ServerEvent, PROTOCOL_VERSION};
use fuzukue_view::{
    server::{Launch, ServerMode, ServerSettings, DEFAULT_URL},
    source_file::{self, PreviewError},
};
use tungstenite::{client::IntoClientRequest, stream::MaybeTlsStream, Message, WebSocket};

use crate::{packaged_server::PackagedServer, server::ServerOwner};

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

pub enum ConnEvent {
    Connected,
    PackagedPeer(Option<u64>),
    AdvertisedTranscriptCache(Vec<CachedSession>),
    ApprovalQueueAvailable(bool),
    ThreadEditConnection(Option<String>),
    Disconnected(String),
    OwnedServerStopped,
    Status(String),
    OutboxChanged,
    DurableServer(Option<u64>),
    DurableSyncError(bool),
    Reset(HttpTarget),
    Event(Envelope),
}

pub struct Target {
    url: String,
    launch: Option<Launch>,
    packaged: Option<PackagedServer>,
    host_tailnet: bool,
    keep_running: bool,
    http: HttpTarget,
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    shot_read_only: Option<bool>,
}

impl Target {
    pub fn new(settings: &ServerSettings, url: Option<String>) -> Result<Self, &'static str> {
        let launch = settings.launch(cfg!(windows))?;
        let (url, authorization) = if settings.mode == ServerMode::Remote {
            // Credentials belong to the configured remote server, regardless of FUZUKUE_URL.
            let authorization = settings
                .remote_token()?
                .map(|token| format!("Bearer {token}"));
            (settings.remote_url()?, authorization)
        } else {
            let url = url.unwrap_or_else(|| match &launch {
                Some(launch) => format!("ws://{}/ws", launch.addr()),
                None => DEFAULT_URL.into(),
            });
            (url, None)
        };
        if let Some(launch) = &launch {
            let addr = launch.addr();
            let uri = url
                .parse::<tungstenite::http::Uri>()
                .map_err(|_| tr!("connection-invalid-fuzukue-url"))?;
            let host = uri.host().unwrap_or_default();
            let host_matches = (host.eq_ignore_ascii_case("localhost") && addr.is_ipv4())
                || host
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .parse::<IpAddr>()
                    == Ok(addr.ip());
            if uri.scheme_str() != Some("ws")
                || !host_matches
                || uri.port_u16().unwrap_or(80) != addr.port()
                || uri.path() != "/ws"
                || uri.query().is_some()
            {
                return Err(
                    tr!("connection-for-automatic-startup-set-fuzukue-url-to-match-the"),
                );
            }
        }
        let base = url
            .replacen("ws://", "http://", 1)
            .replacen("wss://", "https://", 1)
            .trim_end_matches("/ws")
            .to_string();
        let local_files = match &launch {
            Some(Launch::Wsl { distro, .. }) => Some(LocalFiles::Wsl(distro.clone())),
            Some(Launch::Local { .. }) => Some(LocalFiles::Native),
            None if !cfg!(windows) && settings.mode == ServerMode::External
                && url.parse::<tungstenite::http::Uri>().is_ok_and(|uri| {
                    uri.host().is_some_and(|host| host.eq_ignore_ascii_case("localhost")
                        || host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()))
                }) => Some(LocalFiles::Native),
            None => None,
        };
        let launch_addr = launch.as_ref().map(Launch::addr);
        let packaged = if settings.mode == ServerMode::External && url == DEFAULT_URL {
            PackagedServer::installed()
        } else {
            None
        };
        Ok(Self {
            url,
            launch,
            packaged,
            host_tailnet: settings.host_tailnet,
            keep_running: settings.host_tailnet && settings.keep_running,
            http: HttpTarget {
                base,
                authorization,
                workspace: None,
                local_files,
                launch_addr,
            },
            #[cfg(all(target_os = "linux", feature = "headless-shot"))]
            shot_read_only: None,
        })
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn for_shot(url: &str, read_only: bool) -> anyhow::Result<Self> {
        let request = url.into_client_request()?;
        anyhow::ensure!(
            request.uri().scheme_str() == Some("ws") && request.uri().path_and_query().is_some_and(|p| p.as_str() == "/ws"),
            "expected a ws://host:port/ws URL"
        );
        let token_env = if read_only { "FUZUKUE_SHOT_TOKEN" } else { "FUZUKUE_SHOT_FIXTURE_TOKEN" };
        let authorization = fuzukue_proto::compat::env(token_env).ok().filter(|token| !token.is_empty())
            .map(|token| format!("Bearer {token}"));
        Ok(Self {
            url: url.into(),
            launch: None,
            packaged: None,
            host_tailnet: false,
            keep_running: false,
            http: HttpTarget {
                base: url.replacen("ws://", "http://", 1).trim_end_matches("/ws").into(),
                authorization,
                workspace: None,
                local_files: None,
                launch_addr: None,
            },
            shot_read_only: Some(read_only),
        })
    }

    fn connect(&self) -> anyhow::Result<(Socket, bool)> {
        // Older servers send a complete deck in a single frame.
        let config = Some(tungstenite::protocol::WebSocketConfig::default()
            .max_frame_size(Some(64 * 1024 * 1024))
            .max_message_size(Some(64 * 1024 * 1024)));
        let addr = self.launch.as_ref().map(Launch::addr).or_else(|| {
            self.packaged.as_ref().map(|_| fuzukue_view::server::DEFAULT_ADDR.parse().unwrap())
        });
        let Some(addr) = addr else {
            if let Some(authorization) = &self.http.authorization {
                use tungstenite::http::{header::AUTHORIZATION, HeaderValue};
                let mut request = self.url.as_str().into_client_request()?;
                let mut value = HeaderValue::from_str(authorization)?;
                value.set_sensitive(true);
                request.headers_mut().insert(AUTHORIZATION, value);
                let (ws, _) = tungstenite::client::connect_with_config(request, config, 0)?;
                return Ok((ws, false));
            }
            let (ws, _) = tungstenite::client::connect_with_config(self.url.as_str(), config, 3)?;
            return Ok((ws, false));
        };
        let request = self.url.as_str().into_client_request()?;
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(1))?;
        stream.set_read_timeout(Some(Duration::from_secs(1)))?;
        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
        let (ws, response) = tungstenite::client::client_with_config(request, MaybeTlsStream::Plain(stream), config)
            .map_err(|err| anyhow::anyhow!("{err}"))?;
        let packaged = self.packaged.as_ref().is_some_and(|agent| {
            response.headers().get(PackagedServer::peer_header())
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse().ok())
                .is_some_and(|pid| agent.owns_peer(pid))
        });
        Ok((ws, packaged))
    }
}

#[derive(Clone, Hash)]
pub(super) enum LocalFiles {
    Native,
    Wsl(String),
}

#[cfg(test)]
#[test]
fn pdf_fetch_preserves_server_path_errors() {
    use std::io::{BufRead as _, Write as _};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = HttpTarget::for_distribution_test(listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(&mut socket);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("GET /file/build/cafe%CC%81.PDF "));
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        let detail = "Path: open workspace file: Operation not permitted (os error 1)";
        write!(socket, "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\n\r\n{detail}", detail.len()).unwrap();
    });
    let error = client.fetch_pdf("build/cafe\u{301}.PDF").unwrap_err();
    server.join().unwrap();
    assert!(error.contains("HTTP 404: Path: open workspace file: Operation not permitted"));
}

#[derive(Clone, Default, Hash)]
pub struct HttpTarget {
    base: String,
    authorization: Option<String>,
    workspace: Option<String>,
    local_files: Option<LocalFiles>,
    launch_addr: Option<SocketAddr>,
}

impl HttpTarget {
    pub fn url(&self) -> String {
        format!("{}/ws", self.base.replacen("http://", "ws://", 1).replacen("https://", "wss://", 1))
    }

    pub(super) fn server_endpoint(&self) -> &str {
        &self.base
    }

    pub(super) fn outbox_key(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(self.base.as_bytes());
        hash.update([0]);
        if let Some(authorization) = &self.authorization {
            hash.update(authorization.as_bytes());
        }
        format!("{:x}", hash.finalize())
    }

    pub(super) fn manuscript_cache_server(&self) -> Option<[u8; 32]> {
        use sha2::{Digest, Sha256};
        if self.base.is_empty() {
            return None;
        }
        let mut hash = Sha256::new();
        hash.update((self.base.len() as u64).to_le_bytes());
        hash.update(&self.base);
        if let Some(authorization) = &self.authorization {
            hash.update([1]);
            hash.update(authorization);
        }
        Some(hash.finalize().into())
    }

    pub(super) fn same_distribution_server(&self, other: &Self) -> bool {
        self.base == other.base && self.authorization == other.authorization
    }

    pub fn distribution(&self, method: &str, route: &str, json: Option<&str>) -> Result<ureq::Response, ureq::Error> {
        let builder = ureq::AgentBuilder::new().timeout(Duration::from_secs(60));
        let request = self.distribution_request(builder, method, route);
        match json {
            Some(json) => request.set("Content-Type", "application/json").send_string(json),
            None => request.call(),
        }
    }

    pub(super) fn download_client(
        &self,
        platform: &str,
        sha: &str,
        offset: u64,
        etag: &str,
        idle_timeout: Duration,
    ) -> Result<ureq::Response, Box<ureq::Error>> {
        // The socket can stay busy for much longer than one read timeout.
        let builder = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(idle_timeout)
            .timeout_write(idle_timeout);
        let mut request = self.distribution_request(builder, "GET", platform)
            .query("sha256", sha)
            .set("Accept-Encoding", "identity");
        if offset > 0 {
            request = request.set("Range", &format!("bytes={offset}-")).set("If-Range", etag);
        }
        request.call().map_err(Box::new)
    }

    fn distribution_request(&self, builder: ureq::AgentBuilder, method: &str, route: &str) -> ureq::Request {
        let agent = builder.redirects(0).build();
        let request = agent.request(method, &format!("{}/client/{route}", self.base));
        match &self.authorization {
            Some(auth) => request.set("Authorization", auth),
            None => request,
        }
    }

    #[cfg(test)]
    pub(super) fn for_distribution_test(address: SocketAddr) -> Self {
        Self {
            base: format!("http://{address}"),
            authorization: Some("Bearer fixture".into()),
            ..Self::default()
        }
    }

    pub(super) fn select_workspace(&mut self, workspace: Option<String>) {
        self.workspace = workspace;
    }

    /// サーバーからファイルを取る（ブロッキング。バックグラウンドで呼ぶ）。
    pub fn fetch(&self, path: &str) -> Result<Vec<u8>, String> {
        self.fetch_route("file", path)
    }

    pub(super) fn fetch_pdf(&self, path: &str) -> Result<Vec<u8>, String> {
        use std::io::Read as _;
        let path = fuzukue_view::encode_file_path(path);
        let url = format!("{}/file/{path}", self.base);
        match self.get_request(&url, &[]).timeout(Duration::from_secs(30)).call() {
            Err(ureq::Error::Status(status, response)) => {
                let mut detail = String::new();
                let _ = response.into_reader().take(4096).read_to_string(&mut detail);
                Err(if detail.is_empty() { format!("HTTP {status}") } else { format!("HTTP {status}: {detail}") })
            }
            Err(error) => Err(error.to_string()),
            Ok(response) if !(200..300).contains(&response.status()) => Err(format!("HTTP {}", response.status())),
            Ok(response) => {
                let cap = fuzukue_proto::MAX_OPEN_FILE_BYTES;
                let reported_size = response.header("Content-Length").and_then(|size| size.parse::<u64>().ok());
                if reported_size.is_some_and(|size| size > cap) {
                    return Err(format!("PDF exceeds the {cap}-byte download limit"));
                }
                let mut bytes = Vec::new();
                response.into_reader().take(cap + 1).read_to_end(&mut bytes)
                    .map_err(|error| format!("read HTTP response: {error}"))?;
                if bytes.len() as u64 > cap {
                    return Err(format!("PDF exceeds the {cap}-byte download limit"));
                }
                if let Some(expected) = reported_size.filter(|size| *size != bytes.len() as u64) {
                    return Err(format!("incomplete HTTP response: {} of {expected} bytes", bytes.len()));
                }
                Ok(bytes)
            }
        }
    }

    pub(super) fn fetch_attachment(&self, path: &str) -> Result<Vec<u8>, PreviewError> {
        match self.file_response("file", path) {
            Ok(response) => Self::read_bounded(response, fuzukue_proto::MAX_ATTACHMENT_PREVIEW_BYTES),
            Err(ureq::Error::Status(413, _)) => Err(PreviewError::TooLarge),
            Err(_) => Err(PreviewError::Unavailable),
        }
    }

    pub(super) fn fetch_tool_image(&self, id: &str) -> Option<Vec<u8>> {
        use io::Read as _;

        if !fuzukue_proto::is_tool_image_ref(id) {
            return None;
        }
        let agent = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(20)).build();
        let mut request = agent.get(&format!("{}/tool-image", self.base)).query("id", id);
        if let Some(workspace) = &self.workspace {
            request = request.query("workspace", workspace);
        }
        if let Some(auth) = &self.authorization {
            request = request.set("Authorization", auth);
        }
        let response = request.call().ok()?;
        if response.status() != 200 {
            return None;
        }
        let cap = fuzukue_proto::MAX_TOOL_IMAGE_BYTES;
        let mut bytes = Vec::new();
        response.into_reader().take(cap + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() as u64 <= cap).then_some(bytes)
    }

    pub(super) fn local_files(&self) -> Option<&LocalFiles> {
        self.local_files.as_ref()
    }

    pub(super) fn fetch_workspace_config(&self) -> Result<Vec<u8>, String> {
        let response = match self.file_response("file", "fuzukue.toml") {
            Err(ureq::Error::Status(404, _)) => self.file_response("file", "labo.toml"),
            result => result,
        };
        Self::read_file_response(response)
    }

    pub(super) fn fetch_editor(&self, path: &str) -> Result<Vec<u8>, String> {
        self.fetch_preview(path, true).map_err(|error| tr!(error.message_key()).into())
    }

    pub(super) fn fetch_preview(&self, path: &str, editor_route: bool) -> Result<Vec<u8>, PreviewError> {
        let route = if editor_route { "editor" } else { "file" };
        let response = self.file_response(route, path).map_err(|error| match error {
            ureq::Error::Status(413, _) => PreviewError::TooLarge,
            ureq::Error::Status(415, _) => PreviewError::Unsupported,
            _ => PreviewError::Unavailable,
        })?;
        if !(200..300).contains(&response.status()) {
            return Err(PreviewError::Unavailable);
        }
        source_file::read(response.into_reader())
    }

    pub(super) fn fetch_preamble_file(&self, path: &str, editor_route: bool, limit: usize) -> Option<String> {
        let route = if editor_route { "editor" } else { "file" };
        let response = self.file_response(route, path).ok()?;
        let bytes = Self::read_bounded(response, limit as u64).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        (!text.contains('\0')).then_some(text)
    }

    pub(super) fn fetch_exploration(&self, deck: &str) -> Result<Vec<fuzukue_proto::ExplorationNode>, String> {
        let response = self.get(&format!("{}/exploration", self.base), &[("deck", deck)]);
        if let Err(ureq::Error::Status(422, response)) = response {
            return Err(response.into_string().unwrap_or_else(|err| err.to_string()));
        }
        let bytes = Self::read_file_response(response)?;
        serde_json::from_slice(&bytes).map_err(|err| err.to_string())
    }

    fn fetch_route(&self, route: &str, path: &str) -> Result<Vec<u8>, String> {
        let response = self.file_response(route, path).map_err(|error| error.to_string())?;
        Self::read_bounded(response, fuzukue_proto::MAX_OPEN_FILE_BYTES).map_err(|error| {
            if matches!(error, PreviewError::TooLarge)
                && fuzukue_proto::is_inbox_upload_path(std::path::Path::new(path))
            {
                tr!("chat-attachment-preview-too-large").into()
            } else {
                tr!(error.message_key()).into()
            }
        })
    }

    fn file_response(&self, route: &str, path: &str) -> Result<ureq::Response, ureq::Error> {
        let path = fuzukue_view::encode_file_path(path);
        self.get(&format!("{}/{route}/{path}", self.base), &[])
    }

    pub(super) fn read_prose(&self, deck: &str, span: &fuzukue_proto::DocProseSpan) -> Result<String, String> {
        use std::io::Read as _;

        let response = self.get_request(&format!("{}/deck/prose", self.base), &[
            ("deck", deck), ("path", &span.path), ("start", &span.start.to_string()),
            ("len", &span.len.to_string()), ("sha256", &span.sha256),
        ]).timeout(Duration::from_secs(60)).call().map_err(|error| error.to_string())?;
        let mut tex = String::new();
        response.into_reader().take(span.len as u64 + 1).read_to_string(&mut tex)
            .map_err(|error| error.to_string())?;
        if tex.len() != span.len {
            return Err("Incomplete manuscript excerpt.".into());
        }
        Ok(tex)
    }

    pub(super) fn read_deck<T: serde::de::DeserializeOwned>(
        &self,
        route: &str,
        deck: &str,
        card: Option<&str>,
        revision: Option<u64>,
        offset: usize,
        limit: usize,
    ) -> Result<T, String> {
        use std::io::Read as _;

        let mut request = self.get_request(&format!("{}/deck/{route}", self.base), &[("deck", deck)])
            .timeout(Duration::from_secs(60))
            .query("offset", &offset.to_string());
        if let Some(revision) = revision {
            request = request.query("revision", &revision.to_string());
        }
        if let Some(card) = card {
            request = request.query("card", card);
        }
        let response = request.call().map_err(|error| match error {
            ureq::Error::Status(status, response) => {
                let mut text = String::new();
                let _ = response.into_reader().take(4096).read_to_string(&mut text);
                if text.is_empty() { format!("HTTP {status}") } else { text }
            }
            error => error.to_string(),
        })?;
        let mut bytes = Vec::new();
        response.into_reader().take(limit as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() > limit {
            return Err("Deck response exceeds the size limit.".into());
        }
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())
    }

    fn get(&self, url: &str, query: &[(&str, &str)]) -> Result<ureq::Response, ureq::Error> {
        self.get_request(url, query).call()
    }

    fn get_request(&self, url: &str, query: &[(&str, &str)]) -> ureq::Request {
        let mut request = match &self.authorization {
            Some(value) => ureq::AgentBuilder::new()
                .redirects(0)
                .build()
                .get(url)
                .set("Authorization", value),
            None => ureq::get(url),
        };
        if let Some(id) = &self.workspace {
            request = request.query("workspace", id);
        }
        for (key, value) in query {
            request = request.query(key, value);
        }
        request
    }

    fn read_file_response(response: Result<ureq::Response, ureq::Error>) -> Result<Vec<u8>, String> {
        let response = response.map_err(|err| err.to_string())?;
        if !(200..300).contains(&response.status()) {
            return Err(format!("HTTP {}", response.status()));
        }
        Self::read_bounded(response, fuzukue_proto::MAX_OPEN_FILE_BYTES)
            .map_err(|error| tr!(error.message_key()).into())
    }

    fn read_bounded(response: ureq::Response, cap: u64) -> Result<Vec<u8>, PreviewError> {
        use io::Read as _;

        if !(200..300).contains(&response.status()) {
            return Err(PreviewError::Unavailable);
        }
        if response.header("Content-Length").and_then(|size| size.parse::<u64>().ok())
            .is_some_and(|size| size > cap)
        {
            return Err(PreviewError::TooLarge);
        }
        let mut bytes = Vec::new();
        response.into_reader().take(cap + 1).read_to_end(&mut bytes)
            .map_err(|_| PreviewError::Unavailable)?;
        if bytes.len() as u64 > cap {
            return Err(PreviewError::TooLarge);
        }
        Ok(bytes)
    }
}

enum Control {
    Workspace(String),
    Restart(Target),
    Stop,
}

pub struct Connection {
    control: mpsc::Sender<Control>,
    packaged_shutdown: mpsc::Sender<(u64, ClientMsg)>,
    owner: Arc<Mutex<ServerOwner>>,
    parked: bool,
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    shot_managed: bool,
}

#[derive(Default)]
struct ClientServers {
    active: Vec<Weak<Mutex<ServerOwner>>>,
    // Keep a launched server alive when its workbench closes before the last window.
    parked: Vec<Arc<Mutex<ServerOwner>>>,
}
impl gpui_kit::Global for ClientServers {}

impl Connection {
    #[cfg(all(test, target_os = "linux", feature = "headless-shot"))]
    pub(super) fn launch_owner_fixture(&self, http: &mut HttpTarget) -> anyhow::Result<()> {
        let addr = "127.0.0.1:1".parse()?;
        self.owner.lock().unwrap().start(&Launch::Local {
            addr,
            binary: "/bin/sleep".into(),
            project: "3600".into(),
        }, false, false)?;
        http.launch_addr = Some(addr);
        Ok(())
    }

    #[cfg(all(test, target_os = "linux", feature = "headless-shot"))]
    pub(super) fn packaged_shutdown_fixture(&mut self) -> mpsc::Receiver<(u64, ClientMsg)> {
        let (out, requests) = mpsc::channel();
        self.packaged_shutdown = out;
        requests
    }

    pub(super) fn send_packaged_shutdown(&self, peer: u64, request: ClientMsg) -> bool {
        self.packaged_shutdown.send((peer, request)).is_ok()
    }

    pub fn restart(&self, target: Target) {
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        if self.shot_managed && target.shot_read_only.is_none() {
            return;
        }
        let _ = self.control.send(Control::Restart(target));
    }

    pub(super) fn reconnect_to_workspace(&self, id: String) -> bool {
        self.control.send(Control::Workspace(id)).is_ok()
    }

    pub fn shutdown(&self) {
        let _ = self.control.send(Control::Stop);
        if !self.parked {
            self.owner.lock().unwrap().close();
        }
    }

    pub fn park_server(&mut self, cx: &mut gpui_kit::App) {
        self.parked = true;
        cx.default_global::<ClientServers>().parked.push(self.owner.clone());
    }

    pub fn close_parked_servers(cx: &mut gpui_kit::App) {
        if cx.has_global::<ClientServers>() {
            for owner in std::mem::take(&mut cx.global_mut::<ClientServers>().parked) {
                owner.lock().unwrap().close();
            }
        }
    }

    pub fn track_server(&self, cx: &mut gpui_kit::App) {
        let active = &mut cx.default_global::<ClientServers>().active;
        active.retain(|owner| owner.strong_count() > 0);
        active.push(Arc::downgrade(&self.owner));
    }

    pub fn manages_server(&self, http: &HttpTarget, cx: &gpui_kit::App) -> bool {
        http.launch_addr.is_some_and(|addr|
            Self::owners(cx).any(|owner| owner.lock().unwrap().manages(addr)))
    }

    pub fn reap_stopping_server(&self, http: &HttpTarget, cx: &gpui_kit::App) {
        if let Some(addr) = http.launch_addr {
            for owner in Self::owners(cx) {
                let mut owner = owner.lock().unwrap();
                if owner.launched(addr) {
                    owner.reap_after_exit();
                }
            }
        }
    }

    pub fn can_stop_launched_server(&self, http: &HttpTarget, cx: &gpui_kit::App) -> bool {
        http.launch_addr.is_some_and(|addr|
            Self::owners(cx).any(|owner| owner.lock().unwrap().launched(addr)))
    }

    pub fn launched_server_stopped(&self, http: &HttpTarget, cx: &gpui_kit::App) -> bool {
        http.launch_addr.is_some_and(|addr|
            Self::owners(cx).any(|owner| owner.lock().unwrap().stopped(addr)))
    }

    pub fn stop_launched_server(&self, http: &HttpTarget, cx: &gpui_kit::App) -> anyhow::Result<()> {
        if let Some(addr) = http.launch_addr {
            for owner in Self::owners(cx) {
                let mut owner = owner.lock().unwrap();
                if owner.launched(addr) {
                    return owner.force_stop();
                }
            }
        }
        anyhow::bail!("{}", tr!("safe-close-no-response"))
    }

    fn owners(cx: &gpui_kit::App) -> impl Iterator<Item = Arc<Mutex<ServerOwner>>> + '_ {
        cx.try_global::<ClientServers>().into_iter().flat_map(|servers| &servers.active).filter_map(Weak::upgrade)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Clone)]
pub(super) struct Sender {
    out: mpsc::Sender<ClientMsg>,
    workspace: Arc<Mutex<Option<String>>>,
    prompt_outbox: Option<crate::prompt_outbox::Outbox>,
    transcript_resume: Arc<Mutex<Option<TranscriptCursor>>>,
    send_latency: Option<Arc<SendLatency>>,
}

impl From<mpsc::Sender<ClientMsg>> for Sender {
    fn from(out: mpsc::Sender<ClientMsg>) -> Self {
        Self { out, workspace: Default::default(), prompt_outbox: None, transcript_resume: Default::default(), send_latency: None }
    }
}

impl Sender {
    pub(super) fn prompt_received(&self, seq: u64, event: &ServerEvent) -> Option<(Instant, Duration)> {
        let latency = self.send_latency.as_ref()?;
        let item = prompt_item(event)?;
        let mut received = latency.received.lock().unwrap();
        let index = received.iter().position(|(key, id, _)| *key == seq && id == item)?;
        received.remove(index).map(|(_, _, at)| (at, latency.threshold))
    }

    pub(super) fn select_workspace(&self, id: Option<String>) {
        *self.workspace.lock().unwrap() = id;
    }

    pub(super) fn clear_transcript_resume(&self) {
        self.transcript_resume.lock().unwrap().take();
    }

    pub(super) fn sync_transcripts(&self, workspace: &str, epoch: String, through: u64) {
        let mut resume = self.transcript_resume.lock().unwrap();
        if let Some(cursor) = resume.as_mut().filter(|cursor| cursor.workspace == workspace && cursor.epoch == epoch) {
            cursor.through = through;
        } else {
            *resume = Some(TranscriptCursor {
                workspace: workspace.into(), epoch, through, sessions: BTreeMap::new(),
            });
        }
    }

    pub(super) fn transcript_through(&self, workspace: &str, epoch: &str) -> u64 {
        self.transcript_resume.lock().unwrap().as_ref()
            .filter(|cursor| cursor.workspace == workspace && cursor.epoch == epoch)
            .map_or(0, |cursor| cursor.through)
    }

    pub(super) fn applied_transcript_seq(&self, workspace: &str, seq: u64) {
        if let Some(cursor) = self.transcript_resume.lock().unwrap().as_mut().filter(|cursor| cursor.workspace == workspace) {
            cursor.through = cursor.through.max(seq);
        }
    }

    pub(super) fn cache_transcript(&self, session: &str, generation: Option<u64>) {
        if let Some(cursor) = self.transcript_resume.lock().unwrap().as_mut() {
            match generation {
                Some(generation) => { cursor.sessions.insert(session.into(), generation); }
                None => { cursor.sessions.remove(session); }
            }
        }
    }

    pub(super) fn prompt_outbox(&self) -> Option<&crate::prompt_outbox::Outbox> {
        self.prompt_outbox.as_ref()
    }

    pub(super) fn save_prompt(&self, target: &HttpTarget, session: String, text: String) -> anyhow::Result<()> {
        let workspace = self.workspace.lock().unwrap().clone()
            .ok_or_else(|| anyhow::anyhow!("No workspace is selected"))?;
        let outbox = self.prompt_outbox.as_ref()
            .ok_or_else(|| anyhow::anyhow!("Local outbox is unavailable"))?;
        outbox.save(target.outbox_key(), workspace, session, text)
    }

    pub(super) fn send_durable_live(&self, target: &HttpTarget, session: String, text: String, epoch: u64) -> anyhow::Result<()> {
        let workspace = self.workspace.lock().unwrap().clone()
            .ok_or_else(|| anyhow::anyhow!("No workspace is selected"))?;
        let outbox = self.prompt_outbox.as_ref()
            .ok_or_else(|| anyhow::anyhow!("Local outbox is unavailable"))?;
        if let Some(request) = outbox.insert(target.outbox_key(), workspace, session, text, Some(epoch))? {
            // The outbox can recover this ID if the connection stops taking requests.
            let _ = self.out.send(request);
        }
        Ok(())
    }

    pub(super) fn current_prompt_workspace(&self, target: &HttpTarget, entry: &crate::prompt_outbox::Entry) -> bool {
        entry.server == target.outbox_key()
            && self.workspace.lock().unwrap().as_deref() == Some(entry.workspace.as_str())
    }

    pub(super) fn prompt_server_matches(&self, target: &HttpTarget, entry: &crate::prompt_outbox::Entry) -> bool {
        entry.server == target.outbox_key()
    }

    pub(super) fn send(&self, request: ClientMsg) -> Result<(), mpsc::SendError<ClientMsg>> {
        let id = self.workspace.lock().unwrap().clone();
        let request = match id {
            Some(id) if !matches!(request, ClientMsg::SetLocale { .. } | ClientMsg::ListWorkspaces | ClientMsg::OpenWorkspace { .. }
                | ClientMsg::SwitchWorkspace { .. } | ClientMsg::WatchWorkspaceSidebars { .. } | ClientMsg::CompleteWorkspacePath { .. }
                | ClientMsg::EditThread { .. } | ClientMsg::SetSidebarRows { .. } | ClientMsg::ReopenSidebarMemos { .. } | ClientMsg::ImportSidebarRows { .. }
                | ClientMsg::BrowseWorkspace { .. } | ClientMsg::CreateWorkspace { .. } | ClientMsg::ListWorkspaceFiles { .. }
                | ClientMsg::RequestDrain { .. } | ClientMsg::CancelDrain { .. } | ClientMsg::ForceShutdown { .. }) =>
            {
                ClientMsg::InWorkspace { id, request: Box::new(request) }
            }
            _ => request,
        };
        self.out.send(request)
    }
}

struct TranscriptCursor {
    workspace: String,
    epoch: String,
    through: u64,
    sessions: BTreeMap<String, u64>,
}

#[derive(Default)]
struct Cursor {
    workspace: Option<String>,
    seq: Option<u64>,
    pending_workspace_save: bool,
    update_reconnect: bool,
}

impl Cursor {
    /// The server's selection is authoritative, including after a fallback.
    fn workspace_selected(&mut self, id: &str, replay: bool) -> bool {
        let changed = self.workspace.as_deref() != Some(id);
        if replay || changed {
            self.seq = None;
        }
        if changed {
            self.workspace = Some(id.to_owned());
        }
        changed
    }
}

pub fn spawn(
    target: Result<Target, &'static str>,
    events: UnboundedSender<ConnEvent>,
    settings_path: Option<PathBuf>,
    #[cfg(all(target_os = "linux", feature = "headless-shot"))] shot_managed: bool,
) -> (Sender, Connection) {
    let (out_tx, out_rx) = mpsc::channel();
    let (control, commands) = mpsc::channel();
    let (packaged_shutdown, packaged_requests) = mpsc::channel();
    let owner = Arc::new(Mutex::new(ServerOwner::default()));
    let mut sender = Sender::from(out_tx);
    sender.send_latency = SendLatency::from_env().map(Arc::new);
    sender.prompt_outbox = settings_path.as_deref().map(crate::prompt_outbox::Outbox::new);
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    let settings_path = if shot_managed {
        if target.as_ref().is_ok_and(|target| target.shot_read_only == Some(true)) {
            sender.prompt_outbox = None;
        }
        None
    } else {
        settings_path
    };
    let worker = Worker {
        events,
        commands,
        out_rx,
        packaged_requests,
        transcript_resume: sender.transcript_resume.clone(),
        send_latency: sender.send_latency.clone(),
        prompt_outbox: sender.prompt_outbox.clone(),
        owner: owner.clone(),
        settings_path,
    };
    std::thread::spawn(move || worker.run(target));
    (
        sender,
        Connection {
            control,
            packaged_shutdown,
            owner,
            parked: false,
            #[cfg(all(target_os = "linux", feature = "headless-shot"))]
            shot_managed,
        },
    )
}

struct SendLatency {
    threshold: Duration,
    received: Mutex<VecDeque<(u64, String, Instant)>>,
}

impl SendLatency {
    fn from_env() -> Option<Self> {
        let threshold = std::env::var("FUZUKUE_SEND_LATENCY_MS").ok()?.parse().ok()?;
        Some(Self { threshold: Duration::from_millis(threshold), received: Mutex::default() })
    }

    fn record(&self, env: &Envelope, at: Instant) {
        let Some(item) = prompt_item(&env.event) else { return };
        let mut received = self.received.lock().unwrap();
        if received.len() == 256 {
            received.pop_front();
        }
        received.push_back((env.seq, item.to_owned(), at));
    }
}

fn prompt_item(event: &ServerEvent) -> Option<&str> {
    match event {
        ServerEvent::UserPrompt { item, .. } | ServerEvent::TextDelta { item, actor: Actor::User, .. } => Some(item),
        _ => None,
    }
}

struct Worker {
    events: UnboundedSender<ConnEvent>,
    commands: mpsc::Receiver<Control>,
    out_rx: mpsc::Receiver<ClientMsg>,
    packaged_requests: mpsc::Receiver<(u64, ClientMsg)>,
    transcript_resume: Arc<Mutex<Option<TranscriptCursor>>>,
    send_latency: Option<Arc<SendLatency>>,
    prompt_outbox: Option<crate::prompt_outbox::Outbox>,
    owner: Arc<Mutex<ServerOwner>>,
    settings_path: Option<PathBuf>,
}

enum Transfer {
    Control(Control),
    RetryLegacy,
}

impl Worker {
    fn run(self, mut target: Result<Target, &'static str>) {
        loop {
            let command = match target.as_ref() {
                Ok(target) => {
                    // Only the workspace survives a client restart. A new
                    // cursor without a sequence requests the full replay.
                    let mut cursor = Cursor {
                        workspace: self.settings_path.as_deref().and_then(|path| {
                            match crate::settings_file::load_workspace(path) {
                                Ok(id) => id,
                                Err(err) => {
                                    eprintln!("{}", tr!("settings-cannot-read-settings", err = format!("{err:#}")));
                                    None
                                }
                            }
                        }),
                        ..Cursor::default()
                    };
                    let mut http = target.http.clone();
                    http.select_workspace(cursor.workspace.clone());
                    if !self.emit(ConnEvent::Reset(http)) {
                        return;
                    }
                    self.run_target(target, &mut cursor)
                }
                Err(err) => self.wait_for_restart(err.to_string()),
            };
            let Some(Control::Restart(next)) = command else {
                return;
            };
            let mut next = next;
            loop {
                let stopped = self.owner.lock().unwrap().stop();
                match stopped {
                    Ok(_) => {
                        while self.out_rx.try_recv().is_ok() {}
                        self.transcript_resume.lock().unwrap().take();
                        target = Ok(next);
                        break;
                    }
                    Err(err) => match self
                        .wait_for_restart(tr!("connection-cannot-stop-server", err = format!("{:#}", err)))
                    {
                        Some(Control::Restart(retry)) => next = retry,
                        _ => return,
                    },
                }
            }
        }
    }

    fn run_target(&self, target: &Target, cursor: &mut Cursor) -> Option<Control> {
        loop {
            let message = match self.run_connection(target, cursor) {
                Ok(control) => return control,
                Err(message) => self.stop_failed_server(message),
            };
            if !crate::updater::trial_pending() {
                return self.wait_for_restart(message);
            }
            // A managed launch can race the restarting server for the port.
            // The update helper owns the deadline for the new client.
            if !self.emit(ConnEvent::Disconnected(message)) {
                return None;
            }
            if let Some(control) = self.wait(Duration::from_secs(1)) {
                return Some(control);
            }
        }
    }

    fn run_connection(&self, target: &Target, cursor: &mut Cursor) -> Result<Option<Control>, String> {
        let mut may_start = target.launch.is_some() || target.packaged.is_some();
        let mut deadline: Option<Instant> = None;
        let mut delay = Duration::from_millis(200);
        let mut last_error = String::new();
        let mut reconnect_delay = Duration::from_secs(1);
        let mut rapid_failures = 0;
        let mut tried_default = false;
        loop {
            if let Some(command) = self.wait(Duration::ZERO) {
                match command {
                    Control::Workspace(id) => {
                        *cursor = Cursor { workspace: Some(id), pending_workspace_save: true, ..Default::default() };
                        rapid_failures = 0;
                        tried_default = false;
                        reconnect_delay = Duration::from_secs(1);
                    }
                    command => return Ok(Some(command)),
                }
            }
            let exit = self.owner.lock().unwrap().exit();
            match exit {
                Ok(Some((success, message))) => {
                    if success && !crate::updater::trial_pending() {
                        self.emit(ConnEvent::OwnedServerStopped);
                    }
                    return Err(message);
                }
                Ok(None) => {}
                Err(err) => {
                    return Err(tr!("connection-cannot-check-server-status", err = format!("{:#}", err)))
                }
            }
            if deadline.is_some_and(|limit| Instant::now() >= limit) {
                let message = self
                    .owner
                    .lock()
                    .unwrap()
                    .with_stderr(tr!("connection-connection-to-server-timed-out", last_error = last_error.to_string()));
                return Err(message);
            }
            match target.connect() {
                Ok((mut ws, packaged)) => {
                    may_start = false;
                    let peer = packaged.then(|| {
                        use std::sync::atomic::{AtomicU64, Ordering};
                        static NEXT: AtomicU64 = AtomicU64::new(1);
                        NEXT.fetch_add(1, Ordering::Relaxed)
                    });
                    deadline = None;
                    let started = Instant::now();
                    match self.transfer(&mut ws, cursor, target, peer) {
                        Ok(Transfer::Control(Control::Workspace(id))) => {
                            *cursor = Cursor { workspace: Some(id), pending_workspace_save: true, ..Default::default() };
                            rapid_failures = 0;
                            tried_default = false;
                            reconnect_delay = Duration::from_secs(1);
                            continue;
                        }
                        Ok(Transfer::Control(control)) => return Ok(Some(control)),
                        Ok(Transfer::RetryLegacy) => continue,
                        Err(err) => {
                            if started.elapsed() >= Duration::from_secs(15) {
                                reconnect_delay = Duration::from_secs(1);
                                rapid_failures = 0;
                            }
                            rapid_failures += 1;
                            let oversized = matches!(err.downcast_ref(), Some(tungstenite::Error::Capacity(_)));
                            let mut message = err.to_string();
                            if (oversized || rapid_failures >= 3) && !tried_default && cursor.workspace.is_some() {
                                tried_default = true;
                                *cursor = Cursor::default();
                                self.transcript_resume.lock().unwrap().take();
                                if let Some(path) = self.settings_path.as_deref() {
                                    if let Err(error) = crate::settings_file::clear_workspace(path) {
                                        eprintln!("{}", tr!("settings-cannot-save-workspace", err = format!("{error:#}")));
                                    }
                                }
                                message = tr!("connection-workspace-fallback", reason = message);
                            }
                            if !self.emit(ConnEvent::Disconnected(message)) {
                                return Ok(None);
                            }
                        }
                    }
                }
                Err(err) if deadline.is_some() => last_error = err.to_string(),
                Err(err) => {
                    // ポートで何かが応答した場合は、HTTP/WS エラーでも起動しない。
                    // Windows から WSL の閉じたポートへは、localhost の転送のせいで拒否ではなく
                    // 時間切れになる。どちらも「誰も待っていない」とみなす。
                    let refused = err.downcast_ref::<io::Error>().is_some_and(|err| {
                        matches!(
                            err.kind(),
                            io::ErrorKind::ConnectionRefused | io::ErrorKind::TimedOut
                        )
                    });
                    if let Some(launch) = target.launch.as_ref().filter(|_| may_start && refused) {
                        may_start = false;
                        let status = match launch {
                            Launch::Wsl { .. } => tr!("connection-starting-server-in-wsl"),
                            Launch::Local { .. } => tr!("connection-starting-local-server"),
                        };
                        if !self.emit(ConnEvent::Status(status.into())) {
                            return Ok(None);
                        }
                        let start = self.owner.lock().unwrap().start(launch, target.host_tailnet, target.keep_running);
                        if let Err(err) = start {
                            return Err(tr!("connection-cannot-start-server", err = format!("{err:#}")));
                        }
                        if self.transcript_resume.lock().unwrap().is_none() {
                            let had_history = cursor.workspace.is_some() || cursor.seq.is_some();
                            *cursor = Cursor::default();
                            if had_history && !self.emit(ConnEvent::Reset(target.http.clone())) {
                                return Ok(None);
                            }
                        }
                        deadline = Some(Instant::now() + Duration::from_secs(60));
                        last_error = err.to_string();
                    } else if may_start && target.packaged.as_ref().is_some_and(|package| {
                        let refused = err.downcast_ref::<io::Error>()
                            .is_some_and(|err| err.kind() == io::ErrorKind::ConnectionRefused);
                        (refused || package.recovery_pending()) && package.start_if_stopped()
                    }) {
                        may_start = false;
                        deadline = Some(Instant::now() + Duration::from_secs(60));
                        last_error = err.to_string();
                        if !self.emit(ConnEvent::Status(tr!("connection-starting-local-server").into())) {
                            return Ok(None);
                        }
                    } else {
                        if !self.emit(ConnEvent::Disconnected(err.to_string())) {
                            return Ok(None);
                        }
                    }
                }
            }
            let wait = if let Some(limit) = deadline {
                let wait = delay.min(limit.saturating_duration_since(Instant::now()));
                delay = (delay * 2).min(Duration::from_secs(3));
                wait
            } else {
                let wait = reconnect_delay;
                reconnect_delay = (reconnect_delay * 2).min(Duration::from_secs(30));
                wait
            };
            if let Some(command) = self.wait(wait) {
                match command {
                    Control::Workspace(id) => {
                        *cursor = Cursor { workspace: Some(id), pending_workspace_save: true, ..Default::default() };
                        rapid_failures = 0;
                        tried_default = false;
                        reconnect_delay = Duration::from_secs(1);
                    }
                    command => return Ok(Some(command)),
                }
            }
        }
    }

    fn wait(&self, timeout: Duration) -> Option<Control> {
        match self.commands.recv_timeout(timeout) {
            Ok(control) => Some(control),
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(Control::Stop),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
        }
    }

    fn emit(&self, event: ConnEvent) -> bool {
        self.events.unbounded_send(event).is_ok()
    }

    fn wait_for_restart(&self, message: String) -> Option<Control> {
        self.emit(ConnEvent::Status(message))
            .then(|| self.commands.recv().ok())
            .flatten()
    }

    fn prompt_error(&self, last: &mut Option<String>, error: String) {
        if last.as_ref() != Some(&error) {
            eprintln!("Could not sync durable prompts: {error}");
            self.emit(ConnEvent::DurableSyncError(true));
            self.emit(ConnEvent::OutboxChanged);
            *last = Some(error);
        }
    }

    fn stop_failed_server(&self, mut message: String) -> String {
        let stopped = self.owner.lock().unwrap().stop();
        if let Err(err) = stopped {
            message.push_str(&tr!("connection-stop-error-after-disconnect", err = format!("{:#}", err)));
        }
        message
    }

    fn transfer(
        &self,
        ws: &mut Socket,
        cursor: &mut Cursor,
        target: &Target,
        peer: Option<u64>,
    ) -> anyhow::Result<Transfer> {
        if let MaybeTlsStream::Plain(s) = ws.get_mut() {
            s.set_read_timeout(Some(Duration::from_millis(30)))?;
            s.set_write_timeout(Some(Duration::from_secs(1)))?;
            s.set_nodelay(true)?;
        }
        let (epoch, applied, cached_sessions) = self.transcript_resume.lock().unwrap().as_ref()
            .filter(|resume| cursor.workspace.as_deref() == Some(resume.workspace.as_str()))
            .map_or((None, None, Vec::new()), |resume| {
                let sessions = resume.sessions.iter().map(|(session, &generation)| CachedSession {
                    session: session.clone(), generation,
                }).collect();
                (Some(resume.epoch.clone()), Some(resume.through), sessions)
            });
        let resuming_transcripts = epoch.is_some();
        let mut advertised = cached_sessions.clone();
        send(
            ws,
            &ClientMsg::Hello {
                protocol: PROTOCOL_VERSION,
                markdown_components: fuzukue_view::xml_components::capabilities(),
                thread_history: true,
                selection_scoped_transcripts: true,
                epoch,
                cached_sessions,
                locale: Some(crate::i18n::current().tag().into()),
                resume_from: applied.or(cursor.seq),
                workspace: cursor.workspace.clone(),
                platform: Some(format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)),
                build_id: Some(crate::updater::BUILD_ID.into()),
            },
        )?;
        if (target.packaged.is_some() && !self.emit(ConnEvent::PackagedPeer(peer)))
            || !self.emit(ConnEvent::Connected)
        {
            return Ok(Transfer::Control(Control::Stop));
        }

        let mut welcomed = false;
        let server = target.http.outbox_key();
        let mut prompt_protocol = false;
        let mut prompt_epoch = None;
        let mut prompt_ready = false;
        let mut prompt_poll = Instant::now();
        let mut last_prompt_error = None;
        let mut approval_queue = false;
        let mut thread_edit_connection = None;
        let mut approvals_armed = false;
        let mut approval_snapshot = None;
        let mut approval_workspace_seen = false;
        let mut request_feed_received = false;
        let mut scoped = false;
        let mut synced = false;
        loop {
            if let Some(control) = self.wait(Duration::ZERO) {
                return Ok(Transfer::Control(control));
            }
            if welcomed {
                // A queued automatic shutdown belongs only to the socket
                // whose identity was verified when the user closed the window.
                while let Ok((requested_peer, request)) = self.packaged_requests.try_recv() {
                    if peer == Some(requested_peer) {
                        send(ws, &request)?;
                    }
                }
            }
            if prompt_protocol && approval_workspace_seen && Instant::now() >= prompt_poll {
                prompt_poll = Instant::now() + Duration::from_secs(1);
                if let (Some(outbox), Some(workspace)) = (&self.prompt_outbox, &cursor.workspace) {
                    if let Some(epoch) = prompt_epoch.filter(|_| prompt_ready) {
                        match outbox.pending(&server, workspace, epoch) {
                            Ok(requests) => {
                                for request in requests {
                                    send(ws, &request)?;
                                }
                            }
                            Err(error) => self.prompt_error(&mut last_prompt_error, format!("{error:#}")),
                        }
                    } else {
                        send(ws, &ClientMsg::InWorkspace {
                            id: workspace.clone(), request: Box::new(ClientMsg::ListDurablePrompts),
                        })?;
                    }
                }
            }
            loop {
                if !welcomed {
                    break;
                }
                match self.out_rx.try_recv() {
                    Ok(msg) => {
                        let request = match &msg {
                            ClientMsg::InWorkspace { request, .. } => request.as_ref(),
                            request => request,
                        };
                        // Decisions left in the channel by a broken connection must not be
                        // sent before this connection's fresh pending snapshot request.
                        let selected_workspace = matches!(&msg,
                            ClientMsg::InWorkspace { id, .. } if Some(id) == cursor.workspace.as_ref());
                        match request {
                            ClientMsg::EditThread { connection, .. }
                                if thread_edit_connection.as_ref() != Some(connection) => continue,
                            ClientMsg::ListPendingApprovals { request }
                                if approval_queue && approval_workspace_seen && selected_workspace =>
                            {
                                approval_snapshot = Some(*request);
                            }
                            ClientMsg::ListPendingApprovals { .. } => continue,
                            ClientMsg::DecideApproval { .. } if !approvals_armed || !selected_workspace => continue,
                            ClientMsg::ListDurablePrompts if !prompt_protocol || !selected_workspace => continue,
                            ClientMsg::DurablePrompt { action: fuzukue_proto::DurablePromptAction::Live, id, .. } => {
                                let Some((outbox, workspace)) = self.prompt_outbox.as_ref().zip(cursor.workspace.as_deref())
                                    .filter(|_| prompt_protocol && prompt_ready && selected_workspace) else { continue };
                                match outbox.permits_live(&server, workspace, id) {
                                    Ok(true) => {}
                                    Ok(false) => continue,
                                    Err(error) => {
                                        self.prompt_error(&mut last_prompt_error, format!("{error:#}"));
                                        continue;
                                    }
                                }
                            }
                            ClientMsg::WorkspaceRequestSurface { .. }
                                if !request_feed_received || !selected_workspace => continue,
                            _ => {}
                        }
                        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
                        if target.shot_read_only == Some(true)
                            && matches!(request, ClientMsg::WorkspaceRequestSurface { .. })
                        {
                            continue;
                        }
                        if matches!(request, ClientMsg::GetThreadTail { .. } | ClientMsg::GetThreadHistoryFrom { .. }
                            | ClientMsg::GetThreadJob { .. } | ClientMsg::GetThreadJobs { .. }
                            | ClientMsg::GetThreadJobReport { .. } | ClientMsg::GetThreadToolDetails { .. }
                            | ClientMsg::GetThreadHistory { generation: Some(_), .. })
                            && !synced
                        {
                            continue;
                        }
                        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
                        if target.shot_read_only == Some(true) && !matches!(
                            request,
                            ClientMsg::ListPendingApprovals { .. } | ClientMsg::SetLocale { .. } | ClientMsg::SelfUpdateStatus | ClientMsg::ListExtensions | ClientMsg::ListTests | ClientMsg::LookupSymbol { .. } | ClientMsg::SearchDecks { .. } | ClientMsg::SearchLibrary { .. } | ClientMsg::GetThreadArtifacts { .. } | ClientMsg::ListWorkspaces | ClientMsg::BrowseWorkspace { .. } | ClientMsg::ListFiles { .. } | ClientMsg::FindFiles { .. } | ClientMsg::ResolveFile { .. } | ClientMsg::ListAgents | ClientMsg::GetAgentStats | ClientMsg::GetAgentHistory { .. } | ClientMsg::GetPaperPdfMap { .. }
                                | ClientMsg::ReviewReports { action: fuzukue_proto::ReviewReportsAction::List, .. }
                                | ClientMsg::GetThreadTail { .. } | ClientMsg::GetThreadHistory { .. }
                                | ClientMsg::GetThreadHistoryFrom { .. } | ClientMsg::GetThreadJob { .. } | ClientMsg::GetThreadJobs { .. }
                                | ClientMsg::GetThreadJobReport { .. } | ClientMsg::GetThreadToolDetails { .. }
                                 | ClientMsg::GitHubReport { action: fuzukue_proto::GitHubReportAction::Status, .. }
                                | ClientMsg::Ledger { action: fuzukue_proto::LedgerAction::List, .. }
                                | ClientMsg::History { request: fuzukue_proto::HistoryRequest::List { .. } | fuzukue_proto::HistoryRequest::Diff { .. }, .. }
                                | ClientMsg::Git { request: fuzukue_proto::GitRequest::Status | fuzukue_proto::GitRequest::Diff { .. }, .. }
                        ) {
                            self.emit(ConnEvent::Status("shot: read-only connection blocked an outgoing command".into()));
                            continue;
                        }
                        let timing = crate::switch_timing::enabled().then(Instant::now);
                        send(ws, &msg)?;
                        if let Some(started) = timing {
                            crate::switch_timing::sent(request, started);
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return Ok(Transfer::Control(Control::Stop)),
                }
            }
            match ws.read() {
                Ok(frame @ (Message::Text(_) | Message::Binary(_))) => {
                    let received = self.send_latency.as_ref().filter(|_| synced)
                        .map(|latency| (latency, Instant::now()));
                    let timing = crate::switch_timing::enabled().then(Instant::now);
                    let decoded;
                    let text = match &frame {
                        Message::Text(text) => text.as_str(),
                        Message::Binary(bytes) => {
                            let Some(json) = fuzukue_proto::decompress_source_cards(bytes)? else { continue };
                            decoded = json;
                            &decoded
                        }
                        _ => unreachable!(),
                    };
                    let env: Envelope = serde_json::from_str(text)?;
                    if let Some(started) = timing {
                        crate::switch_timing::received(&env.event, frame.len(), started);
                    }
                    if matches!(frame, Message::Binary(_)) && !matches!(env.event, ServerEvent::SourceCards { .. }) {
                        continue;
                    }
                    if let Some((latency, at)) = received {
                        latency.record(&env, at);
                    }
                    match &env.event {
                        ServerEvent::Welcome { protocol, selection_scoped_transcripts, .. } => {
                            prompt_protocol = *protocol >= fuzukue_proto::DURABLE_PROMPT_PROTOCOL;
                            if resuming_transcripts && !selection_scoped_transcripts {
                                // A legacy server could interpret the scoped cursor as full-history progress.
                                self.transcript_resume.lock().unwrap().take();
                                cursor.seq = None;
                                return Ok(Transfer::RetryLegacy);
                            }
                            let capabilities = welcome_capabilities(text)?;
                            approval_queue = capabilities.approval_queue;
                            thread_edit_connection = capabilities.thread_edit_connection;
                            if !self.emit(ConnEvent::ApprovalQueueAvailable(approval_queue))
                                || !self.emit(ConnEvent::ThreadEditConnection(thread_edit_connection.clone()))
                            {
                                return Ok(Transfer::Control(Control::Stop));
                            }
                            welcomed = true;
                            scoped = *selection_scoped_transcripts;
                            if scoped {
                                cursor.seq = None;
                                if !self.emit(ConnEvent::AdvertisedTranscriptCache(std::mem::take(&mut advertised))) {
                                    return Ok(Transfer::Control(Control::Stop));
                                }
                            }
                        }
                        ServerEvent::DurablePromptHealth { epoch } if prompt_protocol
                            && self.prompt_outbox.is_some() && env.workspace == cursor.workspace =>
                        {
                            if prompt_epoch != *epoch || !prompt_ready {
                                prompt_epoch = *epoch;
                                prompt_ready = false;
                                self.emit(ConnEvent::DurableServer(*epoch));
                            }
                            continue;
                        }
                        ServerEvent::DurablePromptChanged if prompt_protocol
                            && self.prompt_outbox.is_some() && env.workspace == cursor.workspace =>
                        {
                            if let Some(id) = &cursor.workspace {
                                send(ws, &ClientMsg::InWorkspace {
                                    id: id.clone(), request: Box::new(ClientMsg::ListDurablePrompts),
                                })?;
                            }
                            continue;
                        }
                        ServerEvent::DurablePromptSnapshot { epoch, entries } if prompt_protocol
                            && env.workspace == cursor.workspace =>
                        {
                            if let Some((outbox, workspace)) = self.prompt_outbox.as_ref().zip(env.workspace.as_deref()) {
                                prompt_epoch = Some(*epoch);
                                prompt_ready = true;
                                prompt_poll = Instant::now();
                                self.emit(ConnEvent::DurableServer(Some(*epoch)));
                                match outbox.merge(&server, workspace, *epoch, entries.clone()) {
                                    Ok(_) => {
                                        last_prompt_error = None;
                                        self.emit(ConnEvent::DurableSyncError(false));
                                        self.emit(ConnEvent::OutboxChanged);
                                    }
                                    Err(error) => self.prompt_error(&mut last_prompt_error, format!("{error:#}")),
                                }
                            }
                            continue;
                        }
                        ServerEvent::DurablePromptReceipt { id, action, requested_revision, result, .. } if prompt_protocol => {
                            if let Some((outbox, workspace)) = self.prompt_outbox.as_ref().zip(env.workspace.as_deref()) {
                                match result {
                                    Ok((revision, receipt)) => match outbox.receipt(
                                        &server, workspace, id, *action, *requested_revision, *revision, *receipt,
                                    ) {
                                        Ok(changed) => {
                                            if last_prompt_error.take().is_some() {
                                                self.emit(ConnEvent::DurableSyncError(false));
                                            }
                                            if changed {
                                                prompt_poll = Instant::now();
                                                self.emit(ConnEvent::OutboxChanged);
                                            }
                                        }
                                        Err(error) => self.prompt_error(&mut last_prompt_error, format!("{error:#}")),
                                    },
                                    Err(error) => self.prompt_error(&mut last_prompt_error, error.clone()),
                                }
                            }
                            continue;
                        }
                        ServerEvent::ApprovalQueue { request, result: Ok(_) } if approval_snapshot == Some(*request) => {
                            approvals_armed = true;
                        }
                        ServerEvent::ThreadSync { .. } => synced = scoped,
                        ServerEvent::WorkspaceRequestDrafts { complete: true, .. } => {
                            request_feed_received = env.workspace.as_ref() == cursor.workspace.as_ref();
                        }
                        ServerEvent::ServerSwapNotice => {
                            cursor.update_reconnect = true;
                            crate::updater::server_restarting();
                            if welcomed {
                                self.owner.lock().unwrap().reap_after_exit();
                            }
                        }
                        ServerEvent::DrainStatus { status } if matches!(
                            status.progress,
                            fuzukue_proto::DrainProgress::Draining
                                | fuzukue_proto::DrainProgress::Forcing
                                | fuzukue_proto::DrainProgress::Ready
                        ) => {
                            cursor.update_reconnect |= status.reason == fuzukue_proto::DrainReason::Update;
                            crate::updater::server_restarting();
                        }
                        _ => {}
                    }
                    let prompt_selection = matches!(&env.event, ServerEvent::WorkspaceSelected { id, .. }
                        if !approval_workspace_seen || cursor.workspace.as_ref() != Some(id));
                    if let ServerEvent::WorkspaceSelected { id, replay } = &env.event {
                        if !approval_workspace_seen || cursor.workspace.as_ref() != Some(id) {
                            approvals_armed = false;
                            approval_snapshot = None;
                            request_feed_received = false;
                        }
                        if !approval_workspace_seen && cursor.update_reconnect {
                            fuzukue_proto::update_timing::record(fuzukue_proto::update_timing::Phase::ClientReconnect, None);
                            cursor.update_reconnect = false;
                        }
                        approval_workspace_seen = true;
                        prompt_poll = Instant::now();
                        if *replay || cursor.workspace.as_deref() != Some(id) {
                            synced = false;
                        }
                        cursor.pending_workspace_save |= cursor.workspace_selected(id, *replay);
                    } else if !scoped && env.seq > 0 {
                        cursor.seq = Some(env.seq);
                    }
                    if cursor.pending_workspace_save
                        && matches!(&env.event, ServerEvent::ThreadSync { .. } | ServerEvent::Threads { .. } if !scoped || synced)
                    {
                        cursor.pending_workspace_save = self.settings_path.as_deref().zip(cursor.workspace.as_deref())
                            .is_some_and(|(path, id)| {
                                let started = crate::switch_timing::enabled().then(Instant::now);
                                let result = crate::settings_file::save_workspace(path, id);
                                if let Some(started) = started {
                                    crate::switch_timing::phase("workspace_selection_saved", started);
                                }
                                if let Err(err) = result {
                                    eprintln!("{}", tr!("settings-cannot-save-workspace", err = format!("{err:#}")));
                                    return true;
                                }
                                false
                            });
                    }
                    if !self.emit(ConnEvent::Event(env)) {
                        return Ok(Transfer::Control(Control::Stop));
                    }
                    if prompt_selection && self.prompt_outbox.is_some() {
                        prompt_epoch = None;
                        prompt_ready = false;
                        last_prompt_error = None;
                        self.emit(ConnEvent::DurableServer(None));
                        self.emit(ConnEvent::DurableSyncError(false));
                        self.emit(ConnEvent::OutboxChanged);
                    }
                }
                Ok(Message::Close(_)) => anyhow::bail!(tr!("connection-server-closed")),
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Cursor;

    #[test]
    fn pdf_fetch_preserves_unicode_paths_and_reports_server_error() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for status in ["200 OK", "404 Not Found"] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 4096];
                let count = stream.read(&mut request).unwrap();
                let request = std::str::from_utf8(&request[..count]).unwrap();
                assert!(request.contains("%E6%9C%AC/%E3%81%8B%E3%82%99%20%E8%B3%87%E6%96%99.PDF"));
                let body = if status.starts_with("200") { "%PDF-1.4" } else { "Permission denied" };
                write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let target = super::HttpTarget::for_distribution_test(address);
        let path = "\u{672c}/\u{304b}\u{3099} \u{8cc7}\u{6599}.PDF";
        assert_eq!(target.fetch_pdf(path).unwrap(), b"%PDF-1.4");
        assert!(target.fetch_pdf(path).unwrap_err().contains("Permission denied"));
        server.join().unwrap();
    }

    #[test]
    fn unknown_saved_workspace_is_replaced_by_server_fallback() {
        let mut cursor = Cursor {
            workspace: Some("removed".into()),
            ..Cursor::default()
        };
        assert!(cursor.workspace_selected("labo", true));
        assert_eq!(cursor.workspace.as_deref(), Some("labo"));
        assert_eq!(cursor.seq, None);
        cursor.seq = Some(12);
        assert!(!cursor.workspace_selected("labo", false));
        assert_eq!(cursor.seq, Some(12));
        assert!(!cursor.workspace_selected("labo", true));
        assert_eq!(cursor.seq, None);
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    #[test]
    fn replayed_navigation_leaves_the_right_pane_closed() {
        use super::{ConnEvent, Envelope, ServerEvent};
        use crate::{RightPane, Workbench};
        use fuzukue_proto::Actor;
        use gpui_kit::AppContext as _;

        crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(|cx| {
            gpui_kit::init(cx);
            crate::math::init(cx);
            let (window, view) = gpui_kit::open_window(
                gpui_kit::component::TitleBar::window_options(),
                cx,
                |window, cx| cx.new(|cx| Workbench::new_with_target(window, cx, Some(Err("Not connected")))),
            ).unwrap();
            window.update(cx, |_, window, cx| {
                view.update(cx, |view, cx| {
                    let session = "thread-fixture".to_owned();
                    let path = "cards/design/fixture.md";
                    let send = |view: &mut Workbench, seq, event, window: &mut _, cx: &mut _| {
                        view.on_conn(ConnEvent::Event(Envelope { seq, workspace: None, event }), window, cx);
                    };
                    let open_file = ServerEvent::OpenFile {
                        session: session.clone(), path: path.into(), lines: None, view: None,
                    };
                    let edit = ServerEvent::ToolCall {
                        session: session.clone(), item: "edit".into(), actor: Actor::Claude,
                        name: "edit".into(), input: serde_json::json!({"paths": [path]}),
                    };
                    view.on_conn(ConnEvent::Connected, window, cx);
                    view.switch_session(session.clone(), cx);
                    send(view, 0, ServerEvent::Cards {
                        deck: String::new(),
                        cards: vec![serde_json::from_value(serde_json::json!({
                            "id": "fixture", "kind": "plan", "title": "Fixture", "status": "open",
                            "path": path, "links": [], "backlinks": [], "files": [], "body": "",
                            "external": false
                        })).unwrap()],
                        diagnostics: Vec::new(),
                    }, window, cx);
                    send(view, 1, open_file.clone(), window, cx);
                    assert_eq!(view.right, RightPane::None);
                    send(view, 2, edit.clone(), window, cx);
                    assert_eq!(view.right, RightPane::None);

                    send(view, 2, ServerEvent::Threads { revision: 0, threads: Vec::new() }, window, cx);
                    view.switch_session(session.clone(), cx);
                    send(view, 3, ServerEvent::ThreadRestored {
                        session, events: vec![open_file.clone(), edit.clone()],
                    }, window, cx);
                    assert_eq!(view.right, RightPane::None);

                    send(view, 0, open_file, window, cx);
                    assert_eq!(view.right, RightPane::Source);
                    assert!(view.source.active_id().is_some());
                    send(view, 4, edit, window, cx);
                    assert_eq!(view.right, RightPane::Card);
                    assert_eq!(view.selected.as_deref(), Some("fixture"));
                });
            }).unwrap();
            cx.spawn(async move |cx| {
                let _ = cx.update(|cx| cx.quit());
            }).detach();
        });
    }
}

fn welcome_capabilities(frame: &str) -> serde_json::Result<fuzukue_proto::WelcomeCapabilities> {
    #[derive(serde::Deserialize)]
    struct Welcome {
        event: fuzukue_proto::WelcomeCapabilities,
    }
    serde_json::from_str::<Welcome>(frame).map(|welcome| welcome.event)
}

fn send(ws: &mut Socket, msg: &ClientMsg) -> anyhow::Result<()> {
    ws.send(Message::Text(serde_json::to_string(msg)?.into()))?;
    Ok(())
}
