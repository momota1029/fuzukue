use super::*;
use crate::{App, library, memos};
use fuzukue_proto::{Actor, ClientMsg, LibraryKind, LibraryLocation};
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn directory_registry_history_and_memos_survive_upgrade_and_restart() -> Result<()> {
    let home = tempfile::tempdir()?;
    let project = home.path().join("project");
    let other = home.path().join("other");
    let state = home.path().join("state");
    fs::create_dir(&project)?;
    fs::create_dir(&other)?;
    let registry = || App::new(home.path().into(), project.clone(), state.clone(), String::new(), None);
    let old = registry()?;
    let other_id = old.register("~/other")?;
    let default = old.select(None)?;
    let old_thread = default.hub.edit_threads(|store| store.create(None))?;
    crate::publish_prompt(&default.hub, &old_thread, Actor::User, "Legacy workspace conversation");
    let memo = memos::add(default.clone(), "Retain the old marigold memo".into(), None).await?;
    let memo_path = memos::home::resolve(home.path(), &memo.path)?;
    let memo_bytes = fs::read(&memo_path)?;
    let registry_bytes = fs::read(state.join("workspaces.toml"))?;
    drop(default);
    drop(old);

    let new = registry()?;
    let diary = new.select(Some(DIARY_WORKSPACE))?;
    assert_eq!(diary.project_dir, path(home.path()));
    assert_eq!(diary.project_dir.metadata()?.permissions().mode() & 0o777, 0o700);
    assert!(new.list().iter().any(|workspace| workspace.id == other_id));
    assert!(new.list().iter().all(|workspace| workspace.id != DIARY_WORKSPACE));
    assert_eq!(fs::read(state.join("workspaces.toml"))?, registry_bytes);
    assert!(new.register("~/.fuzukue/diary").is_err());
    assert!(!diary.project_dir.join("threads").exists());

    let mut prompt = ClientMsg::Prompt { session: String::new(), text: "Synthetic diary amaranth".into() };
    let id = crate::prepare_prompt_thread(&diary, &mut prompt)?.expect("created on first send");
    crate::publish_prompt(&diary.hub, &id, Actor::User, "Synthetic diary amaranth");
    set_private(&diary, &id, true)?;
    assert_eq!(fs::read_dir(diary.project_dir.join("threads"))?.filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "md")).count(), 1);
    assert!(!diary.project_dir.join(".fuzukue/threads").exists());

    let search = |query: &str, kind| library::Search {
        query: query.into(), kinds: vec![kind], deck: None, sort: Default::default(),
        offset: 0, limit: 10, protocol: fuzukue_proto::DIARY_PROTOCOL,
    };
    let regular = new.load(&crate::workspaces::id_for(&project))?;
    assert!(regular.hub.read_threads(|store| store.contains(&old_thread)));
    for workspace in [regular.clone(), diary.clone()] {
        assert!(library::search(workspace.clone(), search("amaranth", LibraryKind::Thread)).await?.hits.is_empty());
        let hits = library::search(workspace, search("marigold", LibraryKind::Memo)).await?.hits;
        assert!(hits.iter().any(|hit| matches!(&hit.location, LibraryLocation::Memo { card, .. } if card == &memo.id)));
    }

    let now = chrono::Utc::now().timestamp_millis();
    diary.hub.publish(ServerEvent::TurnActivity { session: id.clone(), running: true });
    archive_old(&diary, now + INACTIVE_MS + 1000)?;
    assert!(!diary.hub.subscribe_sidebar().0[0].archived);
    diary.hub.publish(ServerEvent::TurnActivity { session: id.clone(), running: false });
    archive_old(&diary, now + INACTIVE_MS + 1000)?;
    diary.hub.flush_dirty_transcripts(false)?;
    drop(regular);
    drop(diary);
    drop(new);

    let diary = registry()?.select(Some(DIARY_WORKSPACE))?;
    let (threads, _, _) = diary.hub.subscribe_sidebar();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].id, id);
    assert!(threads[0].archived && threads[0].private);
    assert_eq!(fs::read(memo_path)?, memo_bytes);
    Ok(())
}

#[test]
fn diary_wire_access_requires_a_compatible_desktop_client() {
    assert!(!crate::supports_diary(fuzukue_proto::TEX_EDITOR_PROTOCOL, true, Some("windows-x86_64")));
    assert!(!crate::supports_diary(fuzukue_proto::DIARY_PROTOCOL, true, Some("android-aarch64")));
    assert!(!crate::supports_diary(fuzukue_proto::DIARY_PROTOCOL, false, Some("linux-x86_64")));
    assert!(crate::supports_diary(fuzukue_proto::DIARY_PROTOCOL, true, Some("linux-x86_64")));
}
