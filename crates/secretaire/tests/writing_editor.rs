use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const CARD: &str = "---\r\nid: toy\r\nkind: definition\r\nstatus: stated\r\nprivate-field: { keep: [1, 2] } # author note\r\n---\r\n## Statement\r\nA synthetic set.\r\n";
const CARD_PATH: &str = "cards/def/toy.md";

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let fixture = Self { _dir: dir, root };
        fixture.write(
            "harness.toml",
            "[build]\npdf_command = ['synthetic-builder-must-not-run']\n",
        );
        fixture.write(CARD_PATH, CARD);
        fixture.write("cards/prop/use-toy.md", "---\nid: use-toy\nkind: lemma\nstatus: stated\nrequires: [toy]\n---\n## Statement\nUse the set.\n");
        let fingerprint = format!("{:x}", Sha256::digest(b"A synthetic set."));
        fixture.write("cards/expl/prose.md", &format!(
            "---\nid: prose\nkind: explanation\nrole: intro\nexplains: [toy]\nanchors: {{toy: '{}'}}\n---\nThe author's opening.\n",
            &fingerprint[..8]
        ));
        fixture.write(
            "structure.yaml",
            "sections:\n- title: A toy paper\n  items: [toy, prose, use-toy]\n",
        );
        fixture.write(
            "style.toml",
            "[[phrase]]\navoid = 'mildly generic'\nuse = 'synthetic'\n",
        );
        fixture.write("reviews/frozen/README.md", "A previous review.\n");
        fixture
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root.join(path)).unwrap()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_secretaire"));
        command
            .args(["research-harness", "writing", "--root"])
            .arg(&self.root)
            .args(args)
            .current_dir(&self.root)
            .env("PATH", "")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, args: &[&str], input: impl AsRef<[u8]>) -> Output {
        start(self.command(args), input.as_ref())
            .wait_with_output()
            .unwrap()
    }

    fn inspect(&self, id: &str) -> Value {
        response(self.run(&["inspect", id], ""), 0)
    }
}

fn start(mut command: Command, input: &[u8]) -> Child {
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child
}

fn response(output: Output, code: i32) -> Value {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn rejected(output: Output, message: &str) {
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(message),
        "{output:?}"
    );
}

fn revision(card: &Value) -> &str {
    card["revision"].as_str().unwrap()
}

fn draft() -> String {
    CARD.replace("A synthetic set.", "A mildly generic set.")
}

#[test]
fn inspect_and_preview_preserve_source_and_report_impact() {
    let fixture = Fixture::new();
    let inspected = fixture.inspect("toy");
    assert_eq!(inspected["path"], CARD_PATH);
    assert_eq!(inspected["content"], CARD);
    assert_eq!(
        revision(&inspected),
        format!("{:x}", Sha256::digest(CARD.as_bytes()))
    );
    let started = std::time::Instant::now();
    let output = fixture.run(
        &["preview-edit", "toy", "--revision", revision(&inspected)],
        draft(),
    );
    eprintln!(
        "Writing preview CLI with empty PATH: {:?}",
        started.elapsed()
    );
    let preview = response(output, 0);
    assert_eq!(preview["valid"], true);
    assert_eq!(preview["affected_facts"], json!(["toy", "use-toy"]));
    assert_eq!(preview["affected_prose"], json!(["prose"]));
    assert_ne!(preview["draft_revision"], inspected["revision"]);
    let warnings = preview["diagnostics"]["warnings"].to_string();
    assert!(warnings.contains("STALE prose"));
    assert!(warnings.contains("PHRASE toy"));
    assert_eq!(fixture.read(CARD_PATH), CARD);
    for directory in ["paper", "html"] {
        assert!(!fixture.root.join(directory).exists());
    }
}

#[test]
fn save_is_deliberate_and_preserves_metadata_reviews_and_anchors() {
    let fixture = Fixture::new();
    let inspected = fixture.inspect("toy");
    let prose = fixture.read("cards/expl/prose.md");
    let edited = draft();
    let saved = response(
        fixture.run(
            &["save-edit", "toy", "--revision", revision(&inspected)],
            &edited,
        ),
        0,
    );
    assert_eq!(saved["changed"], true);
    assert_eq!(fixture.read(CARD_PATH), edited);
    assert_eq!(fixture.inspect("toy")["revision"], saved["revision"]);
    assert_eq!(fixture.read("cards/expl/prose.md"), prose);
    assert_eq!(
        fixture.read("reviews/frozen/README.md"),
        "A previous review.\n"
    );
    let noop = response(
        fixture.run(
            &["save-edit", "toy", "--revision", revision(&saved)],
            &edited,
        ),
        0,
    );
    assert_eq!(noop["changed"], false);
}

#[test]
fn stale_revision_cannot_overwrite_a_concurrent_edit() {
    let fixture = Fixture::new();
    let inspected = fixture.inspect("toy");
    fixture.write(CARD_PATH, &CARD.replace("author note", "intervening note"));
    let intervening = fixture.read(CARD_PATH);
    for command in ["preview-edit", "save-edit"] {
        rejected(
            fixture.run(
                &[command, "toy", "--revision", revision(&inspected)],
                draft(),
            ),
            "EDIT-CONFLICT",
        );
    }
    assert_eq!(fixture.read(CARD_PATH), intervening);
}

#[test]
fn two_saves_from_one_revision_only_commit_one_draft() {
    let fixture = Fixture::new();
    let inspected = fixture.inspect("toy");
    let args = ["save-edit", "toy", "--revision", revision(&inspected)];
    let drafts = [
        draft(),
        CARD.replace("A synthetic set.", "An alternate set."),
    ];
    let one = start(fixture.command(&args), drafts[0].as_bytes());
    let two = start(fixture.command(&args), drafts[1].as_bytes());
    let results = [
        one.wait_with_output().unwrap(),
        two.wait_with_output().unwrap(),
    ];
    let winner = usize::from(results[1].status.success());
    assert!(results[winner].status.success(), "{results:?}");
    assert!(
        String::from_utf8_lossy(&results[1 - winner].stderr).contains("EDIT-CONFLICT"),
        "{results:?}"
    );
    assert_eq!(fixture.read(CARD_PATH), drafts[winner]);
}

#[test]
fn malformed_changed_id_metadata_and_invalid_content_are_refused() {
    let fixture = Fixture::new();
    let inspected = fixture.inspect("toy");
    let args = ["save-edit", "toy", "--revision", revision(&inspected)];
    rejected(fixture.run(&args, b"\xff"), "UTF-8");
    rejected(fixture.run(&args, "no YAML"), "invalid draft");
    rejected(
        fixture.run(&args, CARD.replace("id: toy", "id: changed")),
        "card ID",
    );
    rejected(
        fixture.run(&args, CARD.replace("private-field", "dropped-field")),
        "front matter",
    );
    let invalid = CARD.replace("A synthetic set.", "");
    let report = response(fixture.run(&args, invalid), 1);
    assert_eq!(report["valid"], false);
    assert!(report["diagnostics"]["errors"]
        .to_string()
        .contains("empty Statement"));
    rejected(
        fixture.run(&["save-edit", "toy", "--revision", "fake"], draft()),
        "SHA-256",
    );
    assert_eq!(fixture.read(CARD_PATH), CARD);
}

#[test]
fn saves_copied_comments_as_new_review_files() {
    let fixture = Fixture::new();
    let note = "[toy]\n「A synthetic set.」\n→ Check the quantifier.\n";
    let output = fixture.run(&["save-comments", "reader-round"], note);
    assert_eq!(response(output, 0)["path"], "reviews/reader-round.md");
    rejected(
        fixture.run(&["save-comments", "reader-round"], "different"),
        "create new",
    );
    rejected(fixture.run(&["save-comments", "blank"], " \n"), "empty");
    assert_eq!(fixture.read("reviews/reader-round.md"), note);
    assert_eq!(
        fixture.read("reviews/frozen/README.md"),
        "A previous review.\n"
    );
    assert_eq!(fixture.read(CARD_PATH), CARD);
}

#[test]
fn refuses_traversal_and_ambiguous_card_paths() {
    let fixture = Fixture::new();
    rejected(
        fixture.run(&["save-comments", "../escape"], "a note"),
        "invalid",
    );
    rejected(fixture.run(&["inspect", "../toy"], ""), "invalid");
    fixture.write("cards/prop/toy.md", CARD);
    rejected(fixture.run(&["inspect", "toy"], ""), "found 2");
    fixture.write("harness.toml", "cards_dir = '../cards'\n");
    rejected(fixture.run(&["inspect", "toy"], ""), "normal relative path");
}

#[cfg(unix)]
#[test]
fn refuses_links_for_cards_review_destinations_and_validation_inputs() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let inspected = fixture.inspect("toy");
    let outside = tempfile::tempdir().unwrap();
    let foreign = outside.path().join("foreign.md");
    fs::write(&foreign, CARD).unwrap();

    fs::remove_file(fixture.root.join(CARD_PATH)).unwrap();
    symlink(&foreign, fixture.root.join(CARD_PATH)).unwrap();
    rejected(fixture.run(&["inspect", "toy"], ""), "EDIT-PATH");
    rejected(
        fixture.run(
            &["save-edit", "toy", "--revision", revision(&inspected)],
            draft(),
        ),
        "EDIT-PATH",
    );

    fs::remove_file(fixture.root.join(CARD_PATH)).unwrap();
    fs::hard_link(&foreign, fixture.root.join(CARD_PATH)).unwrap();
    rejected(fixture.run(&["inspect", "toy"], ""), "hard-linked");
    fs::remove_file(fixture.root.join(CARD_PATH)).unwrap();
    fixture.write(CARD_PATH, CARD);
    symlink(&foreign, fixture.root.join("cards/linked-directory")).unwrap();
    rejected(fixture.run(&["inspect", "toy"], ""), "EDIT-PATH");
    fs::remove_file(fixture.root.join("cards/linked-directory")).unwrap();

    symlink(&foreign, fixture.root.join("reviews/link.md")).unwrap();
    rejected(
        fixture.run(&["save-comments", "link"], "new comment"),
        "EDIT-PATH",
    );
    fs::rename(
        fixture.root.join("reviews"),
        fixture.root.join("review-backup"),
    )
    .unwrap();
    symlink(outside.path(), fixture.root.join("reviews")).unwrap();
    rejected(
        fixture.run(&["save-comments", "link"], "new comment"),
        "EDIT-PATH",
    );
    assert!(!outside.path().join("link.md").exists());

    fs::remove_file(fixture.root.join("style.toml")).unwrap();
    symlink(&foreign, fixture.root.join("style.toml")).unwrap();
    rejected(
        fixture.run(
            &["preview-edit", "toy", "--revision", revision(&inspected)],
            draft(),
        ),
        "EDIT-PATH",
    );
    assert_eq!(fs::read_to_string(&foreign).unwrap(), CARD);
}
