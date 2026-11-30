use std::process::Command;
use std::thread;

use super::*;

const OLD_WORKSPACE_RULES: &str =
    "# Fuzukue workspace records\n.fuzukue/\n.labo/\n/threads/\n/inbox/\n/outbox/\n/target/recipe-logs/\n";
const MAP: &str = ".fuzukue/tojihimo/draft~/main.map";
const PATCH: &str = ".fuzukue/tojihimo/draft~/main.patch";
const LOCK: &str = ".fuzukue/tojihimo/draft~/main.map.lock";

fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    assert!(Command::new("git").args(["init", "-q", "--template="]).current_dir(dir.path())
        .status().unwrap().success());
    dir
}

fn write(root: &Path, path: &str, bytes: &[u8]) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn ignored(root: &Path, path: &str) -> bool {
    let output = Command::new("git").current_dir(root).args([
        "-c", "core.excludesFile=/dev/null", "check-ignore", "-q", "--no-index", "--", path,
    ]).output().unwrap();
    match output.status.code() {
        Some(0) => true,
        Some(1) => false,
        _ => panic!("git check-ignore for {path}: {output:?}"),
    }
}

fn prepare_state(root: &Path) -> PathBuf {
    prepare(root).unwrap_or_else(|failure| panic!("{:?}", failure.issue))
}

#[test]
fn migrates_nested_state_and_generated_ignores_with_a_published_file() {
    let repo = repository();
    let root = repo.path();
    let original = format!("private.txt\r\n{}keep-local/\r\n", OLD_WORKSPACE_RULES.replace('\n', "\r\n"));
    write(root, ".gitignore", original.as_bytes());
    write(root, ".fuzukue/.gitignore", b"*\n");
    write(root, ".tojihimo/.gitignore", b"*\n");
    write(root, ".tojihimo/draft~/.gitignore", b"*.map\n*.patch\n");
    write(root, ".tojihimo/draft~/main.map", b"confirmed");
    write(root, ".tojihimo/draft~/main.patch", b"proposed");
    write(root, ".tojihimo/draft~/main.map.lock", b"");
    write(root, ".tojihimo/draft~/notes.txt", b"notes");
    fs::create_dir_all(root.join(STATE_DIR).join("draft~")).unwrap();
    fs::hard_link(root.join(".tojihimo/draft~/main.map"), root.join(MAP)).unwrap();

    // Both roots of a live server may encounter the same interrupted migration.
    thread::scope(|scope| {
        let other = scope.spawn(|| prepare_state(root));
        assert_eq!(prepare_state(root), other.join().unwrap());
    });
    assert!(!root.join(LEGACY_DIR).exists());
    assert_eq!(fs::read(root.join(MAP)).unwrap(), b"confirmed");
    assert_eq!(fs::read(root.join(PATCH)).unwrap(), b"proposed");
    assert_eq!(fs::read(root.join(STATE_DIR).join("draft~/notes.txt")).unwrap(), b"notes");
    for (subdir, rules) in [("", b"*\n".as_slice()), ("draft~", b"*.map\n*.patch\n")] {
        assert_eq!(fs::read(root.join(STATE_DIR).join(subdir).join(LEGACY_IGNORE)).unwrap(), rules);
    }
    assert_eq!(fs::read_to_string(root.join(".gitignore")).unwrap(),
        format!("private.txt\r\n{}keep-local/\r\n", workspace_layout::IGNORE_RULES.replace('\n', "\r\n")));
    assert!(!ignored(root, MAP));
    assert!(!ignored(root, PATCH));
    for path in [LOCK, ".fuzukue/tojihimo/.migration.lock", ".fuzukue/tojihimo/draft~/.tojihimo-1-0.tmp",
        ".fuzukue/tojihimo/draft~/.tojihimo-legacy.gitignore", ".fuzukue/threads/fixture.json",
        ".fuzukue/cache/fixture.json", ".fuzukue/mcp-results/fixture.json", ".fuzukue/main.source-comments.json",
        "deck/.fuzukue/comments.json", "deck/sub/.fuzukue/comments.json", "private.txt", "keep-local/fixture"]
    {
        assert!(ignored(root, path), "{path}");
    }
    assert!(Command::new("git").args(["add", "--", MAP, PATCH]).current_dir(root)
        .status().unwrap().success());
    assert_eq!(prepare_state(root), root.join(STATE_DIR));
}

#[test]
fn keeps_both_copies_if_any_destination_differs() {
    let repo = repository();
    let root = repo.path();
    write(root, ".tojihimo/draft~/main.map", b"old map");
    write(root, ".tojihimo/draft~/main.patch", b"old patch");
    write(root, PATCH, b"new patch");
    let issue = prepare(root).unwrap_err().issue;
    assert_eq!(issue.kind, Issue::Storage);
    assert!(issue.message.contains("migration conflict"));
    assert!(!root.join(MAP).exists());
    assert_eq!(fs::read(root.join(PATCH)).unwrap(), b"new patch");
    assert_eq!(fs::read(root.join(".tojihimo/draft~/main.patch")).unwrap(), b"old patch");
    assert_eq!(fs::read(root.join(".tojihimo/draft~/main.map")).unwrap(), b"old map");
}

#[test]
fn retries_when_a_legacy_map_lock_is_released() {
    let repo = repository();
    let root = repo.path();
    write(root, ".tojihimo/draft~/main.map", b"old map");
    let legacy_lock = root.join(".tojihimo/draft~/main.map.lock");
    fs::write(&legacy_lock, b"").unwrap();
    let held = MapLock::acquire(&legacy_lock).unwrap_or_else(|failure| panic!("{:?}", failure.issue));
    assert_eq!(prepare(root).unwrap_err().issue.kind, Issue::Locked);
    assert!(!root.join(MAP).exists());
    drop(held);
    prepare_state(root);
    assert_eq!(fs::read(root.join(MAP)).unwrap(), b"old map");
    assert!(ignored(root, LOCK));
    assert!(!root.join(LEGACY_DIR).exists());
}

#[test]
fn workspace_creation_and_user_owned_excludes() {
    let repo = repository();
    let root = repo.path();
    workspace_layout::initialize(root).unwrap();
    prepare_state(root);
    assert!(!ignored(root, MAP));
    assert!(!ignored(root, PATCH));
    assert!(ignored(root, LOCK));
    assert!(ignored(root, ".fuzukue/mcp-results/result.json"));
    assert!(ignored(root, "papers/draft/.fuzukue/mcp-results/result.json"));

    let personal = b"# Local settings\n.fuzukue/\n!keep.txt\n";
    let private = b"# Comment drafts and data\n*\n!keep.txt\n";
    let repo = repository();
    let root = repo.path();
    write(root, ".gitignore", personal);
    write(root, ".git/info/exclude", b"/local-only/\n");
    write(root, ".tojihimo/draft~/main.map", b"confirmed");
    prepare_state(root);
    assert_eq!(fs::read(root.join(MAP)).unwrap(), b"confirmed");
    assert_eq!(fs::read(root.join(".gitignore")).unwrap(), personal);
    assert_eq!(fs::read(root.join(".git/info/exclude")).unwrap(), b"/local-only/\n");
    assert!(ignored(root, MAP));
    assert!(ignored(root, LOCK));

    fs::remove_file(root.join(".gitignore")).unwrap();
    assert!(!ignored(root, MAP));
    write(root, ".fuzukue/.gitignore", private);
    prepare_state(root);
    assert_eq!(fs::read(root.join(".fuzukue/.gitignore")).unwrap(), private);
    assert!(ignored(root, MAP));
}
