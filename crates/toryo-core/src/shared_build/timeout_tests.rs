use super::*;
use std::path::PathBuf;

struct Probe {
    cache: PathBuf,
}

impl Runner for Probe {
    fn name(&self) -> &'static str {
        "configured-test-probe"
    }

    fn isolation(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            filesystem_isolation: true,
            read_only_enforcement: true,
            credential_isolation: true,
            network_isolation: true,
            process_tree_isolation: true,
            ..IsolationCapabilities::default()
        }
    }

    fn run(&self, _: RunContext<'_>) -> RunOutcome {
        panic!("configured tests must use the cached runner")
    }

    fn run_configured_test_timed(
        &self,
        context: RunContext<'_>,
        output: &Path,
        target: &Path,
    ) -> (RunOutcome, Option<Duration>) {
        assert_eq!(context.command.placement, Placement::SharedBuild);
        assert!(!context.allow_network && !context.allow_local_connections);
        assert_eq!(target, self.cache.join("target"));
        assert!(build_cache::clear(target).is_err(), "target must be leased");
        let home = fs::read_link(output.join("cargo-home")).unwrap();
        assert_eq!(home, self.cache.join("cargo"));
        assert!(!context.working_tree.join("target").exists());
        assert!(!output.join("private").exists());
        fs::write(output.join("private"), "per copy").unwrap();
        let source = context.working_tree.join("source");
        let input = fs::read_to_string(&source).unwrap();
        fs::write(source, "test edit").unwrap();
        match input.as_str() {
            "first" => {
                assert_eq!(context.command_timeout(), Duration::from_millis(600));
                fs::write(home.join("cached"), "dependency").unwrap();
                fs::write(context.stdout, "partial").unwrap();
                (RunOutcome::TimedOut, Some(Duration::from_millis(607)))
            }
            "second" => {
                assert_eq!(context.command_timeout(), Duration::from_secs(600));
                assert_eq!(
                    fs::read_to_string(home.join("cached")).unwrap(),
                    "dependency"
                );
                (RunOutcome::Exit(0), Some(Duration::from_millis(19_441)))
            }
            _ => panic!("unexpected source copy"),
        }
    }
}

#[test]
fn configured_test_timeout_keeps_the_limit_and_reuses_only_workspace_caches() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let repo = root.join("repo");
    fs::create_dir(&repo).unwrap();
    let management = root.join("management");
    let cache = build_cache::worker_root(&management, &repo);
    let core = ToryoCore::with_components(
        &management,
        Arc::new(CopyBackend),
        Arc::new(Probe {
            cache: cache.clone(),
        }),
        Retention::default(),
    )
    .unwrap();
    let actor = ActorId::from("owner");
    let ws = core.open_directory(&actor, &repo, false, None).unwrap().id;
    let mut test = TestSpec {
        argv: vec!["check".into()],
        timeout: 600,
    };
    let entry = JobEntry {
        job: Job {
            input: core.observe_workspace(&actor, &ws).unwrap(),
            id: "fixture".into(),
            ws,
            actor,
            placement: Placement::SharedBuild,
            slot: None,
            state: JobState::Running,
        },
        command: test.command(),
        skills: SkillSnapshot::default(),
        mcp: McpSnapshot::default(),
        agent: None,
        directory: "fixture".into(),
        input_policy: 0,
        runner: None,
        boot_id: None,
        policy: None,
        result: None,
        work_activity_expires_at: None,
        work_activity_output_purged: false,
        worker_reports: Default::default(),
        progress: vec![],
    };
    let source = root.join("source-tree");
    fs::create_dir_all(source.join("target")).unwrap();
    fs::write(source.join("target/stale"), "ignored").unwrap();
    let run = |test: &TestSpec| {
        let (report, _copy) = core
            .inner
            .test_tree(
                &entry,
                &source,
                &root.join("logs"),
                test,
                &StopToken::default(),
                true,
            )
            .unwrap();
        let saved = fs::read(report.log_directory.join("result.json")).unwrap();
        assert_eq!(
            serde_json::from_slice::<BuildReport>(&saved).unwrap(),
            report
        );
        report
    };
    fs::write(source.join("source"), "first").unwrap();
    let first = run(&test);
    assert!(!first.passed);
    assert_eq!(first.outcome, "TimedOut");
    assert_eq!(first.stdout, "partial");
    assert!(first.stderr.is_empty());
    let timing = first.timing.unwrap();
    assert_eq!((timing.timeout_ms, timing.command_ms), (600, Some(607)));
    assert_eq!(fs::read_to_string(source.join("source")).unwrap(), "first");

    test.timeout = 600_000;
    fs::write(source.join("source"), "second").unwrap();
    let second = run(&test);
    assert!(second.passed);
    let timing = second.timing.unwrap();
    assert_eq!(
        (timing.timeout_ms, timing.command_ms),
        (600_000, Some(19_441))
    );

    fs::rename(cache.join("cargo"), cache.join("elsewhere")).unwrap();
    std::os::unix::fs::symlink(cache.join("elsewhere"), cache.join("cargo")).unwrap();
    let rejected = run(&test);
    assert_eq!(rejected.outcome, "StartFailed");
    assert_eq!(rejected.timing.unwrap().command_ms, None);
    test.timeout = 0;
    assert!(matches!(test.validate(), Err(Error::InvalidInput)));
    core.shutdown().unwrap();
}
