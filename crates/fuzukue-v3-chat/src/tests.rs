use super::*;

const DOC: &str = "原稿/論文.yu";

fn discard_events() -> mpsc::Sender<Event> {
    let (tx, rx) = mpsc::channel(1);
    drop(rx);
    tx
}

#[test]
fn only_larger_teams_can_use_extra_slots_and_server_caps_override_them() -> Result<()> {
    let config = Config::codex("codex".into());
    assert_eq!(config.read_workers, DEFAULT_READ_WORKERS);
    let extended = config.clone().with_read_workers(Some(MAX_WORKERS))?;
    let isolated = config.clone().isolated();
    let last = usize::from(MAX_WORKERS) - 1;
    assert!(Arc::ptr_eq(config.worker_slots(WORKERS - 1), &config.slots));
    assert!(Arc::ptr_eq(
        extended.worker_slots(last),
        isolated.worker_slots(last)
    ));
    let _regular = config.slots.try_acquire_many(WORKERS as u32)?;
    assert!(extended.worker_slots(0).try_acquire().is_err());
    let _extra = isolated
        .worker_slots(last)
        .try_acquire_many(u32::from(MAX_WORKERS - DEFAULT_READ_WORKERS))?;
    assert!(extended.worker_slots(WORKERS).try_acquire().is_err());

    let limited = extended.with_slots(2)?;
    let git = limited.clone().isolated();
    let _both = limited.slots.try_acquire_many(2)?;
    assert!(git.worker_slots(last).try_acquire().is_err());
    assert!(limited.worker_slots(last).try_acquire().is_err());
    assert!(config
        .clone()
        .with_read_workers(Some(MAX_WORKERS + 1))
        .is_err());
    assert!(Config::external_only().with_read_workers(Some(8)).is_err());
    Ok(())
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
async fn local_help_does_not_resolve_a_model_or_start_a_worker() -> Result<()> {
    let mut request = input("/help yulang");
    request.documents.clear();
    let selection = fuzukue_v3::AgentRun {
        model: "openrouter:fuzukue/auto-cost".into(),
        ..Default::default()
    };
    let (tx, mut rx) = mpsc::channel(8);
    let (out, changes) = prepare(Config::external_only(), request, tx, Some(selection)).await?;
    assert_eq!(
        out.reply,
        fuzukue_v3::guide::answer("/help yulang", false).unwrap()
    );
    assert!(out.edits.is_empty() && out.suggestions.is_empty() && out.saves.is_empty());
    assert!(out.note.is_empty() && changes.is_none());
    assert!(rx.recv().await.is_none());
    Ok(())
}

#[test]
fn guide_uses_only_the_current_request_and_preserves_selected_material() -> Result<()> {
    let mut config = Config::external_only();
    let mut request = input("Yulang の関数で引数の型はどう書けばいい？");
    assert!(config.prepare_input(&request)?.is_none());
    let mut packet = serde_json::json!({"message":request.message});
    config.clone().isolated().add_guide(&mut packet);
    assert_eq!(packet["message"], request.message);
    assert_eq!(
        packet["fuzukue_guide"],
        fuzukue_v3::guide::reference(&request.message).unwrap()
    );

    request
        .history
        .push(("/help yulang".into(), request.message));
    request.message = "朝ごはんの献立を考えて".into();
    assert!(config.prepare_input(&request)?.is_none());
    assert!(config.guide.is_none());

    request.message = "Yulangの使い方".into();
    let mut attached = config
        .clone()
        .with_inbox(BTreeMap::new(), vec!["sample.yu".into()]);
    assert!(attached.prepare_input(&request)?.is_none());
    request.references = Some(References {
        kind: "reading".into(),
        materials: BTreeMap::from([("excerpt".into(), "/help".into())]),
        notes: vec![],
        skill: String::new(),
    });
    assert!(config.prepare_input(&request)?.is_none());
    Ok(())
}

#[tokio::test]
async fn demo_proposes_edits_and_keeps_their_source_names() {
    let (tx, mut rx) = mpsc::channel(8);
    let demo = Config::demo().with_models("default".into(), vec![("全体".into(), "other".into())]);
    let output = run(demo, input("「旧」を「新」に置換"), tx).await.unwrap();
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

    fn model(dir: &tempfile::TempDir, key: &str) -> Option<String> {
        serde_json::from_slice(&fs::read(dir.path().join(format!("model-{key}"))).unwrap()).unwrap()
    }

    fn mock() -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake codex");
        fs::write(&path, include_str!("../tests/mock-codex.py")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let config = Config::codex(path);
        (dir, config)
    }

    #[tokio::test]
    async fn development_network_keeps_workspace_writes() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        let config = config.with_development(vec![("project".into(), dir.path().into())]);
        let output = run(config, input("test"), discard_events()).await.unwrap();
        let network = std::env::var_os("FUZUKUE_DEVELOPMENT_NETWORK").is_none_or(|v| v == "1");
        assert_eq!(
            output.reply,
            format!("sandbox_workspace_write.network_access={network}")
        );
    }

    #[tokio::test]
    async fn development_streams_messages_and_keeps_only_the_answer() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        for marker in ["stream", "development"] {
            fs::write(dir.path().join(marker), "").unwrap();
        }
        let extra = dir.path().join("extra");
        fs::create_dir(&extra).unwrap();
        let config = config.with_development(vec![
            ("project".into(), dir.path().into()),
            ("extra".into(), extra),
        ]);
        let (tx, mut rx) = mpsc::channel(16);
        let task = tokio::spawn(run(config, input("stream"), tx));
        let mut updates = vec![];
        while let Some(event) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
        {
            match event {
                Event::Draft(text) if !text.is_empty() => updates.push(text),
                Event::Activity {
                    detail,
                    failed: false,
                } => updates.push(detail),
                _ => continue,
            }
            if updates.len() == 3 {
                break;
            }
        }
        assert_eq!(updates, ["調査中", "test.rs", "回答"]);
        assert!(!task.is_finished());
        fs::write(dir.path().join("continue"), "").unwrap();
        assert_eq!(task.await.unwrap().unwrap().reply, "回答完了");
    }

    #[tokio::test]
    async fn reply_is_visible_before_codex_completes() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        fs::write(dir.path().join("stream"), "").unwrap();
        let (tx, mut rx) = mpsc::channel(4);
        let task = tokio::spawn(run(config, input("stream"), tx));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap(),
            Some(Event::Draft("原稿を".into()))
        );
        assert_eq!(rx.recv().await, Some(Event::Draft(String::new())));
        let update = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap();
        assert_eq!(
            update,
            Some(Event::Progress(fuzukue_v3::ChatUpdate::Message {
                text: "原稿を読んだよ。".into()
            }))
        );
        let draft = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap();
        assert_eq!(draft, Some(Event::Draft("途中\n文".into())));
        assert!(!task.is_finished());
        fs::write(dir.path().join("continue"), "").unwrap();
        assert_eq!(task.await.unwrap().unwrap().reply, "確定");
    }

    #[tokio::test]
    async fn custom_provider_falls_back_before_submission() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        fs::write(dir.path().join("stream"), "").unwrap();
        fs::write(dir.path().join("custom"), "").unwrap();
        let out = run(config, input("direct"), discard_events())
            .await
            .unwrap();
        assert_eq!(out.reply, "Earlier answer");
        assert!(!dir.path().join("submitted").exists());
    }

    #[tokio::test]
    async fn configured_mcp_servers_keep_streaming_and_report_the_usage_limit() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        for marker in ["stream", "profile", "limit"] {
            fs::write(dir.path().join(marker), "").unwrap();
        }
        let error = run(config, input("stream"), discard_events())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("利用上限") && error.contains("6:59 AM"),
            "{error}"
        );
        assert!(dir.path().join("submitted").exists());
        assert!(!dir.path().join("plan").exists());
    }

    #[tokio::test]
    async fn legacy_cli_uses_feature_overrides_and_probes_once_across_turns() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        fs::write(dir.path().join("legacy"), "").unwrap();
        for _ in 0..2 {
            let out = run(config.clone(), input("direct"), discard_events())
                .await
                .unwrap();
            assert_eq!(out.reply, "Earlier answer");
        }
        assert!(dir.path().join("probe").is_file());
    }

    #[tokio::test]
    async fn usage_error_is_private_and_never_replays_the_request() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        let error = run(config, input("usage error"), discard_events())
            .await
            .unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains("codex exec --help") && !text.contains("private"));
        assert_eq!(
            fs::read_to_string(dir.path().join("requests")).unwrap(),
            "one\n"
        );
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
    async fn research_entry_is_separate_from_edits() {
        let _guard = MOCK.lock().await;
        let (_dir, config) = mock();
        let mut req = input("research summary");
        req.documents = BTreeMap::from([("manuscript.yu".into(), "...\n\nPaper".into())]);
        req.references = Some(References {
            kind: "research".into(),
            skill: String::new(),
            notes: vec![],
            materials: BTreeMap::new(),
        });
        let out = run(config.with_journal(true), req, discard_events())
            .await
            .unwrap();
        assert_eq!(out.note, "Evidence\nThe test ran once.");
        assert!(out.edits.is_empty());
    }

    #[tokio::test]
    async fn only_the_explicit_reading_query_can_search_without_private_inputs() {
        let _guard = MOCK.lock().await;
        let (_dir, config) = mock();
        let mut req = input("/supplement 10.1000/test\nprivate message");
        assert_eq!(supplement_query(&req).unwrap(), None);
        req.references = Some(References {
            kind: "reading".into(),
            skill: "private".into(),
            notes: vec!["private".into()],
            materials: BTreeMap::new(),
        });
        assert_eq!(supplement_query(&req).unwrap(), Some("10.1000/test"));
        assert_eq!(
            run(config.with_memory("private".into()), req, discard_events())
                .await
                .unwrap()
                .reply,
            "OK"
        );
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
        assert_eq!(model(&dir, "plan"), None);
        assert!(output.edits.is_empty());
        assert_eq!(rx.recv().await, Some(Event::Plan(vec![])));
        assert!(rx.recv().await.is_none());
        assert!(!dir.path().join("worker-0").exists());
    }

    #[tokio::test]
    async fn selection_sees_only_the_message_app_and_conditions_then_routes_all_work() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        let config = config.with_memory("private memory".into()).with_models(
            "default-1".into(),
            vec![
                ("全体　軽い".into(), "light".into()),
                ("本　執筆と推敲の両方".into(), "private-medium".into()),
                ("全体　重い".into(), "large".into()),
            ],
        );
        let mut request = input("本の章をまとめつつ表記も整えて");
        request.references = Some(References {
            kind: "book".into(),
            skill: "private skill".into(),
            notes: vec!["private notes".into()],
            materials: BTreeMap::from([("file".into(), "private material".into())]),
        });
        let (tx, mut rx) = mpsc::channel(12);
        let answer = run(config, request, tx).await.unwrap();
        assert_eq!(answer.reply, "Complete");
        assert_eq!(rx.recv().await, Some(Event::Model("private-medium".into())));
        assert!(matches!(rx.recv().await, Some(Event::Plan(_))));
        assert_eq!(model(&dir, "select").as_deref(), Some("default-1"));
        for key in ["plan", "worker-0", "worker-1", "synthesize"] {
            assert_eq!(model(&dir, key).as_deref(), Some("private-medium"));
        }
    }

    #[tokio::test]
    async fn a_direct_answer_can_use_a_rule_with_the_cli_default_as_selector() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        let config = config.with_models(String::new(), vec![("軽い作業".into(), "fast".into())]);
        let mut request = input("direct");
        request.documents.clear();
        let (tx, mut rx) = mpsc::channel(3);
        run(config, request, tx).await.unwrap();
        assert_eq!(model(&dir, "select"), None);
        assert_eq!(model(&dir, "plan").as_deref(), Some("fast"));
        assert_eq!(rx.recv().await, Some(Event::Model("fast".into())));
        assert_eq!(rx.recv().await, Some(Event::Plan(vec![])));
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn a_bad_or_missing_choice_never_becomes_a_model_argument() {
        let _guard = MOCK.lock().await;
        for message in ["out of range", "bad answer", "selector error", "no match"] {
            let (dir, config) = mock();
            let default = if message == "no match" {
                ""
            } else {
                "fallback"
            };
            let config = config.with_models(default.into(), vec![("執筆".into(), "author".into())]);
            let (tx, mut rx) = mpsc::channel(12);
            let result = run(config, input(message), tx).await.unwrap();
            assert_eq!(result.reply, "Complete");
            assert_eq!(rx.recv().await, Some(Event::Model(default.into())));
            let expected = (!default.is_empty()).then_some(default);
            for key in ["select", "plan", "worker-0", "worker-1", "synthesize"] {
                assert_eq!(model(&dir, key).as_deref(), expected);
            }
        }
    }

    #[tokio::test]
    async fn selector_timeout_releases_the_slot_and_continues_on_the_default() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        let mut config =
            config.with_models("default-2".into(), vec![("重い".into(), "large".into())]);
        config.selector_limit = Duration::from_secs(1);
        let (tx, mut rx) = mpsc::channel(12);
        run(config.clone(), input("selector timeout"), tx)
            .await
            .unwrap();
        assert_eq!(rx.recv().await, Some(Event::Model("default-2".into())));
        assert_eq!(model(&dir, "plan").as_deref(), Some("default-2"));
        assert_eq!(config.slots.available_permits(), WORKERS);
        let (_, cwd): (u64, PathBuf) =
            serde_json::from_slice(&fs::read(dir.path().join("select")).unwrap()).unwrap();
        assert!(!cwd.exists());
    }

    #[tokio::test]
    async fn configured_default_is_one_argument_for_every_stage() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        let name = "demo-model_1.2";
        let configured = config.clone().with_models(name.into(), vec![]);
        assert!(Arc::ptr_eq(&config.slots, &configured.slots));
        let (tx, mut rx) = mpsc::channel(12);
        run(configured, input("write"), tx).await.unwrap();
        assert!(!dir.path().join("select").exists());
        assert_eq!(rx.recv().await, Some(Event::Model(name.into())));
        for key in ["plan", "worker-0", "worker-1", "synthesize"] {
            assert_eq!(model(&dir, key).as_deref(), Some(name));
        }
        run(config, input("direct"), discard_events())
            .await
            .unwrap();
        assert_eq!(model(&dir, "plan"), None);
    }

    #[tokio::test]
    async fn invalid_model_ids_are_rejected_before_the_first_process() {
        let _guard = MOCK.lock().await;
        let (dir, config) = mock();
        for name in ["--model", "a\nb", "bad name", "x=bad", &"x".repeat(129)] {
            let config = config.clone().with_models(name.into(), vec![]);
            let error = run(config, input("direct"), discard_events())
                .await
                .unwrap_err();
            assert!(!error.to_string().contains(name));
            assert!(!dir.path().join("plan").exists());
        }
        for rules in [
            vec![("条件".into(), "--bad".into())],
            vec![(" \t ".into(), "name".into())],
            vec![("条".repeat(513), "name".into())],
            vec![("条件".into(), "name".into()); 33],
        ] {
            let configured = config.clone().with_models(String::new(), rules);
            assert!(run(configured, input("direct"), discard_events())
                .await
                .is_err());
            assert!(!dir.path().join("select").exists() && !dir.path().join("plan").exists());
        }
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
    async fn cancellation_releases_the_slot_and_relative_cli_paths_are_refused() {
        let _guard = MOCK.lock().await;
        let (_dir, config) = mock();
        let handle = tokio::spawn(run(config.clone(), input("timeout"), discard_events()));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!handle.is_finished());
        handle.abort();
        assert!(handle.await.unwrap_err().is_cancelled());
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
