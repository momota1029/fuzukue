use super::*;

const DOC: &str = "原稿/論文.yu";

fn discard_events() -> mpsc::Sender<Event> {
    let (tx, rx) = mpsc::channel(1);
    drop(rx);
    tx
}

fn input(message: &str) -> Input {
    Input {
        references: None,
        message: message.into(),
        history: vec![("Question".into(), "Earlier answer".into())],
        documents: BTreeMap::from([(DOC.into(), "旧い文章\n旧".into())]),
    }
}

#[tokio::test]
async fn demo_proposes_edits_and_keeps_their_source_names() {
    let (tx, mut rx) = mpsc::channel(8);
    let output = run(Config::demo(), input("「旧」を「新」に置換"), tx)
        .await
        .unwrap();
    assert_eq!(output.edits[DOC], "新い文章\n新");
    assert!(matches!(rx.recv().await, Some(Event::Plan(tasks)) if tasks.len() == 2));
    assert_eq!(rx.recv().await, Some(Event::Started(0)));
    assert_eq!(rx.recv().await, Some(Event::Started(1)));
    let mut finished = vec![];
    for _ in 0..2 {
        let Some(Event::Finished(i, _)) = rx.recv().await else {
            panic!()
        };
        finished.push(i);
    }
    finished.sort_unstable();
    assert_eq!(finished, [0, 1]);
    assert_eq!(rx.recv().await, Some(Event::Synthesizing));
    assert!(rx.recv().await.is_none());
}

#[tokio::test]
async fn demo_only_changes_explicit_bounded_replacements() {
    for message in [
        "元気？",
        "「旧」を「新」に置換しないで",
        "「」を「新」に置換",
        "「旧」を「旧」に置換",
    ] {
        let tx = discard_events();
        assert!(run(Config::demo(), input(message), tx)
            .await
            .unwrap()
            .edits
            .is_empty());
    }
    let mut large = input(&format!("「A」を「{}」に置換", "B".repeat(4096)));
    large.documents.insert(DOC.into(), "A".repeat(4096));
    assert!(run(Config::demo(), large, discard_events())
        .await
        .unwrap()
        .edits
        .is_empty());
}

#[test]
fn rejects_invalid_snapshots_and_requests() {
    for path in [
        "", "/abs", "C:/abs", "a/../b", "a\\b", "x//y", "./a", "a\0b",
    ] {
        let mut request = input("Test");
        request.documents.insert(path.into(), "Body".into());
        assert!(validate(&request).is_err());
    }
    assert!(validate(&input(" ")).is_err());
    assert!(validate(&input(&"x".repeat(MAX_INPUT))).is_err());
}

#[cfg(unix)]
mod cli {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    // Do not fork while another test holds the mock executable open for
    // writing. An inherited descriptor can otherwise cause ETXTBSY.
    static MOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    fn mock() -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake codex");
        fs::write(&path, include_str!("../tests/mock-codex.py")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let mut config = Config::codex(path);
        config.process_limit = Duration::from_secs(6);
        (dir, config)
    }

    #[tokio::test]
    async fn concurrent_workers_have_unique_processes_and_temporary_directories() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        let result = run(
            config,
            input("先行 $(echo injected)\n二行目"),
            discard_events(),
        )
        .await
        .unwrap();
        assert_eq!(result.reply, "Complete");
        assert_eq!(result.edits[DOC], "新い文章\n新");
        let mut pids = std::collections::BTreeSet::new();
        let mut directories = std::collections::BTreeSet::new();
        for key in ["plan", "worker-0", "worker-1", "synthesize"] {
            let (pid, cwd): (u64, PathBuf) =
                serde_json::from_slice(&fs::read(dir.path().join(key)).unwrap()).unwrap();
            assert!(pids.insert(pid));
            assert!(!cwd.exists());
            assert!(directories.insert(cwd));
        }
    }

    #[tokio::test]
    async fn ordinary_chat_uses_history_and_needs_no_workers() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        let mut request = input("direct");
        request.documents.clear();
        let (tx, mut rx) = mpsc::channel(2);
        let output = run(config, request, tx).await.unwrap();
        assert_eq!(output.reply, "Earlier answer");
        assert!(output.edits.is_empty());
        assert_eq!(rx.recv().await, Some(Event::Plan(vec![])));
        assert!(rx.recv().await.is_none());
        assert!(!dir.path().join("worker-0").exists());
    }

    #[tokio::test]
    async fn errors_reject_the_whole_change_and_keep_model_output_private() {
        let _guard = MOCK.lock().await;
        for (message, error) in [
            ("failure", "exited unsuccessfully"),
            ("unknown", "Unknown document"),
            ("duplicate", "Duplicate document"),
            ("too many", "Invalid worker plan"),
            ("invalid", "Invalid structured"),
            ("oversize", "exceeds 2 MiB"),
        ] {
            let (dir, config) = mock();
            let result = run(config.clone(), input(message), discard_events())
                .await
                .unwrap_err();
            let actual = format!("{result:#}");
            assert!(
                actual.contains(error) && !actual.contains("private"),
                "{actual}"
            );
            assert_eq!(config.slots.available_permits(), WORKERS);
            if message == "failure" {
                assert!(!dir.path().join("synthesize").exists());
                let (_, sibling): (u64, PathBuf) =
                    serde_json::from_slice(&fs::read(dir.path().join("worker-1")).unwrap())
                        .unwrap();
                assert!(!sibling.exists());
            }
        }
    }

    #[tokio::test]
    async fn timeout_releases_the_slot_and_relative_cli_paths_are_refused() {
        let _guard = MOCK.lock().await;
        let (_dir, mut config) = mock();
        config.process_limit = Duration::from_millis(200);
        let error = run(config.clone(), input("timeout"), discard_events())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("timed out"));
        assert_eq!(config.slots.available_permits(), WORKERS);
        let result = run(
            Config::codex("codex".into()),
            input("query"),
            discard_events(),
        )
        .await;
        assert!(result.unwrap_err().to_string().contains("absolute"));
    }
}
