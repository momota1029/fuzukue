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

fn snapshot(jobs: &Jobs, root: &Path) -> Arc<Snapshot> {
    jobs.0.lock().unwrap()[root].snapshot.clone().unwrap()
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
    jobs.open(first.clone(), "main.tex".into(), 1, &tx);
    // This subscriber's workspace is the root's subdirectory.
    jobs.open(second.clone(), "main.tex".into(), 2, &tx);
    for _ in 0..2 {
        let result = receive(&mut rx).await;
        assert!(result.issue.is_none(), "{:?}", result.issue);
        let (root, expected) = if result.request == Some(1) { (&first, "initial") } else { (&second, "different") };
        assert!(snapshot(&jobs, root).view.units[0].body.text.contains(expected));
    }
    for path in ["main", "main.map~/main"] {
        assert!(base.join(format!(".tojihimo/{path}.map")).is_file());
        assert!(base.join(format!(".tojihimo/{path}.patch")).is_file());
        assert!(base.join(format!(".tojihimo/{path}.map.lock")).is_file());
        assert!(Command::new("git").args(["check-ignore", "-q", &format!(".tojihimo/{path}.map.lock")])
            .current_dir(&base).status().unwrap().success());
    }
    assert_eq!(fs::read(base.join(".tojihimo/.gitignore")).unwrap(), b"*.lock\n");
}

#[tokio::test]
async fn cli_lock_and_invalid_pairs_preserve_the_previous_view() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("main.tex");
    manuscript(&root, "An initial paragraph.");
    let map = base.join(".tojihimo/main.map");
    let patch = base.join(".tojihimo/main.patch");
    let lock = base.join(".tojihimo/main.map.lock");
    fs::create_dir(map.parent().unwrap()).unwrap();
    let cli_lock = File::options().read(true).write(true).create_new(true).open(&lock).unwrap();
    cli_lock.try_lock().unwrap();
    let jobs = Arc::new(Jobs::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

    jobs.open(root.clone(), "main.tex".into(), 1, &tx);
    let result = receive(&mut rx).await;
    assert_eq!(result.issue.unwrap().kind, Issue::Locked);
    assert!(result.summary.is_none());
    assert!(!map.exists() && !patch.exists() && lock.exists());

    cli_lock.unlock().unwrap();
    jobs.open(root.clone(), "main.tex".into(), 2, &tx);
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
    let restarted = Arc::new(Jobs::default());
    restarted.open(root.clone(), "main.tex".into(), 3, &tx);
    let result = receive(&mut rx).await;
    assert_eq!(result.issue.unwrap().kind, Issue::InvalidState);
    assert_eq!(fs::read(&map).unwrap(), original);
    assert!(!patch.exists());

    fs::remove_file(&map).unwrap();
    jobs.saved(&root);
    let result = receive(&mut rx).await;
    assert_eq!(result.issue.unwrap().kind, Issue::InvalidState);
    assert_eq!(result.summary.unwrap(), first);
    assert!(!map.exists() && !patch.exists());

    fs::write(&map, original).unwrap();
    fs::write(&patch, saved_patch).unwrap();
    assert!(Command::new("git").args(["add", "--", ".tojihimo/main.map", ".tojihimo/main.patch"])
        .current_dir(&base).status().unwrap().success());
    fs::remove_file(&map).unwrap();
    fs::remove_file(&patch).unwrap();
    let restarted = Arc::new(Jobs::default());
    restarted.open(root, "main.tex".into(), 4, &tx);
    let result = receive(&mut rx).await;
    assert_eq!(result.issue.unwrap().kind, Issue::InvalidState);
    assert!(!map.exists() && !patch.exists());
}

#[tokio::test]
async fn open_recovers_a_valid_patch_first_cli_transaction() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("main.tex");
    let map_path = base.join(".tojihimo/main.map");
    let patch_path = base.join(".tojihimo/main.patch");
    manuscript(&root, "The paragraph to confirm.");
    let initial_jobs = Arc::new(Jobs::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    initial_jobs.open(root.clone(), "main.tex".into(), 1, &tx);
    assert!(receive(&mut rx).await.issue.is_none());
    let first = snapshot(&initial_jobs, &root);
    let id = first.view.units[0].index.id.as_deref().unwrap();

    let old_map_bytes = fs::read(&map_path).unwrap();
    let old_map: ConfirmedMap = serde_json::from_slice(&old_map_bytes).unwrap();
    let old_patch: Patch = serde_json::from_slice(&fs::read(&patch_path).unwrap()).unwrap();
    let (confirmed, in_flight) = v3::apply(&old_map, &old_patch, &tojihimo::PermanentId::new(id).unwrap()).unwrap();
    assert!(in_flight.in_flight.is_some());
    fs::write(&patch_path, serde_json::to_vec(&in_flight).unwrap()).unwrap();
    assert_eq!(fs::read(&map_path).unwrap(), old_map_bytes);

    let jobs = Arc::new(Jobs::default());
    jobs.open(root.clone(), "main.tex".into(), 2, &tx);
    let result = receive(&mut rx).await;
    assert!(result.issue.is_none(), "{:?}", result.issue);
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
async fn ignored_deck_master_reports_parent_inputs_without_creating_state() {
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
    jobs.open(root.clone(), "papers/topic/build/paper.tex".into(), 1, &tx);
    let issue = receive(&mut rx).await.issue.unwrap();
    assert!(issue.message.contains("Git-ignored"));
    assert!(issue.diagnostics.iter().any(|diagnostic| {
        diagnostic.span.path == "paper.tex"
            && diagnostic.message.contains("expected a literal relative TeX path")
            && diagnostic.message.contains("../cards/result/statement.tex")
    }), "{issue:?}");
    assert!(!base.join(".tojihimo").exists());

    manuscript(&root, "A valid but generated manuscript.");
    jobs.open(root, "papers/topic/build/paper.tex".into(), 2, &tx);
    let issue = receive(&mut rx).await.issue.unwrap();
    assert!(issue.message.contains("Git-ignored"));
    assert!(issue.diagnostics.is_empty());
    assert!(!base.join(".tojihimo").exists());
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
    fs::write(base.join("writing/part.tex"), r"\newcommand{\examplename}{Example}

An observed result.").unwrap();
    manuscript(&outside, r"\input{../part.tex}");
    let math = directory.join("math.tex");
    manuscript(&math, "A formula $x with a missing delimiter.");
    let jobs = Arc::new(Jobs::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

    for (name, root, fragment) in [
        ("preamble", preamble, r"missing \begin{document}"),
        ("missing", missing, "absent"),
        ("outside", outside, "expected a literal relative TeX path"),
    ] {
        jobs.open(root, format!("writing/topic/{name}.tex"), 1, &tx);
        let issue = receive(&mut rx).await.issue.unwrap();
        assert_eq!(issue.kind, Issue::Scan);
        assert!(issue.diagnostics.iter().any(|diagnostic| {
            diagnostic.span.path == format!("{name}.tex") && diagnostic.message.contains(fragment)
        }), "{issue:?}");
        for extension in ["map", "patch"] {
            assert!(!base.join(format!(".tojihimo/writing~/topic~/{name}.{extension}")).exists());
        }
    }

    jobs.open(math.clone(), "writing/topic/math.tex".into(), 2, &tx);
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
    let patch = base.join(".tojihimo/main.patch");
    manuscript(&root, "\\input{part}");
    fs::write(&child, "One included paragraph.\n").unwrap();
    let jobs = Arc::new(Jobs::default());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    jobs.open(root.clone(), "main.tex".into(), 1, &tx);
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
    let map_path = base.join(".tojihimo/main.map");
    let patch_path = base.join(".tojihimo/main.patch");
    manuscript(&root, "A confirmed paragraph.\n\n\\begin{theorem}A complete result.\\end{theorem}");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let jobs = Arc::new(Jobs::default());
    jobs.open(root.clone(), "main.tex".into(), 1, &tx);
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
fn superseded_scan_does_not_publish_its_patch() {
    let repo = repository();
    let base = repo.path().canonicalize().unwrap();
    let root = base.join("main.tex");
    let patch_path = base.join(".tojihimo/main.patch");
    manuscript(&root, "The initial body.");
    assert!(matches!(tojihimo_state::refresh(&root, false, |_| {}, |_| false), Ok(Some(_))));
    let first = fs::read(&patch_path).unwrap();
    manuscript(&root, "The body changed during scanning.");
    assert!(matches!(tojihimo_state::refresh(&root, true, |_| {}, |sources| sources.contains(&root)), Ok(None)));
    assert_eq!(fs::read(patch_path).unwrap(), first);
}
