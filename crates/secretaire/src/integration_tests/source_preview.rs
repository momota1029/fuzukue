use super::{mcp_app, mcp_data, mcp_request_for, TempProject};
use anyhow::Result;
use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Request, StatusCode},
    Extension,
};
use fuzukue_i18n::Locale;
use fuzukue_proto::ServerEvent;
use fuzukue_view::{encode_file_path, source_file};
use image::{DynamicImage, ImageFormat};
use serde_json::json;
use std::{fs, io::Cursor, net::SocketAddr, os::unix::fs::symlink, sync::Arc};
use tower::ServiceExt;

const IMAGE: &str = "target/themes/sheet 100%.png";

#[tokio::test]
async fn editor_route_and_open_file_agree_on_workspace_previews() -> Result<()> {
    let project = TempProject::new()?;
    let app = mcp_app(&project);
    let root = project.path();
    fs::write(root.join(".gitignore"), "/target/\n")?;
    fs::create_dir_all(root.join("target/themes"))?;
    let mut png = Cursor::new(Vec::new());
    DynamicImage::new_rgba16(2464, 2255).write_to(&mut png, ImageFormat::Png)?;
    let png = png.into_inner();
    fs::write(root.join(IMAGE), &png)?;
    fs::write(root.join("source.txt"), "one\ntwo\n")?;
    fs::write(root.join("paper.tex"), "\\section{Synthetic example}\n")?;
    fs::write(root.join("binary.dat"), [0xff, 0x00])?;
    fs::write(root.join("corrupt.png"), &png[..16])?;
    fs::File::create(root.join("oversized.png"))?.set_len(source_file::MAX_BYTES + 1)?;
    let outside = TempProject::new()?;
    fs::write(outside.path().join("outside.txt"), "outside")?;
    symlink(outside.path().join("outside.txt"), root.join("outside.txt"))?;
    symlink(root.join(IMAGE), root.join("inside.png"))?;
    fs::hard_link(root.join("source.txt"), root.join("linked.txt"))?;

    let access = crate::remote::Access::new(&app.state_dir, Default::default())?;
    let router = crate::router(crate::App::fixture(app.clone()), Arc::new(access)).layer(
        Extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1234)))),
    );
    let get = |path: &str| {
        router.clone().oneshot(
            Request::get(format!(
                "/editor/{}?workspace={}",
                encode_file_path(path),
                app.id
            ))
            .body(Body::empty())
            .unwrap(),
        )
    };
    let session = app.hub.edit_threads(|store| store.create(None))?;
    let (_, mut live) = app.hub.subscribe_client(u64::MAX, true);
    let open = |arguments| {
        mcp_request_for(
            &app,
            &session,
            "tools/call",
            json!({
                "name": "open_file", "arguments": arguments,
            }),
        )
    };

    for (path, ty, bytes) in [
        (IMAGE, "image/png", png.as_slice()),
        ("inside.png", "image/png", png.as_slice()),
        (
            "linked.txt",
            "text/plain; charset=utf-8",
            &b"one\ntwo\n"[..],
        ),
    ] {
        let response = get(path).await?;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(response.headers()[header::CONTENT_TYPE], ty);
        assert_eq!(to_bytes(response.into_body(), bytes.len()).await?, bytes);
    }
    for (path, status, error) in [
        (
            "binary.dat",
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            source_file::PreviewError::Unsupported,
        ),
        (
            "corrupt.png",
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            source_file::PreviewError::Unsupported,
        ),
        (
            "oversized.png",
            StatusCode::PAYLOAD_TOO_LARGE,
            source_file::PreviewError::TooLarge,
        ),
        (
            "outside.txt",
            StatusCode::NOT_FOUND,
            source_file::PreviewError::Unavailable,
        ),
        (
            "missing.png",
            StatusCode::NOT_FOUND,
            source_file::PreviewError::Unavailable,
        ),
        (
            "target",
            StatusCode::NOT_FOUND,
            source_file::PreviewError::Unavailable,
        ),
    ] {
        let is_localized = |message: &str| {
            Locale::available().any(|locale| message.contains(locale.text(error.message_key())))
        };
        let response = get(path).await?;
        assert_eq!(response.status(), status, "{path}");
        let message = String::from_utf8(to_bytes(response.into_body(), 2048).await?.to_vec())?;
        assert!(is_localized(&message), "{message}");

        let result = open(json!({"path": path})).await;
        assert_eq!(result["isError"], true, "{result}");
        assert!(
            is_localized(result["content"][0]["text"].as_str().unwrap()),
            "{result}"
        );
        assert!(live.try_recv().is_err(), "{path} produced a UI event");
    }
    for (path, lines) in [(IMAGE, None), ("source.txt", Some((2, 2)))] {
        let args = if lines.is_some() {
            json!({"path": path, "line": 2})
        } else {
            json!({"path": path})
        };
        assert_eq!(
            mcp_data(&open(args).await),
            &json!({"path": path, "lines": lines})
        );
        assert!(matches!(live.try_recv()?.event,
            ServerEvent::OpenFile { session: id, path: file, lines: range, view: None }
            if id == session && file == path && range == lines));
    }

    let args = json!({"path": "paper.tex", "view": "source", "line": 1});
    let mut explicit = args.clone();
    explicit["folder"] = json!(app.front.default_folder().id());
    for args in [args, explicit] {
        let result = open(args).await;
        assert_eq!(mcp_data(&result), &json!({"path": "paper.tex", "lines": [1, 1], "view": "source"}));
        assert!(matches!(live.try_recv()?.event,
            ServerEvent::OpenFile { session: id, path, lines: Some((1, 1)), view: Some(fuzukue_proto::OpenFileView::Source) }
            if id == session && path == "paper.tex"));
    }
    for args in [
        json!({"path": "paper.tex", "view": "source", "folder": "other-fixture"}),
        json!({"path": "source.txt", "view": "source"}),
        json!({"path": "missing.tex", "view": "source"}),
        json!({"path": "paper.tex", "view": "pdf"}),
    ] {
        assert_eq!(open(args).await["isError"], true);
        assert!(live.try_recv().is_err());
    }
    Ok(())
}

#[test]
fn file_actions_resolve_uploads_from_the_selected_folder() -> Result<()> {
    let project = TempProject::new()?;
    let app = mcp_app(&project);
    let path = "inbox/2026-01-01/sample.txt";
    let upload = app.state_dir.join(path);
    fs::create_dir_all(upload.parent().unwrap())?;
    fs::write(&upload, "synthetic upload")?;

    let folder = app.front.default_folder();
    let resolved = crate::file_browser::resolve_file(&app, folder, path, true)?;
    assert_eq!(resolved.absolute.as_deref(), upload.canonicalize()?.to_str());
    assert!(resolved.deck.is_none());
    Ok(())
}

#[test]
fn chat_attachment_captures_the_target_before_a_workspace_alias_changes() -> Result<()> {
    let project = TempProject::new()?;
    let app = mcp_app(&project);
    let root = project.path();
    fs::write(root.join("original.tex"), "attached")?;
    fs::write(root.join("other.tex"), "unattached")?;
    symlink("original.tex", root.join("alias.tex"))?;
    let prefix = fuzukue_proto::WORKSPACE_FILE_REFERENCE_PREFIX;
    let alias = format!("{prefix}alias.tex");
    let mut prompt = fuzukue_proto::ClientMsg::PromptWithAttachments {
        session: String::new(),
        text: "Read the first attachment".into(),
        paths: vec![alias.clone()],
    };
    assert!(crate::prepare_prompt_thread(&app, &mut prompt)?.is_some());

    let mut overflow = vec![format!("{prefix}missing.tex"); fuzukue_proto::MAX_ATTACHMENTS + 1];
    let error = crate::capture_workspace_attachment_paths(root, &app.state_dir, &mut overflow).unwrap_err();
    assert_eq!(error.to_string(), "Too many attachments");

    let mut paths = vec![alias.clone()];
    crate::capture_workspace_attachment_paths(root, &app.state_dir, &mut paths)?;
    assert_eq!(paths, [format!("{prefix}original.tex")]);

    fs::remove_file(root.join("alias.tex"))?;
    symlink("other.tex", root.join("alias.tex"))?;
    assert!(crate::attachment_read_path(root, &app.state_dir, &alias).is_err());
    assert_eq!(crate::attachment_read_path(root, &app.state_dir, &paths[0])?,
        root.join("original.tex").canonicalize()?);

    fs::remove_file(root.join("original.tex"))?;
    symlink("other.tex", root.join("original.tex"))?;
    assert!(crate::attachment_read_path(root, &app.state_dir, &paths[0]).is_err());
    Ok(())
}

#[test]
fn saved_workspace_attachment_can_be_missing_after_a_rename() -> Result<()> {
    let project = TempProject::new()?;
    let app = mcp_app(&project);
    let root = project.path();
    let prefix = fuzukue_proto::WORKSPACE_FILE_REFERENCE_PREFIX;
    fs::write(root.join("draft.tex"), "moved")?;
    fs::write(root.join("notes.tex"), "still available")?;
    let paths = [format!("{prefix}draft.tex"), format!("{prefix}notes.tex")];
    fs::rename(root.join("draft.tex"), root.join("chapter.tex"))?;

    assert!(crate::with_attachments(root, &app.state_dir, "Read these", &paths).is_err());
    let (prompt, images) = crate::with_attachment_source(
        root, &app.state_dir, "Read these", &paths, crate::AttachmentSource::Saved,
    )?;
    assert!(prompt.starts_with("Read these"));
    assert!(prompt.contains(r#""kind":"unavailable workspace file""#));
    assert!(prompt.contains(r#""path":"draft.tex""#));
    assert!(prompt.contains(root.join("notes.tex").to_str().unwrap()));
    assert!(!prompt.contains("chapter.tex"));
    assert!(images.is_empty());
    Ok(())
}

#[test]
fn chat_attachment_references_a_workspace_file_without_copying() -> Result<()> {
    let project = TempProject::new()?;
    let app = mcp_app(&project);
    let root = project.path();
    fs::write(root.join("chapter.tex"), "A synthetic chapter")?;
    let prefix = fuzukue_proto::WORKSPACE_FILE_REFERENCE_PREFIX;
    let (prompt, images) = crate::with_attachments(root, &app.state_dir, "Read this", &[format!("{prefix}chapter.tex")])?;
    assert!(prompt.contains(r#""path":"chapter.tex""#));
    assert!(prompt.contains(root.join("chapter.tex").to_str().unwrap()));
    assert!(images.is_empty());

    let outside = TempProject::new()?;
    fs::write(outside.path().join("chapter.tex"), "outside")?;
    symlink(outside.path().join("chapter.tex"), root.join("alias.tex"))?;
    fs::write(root.join(".env"), "protected")?;
    for path in ["alias.tex", ".env", "missing.tex", "../chapter.tex", ".", "/chapter.tex"] {
        assert!(crate::with_attachments(root, &app.state_dir, "", &[format!("{prefix}{path}")]).is_err(), "{path}");
    }
    Ok(())
}
