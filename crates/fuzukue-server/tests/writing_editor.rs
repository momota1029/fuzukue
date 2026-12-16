#![cfg(unix)]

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
        let mut command = Command::new(env!("CARGO_BIN_EXE_fuzukue-server"));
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

#[cfg(unix)]
#[test]
fn hard_linked_cards_are_rejected_when_the_filesystem_permits_links() {
    let fixture = Fixture::new();
    let path = fixture.root.join(CARD_PATH);
    let original = fixture.inspect("toy");
    let alias = path.with_extension("backup");
    match fs::hard_link(&path, &alias) {
        Ok(()) => {
            rejected(fixture.run(&["inspect", "toy"], ""), "hard-linked");
            rejected(
                fixture.run(
                    &["save-edit", "toy", "--revision", revision(&original)],
                    draft(),
                ),
                "hard-linked",
            );
            assert_eq!(fs::read_to_string(&alias).unwrap(), CARD);
        }
        // The macOS build sandbox can prohibit link creation even within
        // one temporary directory. Keep the symlink cases unconditional.
        #[cfg(target_os = "macos")]
        Err(error) if error.raw_os_error() == Some(libc::EPERM) => {
            eprintln!("Hard-link fixture unavailable (EPERM), editor link checks unexercised");
            assert!(!alias.try_exists().unwrap());
        }
        Err(error) => panic!("cannot create hard-link fixture: {error}"),
    }
    assert_eq!(fixture.read(CARD_PATH), CARD);
}

#[test]
fn refresh_legacy_anchors_checks_revision_and_keeps_review_bytes() {
    let fixture = Fixture::new();
    let path = "cards/expl/prose.md";
    let source = "---\r\nid: prose\r\nkind: explanation\r\nrole: intro\r\nexplains: [toy]\r\nanchors: {toy: '00000000'} # reread\r\ncustom: yes\r\n---\r\nFirst.\r\n<!-- unresolved -->\nLast.";
    fixture.write(path, source);
    let inspected = fixture.inspect("prose");
    let args = ["anchor", "prose", "--revision", revision(&inspected)];
    let current = source.replace("First.", "Edited.");
    fixture.write(path, &current);
    rejected(fixture.run(&args, ""), "EDIT-CONFLICT");
    assert_eq!(fixture.read(path), current);
    let next = fixture.inspect("prose");
    let result = fixture.run(&["anchor", "prose", "--revision", revision(&next)], "");
    assert!(result.status.success(), "{result:?}");
    let saved = fixture.read(path);
    assert!(saved.starts_with(current.split_once("anchors:").unwrap().0));
    assert!(saved.ends_with(current.split_once('}').unwrap().1));
    assert!(!saved.contains("00000000"));
    rejected(
        fixture.run(
            &["save-edit", "prose", "--revision", revision(&next)],
            &current,
        ),
        "EDIT-CONFLICT",
    );
    assert!(fixture.run(&["anchor", "prose"], "").status.success());
    assert_eq!(fixture.read(path), saved);
    assert_eq!(
        fixture.read("reviews/frozen/README.md"),
        "A previous review.\n"
    );
    assert_eq!(fixture.read(CARD_PATH), CARD);
}

#[test]
fn preview_build_skips_builder_and_protects_sources_and_notes() {
    let fixture = Fixture::new();
    fixture.write("paper/main.tex", "handwritten");
    for name in [
        "../cards/def/toy.md",
        "../reviews/frozen/README.md",
        "./main.tex",
        "sub/../main.tex",
    ] {
        let result = fixture.run(&["render", "--out", name], "");
        assert!(!result.status.success(), "{result:?}");
    }
    let build = fixture.run(&["build", "--no-pdf"], "");
    assert!(build.status.success(), "{build:?}");
    assert!(fixture.read("paper/cards.tex").contains("A synthetic set."));
    assert!(fixture.read("html/read.html").contains("A synthetic set."));
    assert!(fixture.read("html/index.html").contains("A synthetic set."));
    assert_eq!(fixture.read("paper/main.tex"), "handwritten");
    assert_eq!(
        fixture.read("reviews/frozen/README.md"),
        "A previous review.\n"
    );
    assert_eq!(fixture.read(CARD_PATH), CARD);
}

#[test]
fn new_explanations_keep_numeric_fingerprints_as_strings() {
    let fixture = Fixture::new();
    let (statement, fingerprint) = (0..10000)
        .find_map(|i| {
            let statement = format!("Synthetic case {i}.");
            let digest = format!("{:x}", Sha256::digest(statement.as_bytes()));
            let prefix = &digest[..8];
            (prefix.bytes().all(|b| b.is_ascii_digit()) && !prefix.starts_with('0'))
                .then(|| (statement, prefix.to_owned()))
        })
        .unwrap();
    fixture.write(CARD_PATH, &CARD.replace("A synthetic set.", &statement));
    let created = fixture.run(&["new", "explanation", "fresh", "--explains", "toy"], "");
    assert!(created.status.success(), "{created:?}");
    let before = fixture.inspect("fresh");
    assert!(before["content"]
        .as_str()
        .unwrap()
        .contains(&format!("'{fingerprint}'")));
    let check = response(fixture.run(&["check", "--json"], ""), 0);
    assert!(!check["warnings"].to_string().contains("STALE fresh"));
    let annotated = "---\nid: fresh\nkind: explanation\nrole: intro\nexplains: [toy, use-toy]\nanchors:\n  toy: '00000000' # keep this review\n  use-toy: '00000000'\n---\nKeep me.\n";
    fixture.write("cards/expl/fresh.md", annotated);
    rejected(fixture.run(&["anchor", "fresh"], ""), "YAML comment");
    assert_eq!(fixture.read("cards/expl/fresh.md"), annotated);
}

#[test]
fn fact_fingerprints_exclude_explanations_and_reject_ambiguous_cards() {
    let deck = Fixture::new();
    let output = response(deck.run(&["fingerprints"], ""), 0);
    assert_eq!(
        output["toy"],
        &format!("{:x}", Sha256::digest(b"A synthetic set."))[..8]
    );
    assert_eq!(output.as_object().unwrap().len(), 2);
    assert!(output.get("prose").is_none());
    deck.write("cards/def/other.md", CARD);
    assert!(!deck.run(&["fingerprints"], "").status.success());
    assert!(!deck.run(&["watch"], "").status.success());
}

#[test]
fn review_reports_minimal_lines_and_reader_fragment_without_publication() {
    let f = Fixture::new();
    let info = f.inspect("toy");
    let args = [
        "preview-edit",
        "toy",
        "--revision",
        revision(&info),
        "--review",
    ];
    let unchanged = response(f.run(&args, CARD), 0);
    assert!(unchanged["change"].is_null());
    let text = CARD.replace("A synthetic set.", "A <script>図</script> set.");
    let result = response(f.run(&args, text), 0);
    assert_eq!(
        result["change"],
        json!({"line":8,"before":"A synthetic set.\r\n","after":"A <script>図</script> set.\r\n"})
    );
    let html = result["html"].as_str().unwrap();
    assert!(
        html.contains("Definition 1.1") && html.contains("&lt;script&gt;図&lt;/script&gt;"),
        "{html}"
    );
    assert!(!html.contains("<script>"));
    assert_eq!(f.read(CARD_PATH), CARD);
    assert!(!f.root.join("html").exists());
}

#[test]
fn legacy_method_command_is_read_as_data_in_check_preview_save_and_anchor() {
    let f = Fixture::new();
    f.write("survey/harness.toml", "");
    f.write(
        "survey/pool/toy.md",
        "---\nid: toy\nkind: definition\n---\n## Statement\nOriginal.\n",
    );
    let with_evidence = CARD.replace("status: stated", "status: stated\r\nevidence: [survey:toy]");
    f.write(CARD_PATH, &with_evidence);
    let command = "['{python}', '-B', 'missing/method-harness/scripts/method.py', '--root', 'survey', 'fingerprints']";
    let config = format!("[evidence.survey]\ncommand = {command}\n");
    let info = f.inspect("toy");
    for declaration in [config.clone(), config.replace("'-B', ", "")] {
        f.write("harness.toml", &declaration);
        response(f.run(&["check", "--json"], ""), 0);
        let preview = response(
            f.run(
                &["preview-edit", "toy", "--revision", revision(&info)],
                &with_evidence,
            ),
            0,
        );
        assert!(preview["diagnostics"]["warnings"]
            .to_string()
            .contains("deferred to check"));
    }
    f.write("harness.toml", &config);
    let saved = response(
        f.run(
            &["save-edit", "toy", "--revision", revision(&info)],
            with_evidence.replace("synthetic", "changed"),
        ),
        0,
    );
    let anchored = f.run(&["anchor", "toy", "--revision", revision(&saved)], "");
    assert!(anchored.status.success(), "{anchored:?}");
    assert!(f.read(CARD_PATH).contains("evidence_anchors"));
    assert_eq!(f.read("harness.toml"), config);
    for invalid in [
        config.replace("method.py", "run.py"),
        config.replace("fingerprints", "run"),
        config.replace("'survey'", "'/outside'"),
        config.replace("'survey'", "'../outside'"),
        format!("{config}extra=true\n"),
    ] {
        f.write("harness.toml", &invalid);
        let result = response(f.run(&["check", "--json"], ""), 1);
        assert!(result["errors"].to_string().contains("survey"));
    }
}

#[test]
fn save_receipt_and_watch_share_safe_output_ownership() {
    let f = Fixture::new();
    let info = f.inspect("toy");
    let receipt = f.run(
        &["save-edit", "toy", "--revision", revision(&info)],
        draft(),
    );
    assert!(receipt.status.success(), "{receipt:?}");
    let hook = ["hook", "--no-pdf"];
    let once = ["watch", "--no-pdf", "--once"];
    let first = f.run(&hook, &receipt.stdout);
    assert!(first.status.success(), "{first:?}");
    assert!(f.read("html/read.html").contains("mildly generic"));
    let second = f.run(&once, "");
    assert!(
        second.status.success() && second.stdout.is_empty(),
        "{second:?}"
    );
    f.write("style.toml", "# new rules\n");
    let style = f.run(&hook, r#"{"paths":["style.toml"]}"#);
    assert!(
        style.status.success() && !style.stdout.is_empty(),
        "{style:?}"
    );
    f.write(CARD_PATH, CARD);
    rejected(f.run(&hook, &receipt.stdout), "EDIT-CONFLICT");
    f.write("html/read.html", "Hand-edited.");
    rejected(f.run(&once, ""), "output edited");
    assert_eq!(f.read("html/read.html"), "Hand-edited.");
}

#[test]
fn checked_typesetting_requires_one_explicit_engine_and_protects_existing_outputs() {
    let f = Fixture::new();
    for flags in [
        &["build", "--incremental"][..],
        &["build", "--verify-pdf", "--incremental"],
        &["build", "--no-pdf", "--incremental"],
    ] {
        rejected(f.run(flags, ""), "--incremental requires --typeset");
    }
    for flags in [
        &["build", "--typeset", "pdflatex", "--no-pdf"][..],
        &["build", "--typeset", "pdflatex", "--verify-pdf"],
        &["build", "--verify-pdf", "--no-pdf"],
    ] {
        rejected(f.run(flags, ""), "choose only one");
    }
    rejected(
        f.run(&["build", "--typeset", "arbitrary-command"], ""),
        "select pdflatex",
    );
    rejected(f.run(&["build", "--verify-pdf"], ""), "outdated TeX/HTML");
    let build = ["build", "--typeset", "pdflatex"];
    f.write("harness.toml", "[build]\npdf = false\n");
    rejected(f.run(&build, ""), "PDF disabled");
    f.write("harness.toml", "[build]\ntex = ['cards.tex', 'appendix.tex']\n");
    f.write("paper/appendix.pdf", "author PDF");
    rejected(f.run(&build, ""), "untracked PDF");
    assert_eq!(f.read("paper/appendix.pdf"), "author PDF");
    for path in ["paper/cards.pdf", "paper/cards.tex", "html/index.html"] {
        assert!(!f.root.join(path).exists());
    }
}

#[test]
fn checked_typesetting_verifies_each_output_and_local_input_without_a_builder() {
    let f = Fixture::new();
    f.write(
        "harness.toml",
        "[build]\ntex=['full.tex',{out='intro.tex',sections=1}]\npdf_command=['must-not-run']\n",
    );
    // This is an actual TeX integration test on hosts with TeX Live or MacTeX.
    if fuzukue_reading::external::executable("pdflatex").is_none() {
        eprintln!("pdflatex unavailable; skipping external typesetting");
        return;
    }
    f.write("note.tex", "Independently edited note.\n");
    f.write("cards/expl/prose.md", &f.read("cards/expl/prose.md").replace("opening.", "opening. \\input{note.tex}"));
    let build = ["build", "--typeset", "pdflatex"];
    let verify = ["build", "--verify-pdf"];
    let result = f.run(&build, "");
    assert!(result.status.success(), "{result:?}");
    let incremental = ["build", "--typeset", "pdflatex", "--incremental"];
    let hit = f.run(&incremental, "");
    assert!(hit.status.success(), "{hit:?}");
    assert_eq!(String::from_utf8_lossy(&hit.stdout).matches("reused, 0 passes").count(), 2);
    let report = response(f.run(&verify, ""), 0);
    assert_eq!(report["verified"].as_array().unwrap().len(), 2);
    for (i, name) in ["full", "intro"].iter().enumerate() {
        let path = format!("paper/{name}.pdf");
        let pdf = fs::read(f.root.join(&path)).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        let row = &report["verified"][i];
        assert_eq!(row["path"].as_str().unwrap().replace('\\', "/"), path);
        assert_eq!(row["engine"], "pdflatex");
        assert_eq!(row["sha256"], format!("{:x}", Sha256::digest(pdf)));
        assert!(row["pages"].as_u64().unwrap() > 0);
    }
    let saved = fs::read(f.root.join("paper/full.pdf")).unwrap();
    f.write("note.tex", "A revised note.\n");
    rejected(f.run(&verify, ""), "local TeX input changed");
    f.write("note.tex", "\\undefinedTeXCommand\n");
    rejected(f.run(&incremental, ""), "pdflatex failed");
    rejected(f.run(&build, ""), "pdflatex failed");
    assert_eq!(fs::read(f.root.join("paper/full.pdf")).unwrap(), saved);
    f.write("note.tex", "Independently edited note.\n");
    f.write("paper/intro.pdf", "annotations by hand");
    rejected(f.run(&incremental, ""), "PDF edited");
    rejected(f.run(&verify, ""), "PDF edited");
    rejected(f.run(&build, ""), "PDF edited");
    assert_eq!(f.read("paper/intro.pdf"), "annotations by hand");
    assert_eq!(fs::read(f.root.join("paper/full.pdf")).unwrap(), saved);
    assert_eq!(f.read("reviews/frozen/README.md"), "A previous review.\n");
    assert_eq!(f.read(CARD_PATH), CARD);
}

#[cfg(unix)]
#[test]
fn checked_typesetting_preserves_ownership_and_validates_all_destinations_before_publishing() {
    use std::os::unix::fs::PermissionsExt;
    if fuzukue_reading::external::executable("pdflatex").is_none() {
        return;
    }
    let f = Fixture::new();
    f.write(
        "harness.toml",
        "[build]\ntex=['full.tex','last.tex']\npdf_command=['false']\n",
    );
    let build = ["build", "--typeset", "pdflatex"];
    let verify = ["build", "--verify-pdf"];
    let result = f.run(&build, "");
    assert!(result.status.success(), "{result:?}");
    let checked = response(f.run(&verify, ""), 0);
    // Legacy command failure leaves both PDFs untouched.
    let failed = f.run(&["build"], "");
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    assert!(String::from_utf8_lossy(&failed.stdout).contains("pdf:last.tex: FAILED"));
    assert_eq!(response(f.run(&verify, ""), 0), checked);
    let original = fs::read(f.root.join("paper/last.pdf")).unwrap();
    let paths = [
        "paper/full.pdf",
        "paper/full.tex",
        "paper/last.tex",
        "html/index.html",
        "html/read.html",
    ];
    let unchanged = paths.map(|p| fs::read(f.root.join(p)).unwrap());

    // Open a previously generated output as input. TeX's recorder must
    // detect the overlap even though the source uses a relative filename.
    let prose = f.read("cards/expl/prose.md");
    f.write(
        "cards/expl/prose.md",
        &format!(
            "{prose}\n{}",
            r"\newread\reviewfile\openin\reviewfile=paper/last.pdf\relax\closein\reviewfile"
        ),
    );
    rejected(f.run(&build, ""), "TeX input overlaps an output");
    assert_eq!(paths.map(|p| fs::read(f.root.join(p)).unwrap()), unchanged);

    assert_eq!(fs::read(f.root.join("paper/last.pdf")).unwrap(), original);

    // The test-only wrapper simulates another writer editing the last PDF
    // once TeX has started, after the initial ownership checks.
    f.write("cards/expl/prose.md", &format!("{prose}\nA revision.\n"));
    let tools = tempfile::tempdir().unwrap();
    let engine = tools.path().join("pdflatex");
    fs::write(&engine, "#!/bin/sh\nprintf 'annotated' > paper/last.pdf\nPATH=${PATH#*:}\nexport PATH\nexec pdflatex \"$@\"\n").unwrap();
    fs::set_permissions(&engine, fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = f.command(&build);
    command.env("PATH", tools.path());
    rejected(
        start(command, b"").wait_with_output().unwrap(),
        "outputs changed during typesetting",
    );
    assert_eq!(f.read("paper/last.pdf"), "annotated");
    assert_eq!(paths.map(|p| fs::read(f.root.join(p)).unwrap()), unchanged);
}

fn write_blank_pdf(f: &Fixture) {
    // Produce a real single-page PDF without depending on a TeX installation.
    let mut pdf = "%PDF-1.4\n".to_string();
    let mut xref = String::from("xref\n0 4\n0000000000 65535 f \n");
    for (i, obj) in [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 60 40] /Resources << >> >>",
    ]
    .iter()
    .enumerate()
    {
        xref.push_str(&format!("{:010} 00000 n \n", pdf.len()));
        pdf.push_str(&format!("{} 0 obj\n{obj}\nendobj\n", i + 1));
    }
    pdf.push_str(&format!(
        "{xref}trailer\n<< /Root 1 0 R /Size 4 >>\nstartxref\n{}\n%%EOF\n",
        pdf.len()
    ));
    f.write("blank.pdf", &pdf);
}

#[test]
fn incremental_typesetting_reuses_only_tracked_targets_and_guards_the_whole_batch() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let f = Fixture::new();
    f.write("harness.toml", "[build]\ntex=[{out='intro.tex', sections=1}, 'full.tex']\npdf_command=['must-never-run']\n");
    f.write("structure.yaml", "sections:\n- title: Introduction\n  items: [toy, prose]\n- title: Later\n  items: [use-toy]\n");
    f.write("intro.txt", "opening");
    f.write("full.txt", "extra");

    write_blank_pdf(&f);
    let tools = tempfile::tempdir().unwrap();
    let script = r#"#!/bin/sh
set -eu
for arg in "$@"; do
  case "$arg" in -output-directory=*) out=${arg#*=} ;; esac
done
target=intro
if /usr/bin/grep -q Later "$out/draft.tex"; then target=full; fi
echo "$target" >> runs
echo "INPUT ./$target.txt" > "$out/draft.fls"
if ! test -e incomplete; then echo "INPUT $out/draft.tex" >> "$out/draft.fls"; fi
: > "$out/draft.log"
/bin/cp blank.pdf "$out/draft.pdf"
if test -e race; then
  printf 'edited' > "$RACE_PATH"
fi
"#;
    let engine = tools.path().join("pdflatex");
    fs::write(&engine, script).unwrap();
    fs::set_permissions(&engine, fs::Permissions::from_mode(0o700)).unwrap();
    let stamp = format!("paper/.build-stamps/{:x}.json", Sha256::digest(b"typeset:intro.tex"));
    let run = |incremental: bool| {
        let mut args = vec!["build", "--typeset", "pdflatex"];
        if incremental {
            args.push("--incremental");
        }
        let mut command = f.command(&args);
        command.env("PATH", tools.path()).env("RACE_PATH", &stamp);
        start(command, b"").wait_with_output().unwrap()
    };
    let check = |incremental, expected| {
        f.write("runs", "");
        let output = run(incremental);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(f.read("runs"), expected, "{output:?}");
    };
    let both = "intro\nfull\n";
    check(true, both);
    let untouched = || ["paper/intro.pdf", &stamp, "paper/intro.tex", "html/index.html"]
        .map(|name| fs::metadata(f.root.join(name)).unwrap().ino());
    let baseline = untouched();
    check(true, "");
    f.write("full.txt", "other");
    check(true, "full\n");
    fs::remove_file(f.root.join("paper/full.pdf")).unwrap();
    check(true, "full\n");
    assert_eq!(untouched(), baseline);

    // A stamp missing a dependency must never create a false hit.
    let mut edited: Value = serde_json::from_str(&f.read(&stamp)).unwrap();
    edited["inputs"] = json!({});
    f.write(&stamp, &edited.to_string());
    check(true, "intro\n");
    // A changed engine at the same path and a changed source both invalidate reuse.
    fs::write(&engine, format!("{script}\n# another version\n")).unwrap();
    check(true, both);
    f.write("style.toml", "# new style\n");
    check(true, both);
    check(false, both);
    check(true, "");

    // A partial recorder with no main input is never sufficient for reuse.
    f.write("incomplete", "yes");
    check(false, both);
    check(true, both);
    fs::remove_file(f.root.join("incomplete")).unwrap();
    check(true, both);
    check(true, "");

    // An edit to the reused target's stamp during the second compilation
    // cancels publication of the whole batch, including the fresh full PDF.
    let full = f.root.join("paper/full.pdf");
    let old = fs::metadata(&full).unwrap().ino();
    f.write("race", "yes");
    f.write("full.txt", "one more change");
    rejected(run(true), "outputs changed during typesetting");
    assert_eq!(f.read(&stamp), "edited");
    assert_eq!(fs::metadata(&full).unwrap().ino(), old);
}

#[test]
fn incremental_japanese_typesetting_checks_the_driver_and_its_inputs() {
    use std::os::unix::fs::PermissionsExt;

    let f = Fixture::new();
    f.write(
        "harness.toml",
        "language='ja'\n[build]\ntex=['draft.tex']\n",
    );
    write_blank_pdf(&f);
    let tools = tempfile::tempdir().unwrap();
    let config = tools.path().join("texmf/dvipdfmx.cfg");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, "").unwrap();
    let install = |name: &str, script: &str| {
        let path = tools.path().join(name);
        fs::write(&path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    };
    for engine in ["uplatex", "platex"] {
        install(
            engine,
            r#"#!/bin/sh
set -eu
for arg in "$@"; do
  case "$arg" in -output-directory=*) out=${arg#*=} ;; esac
done
echo engine >> runs
echo "INPUT $out/draft.tex" > "$out/draft.fls"
if test -e external; then echo "INPUT $EXTERNAL" >> "$out/draft.fls"; fi
: > "$out/draft.log"
/bin/cp page.dvi "$out/draft.dvi"
"#,
        );
    }
    let driver = r#"#!/bin/sh
set -eu
echo driver >> runs
/bin/cp blank.pdf "$2"
if test "${KPATHSEA_DEBUG:-}" = 4 && ! test -e missing; then
  echo "kdebug:fopen($CONFIG, rb) => 0x100"
  echo "kdebug:fopen($3, rb) => 0x200"
  if test -e local.map; then echo '[1kdebug:fopen(./local.map, rb) => 0x300'; fi
fi
"#;
    install("dvipdfmx", driver);
    let page = |special: &[u8]| {
        // DVI preamble, one page with a four-byte special length, postamble.
        let mut dvi = vec![247, 2];
        dvi.resize(15, 0);
        dvi.push(139);
        dvi.extend([0; 44]);
        dvi.push(242);
        dvi.extend((special.len() as u32).to_be_bytes());
        dvi.extend(special);
        dvi.extend([140, 248]);
        dvi.extend([0; 28]);
        dvi.extend([249, 0, 0, 0, 0, 2, 223, 223, 223, 223]);
        fs::write(f.root.join("page.dvi"), dvi).unwrap();
    };
    let check = |engine: &str, reuse: bool| {
        f.write("runs", "");
        let mut command = f.command(&["build", "--typeset", engine, "--incremental"]);
        command
            .env("PATH", tools.path())
            .env("CONFIG", &config)
            .env("EXTERNAL", tools.path().join("note.tex"));
        let output = start(command, b"").wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let expected = if reuse { "" } else { "engine\ndriver\n" };
        assert_eq!(f.read("runs"), expected, "{output:?}");
    };

    page(b"pdf:dest (page.1) [@thispage /XYZ @xpos @ypos null]");
    check("uplatex", false);
    check("uplatex", true);
    install("dvipdfmx", &format!("{driver}\n# upgraded\n"));
    check("uplatex", false);
    check("uplatex", true);
    check("platex", false);
    check("platex", true);

    // Force a fresh build. None of these cases may leave a receipt.
    fs::write(tools.path().join("note.tex"), "external").unwrap();
    f.write("external", "");
    f.write("style.toml", "# external input\n");
    check("platex", false);
    check("platex", false);
    fs::remove_file(f.root.join("external")).unwrap();
    f.write("missing", "");
    check("platex", false);
    check("platex", false);
    fs::remove_file(f.root.join("missing")).unwrap();
    f.write("local.map", "");
    check("platex", false);
    check("platex", false);
    fs::remove_file(f.root.join("local.map")).unwrap();
    page(b"pdf:image (unrecorded.pdf)");
    check("platex", false);
    check("platex", false);
    f.write("page.dvi", "truncated");
    check("platex", false);
    check("platex", false);
}
