//! Workspace-local storage for raster images returned by backend tools.

use std::{
    fs::{self, File},
    io::{Cursor, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use axum::{
    extract::{Query, State},
    http::{header, HeaderValue, StatusCode},
    response::Response,
};
use base64::prelude::{Engine, BASE64_STANDARD};
use fuzukue_proto::{MAX_TOOL_IMAGE_BYTES, MAX_TOOL_IMAGES_PER_RESULT};
use image::{ImageFormat, ImageReader};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::App;

const MAX_FILES: usize = 1024;
const MAX_BYTES: u64 = 128 * 1024 * 1024;

pub(crate) struct Store {
    dir: PathBuf,
    writes: Mutex<()>,
}

impl Store {
    pub(crate) fn new(state: &Path) -> Self {
        Self { dir: state.join("tool-images"), writes: Mutex::new(()) }
    }

    fn save(&self, part: &Value) -> Option<String> {
        let (mime, data) = if part["source"]["type"] == "base64" {
            (part["source"]["media_type"].as_str()?, part["source"]["data"].as_str()?)
        } else if part.get("source").is_none() {
            (part["mimeType"].as_str()?, part["data"].as_str()?)
        } else {
            return None;
        };
        let (format, ext) = match mime {
            "image/png" => (ImageFormat::Png, "png"),
            "image/jpeg" => (ImageFormat::Jpeg, "jpg"),
            "image/gif" => (ImageFormat::Gif, "gif"),
            "image/webp" => (ImageFormat::WebP, "webp"),
            _ => return None,
        };
        let cap = MAX_TOOL_IMAGE_BYTES as usize;
        if data.len() > cap.div_ceil(3) * 4 {
            return None;
        }
        let bytes = BASE64_STANDARD.decode(data).ok()?;
        if bytes.len() > cap {
            return None;
        }

        let id = format!("{:x}.{ext}", Sha256::digest(&bytes));
        let _lock = self.writes.lock().ok()?;
        if self.open(&id).is_some() {
            return Some(id);
        }
        crate::durable::create_dir_all(&self.dir).ok()?;
        if !fs::symlink_metadata(&self.dir).ok()?.is_dir() {
            return None;
        }
        let mut count = 0;
        let mut used = bytes.len() as u64;
        for entry in fs::read_dir(&self.dir).ok()? {
            let entry = entry.ok()?;
            let metadata = entry.metadata().ok()?;
            used = used.saturating_add(metadata.len());
            count += 1;
            if count >= MAX_FILES || used > MAX_BYTES {
                return None;
            }
        }
        let mut reader = ImageReader::with_format(Cursor::new(&bytes), format);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);
        reader.decode().ok()?;

        let mut file = tempfile::NamedTempFile::new_in(&self.dir).ok()?;
        file.write_all(&bytes).ok()?;
        file.as_file().sync_all().ok()?;
        file.persist_noclobber(self.dir.join(&id)).ok()?;
        crate::durable::sync_dir(&self.dir).ok()?;
        Some(id)
    }

    fn open(&self, id: &str) -> Option<File> {
        if !fuzukue_proto::is_tool_image_ref(id) {
            return None;
        }
        let state = self.dir.parent()?.canonicalize().ok()?;
        let path = state.join(self.dir.file_name()?).join(id);
        crate::mcp::workspace_read::open_regular_source(&path).ok()
    }
}

pub(crate) fn collect(
    store: Option<&Store>,
    parts: &[Value],
    summarize: impl FnOnce(&str) -> String,
) -> Option<(String, Vec<String>)> {
    let mut count = 0usize;
    let mut images = Vec::new();
    for part in parts.iter().filter(|part| part["type"] == "image") {
        count += 1;
        if count <= MAX_TOOL_IMAGES_PER_RESULT {
            if let Some(id) = store.and_then(|store| store.save(part)) {
                images.push(id);
            }
        }
    }
    if count == 0 {
        return None;
    }

    let mut output = summarize(&crate::capture::text_blocks(parts));
    if !output.is_empty() {
        output.push('\n');
    }
    let label = if count == 1 { "image" } else { "images" };
    output.push_str(&format!("[Tool returned {count} {label}]"));
    if images.len() < count {
        output.push_str(&format!(" [{} unavailable]", count - images.len()));
    }
    Some((output, images))
}

#[derive(serde::Deserialize)]
pub(crate) struct ImageQuery {
    workspace: Option<String>,
    folder: Option<String>,
    id: String,
}

pub(crate) async fn download(
    State(app): State<Arc<App>>,
    Query(query): Query<ImageQuery>,
) -> Result<Response, StatusCode> {
    let (app, _) = app.route_folder(query.workspace, query.folder.as_deref()).await.map_err(|_| StatusCode::NOT_FOUND)?;
    let id = query.id;
    let file = tokio::task::spawn_blocking(move || Store::new(&app.state_dir).open(&id))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let mut response = crate::file_browser::stream_file_with_limit(file, Some(MAX_TOOL_IMAGE_BYTES))?;
    response.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    Ok(response)
}

#[cfg(test)]
pub(crate) fn png_fixture() -> Vec<u8> {
    let mut png = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2).write_to(&mut png, ImageFormat::Png).unwrap();
    png.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::{to_bytes, Body}, extract::ConnectInfo, http::Request, Extension};
    use serde_json::json;
    use tower::ServiceExt as _;

    #[test]
    fn enforces_image_and_workspace_limits_and_keeps_saved_images() -> anyhow::Result<()> {
        let state = tempfile::tempdir()?;
        let store = Store::new(state.path());
        let image = json!({"type": "image", "mimeType": "image/png", "data": BASE64_STANDARD.encode(png_fixture())});
        let oversized = json!({"type": "image", "mimeType": "image/png", "data": "A".repeat(6 * 1024 * 1024)});
        let invalid = json!({"type": "image", "mimeType": "image/png", "data": "PGh0bWw+"});
        let remote = json!({"type": "image", "source": {"type": "url", "url": "https://example.invalid/image.png"}});
        let (output, images) = collect(Some(&store), &[image.clone(), invalid, remote, oversized], str::to_owned).unwrap();
        assert_eq!(output, "[Tool returned 4 images] [3 unavailable]");
        assert_eq!(images.len(), 1);
        assert_eq!(store.save(&image).as_ref(), images.first());
        assert!(store.open("../config").is_none());

        File::create(store.dir.join("quota-fixture"))?.set_len(MAX_BYTES)?;
        let other = json!({
            "type": "image", "mimeType": "image/png",
            "data": BASE64_STANDARD.encode({
                let mut png = Cursor::new(Vec::new());
                image::DynamicImage::new_rgb8(1, 1).write_to(&mut png, ImageFormat::Png)?;
                png.into_inner()
            }),
        });
        assert!(store.save(&other).is_none());
        assert_eq!(Store::new(state.path()).save(&image).as_ref(), images.first());
        let repeated = vec![image; MAX_TOOL_IMAGES_PER_RESULT + 1];
        let (output, images) = collect(Some(&store), &repeated, str::to_owned).unwrap();
        assert_eq!(images.len(), MAX_TOOL_IMAGES_PER_RESULT);
        assert!(output.ends_with("[1 unavailable]"));
        Ok(())
    }

    #[tokio::test]
    async fn retrieves_images_only_through_workspace_access() -> anyhow::Result<()> {
        let project = tempfile::tempdir()?;
        let state = tempfile::tempdir()?;
        let bytes = png_fixture();
        let image = json!({"type": "image", "mimeType": "image/png", "data": BASE64_STANDARD.encode(&bytes)});
        let id = Store::new(state.path()).save(&image).unwrap();
        let workspace = Arc::new(crate::Workspace::new(
            project.path().into(), "127.0.0.1:7878".into(), state.path().into(), Arc::new(crate::Hub::new()),
        ));
        let workspace_id = workspace.id.clone();
        let token = crate::remote::ensure_token(state.path(), false)?;
        let access = Arc::new(crate::remote::Access::new(state.path(), Default::default())?);
        let peer: std::net::SocketAddr = "192.168.1.25:1234".parse()?;
        let router = crate::router(App::fixture(workspace), access).layer(Extension(ConnectInfo(peer)));
        let request = |workspace: &str, id: &str, authorized: bool| {
            let mut request = Request::get(format!("/tool-image?workspace={workspace}&id={id}"));
            if authorized {
                request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
            }
            request.body(Body::empty()).unwrap()
        };

        let response = router.clone().oneshot(request(&workspace_id, &id, false)).await?;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = router.clone().oneshot(request(&workspace_id, &id, true)).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(to_bytes(response.into_body(), 1024).await?.as_ref(), bytes);
        let response = router.clone().oneshot(request("missing", &id, true)).await?;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let response = router.oneshot(request(&workspace_id, "..%2Fconfig", true)).await?;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        Ok(())
    }
}
