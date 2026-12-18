use super::*;
use crate::{CopyBackend, ProcessRunner, Retention, RunSettings};
use fuzukue_server_protocol::{
    DOCUMENT_CHUNK_BYTES, FILE_CHUNK_BYTES, MAX_DOCUMENT_VIEW_BYTES, MAX_FILE_BYTES,
};
use std::sync::Arc;

fn fixture() -> anyhow::Result<(tempfile::TempDir, ToryoCore, ActorId, WorkspaceId)> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("repo");
    fs::create_dir(&root)?;
    assert!(Command::new("git")
        .args(["init", "--quiet", "--template="])
        .current_dir(&root)
        .status()?
        .success());
    let core = ToryoCore::with_components(
        dir.path().join("state"),
        Arc::new(CopyBackend),
        Arc::new(ProcessRunner),
        Retention::default(),
    )?;
    let actor = ActorId("owner".into());
    let ws = core
        .register_workspace(&actor, &"register".into(), &root, RunSettings::default())?
        .accepted
        .id;
    Ok((dir, core, actor, ws))
}

#[test]
fn edit_and_view_have_distinct_inclusive_limits() -> anyhow::Result<()> {
    let (dir, core, actor, ws) = fixture()?;
    let file = dir.path().join("repo/draft.tex");
    for limit in [MAX_DOCUMENT_BYTES, MAX_DOCUMENT_VIEW_BYTES] {
        for size in [limit - 1, limit, limit + 1] {
            fs::write(&file, "x".repeat(size))?;
            let edit = core.read_document(&actor, &ws, "draft.tex");
            if size <= MAX_DOCUMENT_BYTES {
                assert!(edit?.is_valid());
            } else {
                assert_eq!(edit, Err(Error::DocumentTooLarge));
            }
            let view =
                core.read_document_range(&actor, &ws, "draft.tex", 0, DOCUMENT_CHUNK_BYTES, None);
            if size > MAX_DOCUMENT_VIEW_BYTES {
                assert_eq!(view, Err(Error::DocumentTooLarge));
            } else {
                let chunk = view?;
                assert_eq!(chunk.total_bytes, size);
                assert_eq!(chunk.has_more, size > DOCUMENT_CHUNK_BYTES);
                if size > MAX_DOCUMENT_BYTES {
                    assert!(core
                        .write_document(&actor, &ws, "draft.tex", &chunk.revision, "short".into())
                        .is_err());
                    assert_eq!(fs::metadata(&file)?.len(), size as u64);
                }
            }
        }
    }
    for bytes in [b"a\0b", b"a\xffb"] {
        fs::write(&file, bytes)?;
        assert_eq!(
            core.read_document_range(&actor, &ws, "draft.tex", 0, 8, None),
            Err(Error::InvalidInput)
        );
    }
    Ok(())
}

#[test]
fn text_ranges_require_the_same_revision_and_complete_utf8() -> anyhow::Result<()> {
    let (dir, core, actor, ws) = fixture()?;
    let file = dir.path().join("repo/note.md");
    fs::write(&file, "a文🌸")?;
    let read = |offset, length, revision: Option<&str>| {
        core.read_document_range(&actor, &ws, "note.md", offset, length, revision)
    };
    let first = read(0, 3, None)?;
    let revision = Some(first.revision.as_str());
    assert_eq!(first.text, "a");
    assert!(first.has_more);
    assert_eq!(first.total_bytes, 8);
    assert_eq!(read(1, 7, None), Err(Error::InvalidInput));
    assert_eq!(read(2, 3, revision), Err(Error::InvalidInput));
    assert_eq!(read(1, 2, revision), Err(Error::InvalidInput));
    assert_eq!(read(1, 6, revision)?.text, "文");
    assert_eq!(read(4, 4, revision)?.text, "🌸");
    assert!(!read(8, 1, revision)?.has_more);
    assert_eq!(read(9, 1, revision), Err(Error::InvalidInput));
    assert_eq!(read(0, 0, None), Err(Error::InvalidInput));
    assert_eq!(
        read(0, DOCUMENT_CHUNK_BYTES + 1, None),
        Err(Error::InvalidInput)
    );
    // Replace with a different, same-size revision without relying on timestamp granularity.
    let next = file.with_extension("tmp");
    fs::write(&next, "b文🌸")?;
    fs::rename(next, &file)?;
    assert_eq!(read(1, 7, revision), Err(Error::DocumentRevisionChanged));
    assert_ne!(read(0, 8, None)?.revision, first.revision);
    fs::write(file, vec![1; DOCUMENT_CHUNK_BYTES])?;
    let escaped = crate::local::Response::DocumentRange(read(0, DOCUMENT_CHUNK_BYTES, None)?);
    assert!(serde_json::to_vec(&escaped)?.len() + 1 < 1024 * 1024);
    Ok(())
}

#[test]
fn binary_chunks_share_one_snapshot_until_replacement() -> anyhow::Result<()> {
    let (dir, core, actor, ws) = fixture()?;
    let file = dir.path().join("repo/source.pdf");
    fs::write(&file, vec![3; FILE_CHUNK_BYTES + 1])?;
    let first = core.read_file_chunk(&actor, &ws, "source.pdf", 0)?;
    let snapshot = || core.view_snapshot(file.canonicalize()?, None, true);
    let before = snapshot()?;
    let last = core.read_file_chunk(&actor, &ws, "source.pdf", FILE_CHUNK_BYTES as u64)?;
    assert_eq!(last.revision, first.revision);
    assert!(Arc::ptr_eq(&before, &snapshot()?));
    assert_eq!(
        core.read_file_chunk(&"other".into(), &ws, "source.pdf", 0),
        Err(Error::Forbidden)
    );
    fs::write(&file, b"changed")?;
    assert!(!Arc::ptr_eq(&before, &snapshot()?));
    assert_ne!(
        last.revision,
        core.read_file_chunk(&actor, &ws, "source.pdf", 1)?.revision
    );
    assert_eq!(
        core.read_file_chunk_at_revision(&actor, &ws, "source.pdf", 0, Some(&last.revision)),
        Err(Error::DocumentRevisionChanged)
    );
    File::create(&file)?.set_len(MAX_FILE_BYTES)?;
    assert_eq!(
        core.read_file_chunk(&actor, &ws, "source.pdf", 0)?.size,
        MAX_FILE_BYTES
    );
    File::create(file)?.set_len(MAX_FILE_BYTES + 1)?;
    assert_eq!(
        core.read_file_chunk(&actor, &ws, "source.pdf", 0),
        Err(Error::DocumentTooLarge)
    );
    Ok(())
}

#[test]
fn preflight_lists_each_applicable_limit_and_observe_uses_eligible_files() -> anyhow::Result<()> {
    let (dir, core, actor, ws) = fixture()?;
    let root = dir.path().join("repo");
    fs::create_dir(root.join("章"))?;
    for (path, size) in [
        ("fits.md", MAX_DOCUMENT_BYTES as u64),
        ("章/long.tex", MAX_DOCUMENT_BYTES as u64 + 1),
        ("talk.HTML", MAX_DOCUMENT_VIEW_BYTES as u64 + 1),
        (".git/skip", MAX_FILE_BYTES + 1),
    ] {
        File::create(root.join(path))?.set_len(size)?;
    }
    std::os::unix::fs::symlink("章/long.tex", root.join("link.md"))?;
    let report = core.preflight_documents(&actor, &ws, 0)?;
    assert_eq!(report.files.len(), 3);
    assert_eq!(report.files[0].relative_path, Path::new("talk.HTML"));
    assert_eq!(report.files[0].reason, "text_edit");
    assert_eq!(report.files[1].reason, "text_view");
    assert_eq!(report.files[1].size, MAX_DOCUMENT_VIEW_BYTES as u64 + 1);
    assert_eq!(report.files[1].limit, MAX_DOCUMENT_VIEW_BYTES as u64);
    assert_eq!(report.files[2].relative_path, Path::new("章/long.tex"));
    assert_eq!(core.observe_workspace_with_limits(&actor, &ws)?.1, report);
    File::create(root.join("book.PDF"))?.set_len(MAX_FILE_BYTES + 1)?;
    File::create(root.join("ok.pdf"))?.set_len(MAX_FILE_BYTES)?;
    let report = core.preflight_documents(&actor, &ws, 0)?;
    assert_eq!(report.files.len(), 4);
    assert_eq!(report.files[0].reason, "pdf_view");
    assert_eq!(report.files[0].limit, MAX_FILE_BYTES);
    assert_eq!(
        core.preflight_documents(&"other".into(), &ws, 0),
        Err(Error::Forbidden)
    );
    Ok(())
}

#[tokio::test]
async fn pdf_batches_bind_identity_revision_and_page_even_for_duplicate_names() -> anyhow::Result<()>
{
    let (dir, core, actor, ws) = fixture()?;
    let root = dir.path().join("repo");
    let path = "a/paper.pdf";
    let other = "b/paper.pdf";
    let pdf =
        include_bytes!("../../../../../tests/fixtures/reading-companion/synthetic/note/main.pdf");
    fs::create_dir(root.join("a"))?;
    fs::create_dir(root.join("b"))?;
    fs::write(root.join(path), pdf)?;
    let second =
        include_bytes!("../../../../../tests/fixtures/reading-companion/synthetic/mixed.pdf");
    fs::write(root.join(other), second)?;
    let revision = core.file_revision(&actor, &ws, path)?;
    let other_revision = core.file_revision(&actor, &ws, other)?;
    let denied = crate::CommandSession::new(core.clone(), "other".into());
    assert_eq!(
        denied
            .read_pdf_batch(ws.clone(), path.into(), revision.clone(), 1, 1)
            .await,
        Err(Error::Forbidden)
    );
    let session = crate::CommandSession::new(core, actor);
    let read = |path: &str, revision: &String, first, last| {
        session.read_pdf_batch(ws.clone(), path.into(), revision.clone(), first, last)
    };
    for (first, last) in [(0, 1), (1, 17), (2, 1)] {
        assert_eq!(
            read(path, &revision, first, last).await,
            Err(Error::InvalidInput)
        );
    }
    assert_eq!(
        read(other, &revision, 1, 2).await,
        Err(Error::DocumentRevisionChanged)
    );
    if Command::new("pdftotext").arg("-v").output().is_ok() {
        let pages = read(path, &revision, 1, 16).await?;
        assert_eq!(pages.len(), 2);
        assert!(pages[1].contains("Examples"));
        let mixed = read(other, &other_revision, 1, 16).await?;
        assert_eq!(mixed.len(), 16);
        assert!(mixed[0].trim().is_empty());
        assert!(mixed[1].contains("Chart"));
        let tail = read(other, &other_revision, 16, 31).await?;
        assert_eq!(tail.len(), 3);
        assert!(tail[2].contains("Dawn"));
        assert_eq!(read(other, &other_revision, 18, 18).await?, tail[2..]);
        assert_eq!(
            read(other, &other_revision, 19, 19).await,
            Err(Error::InvalidInput)
        );
    } else {
        assert_eq!(read(path, &revision, 1, 2).await, Err(Error::Unavailable));
    }
    fs::write(root.join(path), second)?;
    assert_eq!(
        read(path, &revision, 1, 2).await,
        Err(Error::DocumentRevisionChanged)
    );
    Ok(())
}

#[tokio::test]
async fn pdf_page_ranges_are_one_based_and_bounded() -> anyhow::Result<()> {
    let (dir, core, actor, ws) = fixture()?;
    let file = dir.path().join("repo/book.pdf");
    fs::write(
        &file,
        include_bytes!("../../../../../tests/fixtures/reading-companion/synthetic/note/main.pdf"),
    )?;
    let session = crate::CommandSession::new(core, actor);
    let read = |first, last| session.read_pdf_pages(ws.clone(), "book.pdf".into(), first, last);
    for (first, last) in [(0, 1), (2, 1), (1, 17), (1, u32::MAX)] {
        assert_eq!(read(first, last).await, Err(Error::InvalidInput));
    }
    if Command::new("pdftotext").arg("-v").output().is_err() {
        return Ok(());
    }
    let both = read(1, 2).await?;
    assert_eq!(both.len(), 2);
    assert!(both[0].contains("Averages"));
    assert!(both[1].contains("Examples"));
    assert_eq!(read(2, 2).await?, both[1..]);
    assert_eq!(read(2, 3).await, Err(Error::InvalidInput));
    // A sparse gap before the final startxref keeps the page objects and offsets intact.
    use std::io::{Seek, SeekFrom, Write};
    let pdf = fs::read(&file)?;
    let trailer = pdf.windows(9).rposition(|s| s == b"startxref").unwrap();
    let mut large = File::create(&file)?;
    large.write_all(&pdf[..trailer])?;
    large.seek(SeekFrom::Start(MAX_FILE_BYTES))?;
    large.write_all(&pdf[trailer..])?;
    drop(large);
    assert_eq!(read(2, 2).await?, both[1..]);
    fs::write(&file, b"not a PDF")?;
    assert_eq!(read(1, 1).await, Err(Error::InvalidInput));
    Ok(())
}

#[tokio::test]
async fn preflight_and_observation_are_available_over_the_owner_socket() -> anyhow::Result<()> {
    use crate::{
        client::Endpoint,
        local::{AgentCall, LocalServer, Request, Response},
    };
    let (dir, core, actor, ws) = fixture()?;
    fs::write(
        dir.path().join("repo/notes.md"),
        "a".repeat(MAX_DOCUMENT_BYTES + 1),
    )?;
    let mut server = LocalServer::bind(core, actor)?;
    let key = server.enable_agent_access()?.to_owned();
    let endpoint = Endpoint::Unix(server.socket_path().to_owned());
    let serving = tokio::spawn(server.serve());
    let call: AgentCall = serde_json::from_value(serde_json::json!({
        "op": "preflight_documents", "workspace": ws,
    }))?;
    let Response::DocumentPreflight(report) = endpoint.agent_call(&key, call).await? else {
        anyhow::bail!("missing agent report");
    };
    assert_eq!(report.files.len(), 1);
    let Response::Version(version) = endpoint
        .owner_call(&key, Request::ObserveWorkspace { workspace: ws })
        .await?
    else {
        anyhow::bail!("missing observation");
    };
    assert_eq!(version.document_limits, Some(report));
    serving.abort();
    Ok(())
}

#[tokio::test]
async fn large_document_round_trips_over_the_authenticated_owner_socket() -> anyhow::Result<()> {
    use crate::{
        client::Endpoint,
        local::{AgentCall, LocalServer, Request, Response},
    };
    use fuzukue_server_protocol::{DocumentWriteOutcome, LEGACY_DOCUMENT_BYTES};
    let (dir, core, actor, ws) = fixture()?;
    let file = dir.path().join("repo/large.tex");
    let original = DocumentSnapshot::new("語".repeat(LEGACY_DOCUMENT_BYTES / 3 + 1));
    fs::write(&file, &original.text)?;
    let mut server = LocalServer::bind(core, actor)?;
    let key = server.enable_agent_access()?.to_owned();
    let endpoint = Endpoint::Unix(server.socket_path().to_owned());
    let serving = tokio::spawn(server.serve());
    let read = || AgentCall::ReadDocument {
        workspace: ws.clone(),
        relative_path: "large.tex".into(),
    };
    let save = |text| Request::WriteDocument {
        workspace: ws.clone(),
        relative_path: "large.tex".into(),
        expected_revision: original.revision.clone(),
        text,
    };
    assert!(
        endpoint.agent_call(&key, read()).await? == Response::DocumentSnapshot(original.clone())
    );
    let text = "\x01".repeat(MAX_DOCUMENT_BYTES - 3) + "終";
    let expected = DocumentSnapshot::new(text.clone());
    assert!(matches!(endpoint.owner_call(&key, save(text)).await?,
        Response::DocumentWrite(DocumentWriteOutcome::Saved { revision, .. }) if revision == expected.revision));
    assert!(
        matches!(endpoint.owner_call(&key, save("old".into())).await?,
        Response::DocumentWrite(DocumentWriteOutcome::RevisionChanged { latest: Some(text), .. })
        if text == expected.text)
    );
    assert!(fs::read(&file)? == expected.text.as_bytes());
    assert!(endpoint.agent_call(&key, read()).await? == Response::DocumentSnapshot(expected));
    serving.abort();
    Ok(())
}
