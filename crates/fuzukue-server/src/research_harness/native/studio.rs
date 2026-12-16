//! Foreground, loopback-only review of a single user-selected project.
//! Only static bundled files are served. All data, including reads, requires
//! the launcher capability and an exact same-origin JSON POST.
use std::ffi::OsString;
use std::io::Write;
use std::net::Ipv4Addr;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

mod project;
mod slide;

const USAGE: &str = "\
Usage: fuzukue-server research-harness studio writing --root DIR [ID...] [--port N]
       fuzukue-server research-harness studio slide --root WORKSPACE TALK/slide-harness.toml [--port N]
Private offline Writing editor / Slide review. Open the printed URL locally.
The URL is a secret. Default port: automatically assigned on 127.0.0.1.
Stop with Ctrl+C. No browser, build command or external service is started.";

pub(super) fn run(args: &[OsString]) -> Result<i32> {
    let args = args
        .iter()
        .map(|s| s.to_str().context("studio expects UTF-8 arguments"))
        .collect::<Result<Vec<_>>>()?;
    if matches!(
        args.as_slice(),
        ["--help" | "-h"] | ["writing" | "slide", "--help" | "-h"]
    ) {
        println!("{USAGE}");
        return Ok(0);
    }
    let [family @ ("writing" | "slide"), "--root", dir, rest @ ..] = args.as_slice() else {
        eprintln!("{USAGE}");
        return Ok(2);
    };
    ensure!(
        !dir.is_empty()
            && !dir.starts_with('-')
            && !Path::new(dir)
                .components()
                .any(|c| c == Component::ParentDir),
        "expected an explicit root without traversal"
    );
    let raw = std::env::current_dir()?.canonicalize()?.join(dir);
    let root = raw.canonicalize()?;
    ensure!(
        root.is_dir()
            && raw
                .ancestors()
                .filter(|p| !p.as_os_str().is_empty())
                .all(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())),
        "use the actual root directory, without symlinks"
    );
    let (rest, port) = match rest {
        [rest @ .., "--port", number] => (rest, number.parse::<u16>().context("invalid port")?),
        _ => (rest, 0),
    };
    let mode = match (*family, rest) {
        ("writing", ids) => Mode::Writing(project::cards(&root, ids)?),
        ("slide", [config]) if !config.starts_with('-') && config.ends_with(".toml") => {
            let path = project::checked(&root, Path::new(config))?;
            ensure!(path.is_file(), "expected a slide configuration");
            Mode::Slide((*config).to_owned())
        }
        _ => bail!("{USAGE}"),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(serve(root, mode, port))?;
    Ok(0)
}

enum Mode {
    Writing(Vec<String>),
    Slide(String),
}

struct Session {
    root: PathBuf,
    mode: Mode,
    host: String,
    token: String,
    operations: Arc<Semaphore>,
}

fn random_hex<const N: usize>() -> Result<String> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("no OS randomness"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

async fn serve(root: PathBuf, mode: Mode, port: u16) -> Result<()> {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let session = Arc::new(Session {
        root,
        mode,
        host: listener.local_addr()?.to_string(),
        token: random_hex::<32>()?,
        operations: Arc::new(Semaphore::new(1)),
    });
    let app = Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("studio/index.html")) }),
        )
        .route(
            "/ui.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("studio/ui.js"),
                )
            }),
        )
        .route("/api", post(request))
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(session.clone(), protect))
        .with_state(session.clone());
    // The fragment never appears in an HTTP request or the referrer.
    println!("http://{}/#{}", session.host, session.token);
    std::io::stdout().flush()?;
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

fn only<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = h.get_all(name).iter();
    let first = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(first)
}

async fn protect(State(session): State<Arc<Session>>, req: Request, next: Next) -> Response {
    let h = req.headers();
    if only(h, "host") != Some(session.host.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if req.uri().path() == "/api"
        && (only(h, "origin") != Some(format!("http://{}", session.host).as_str())
            || only(h, "content-type") != Some("application/json")
            || !bool::from(
                only(h, "x-fuzukue-session")
                    .unwrap_or_default()
                    .as_bytes()
                    .ct_eq(session.token.as_bytes()),
            ))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(req).await;
    for (k, v) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("cross-origin-resource-policy", "same-origin"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; connect-src 'self'; frame-src 'self'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    ] {
        response
            .headers_mut()
            .insert(k, axum::http::HeaderValue::from_static(v));
    }
    response
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Open,
    Inspect {
        id: String,
    },
    Preview {
        id: String,
        revision: String,
        content: String,
    },
    Save {
        id: String,
        revision: String,
        content: String,
    },
    Note {
        id: String,
        revision: String,
        text: String,
        #[serde(default)]
        quote: String,
        #[serde(default)]
        target: String,
        point: Option<[f64; 2]>,
        image: Option<usize>,
        #[serde(default)]
        kind: String,
    },
    SlideNote {
        id: String,
        revision: String,
        note: String,
        op: ReviewOp,
        text: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReviewOp {
    Edit,
    Resolve,
    Reopen,
    Delete,
    Restore,
}

async fn request(State(s): State<Arc<Session>>, Json(action): Json<Action>) -> Response {
    let Ok(permit) = s.operations.clone().try_acquire_owned() else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error":"別の処理が進行中。完了後にもう一度実行してください。"})),
        )
            .into_response();
    };
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        s.handle(action)
    })
    .await;
    match result {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(error)) => {
            let message = format!("{error:#}");
            let status = if message.contains("EDIT-CONFLICT") || message.contains("STALE") {
                StatusCode::CONFLICT
            } else {
                StatusCode::UNPROCESSABLE_ENTITY
            };
            (status, Json(json!({"error":message}))).into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

impl Session {
    fn handle(&self, action: Action) -> Result<Value> {
        ensure!(
            self.root.canonicalize()? == self.root,
            "selected root changed"
        );
        if let Action::Note { text, quote, .. } = &action {
            ensure!(
                !text.trim().is_empty()
                    && text.chars().count() <= 6000
                    && quote.chars().count() <= 2400
                    && !text.contains('\0')
                    && !quote.contains('\0'),
                "invalid comment or quote"
            );
        }
        match &self.mode {
            Mode::Writing(ids) => project::writing(&self.root, ids, action),
            Mode::Slide(config) => slide::review(&self.root, config, action),
        }
    }
}
