
#[tokio::test]
async fn w28_d13_saved_view_reopens_from_backup() {
    use secretaire::store::backup;

    let fixture = Fixture::new().await;
    let owner = fixture.principal(USER);
    let other = fixture.principal(OTHER);
    let mut view = save(None, None, &[SECOND, FIRST]);
    view.name = "view-a".into();
    let saved = fixture.context.save_view(owner, &meta(1), view, 1).await.unwrap();
    let checkpoint = fixture.context.change(owner, ContextFeed::Catalog, 1).unwrap();
    assert!(checkpoint.is_some());
    let backup_dir = tempfile::tempdir().unwrap();
    let bundle = backup_dir.path().join("view.tar");
    backup::backup_store(&fixture.store, &bundle).unwrap();
    if let Some(artifacts) = std::env::var_os("W28_ARTIFACT_DIR") {
        let artifacts = std::path::PathBuf::from(artifacts);
        std::fs::create_dir_all(&artifacts).unwrap();
        std::fs::copy(&bundle, artifacts.join("view.tar")).unwrap();
    }
    let restored = backup_dir.path().join("restored");
    let identity = backup::restore(&bundle, &restored, FRONT, FRONT.generation, FRONT.generation + 1)
        .unwrap().identity;
    let store = Arc::new(Store::open(&restored, identity, NonZeroUsize::MIN).unwrap());
    let context = Context::new(store, fixture.targets.clone()).unwrap();
    assert_eq!(context.list_views(owner).unwrap(), [saved]);
    assert!(context.list_views(other).unwrap().is_empty());
    assert_eq!(context.change(owner, ContextFeed::Catalog, 1).unwrap(), checkpoint);
}
