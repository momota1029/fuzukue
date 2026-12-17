use super::super::{read_snapshot, write::write_recoverably, DocumentSnapshot};
use fuzukue_server_protocol::{preview_document_edit, DocumentEditProposal, DocumentWriteOutcome};
use std::{
    fs::{self, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

const BASE: &str = "opening\n\nshared\n\nclosing\n";
const HUMAN: &str = "opening\n\nhuman save\n\nclosing\n";
const PROPOSED: &str = "agent opening\n\nagent shared\n\nclosing\n";
const EXTERNAL_SAVE_PATH: &str = "FUZUKUE_EDIT_FIXTURE_EXTERNAL_SAVE";
const EXTERNAL_SAVE_MODE: &str = "FUZUKUE_EDIT_FIXTURE_EXTERNAL_SAVE_MODE";
const READY: &str = "external writer has opened the file";

#[test]
#[ignore = "spawned by fixture tests with a private file path"]
fn external_writer() -> anyhow::Result<()> {
    let path = PathBuf::from(std::env::var_os(EXTERNAL_SAVE_PATH).unwrap());
    let mode = std::env::var(EXTERNAL_SAVE_MODE)?;
    let mut in_place = if mode == "open" {
        let file = OpenOptions::new().write(true).open(&path)?;
        writeln!(io::stdout(), "{READY}")?;
        io::stdout().flush()?;
        Some(file)
    } else {
        None
    };

    // Release only when the parent reaches the selected point in the save.
    let mut signal = [0];
    io::stdin().read_exact(&mut signal)?;
    assert_eq!(signal, [1]);
    if let Some(file) = &mut in_place {
        file.set_len(0)?;
        file.write_all(HUMAN.as_bytes())?;
    } else if mode == "in-place" {
        fs::write(path, HUMAN)?;
    } else {
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        temp.write_all(HUMAN.as_bytes())?;
        temp.persist(path)?;
    }
    Ok(())
}

fn spawn_writer(path: &Path, mode: &str) -> anyhow::Result<Child> {
    Ok(Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "documents::tests::recovery::external_writer",
            "--ignored",
        ])
        .env(EXTERNAL_SAVE_PATH, path)
        .env(EXTERNAL_SAVE_MODE, mode)
        .stdin(Stdio::piped())
        .stdout(if mode == "open" {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()?)
}

fn release_writer(mut child: Child) -> anyhow::Result<()> {
    child.stdin.take().unwrap().write_all(&[1])?;
    anyhow::ensure!(child.wait()?.success(), "The fixture writer failed");
    Ok(())
}

fn save_externally(path: &Path, mode: &str) {
    release_writer(spawn_writer(path, mode).unwrap()).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), HUMAN);
}

#[test]
fn external_save_before_check_can_be_rebased_without_overwriting_human_text() -> anyhow::Result<()>
{
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let path = root.join("fixture.md");
    fs::write(&path, BASE)?;
    let base = read_snapshot(&path)?;

    let result = write_recoverably(
        &root,
        &path,
        &base.revision,
        PROPOSED.into(),
        || save_externally(&path, "replace"),
        || panic!("The stale revision must stop the replacement"),
    )?;
    let latest = read_snapshot(&path)?;
    assert_eq!(
        result,
        DocumentWriteOutcome::RevisionChanged {
            current_revision: latest.revision.clone(),
            latest: Some(latest.text.clone()),
        }
    );
    assert_eq!(latest.text, HUMAN);
    assert_eq!(fs::read_dir(&root)?.count(), 1);

    let proposal = DocumentEditProposal {
        base_revision: base.revision.clone(),
        text: PROPOSED.into(),
    };
    let preview = preview_document_edit(&base, &proposal, &latest).unwrap();
    assert_eq!(preview.text, "agent opening\n\nhuman save\n\nclosing\n");
    assert_eq!(preview.conflicts.len(), 1);
    assert_eq!(preview.conflicts[0].proposed_text, "agent ");
    assert_eq!(fs::read_to_string(&path)?, HUMAN);

    let non_overlapping = DocumentEditProposal {
        text: "agent opening\n\nshared\n\nclosing\n".into(),
        ..proposal
    };
    let retry = preview_document_edit(&base, &non_overlapping, &latest).unwrap();
    assert_eq!(retry.text, preview.text);
    assert!(retry.conflicts.is_empty());
    let saved = write_recoverably(
        &root,
        &path,
        &retry.current_revision,
        retry.text.clone(),
        || {},
        || {},
    )?;
    let written = DocumentSnapshot::new(retry.text.clone());
    assert_eq!(
        saved,
        DocumentWriteOutcome::Saved {
            revision: written.revision.clone(),
            concurrent_save: None,
        }
    );
    assert_eq!(fs::read_dir(&root)?.count(), 1);

    // Repeating a save based on the old revision cannot replace the document again.
    let stale = write_recoverably(
        &root,
        &path,
        &retry.current_revision,
        retry.text,
        || {},
        || panic!("A retry with the old revision must stop the replacement"),
    )?;
    assert_eq!(
        stale,
        DocumentWriteOutcome::RevisionChanged {
            current_revision: written.revision,
            latest: Some(written.text.clone()),
        }
    );
    assert_eq!(fs::read_to_string(&path)?, written.text);
    Ok(())
}

#[test]
fn external_replacement_after_final_check_is_recoverable() -> anyhow::Result<()> {
    check_displaced_save(HUMAN.as_bytes(), |path| save_externally(path, "replace"))
}

#[test]
fn in_place_save_completed_after_final_check_is_recoverable() -> anyhow::Result<()> {
    check_displaced_save(HUMAN.as_bytes(), |path| save_externally(path, "in-place"))
}

#[test]
fn displaced_large_manuscript_is_preserved_in_full() -> anyhow::Result<()> {
    let bytes = "別の編集\n".repeat(20_000);
    check_displaced_save(bytes.as_bytes(), |path| fs::write(path, &bytes).unwrap())
}

#[test]
fn displaced_non_text_bytes_are_preserved() -> anyhow::Result<()> {
    let bytes = b"\0\xff";
    check_displaced_save(bytes, |path| fs::write(path, bytes).unwrap())
}

fn check_displaced_save(expected: &[u8], external_save: impl FnOnce(&Path)) -> anyhow::Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let directory = root.join("notes");
    fs::create_dir(&directory)?;
    let path = directory.join("fixture.md");
    fs::write(&path, BASE)?;
    let base = read_snapshot(&path)?;

    let result = write_recoverably(
        &root,
        &path,
        &base.revision,
        PROPOSED.into(),
        || {},
        || external_save(&path),
    )?;
    let reply = crate::local::Response::DocumentWrite(result);
    let reply: crate::local::Response = serde_json::from_slice(&serde_json::to_vec(&reply)?)?;
    let crate::local::Response::DocumentWrite(DocumentWriteOutcome::Saved {
        revision,
        concurrent_save: Some(notice),
    }) = reply
    else {
        anyhow::bail!("Expected a completed save with a recovery notice, got {reply:?}");
    };
    assert_eq!(revision, DocumentSnapshot::new(PROPOSED.into()).revision);
    assert_eq!(fs::read_to_string(&path)?, PROPOSED);
    assert!(notice.recovery_path.starts_with("notes/.fuzukue-recovery-"));
    assert!(notice.message.contains(&notice.recovery_path));
    assert!(notice.message.contains("copy or merge"));
    assert_eq!(fs::read(root.join(&notice.recovery_path))?, expected);
    Ok(())
}

#[test]
fn in_place_writer_that_flushes_after_comparison_can_escape_recovery() -> anyhow::Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().canonicalize()?;
    let path = root.join("fixture.md");
    fs::write(&path, BASE)?;
    let base = read_snapshot(&path)?;

    let mut child = spawn_writer(&path, "open")?;
    let mut output = BufReader::new(child.stdout.take().unwrap());
    loop {
        let mut line = String::new();
        anyhow::ensure!(
            output.read_line(&mut line)? != 0,
            "Writer exited before opening file"
        );
        if line.trim() == READY {
            break;
        }
    }
    let result = write_recoverably(&root, &path, &base.revision, PROPOSED.into(), || {}, || {});
    release_writer(child)?;
    assert_eq!(
        result?,
        DocumentWriteOutcome::Saved {
            revision: DocumentSnapshot::new(PROPOSED.into()).revision,
            concurrent_save: None,
        }
    );
    assert_eq!(fs::read_to_string(&path)?, PROPOSED);
    assert_eq!(fs::read_dir(&root)?.count(), 1);
    Ok(())
}
