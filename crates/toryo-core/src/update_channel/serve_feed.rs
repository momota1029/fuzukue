use super::{revision, Role, LINUX_X64, WINDOWS_LAUNCHER, WINDOWS_X64};
use axum::{
    body::Body,
    extract::{ConnectInfo, State},
    http::{header, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use fuzukue_server_protocol::update::operator;
use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
};
use tokio::{fs, io::AsyncReadExt, net::TcpListener};

pub(super) async fn serve(root: &Path, address: SocketAddr) -> anyhow::Result<()> {
    anyhow::ensure!(
        address.port() != 0 && (address.ip().is_loopback() || operator::is_tailscale(address.ip())),
        "The feed address must be loopback or Tailscale with a fixed port"
    );
    let root = fs::canonicalize(root).await?;
    anyhow::ensure!(root.is_dir(), "The feed must be a directory");
    let listener = TcpListener::bind(address).await?;
    let router = Router::new()
        .route("/{*path}", get(serve_file))
        .with_state((root, address));
    eprintln!("Signed update feed at http://{address}");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

fn published_path(path: &str) -> Option<&Path> {
    let relative = path.strip_prefix('/')?;
    let parts: Vec<_> = relative.split('/').collect();
    match parts.as_slice() {
        ["channels", "dogfood" | "stable", "manifest.json"] => {}
        ["releases", rev, "manifest.json"] if revision(rev).is_ok() => {}
        ["releases", rev, "artifacts", role, platform, file] if revision(rev).is_ok() => {
            let role = Role::parse(role).ok()?;
            let platform = [LINUX_X64, WINDOWS_X64]
                .into_iter()
                .find(|p| p.name() == *platform)?;
            let names = platform.files(role);
            let windows_launcher = platform == WINDOWS_X64
                && role == Role::Server
                && [WINDOWS_LAUNCHER, "fuzukue-launcher.exe", "fuzukue.ico"].contains(file);
            if !names.iter().any(|name| name == file) && !windows_launcher {
                return None;
            }
        }
        _ => return None,
    }
    Some(Path::new(relative))
}

async fn serve_file(
    State((root, address)): State<(PathBuf, SocketAddr)>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    uri: Uri,
) -> Response {
    if !operator::permits(address.ip(), peer.ip()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(relative) = published_path(uri.path()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let path = root.join(relative);
    if fs::canonicalize(&path).await.ok().as_deref() != Some(path.as_path())
        || !fs::metadata(&path)
            .await
            .is_ok_and(|metadata| metadata.is_file())
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(file) = fs::File::open(path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(metadata) = file.metadata().await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !metadata.is_file() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let stream = futures_util::stream::try_unfold(file, |mut file| async {
        let mut chunk = vec![0; 64 * 1024];
        let read = file.read(&mut chunk).await?;
        chunk.truncate(read);
        Ok::<_, io::Error>((read != 0).then_some((chunk, file)))
    });
    (
        [
            (header::CONTENT_LENGTH, metadata.len().to_string()),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_channel_serve_feed_exposes_only_publication_paths() {
        let rev = "a".repeat(40);
        assert!(published_path("/channels/dogfood/manifest.json").is_some());
        assert!(published_path(&format!(
            "/releases/{rev}/artifacts/client/windows-x64/fuzukue-client.exe"
        ))
        .is_some());
        assert!(published_path(&format!(
            "/releases/{rev}/artifacts/toryo/linux-x64/toryo-server"
        ))
        .is_some());
        assert!(published_path(&format!(
            "/releases/{rev}/artifacts/server/windows-x64/dogfood-windows.ps1"
        ))
        .is_some());
        for path in [
            "/trusted-public-key".to_owned(),
            "/channels/dogfood/../owner-key".to_owned(),
            "/releases/../manifest.json".to_owned(),
            format!("/releases/{rev}/artifacts/client/windows-x64/fuzukue-server.exe"),
            format!("/releases/{rev}/artifacts/client/windows-x64/%2e%2e"),
        ] {
            assert!(published_path(&path).is_none(), "{path}");
        }
    }
}
