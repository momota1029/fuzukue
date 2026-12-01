use std::{fs::{self, File}, process::Command};

use fuzukue_proto::{SourceCardDiagnosticKind, SourceCardKind, SourceCardStatus, SourceCardsSummary};
use tojihimo::v3::{self, ConfirmedMap, Patch};

use super::*;

fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    assert!(Command::new("git").args(["init", "--quiet"]).current_dir(dir.path()).status().unwrap().success());
    dir
}

const PREAMBLE: &str = "\\documentclass{article}\n\\newtheorem{theorem}{Theorem}\n\\begin{document}\n";

fn manuscript(root: &Path, body: &str) {
    fs::write(root, format!("{PREAMBLE}{body}\n\\end{{document}}\n")).unwrap();
}

struct Update {
    request: Option<u64>,
    summary: Option<SourceCardsSummary>,
    issue: Option<SourceCardsIssue>,
}

async fn receive(rx: &mut tokio::sync::mpsc::UnboundedReceiver<ServerEvent>) -> Update {
    let event = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
    let ServerEvent::SourceCards { request, summary, issue, .. } = event else { panic!("{event:?}") };
    Update { request, summary, issue }
}

async fn stop_watching(jobs: Arc<Jobs>) {
    let previous = Arc::downgrade(&jobs);
    drop(jobs);
    tokio::time::timeout(Duration::from_secs(2), async {
        while previous.strong_count() != 0 {
            tokio::task::yield_now().await;
        }
    }).await.unwrap();
}

fn snapshot(jobs: &Jobs, root: &Path) -> Arc<Snapshot> {
    jobs.0.lock().unwrap()[root].snapshot.clone().unwrap()
}

#[tokio::test]
async fn prewarming_reuses_an_existing_pair_without_publishing_changes() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("main.tex");
    let bbl = base.join("build/main.bbl");
    let patch = base.join(".fuzukue/tojihimo/main.patch");
    manuscript(&root, "The initial manuscript.");
    let warm = Arc::new(Jobs::default());
    warm.prewarm(root.clone(), bbl.clone());
    assert!(!patch.exists());
    assert!(!warm.0.lock().unwrap().contains_key(&root));
    stop_watching(warm).await;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let jobs = Arc::new(Jobs::default());
    jobs.open(root.clone(), "main.tex".into(), 1, &tx, Some(bbl.clone()));
    assert!(receive(&mut rx).await.issue.is_none());
    let original = fs::read(&patch).unwrap();
    stop_watching(jobs).await;

    let warm = Arc::new(Jobs::default());
    warm.prewarm(root.clone(), bbl.clone());
    let expected = snapshot(&warm, &root).summary.generation;
    assert!(warm.0.lock().unwrap()[&root].subscribers.is_empty());
    assert_eq!(fs::read(&patch).unwrap(), original);
    warm.open(root.clone(), "main.tex".into(), 2, &tx, Some(bbl.clone()));
    assert_eq!(receive(&mut rx).await.summary.unwrap().generation, expected);
    stop_watching(warm).await;

    manuscript(&root, "A changed manuscript.");
    let warm = Arc::new(Jobs::default());
    warm.prewarm(root.clone(), bbl);
    assert!(!warm.0.lock().unwrap().contains_key(&root));
    assert_eq!(fs::read(&patch).unwrap(), original);
}

#[tokio::test]
async fn foreground_manuscript_open_completes_while_the_same_manuscript_is_prewarming() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("main.tex");
    let bbl = base.join("build/main.bbl");
    manuscript(&root, "The initial manuscript.");

    let (entered, started) = tokio::sync::oneshot::channel();
    let (resume, waiting) = std::sync::mpsc::channel();
    let jobs = Arc::new(Jobs::default());
    let warming = jobs.clone();
    let warm_root = root.clone();
    let warm_bbl = bbl.clone();
    let task = tokio::task::spawn_blocking(move || {
        warming.prewarm_with(warm_root, warm_bbl, |jobs, root| {
            entered.send(()).unwrap();
            waiting.recv().unwrap();
            jobs.pass(root, true)
        });
    });
    tokio::time::timeout(Duration::from_secs(5), started).await.unwrap().unwrap();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    jobs.open(root.clone(), "main.tex".into(), 1, &tx, Some(bbl));
    let result = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await;
    resume.send(()).unwrap();
    task.await.unwrap();
    let Some(ServerEvent::SourceCards { summary: Some(summary), issue: None, .. }) = result.unwrap()
        else { panic!("Foreground open did not return a manuscript") };
    assert_eq!(snapshot(&jobs, &root).summary.generation, summary.generation);
}

#[tokio::test]
async fn two_roots_with_the_same_file_name_have_independent_pairs() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let first = base.join("main.tex");
    let second = base.join("main.map/main.tex");
    fs::create_dir(second.parent().unwrap()).unwrap();
    manuscript(&first, "The initial manuscript.");
    manuscript(&second, "A different manuscript.");

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let jobs = Arc::new(Jobs::default());
    jobs.open(first.clone(), "main.tex".into(), 1, &tx, None);
    // This subscriber's workspace is the root's subdirectory.
    jobs.open(second.clone(), "main.tex".into(), 2, &tx, None);
    for _ in 0..2 {
        let result = receive(&mut rx).await;
        assert!(result.issue.is_none(), "{:?}", result.issue);
        let (root, expected) = if result.request == Some(1) { (&first, "initial") } else { (&second, "different") };
        assert!(snapshot(&jobs, root).view.units[0].body.text.contains(expected));
    }
    for path in ["main", "main.map~/main"] {
        assert!(base.join(format!(".fuzukue/tojihimo/{path}.map")).is_file());
        assert!(base.join(format!(".fuzukue/tojihimo/{path}.patch")).is_file());
        assert!(base.join(format!(".fuzukue/tojihimo/{path}.map.lock")).is_file());
        assert!(Command::new("git").args(["check-ignore", "-q", &format!(".fuzukue/tojihimo/{path}.map.lock")])
            .current_dir(&base).status().unwrap().success());
    }
    assert!(fs::read(base.join(".fuzukue/tojihimo/.gitignore")).unwrap().starts_with(b"*.lock\n"));
}

#[tokio::test]
async fn cli_lock_and_invalid_pairs_preserve_the_previous_view() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("main.tex");
    manuscript(&root, "An initial paragraph.");
    let map = base.join(".fuzukue/tojihimo/main.map");
    let patch = base.join(".fuzukue/tojihimo/main.patch");
    let lock = base.join(".fuzukue/tojihimo/main.map.lock");
    fs::create_dir_all(map.parent().unwrap()).unwrap();
    let cli_lock = File::options().read(true).write(true).create_new(true).open(&lock).unwrap();
    cli_lock.try_lock().unwrap();
    let jobs = Arc::new(Jobs::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

    jobs.open(root.clone(), "main.tex".into(), 1, &tx, None);
    let result = receive(&mut rx).await;
    assert_eq!(result.issue.unwrap().kind, Issue::Locked);
    assert!(result.summary.is_none());
    assert!(!map.exists() && !patch.exists() && lock.exists());

    cli_lock.unlock().unwrap();
    jobs.open(root.clone(), "main.tex".into(), 2, &tx, None);
    let first = receive(&mut rx).await.summary.unwrap();
    let saved_patch = fs::read(&patch).unwrap();
    cli_lock.try_lock().unwrap();
    manuscript(&root, "The revised paragraph.");
    jobs.saved(&root);
    let result = receive(&mut rx).await;
    assert_eq!(result.issue.unwrap().kind, Issue::Locked);
    assert_eq!(result.summary.unwrap(), first);
    assert_eq!(fs::read(&patch).unwrap(), saved_patch);
    cli_lock.unlock().unwrap();
    assert!(lock.is_file());

    let original = fs::read(&map).unwrap();
    let confirmed: ConfirmedMap = serde_json::from_slice(&original).unwrap();
    let proposed: Patch = serde_json::from_slice(&saved_patch).unwrap();
    let different = v3::compose(&confirmed, &proposed).unwrap();
    let different = serde_json::to_vec(&different).unwrap();
    fs::write(&map, &different).unwrap();
    jobs.saved(&root);
    let result = receive(&mut rx).await;
    assert_eq!(result.issue.unwrap().kind, Issue::BaseMismatch);
    assert_eq!(result.summary.unwrap(), first);
    assert_eq!(fs::read(&map).unwrap(), different);
    assert_eq!(fs::read(&patch).unwrap(), saved_patch);

    fs::write(&map, &original).unwrap();
    fs::write(&patch, b"{bad json").unwrap();
    jobs.saved(&root);
    let result = receive(&mut rx).await;
    assert_eq!(result.issue.unwrap().kind, Issue::InvalidState);
    assert_eq!(result.summary.unwrap(), first);
    assert_eq!(fs::read(&patch).unwrap(), b"{bad json");

    fs::remove_file(&patch).unwrap();
    let result = receive(&mut rx).await;
    assert_eq!(result.issue.unwrap().kind, Issue::InvalidState);
    assert_eq!(result.summary.unwrap(), first);
    assert_eq!(fs::read(&map).unwrap(), original);
    assert!(!patch.exists());

    fs::remove_file(&map).unwrap();
    jobs.open(root.clone(), "main.tex".into(), 3, &tx, None);
    let result = receive(&mut rx).await;
    assert_eq!(result.request, Some(3));
    assert_eq!(result.issue.unwrap().kind, Issue::InvalidState);
    assert_eq!(result.summary.unwrap(), first);
    assert!(!map.exists() && !patch.exists());
    stop_watching(jobs).await;

    fs::write(&map, original).unwrap();
    let restarted = Arc::new(Jobs::default());
    restarted.open(root.clone(), "main.tex".into(), 4, &tx, None);
    let result = receive(&mut rx).await;
    assert_eq!(result.request, Some(4));
    assert_eq!(result.issue.unwrap().kind, Issue::InvalidState);
    assert!(result.summary.is_none());
    stop_watching(restarted).await;
    fs::write(&patch, saved_patch).unwrap();
    assert!(Command::new("git").args(["add", "--", ".fuzukue/tojihimo/main.map", ".fuzukue/tojihimo/main.patch"])
        .current_dir(&base).status().unwrap().success());
    fs::remove_file(&map).unwrap();
    fs::remove_file(&patch).unwrap();
    let restarted = Arc::new(Jobs::default());
    restarted.open(root, "main.tex".into(), 5, &tx, None);
    let result = receive(&mut rx).await;
    assert_eq!(result.issue.unwrap().kind, Issue::InvalidState);
    assert!(!map.exists() && !patch.exists());
}

#[tokio::test]
async fn open_recovers_a_valid_patch_first_cli_transaction() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("main.tex");
    let map_path = base.join(".fuzukue/tojihimo/main.map");
    let patch_path = base.join(".fuzukue/tojihimo/main.patch");
    manuscript(&root, "The paragraph to confirm.");
    let initial_jobs = Arc::new(Jobs::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    initial_jobs.open(root.clone(), "main.tex".into(), 1, &tx, None);
    assert!(receive(&mut rx).await.issue.is_none());
    let first = snapshot(&initial_jobs, &root);
    let id = first.view.units[0].index.id.as_deref().unwrap();
    stop_watching(initial_jobs).await;

    let old_map_bytes = fs::read(&map_path).unwrap();
    let old_map: ConfirmedMap = serde_json::from_slice(&old_map_bytes).unwrap();
    let old_patch: Patch = serde_json::from_slice(&fs::read(&patch_path).unwrap()).unwrap();
    let (confirmed, in_flight) = v3::apply(&old_map, &old_patch, &tojihimo::PermanentId::new(id).unwrap()).unwrap();
    assert!(in_flight.in_flight.is_some());
    fs::write(&patch_path, serde_json::to_vec(&in_flight).unwrap()).unwrap();
    assert_eq!(fs::read(&map_path).unwrap(), old_map_bytes);

    let legacy = base.join(".tojihimo");
    fs::rename(map_path.parent().unwrap(), &legacy).unwrap();
    let jobs = Arc::new(Jobs::default());
    jobs.open(root.clone(), "main.tex".into(), 2, &tx, None);
    let result = receive(&mut rx).await;
    assert!(result.issue.is_none(), "{:?}", result.issue);
    assert!(!legacy.exists());
    let reopened = snapshot(&jobs, &root);
    assert_eq!(reopened.summary.pending_count, 0);
    assert_eq!(reopened.view.units[0].index.id.as_deref(), Some(id));
    assert_eq!(reopened.view.units[0].index.statuses, [SourceCardStatus::Confirmed]);
    let map: ConfirmedMap = serde_json::from_slice(&fs::read(&map_path).unwrap()).unwrap();
    let patch: Patch = serde_json::from_slice(&fs::read(&patch_path).unwrap()).unwrap();
    assert_eq!(map, confirmed);
    assert_eq!(patch, Patch::empty(&map).unwrap());
}

#[tokio::test]
async fn ignored_deck_master_has_no_state_but_a_source_master_can_read_cards() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let paper = base.join("papers/topic");
    let root = paper.join("build/paper.tex");
    fs::create_dir_all(root.parent().unwrap()).unwrap();
    fs::create_dir_all(paper.join("cards/result")).unwrap();
    fs::write(base.join(".gitignore"), "build/\n").unwrap();
    fs::write(paper.join("structure.yaml"), "title: Topic\nsections: []\n").unwrap();
    fs::write(paper.join("cards/result/statement.tex"), "An observed result.").unwrap();
    manuscript(&root, r"\input{../cards/result/statement.tex}");

    let jobs = Arc::new(Jobs::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    jobs.open(root.clone(), "papers/topic/build/paper.tex".into(), 1, &tx, None);
    let issue = receive(&mut rx).await.issue.unwrap();
    assert!(issue.message.contains("Git-ignored"));
    assert!(issue.diagnostics.is_empty());
    assert!(!base.join(".fuzukue/tojihimo").exists());

    let source = paper.join("source/paper.tex");
    fs::create_dir(source.parent().unwrap()).unwrap();
    manuscript(&source, r"\include{../cards/result/statement}");
    jobs.open(source.clone(), "papers/topic/source/paper.tex".into(), 2, &tx, None);
    let update = receive(&mut rx).await;
    assert!(update.issue.is_none(), "{:?}", update.issue);
    let current = snapshot(&jobs, &source);
    let body = &current.view.units[0].body;
    assert_eq!(body.text, "An observed result.");
    assert_eq!(body.spans[0].path, "../cards/result/statement.tex");
    assert!(!base.join(".fuzukue/tojihimo/papers~/topic~/build~").exists());
}

#[tokio::test]
async fn failed_initial_scans_report_files_and_leave_no_canonical_pair() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let directory = base.join("writing/topic");
    fs::create_dir_all(&directory).unwrap();
    let preamble = directory.join("preamble.tex");
    fs::write(&preamble, "\\documentclass{article}\n").unwrap();
    let missing = directory.join("missing.tex");
    manuscript(&missing, r"\input{absent}");
    let outside = directory.join("outside.tex");
    let external = tempfile::tempdir_in(base.parent().unwrap()).unwrap();
    fs::write(external.path().join("part.tex"), "Outside the worktree.").unwrap();
    let name = external.path().file_name().unwrap().to_str().unwrap();
    manuscript(&outside, &format!(r"\input{{../../../{name}/part.tex}}"));
    let math = directory.join("math.tex");
    manuscript(&math, "A formula $x with a missing delimiter.");
    let jobs = Arc::new(Jobs::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

    for (name, root, fragment) in [
        ("preamble", preamble, r"missing \begin{document}"),
        ("missing", missing, "absent"),
        ("outside", outside, "inside the base directory"),
    ] {
        jobs.open(root, format!("writing/topic/{name}.tex"), 1, &tx, None);
        let issue = receive(&mut rx).await.issue.unwrap();
        assert_eq!(issue.kind, Issue::Scan);
        assert!(issue.diagnostics.iter().any(|diagnostic| {
            diagnostic.span.path == format!("{name}.tex") && diagnostic.message.contains(fragment)
        }), "{issue:?}");
        for extension in ["map", "patch"] {
            assert!(!base.join(format!(".fuzukue/tojihimo/writing~/topic~/{name}.{extension}")).exists());
        }
    }

    jobs.open(math.clone(), "writing/topic/math.tex".into(), 2, &tx, None);
    let result = receive(&mut rx).await;
    assert!(result.issue.is_none(), "{:?}", result.issue);
    let current = snapshot(&jobs, &math);
    assert!(current.view.diagnostics.iter().any(|diagnostic| {
        diagnostic.span.path == "math.tex" && diagnostic.message.to_lowercase().contains("math")
    }), "{:?}", current.view.diagnostics);
}

#[tokio::test]
async fn incomplete_scan_keeps_the_pair_and_last_view() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("main.tex");
    let child = base.join("part.tex");
    let patch = base.join(".fuzukue/tojihimo/main.patch");
    manuscript(&root, "\\input{part}");
    fs::write(&child, "One included paragraph.\n").unwrap();
    let jobs = Arc::new(Jobs::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    jobs.open(root.clone(), "main.tex".into(), 1, &tx, None);
    let first = receive(&mut rx).await.summary.unwrap();
    let saved = fs::read(&patch).unwrap();

    fs::remove_file(&child).unwrap();
    jobs.saved(&root);
    let result = receive(&mut rx).await;
    let issue = result.issue.unwrap();
    assert_eq!(issue.kind, Issue::Scan);
    assert!(issue.diagnostics.iter().any(|item| item.kind == SourceCardDiagnosticKind::Io));
    assert_eq!(result.summary.unwrap(), first);
    assert_eq!(fs::read(&patch).unwrap(), saved);

    fs::write(&child, "The restored paragraph.\n").unwrap();
    jobs.saved(&child);
    let result = receive(&mut rx).await;
    assert!(result.issue.is_none());
    assert!(snapshot(&jobs, &root).view.units[0].body.text.contains("restored"));
}

#[tokio::test]
async fn current_view_exposes_deleted_and_unkeyed_items() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("main.tex");
    let map_path = base.join(".fuzukue/tojihimo/main.map");
    let patch_path = base.join(".fuzukue/tojihimo/main.patch");
    manuscript(&root, "A confirmed paragraph.\n\n\\begin{theorem}A complete result.\\end{theorem}");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let jobs = Arc::new(Jobs::default());
    jobs.open(root.clone(), "main.tex".into(), 1, &tx, None);
    let result = receive(&mut rx).await;
    assert_eq!(result.summary.unwrap().units, 2);

    // Prepare A as if the fixture's initial additions had been confirmed.
    let map = serde_json::from_slice(&fs::read(&map_path).unwrap()).unwrap();
    let patch = serde_json::from_slice(&fs::read(&patch_path).unwrap()).unwrap();
    let confirmed = v3::compose(&map, &patch).unwrap();
    fs::write(&map_path, serde_json::to_vec(&confirmed).unwrap()).unwrap();
    fs::write(&patch_path, serde_json::to_vec(&Patch::empty(&confirmed).unwrap()).unwrap()).unwrap();

    manuscript(&root, "\\begin{theorem}A complete result.\\end{theorem}");
    jobs.saved(&root);
    assert!(receive(&mut rx).await.issue.is_none());
    let current = snapshot(&jobs, &root);
    assert_eq!(current.view.units[0].index.kind, SourceCardKind::Theorem);
    assert_eq!(current.view.missing[0].status, SourceCardStatus::Deleted);
    assert!(current.view.missing[0].text.contains("confirmed paragraph"));

    manuscript(&root, "\\begin{theorem}A complete result.\\end{theorem}\n\n\\section{An incomplete heading");
    jobs.saved(&root);
    let result = receive(&mut rx).await;
    assert!(result.issue.is_none(), "{:?}", result.issue);
    let current = snapshot(&jobs, &root);
    assert!(current.view.diagnostics.iter().any(|item| item.kind == SourceCardDiagnosticKind::Incomplete));
    assert!(current.view.units.iter().any(|unit| unit.index.id.is_none() && unit.index.statuses.contains(&SourceCardStatus::Blocked)));
    assert!(current.view.blocked.iter().any(|item| item.entry_key.is_none()));
    assert!(current.summary.pending_count >= 2);
}

#[test]
fn japanese_included_headings_keep_their_ids_across_edits() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("main.tex");
    let chapter = base.join("chapter.tex");
    let nested = base.join("nested.tex");
    let map_path = base.join(".fuzukue/tojihimo/main.map");
    let patch_path = base.join(".fuzukue/tojihimo/main.patch");
    manuscript(&root, r"\section{導入}\label{sec:first}

後で原稿から削除する合成段落。

\include{chapter}");
    fs::write(&chapter, r"\section{第二節}\label{sec:second}
\input{nested}").unwrap();
    fs::write(&nested, r"\subsection{補助結果}\label{sec:aux}

編集後も残る合成段落。
").unwrap();
    let refresh = |has_pair| {
        tojihimo_state::refresh(&root, None, has_pair, false, |_| {}, |_| false, |_| {})
            .unwrap_or_else(|failure| panic!("{:?}", failure.issue))
            .unwrap().view
    };
    refresh(false);
    let map = serde_json::from_slice(&fs::read(&map_path).unwrap()).unwrap();
    let patch = serde_json::from_slice(&fs::read(&patch_path).unwrap()).unwrap();
    let confirmed = v3::compose(&map, &patch).unwrap();
    fs::write(&map_path, serde_json::to_vec(&confirmed).unwrap()).unwrap();
    fs::write(&patch_path, serde_json::to_vec(&Patch::empty(&confirmed).unwrap()).unwrap()).unwrap();
    let before = refresh(true);
    let heading_id = |view: &super::snapshot::View, label: &str| {
        view.units.iter().find(|unit| {
            unit.index.kind == SourceCardKind::Heading && unit.body.text.contains(label)
        }).unwrap().index.id.clone().unwrap()
    };
    let section = heading_id(&before, r"\label{sec:second}");
    let subsection = heading_id(&before, r"\label{sec:aux}");

    manuscript(&root, r"\section{導入}\label{sec:first}
\include{chapter}");
    fs::write(&nested, r"\subsection{修正した補助結果}\label{sec:aux}

編集後も残る合成段落。
").unwrap();
    let after = refresh(true);
    assert_eq!(heading_id(&after, r"\label{sec:second}"), section);
    assert_eq!(heading_id(&after, r"\label{sec:aux}"), subsection);
    assert!(after.missing.iter().any(|item| item.text.contains("削除する合成段落")));
    assert!(after.blocked.is_empty());
}

#[test]
fn superseded_scan_does_not_publish_its_patch() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("main.tex");
    let patch_path = base.join(".fuzukue/tojihimo/main.patch");
    manuscript(&root, "The initial body.");
    assert!(matches!(tojihimo_state::refresh(&root, None, false, false, |_| {}, |_| false, |_| {}), Ok(Some(_))));
    let first = fs::read(&patch_path).unwrap();
    manuscript(&root, "The body changed during scanning.");
    assert!(matches!(tojihimo_state::refresh(&root, None, true, false, |_| {}, |sources| sources.contains(&root), |_| {}), Ok(None)));
    assert_eq!(fs::read(patch_path).unwrap(), first);
}

#[test]
fn legacy_pair_stays_intact_until_parent_inputs_change_the_patch() {
    // Produced by Tojihimo 6f698b4: map new, refresh, apply --all, edit part.tex, refresh.
    let legacy_map = include_bytes!("fixtures/legacy.map");
    let legacy_patch = include_bytes!("fixtures/legacy.patch");
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("writing/example/main.tex");
    let pair = base.join(".fuzukue/tojihimo/writing~/example~");
    fs::create_dir_all(root.parent().unwrap()).unwrap();
    fs::create_dir_all(&pair).unwrap();
    fs::write(pair.join("main.map"), legacy_map).unwrap();
    fs::write(pair.join("main.patch"), legacy_patch).unwrap();
    fs::write(root.with_file_name("part.tex"), "The revised included paragraph.\n").unwrap();
    let body = "An unchanged confirmed paragraph.\n\n\\input{part}";
    manuscript(&root, body);

    let scan = || tojihimo_state::refresh(&root, None, false, false, |_| {}, |_| false, |_| {})
        .map_err(|failure| failure.issue).unwrap().unwrap();
    let first = scan();
    assert_eq!(first.view.units[0].index.id.as_deref(), Some("p-322b3a4ade60"));
    assert_eq!(first.view.units[0].index.statuses, [SourceCardStatus::Confirmed]);
    assert_eq!(first.view.units[1].index.id.as_deref(), Some("p-9432eb25f78b"));
    assert_eq!(first.view.units[1].index.statuses, [SourceCardStatus::Changed]);
    assert_eq!(fs::read(pair.join("main.map")).unwrap(), legacy_map.as_slice());
    assert_eq!(fs::read(pair.join("main.patch")).unwrap(), legacy_patch.as_slice());

    let shared = base.join("writing/shared.tex");
    fs::write(&shared, "A new paragraph outside the root directory.\n").unwrap();
    manuscript(&root, &format!("{body}\n\n\\input{{../shared}}"));
    let second = scan();
    assert!(second.sources.contains(&shared));
    assert_eq!(second.view.units[0].index, first.view.units[0].index);
    assert_eq!(second.view.units[1].index, first.view.units[1].index);
    assert_eq!(second.view.units[2].body.spans[0].path, "../shared.tex");
    assert_eq!(fs::read(pair.join("main.map")).unwrap(), legacy_map.as_slice());
    let saved = fs::read(pair.join("main.patch")).unwrap();
    let patch: Patch = serde_json::from_slice(&saved).unwrap();
    let map: ConfirmedMap = serde_json::from_slice(legacy_map).unwrap();
    patch.validate(&map).unwrap();
    assert_eq!(patch.path_prefix, "writing/example");
    assert_eq!(v3::compose(&map, &patch).unwrap().units.len(), 3);
    assert_eq!(scan().view.units[2].index.id, second.view.units[2].index.id);
    assert_eq!(fs::read(pair.join("main.patch")).unwrap(), saved);
}

#[test]
fn worktree_protected_inputs_cannot_publish_cards_or_state() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("writing/example/main.tex");
    fs::create_dir_all(root.parent().unwrap()).unwrap();
    for path in [".git", ".fuzukue", ".fuzukue/tojihimo", "threads", ".tojihimo"] {
        fs::create_dir_all(base.join(path)).unwrap();
        fs::write(base.join(path).join("dummy.tex"), "Synthetic protected content.\n").unwrap();
        manuscript(&root, &format!(r"\input{{../../{path}/dummy}}"));
        let Err(failure) = tojihimo_state::refresh(&root, None, false, false, |_| {}, |_| false, |_| {}) else {
            panic!("source cards accepted a protected input: {path}");
        };
        assert_eq!(failure.issue.kind, Issue::Scan);
        if path == ".tojihimo" {
            // The legacy input path disappears during migration and fails as missing.
            assert!(!base.join(path).exists());
        } else {
            assert!(failure.issue.message.contains("protected workspace data"), "{path}");
        }
        assert!(!base.join(".fuzukue/tojihimo/writing~/example~/main.map").exists());
        assert!(!base.join(".fuzukue/tojihimo/writing~/example~/main.patch").exists());
    }
}

#[test]
fn opening_parked_headings_recovers_unique_labels_and_preserves_other_ids() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("main.tex");
    let state = base.join(".fuzukue/tojihimo");
    let map_path = state.join("main.map");
    let patch_path = state.join("main.patch");
    let options = tojihimo::tex::ScanOptions { base: Some(base.clone()) };
    let empty = ConfirmedMap::default();

    manuscript(&root, r"\subsection{An old heading}\label{sec:stable}
\subsection{Unclear west}
\subsection{Unclear east}");
    let initial = v3::current_with_options(&empty, &Patch::empty(&empty).unwrap(), &root, &options).unwrap();
    let ids = &initial.patch.target_order;
    let confirmed = v3::compose(&empty, &initial.patch).unwrap();
    fs::create_dir_all(&state).unwrap();

    for (map, pending) in [(&empty, initial.patch.clone()), (&confirmed, Patch::empty(&confirmed).unwrap())] {
        manuscript(&root, r"\subsection{A completely different title}\label{sec:stable}
\subsection{Unclear north}
\subsection{Unclear south}");
        let parked = v3::current_with_options(map, &pending, &root, &options).unwrap();
        assert_eq!(parked.missing.len(), 3);
        let map_bytes = serde_json::to_vec(map).unwrap();
        fs::write(&map_path, &map_bytes).unwrap();
        fs::write(&patch_path, serde_json::to_vec(&parked.patch).unwrap()).unwrap();
        let refresh = || tojihimo_state::refresh(&root, None, true, false, |_| {}, |_| false, |_| {})
            .map_err(|error| error.issue).unwrap().unwrap().view;

        let view = refresh();
        assert_eq!(view.units[0].index.id.as_deref(), Some(ids[0].as_str()));
        assert_eq!(view.missing.len(), 2);
        assert!(ids[1..].iter().all(|id| view.missing.iter().any(|unit| unit.id == id.as_str())));
        assert_eq!(fs::read(&map_path).unwrap(), map_bytes);
        let patch_bytes = fs::read(&patch_path).unwrap();
        let repaired: Patch = serde_json::from_slice(&patch_bytes).unwrap();
        assert_eq!(repaired.entries[&ids[0]].kind,
            if map.units.is_empty() { v3::EntryKind::Add } else { v3::EntryKind::Change });

        assert!(refresh() == view);
        assert_eq!(fs::read(&patch_path).unwrap(), patch_bytes);
    }
}
