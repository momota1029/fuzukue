//! Operator controls on the direct loopback listener, independent of the WebSocket.
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{DrainReason, Update, WaitAction, WaitControl};

pub(crate) const PATH: &str = "/self-update/wait";
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) const PACKAGE_SHUTDOWN: &str = "/self-update/package-shutdown";

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn package_marker() -> Option<std::path::PathBuf> {
    if crate::linux_package() {
        std::env::var_os("FUZUKUE_LINUX_PACKAGE_TRIAL")
    } else if crate::macos_package() {
        std::env::var_os("FUZUKUE_MACOS_PACKAGE_TRIAL")
    } else {
        None
    }.map(Into::into)
}

#[derive(Clone)]
pub(crate) struct PackageTrial {
    marker: std::path::PathBuf,
    #[cfg(target_os = "linux")]
    nonce: Vec<u8>,
}

impl PackageTrial {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn detect() -> Option<Self> {
        let marker = package_marker()?;
        #[cfg(target_os = "linux")]
        let nonce = std::fs::read(&marker).ok()?;
        #[cfg(target_os = "macos")]
        if !marker.exists() {
            return None;
        }
        Some(Self {
            marker,
            #[cfg(target_os = "linux")]
            nonce,
        })
    }

    pub(crate) fn active(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            // A later update writes a new nonce to the same path.
            std::fs::read(&self.marker).is_ok_and(|nonce| nonce == self.nonce)
        }
        #[cfg(not(target_os = "linux"))]
        self.marker.exists()
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) async fn hold_package_requests(
    State(trial): State<PackageTrial>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    if request.uri().path() != super::HEALTH_ROUTE && trial.active() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    next.run(request).await
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Deserialize)]
pub(crate) struct PackageShutdown {
    pid: u32,
    token: String,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) async fn shutdown_package(
    State(app): State<Arc<crate::App>>,
    headers: HeaderMap,
    Json(request): Json<PackageShutdown>,
) -> Result<StatusCode, (StatusCode, String)> {
    let update = local_update(&app, &headers).map_err(|(status, message)| (status, message.to_owned()))?;
    let marker = package_marker().ok_or_else(|| (StatusCode::NOT_FOUND, "Packaged update is unavailable.".to_owned()))?;
    // Only the installer running under the server's account can read
    // the nonce in the private install directory.
    if request.pid != std::process::id() || request.token.is_empty()
        || !tokio::fs::read_to_string(marker).await.is_ok_and(|secret| secret.trim() == request.token)
    {
        return Err((StatusCode::FORBIDDEN, "Invalid package shutdown request.".into()));
    }
    update.shutdown_for_package(&app).await.map_err(|error| {
        let message = if error.is::<super::planned::ActivityUnknown>() {
            tracing::warn!(%error, "Package shutdown refused");
            error.to_string()
        } else {
            "Work is active or could not be saved.".into()
        };
        (StatusCode::CONFLICT, message)
    })?;
    Ok(StatusCode::NO_CONTENT)
}

type Error = (StatusCode, &'static str);

fn local_update<'a>(app: &'a crate::App, headers: &HeaderMap) -> Result<&'a Update, Error> {
    // Require a numeric loopback Host and reject browser-originated requests.
    // The remote middleware also checks the actual peer and listener.
    let mut hosts = headers.get_all(header::HOST).iter();
    let host = hosts.next().and_then(|host| host.to_str().ok());
    let loopback = host.is_some_and(|host| {
        host.parse::<SocketAddr>()
            .is_ok_and(|addr| addr.ip().is_loopback())
            || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
            || host == "[::1]"
    });
    if !loopback || hosts.next().is_some() || headers.contains_key(header::ORIGIN) {
        return Err((
            StatusCode::FORBIDDEN,
            "Use a direct loopback address from the server host.",
        ));
    }
    app.self_update
        .get()
        .map(Arc::as_ref)
        .ok_or((StatusCode::NOT_FOUND, "Self-update is unavailable."))
}

#[derive(Deserialize)]
pub(crate) struct StatusQuery {
    #[serde(default)]
    package_idle: bool,
}

pub(crate) async fn status(
    State(app): State<Arc<crate::App>>,
    Query(query): Query<StatusQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, Error> {
    let update = local_update(&app, &headers)?;
    let control = *update.wait_control.lock().unwrap();
    if query.package_idle {
        if !cfg!(target_os = "macos") || std::env::var_os("FUZUKUE_MACOS_PACKAGE").is_none() {
            return Err((StatusCode::NOT_FOUND, "Packaged update is unavailable."));
        }
        // Older package installers use this probe before an independent stop.
        // A snapshot cannot reserve the server's admission gate for that stop.
        return Ok(Json(json!({ "idle": false, "pid": std::process::id() })));
    }
    let Some((started_at, DrainReason::Update)) = control.owner() else {
        return Err((StatusCode::CONFLICT, "No update is draining."));
    };
    Ok(Json(json!({
        "started_at": started_at,
        "accepts_controls": matches!(control, WaitControl::Open(..) | WaitControl::Planned(_, _, None)),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Control {
    started_at: i64,
    action: WaitAction,
    #[serde(default)]
    confirm: bool,
}

pub(crate) async fn control(
    State(app): State<Arc<crate::App>>,
    headers: HeaderMap,
    Json(request): Json<Control>,
) -> Result<StatusCode, Error> {
    let update = local_update(&app, &headers)?;
    if request.action == WaitAction::Force && !request.confirm {
        return Err((
            StatusCode::BAD_REQUEST,
            "Force requires confirm=true after operator approval.",
        ));
    }
    update
        .control_wait(request.started_at, request.action)
        .map_err(|_| {
            (
                StatusCode::CONFLICT,
                "This update wait is no longer accepting controls.",
            )
        })?;
    Ok(StatusCode::ACCEPTED)
}
