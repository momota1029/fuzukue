//! The client identifies a registered manuscript and supplies only a basename.
//! Resolve on the owner while a rename cannot change the document's location.
use super::{
    error, send,
    ui::{protected, safe_path},
    valid_locator, Server,
};
use crate::{
    bridge::{MissingCapability, RemoteError},
    settings::Toryo,
};
use fuzukue_server_protocol::{
    yumark_images::{matches_image, valid_name},
    DocumentLocator, Response, ENVIRONMENT_DOCUMENT_ROOT, MAX_YUMARK_IMAGE_BYTES,
};
use std::path::Path;
use tokio::io::AsyncWrite;

fn denied() -> Response {
    error(
        "invalid_request",
        "Invalid, protected or unavailable image path",
    )
}

fn owner_error(cause: anyhow::Error) -> Response {
    if cause.is::<MissingCapability>() {
        return error(
            "unsupported_capability",
            "Update Toryo to transfer Yumark images",
        );
    }
    match cause.downcast_ref::<RemoteError>().map(RemoteError::kind) {
        Some("DocumentDestinationExists") => error("already_exists", "No free image name"),
        Some("DocumentTooLarge") => error("file_too_large", "Image exceeds 4 MiB"),
        Some(_) => denied(),
        None => error(
            "toryo_unavailable",
            "Could not transfer the manuscript image",
        ),
    }
}

fn allowed(route: &Toryo, path: &str) -> bool {
    safe_path(path)
        && !route
            .protected_paths
            .iter()
            .any(|rule| protected(path, rule))
}

fn sibling(entry: &str, name: &str) -> String {
    let dir = entry.rfind('/').map_or("", |i| &entry[..=i]);
    format!("{dir}{name}")
}

fn candidates(name: &str) -> impl Iterator<Item = String> + '_ {
    // Preserve both extension spelling and UTF-8 boundaries on long basenames.
    let (stem, ext) = name.rsplit_once('.').expect("validated image name");
    std::iter::once(name.to_owned()).chain((2..=256).map(move |index| {
        let suffix = format!("-{index}.{ext}");
        let prefix = &stem[..stem.floor_char_boundary(255 - suffix.len())];
        format!("{prefix}{suffix}")
    }))
}

impl Server {
    fn image_route(
        &self,
        id: &str,
        locator: &DocumentLocator,
        name: &str,
    ) -> Result<Toryo, Response> {
        let (stored, route) = self.document_route(id)?;
        let path = &locator.relative_path;
        if stored != *locator
            || !valid_locator(locator)
            || (locator.root_id != ENVIRONMENT_DOCUMENT_ROOT
                && locator.root_id != route.project_workspace)
            || !Path::new(path)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("yu"))
            || !valid_name(name)
            || !allowed(&route, path)
            || !allowed(&route, &sibling(path, name))
        {
            return Err(denied());
        }
        Ok(route)
    }

    pub(super) async fn import_yumark_image(
        &self,
        id: &str,
        locator: &DocumentLocator,
        name: &str,
        bytes: &[u8],
    ) -> Response {
        let _paths = self.document_paths.read().await;
        let route = match self.image_route(id, locator, name) {
            Ok(route) => route,
            Err(reason) => return reason,
        };
        if !route.writable || !matches_image(name, bytes) {
            return denied();
        }
        let names: Vec<_> = candidates(name)
            .filter(|n| allowed(&route, &sibling(&locator.relative_path, n)))
            .collect();
        match route.import_yumark_image(locator, &names, bytes).await {
            Ok(name) if names.contains(&name) => Response::YumarkImageImported { name },
            Ok(_) => denied(),
            Err(cause) => owner_error(cause),
        }
    }

    pub(super) async fn send_yumark_image(
        &self,
        id: String,
        locator: &DocumentLocator,
        name: &str,
        output: &mut (impl AsyncWrite + Unpin),
    ) -> anyhow::Result<()> {
        let snapshot = async {
            let _paths = self.document_paths.read().await;
            let route = self.image_route(&id, locator, name)?;
            let mut stream = route
                .yumark_image_stream(locator, name)
                .await
                .map_err(owner_error)?;
            let first = stream.next_file_chunk().await.map_err(owner_error)?;
            if first.size == 0
                || first.size > MAX_YUMARK_IMAGE_BYTES as u64
                || first.pdf_revision.is_some()
                || !matches!(first.media_type.as_str(), "image/png" | "image/jpeg")
            {
                return Err(denied());
            }
            Ok((stream, first))
        }
        .await;
        match snapshot {
            Ok((stream, chunk)) => Self::send_snapshot(id, stream, chunk, output).await,
            Err(reason) => send(output, reason).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn siblings_stay_under_the_document_parent() {
        assert_eq!(sibling("a.yu", "a.JPG"), "a.JPG");
        assert_eq!(sibling("d:/論文/章.yu", "図.png"), "d:/論文/図.png");
        assert_eq!(sibling("/a.yu", "a.png"), "/a.png");
        assert_eq!(candidates("図.png").nth(1).unwrap(), "図-2.png");
        let long = format!("{}.JpEg", "図".repeat(83));
        assert!(candidates(&long).all(|n| valid_name(&n)));
    }

    #[tokio::test]
    async fn owner_round_trip_with_collision_and_stale_locator() -> anyhow::Result<()> {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        use fuzukue_server_protocol::{negotiation::Hello, yumark_images::parts, Request};
        use std::{fs, process::Command, sync::Arc};
        use toryo_core::{
            local::Embedded, ActorId, CopyBackend, ProcessRunner, RequestId, ToryoCore,
        };

        async fn exchange(
            server: &Server,
            requests: impl IntoIterator<Item = Request>,
        ) -> anyhow::Result<Vec<Response>> {
            let mut input = Vec::new();
            for request in std::iter::once(Request::Hello {
                offer: Hello::local(&[]).with_writing(),
            })
            .chain(requests)
            {
                serde_json::to_writer(&mut input, &request)?;
                input.push(b'\n');
            }
            let mut output = Vec::new();
            server.client(&input[..], &mut output).await?;
            let mut replies = serde_json::Deserializer::from_slice(&output).into_iter::<Response>();
            assert!(
                matches!(replies.next().transpose()?, Some(Response::HelloAck {ack}) if ack.writing().yumark_images)
            );
            Ok(replies.collect::<Result<_, _>>()?)
        }

        let home = tempfile::tempdir()?;
        let root = home.path().join("root");
        let folder = root.join("slides");
        fs::create_dir_all(&folder)?;
        assert!(Command::new("git")
            .args(["init", "--quiet", "--template="])
            .current_dir(&root)
            .status()?
            .success());
        fs::write(folder.join("main.yu"), "...")?;
        fs::write(folder.join("図.png"), b"existing")?;
        let core = ToryoCore::with_components(
            home.path().join("toryo"),
            Arc::new(CopyBackend),
            Arc::new(ProcessRunner),
            Default::default(),
        )?;
        let actor = ActorId("slides".into());
        let workspace = core
            .register_workspace(
                &actor,
                &RequestId("register".into()),
                &root,
                Default::default(),
            )?
            .accepted;
        let mut server = super::super::document_tests::fixture(home.path())?;
        server.settings = toml::from_str(
            "port=0\ntoryo=[]\ndefault_workspace='slides'\n[models]\nfront='fixture'",
        )?;
        server
            .settings
            .attach_workspace(workspace.id.0.clone(), Embedded::new(core, actor)?);
        let locator = DocumentLocator {
            toryo_id: "slides".into(),
            root_id: workspace.id.0,
            relative_path: "slides/main.yu".into(),
        };
        let Response::Document { document } = server.dispatch(Request::RegisterDocument {
            locator: locator.clone(),
            display_name: "main.yu".into(),
            origin_thread_id: None,
        })?
        else {
            anyhow::bail!("register manuscript")
        };

        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.resize(1_111_111, 123);
        let header = Request::ImportYumarkImage {
            document_id: document.id.clone(),
            locator: locator.clone(),
            name: "図.png".into(),
            size: bytes.len(),
        };
        let result = exchange(
            &server,
            std::iter::once(header.clone()).chain(parts(&bytes).take(1)),
        )
        .await?;
        assert!(matches!(&result[..], [Response::Error { .. }]));
        assert!(!folder.join("図-2.png").exists());
        let result = exchange(&server, std::iter::once(header).chain(parts(&bytes))).await?;
        assert!(
            matches!(&result[..], [Response::YumarkImageImported {name}] if name=="図-2.png"),
            "{result:?}"
        );
        assert_eq!(fs::read(folder.join("図.png"))?, b"existing");
        assert!(fs::read(folder.join("図-2.png"))? == bytes);

        let read = Request::ReadYumarkImage {
            document_id: document.id.clone(),
            locator: locator.clone(),
            name: "図-2.png".into(),
        };
        let mut received = Vec::new();
        for response in exchange(&server, [read]).await? {
            let Response::FileChunk { document_id, chunk } = response else {
                anyhow::bail!("missing image chunk")
            };
            assert_eq!(document_id, document.id);
            assert_eq!(chunk.offset, received.len() as u64);
            STANDARD.decode_vec(chunk.data, &mut received)?;
        }
        assert!(received == bytes);

        let stale = DocumentLocator {
            relative_path: "other.yu".into(),
            ..locator
        };
        assert!(matches!(
            server
                .import_yumark_image(&document.id, &stale, "bad.png", &bytes)
                .await,
            Response::Error { .. }
        ));
        assert!(!root.join("bad.png").exists());
        Ok(())
    }
}
