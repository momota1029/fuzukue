use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

fn put(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn invoke(root: &Path, corpus: &str, args: &[&str], success: bool) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .current_dir(root)
        .env("PATH", "")
        .args(["--root", corpus, "literature"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(result.status.success(), success, "{args:?}: {result:?}");
    if success {
        serde_json::from_slice(&result.stdout).unwrap()
    } else {
        assert!(result.stdout.is_empty());
        Value::Null
    }
}

fn run(root: &Path, args: &[&str]) -> Value {
    invoke(root, "Library", args, true)
}

fn reject(root: &Path, args: &[&str]) {
    invoke(root, "Library", args, false);
}

const EXPORT: &[&str] = &[
    "export",
    "--method",
    "method=Method",
    "--writing",
    "writing=Writing",
];
const PLAN: &[&str] = &["workflow", "plan", "proof"];
const RECIPE: &str = "Library/workflows/proof.toml";
const SELECT: &str = "version=1\n[[steps]]\nid='A'\nop='select'\nkind='claim'\n";

fn library() -> TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    put(root, "Library/harness.toml", "name='Geometry'\n");
    put(
        root,
        "Library/src/book.md",
        "---\nid: book\ntitle: Elementary geometry\n---\n",
    );
    put(
        root,
        "Library/pool/records/page.yaml",
        "- id: page\n  src: book\n  loc: p. 7\n",
    );
    put(
        root,
        "Library/pool/claims/arc.md",
        "---\nid: arc\ntitle: 円弧の長さ\nsupports: [page]\n---\nBody not for export.\n",
    );
    put(
        root,
        "Method/pool/demo/measure.md",
        "---\nid: measure\nevidence: [lit:arc]\n---\n",
    );
    put(
        root,
        "Writing/cards/prose/lesson.md",
        "---\nid: lesson\nevidence: [method:measure]\n---\n",
    );
    run(root, EXPORT);
    tmp
}

#[test]
fn saved_steps_traverse_real_indexes_and_commit_once() {
    let tmp = library();
    let root = tmp.path();
    run(root, &["workflow", "init", "proof", "--template", "trace"]);
    assert_eq!(
        run(root, &["workflow", "list"])["workflows"],
        json!(["proof"])
    );
    let recipe = format!(
        "{SELECT}query='円弧'\nreview='unread'\n{}",
        r#"
[[steps]]
id='B'
op='follow'
direction='incoming'
from='A'
kind='method'
[[steps]]
id='C'
op='follow'
from='B'
direction='incoming'
kind='writing'
[[steps]]
id='D'
op='follow'
from='A'
direction='outgoing'
kind='record'
[[steps]]
id='reading'
op='union'
inputs=['A','B','C','D']
"#
    );
    put(root, RECIPE, &recipe);
    reject(root, &["workflow", "init", "proof"]);
    assert_eq!(fs::read_to_string(root.join(RECIPE)).unwrap(), recipe);
    let plan = run(root, PLAN);
    assert_eq!(run(root, PLAN), plan);
    assert!(!root.join("Library/collections").exists());
    assert_eq!(plan["over_limit"], false);
    assert_eq!(plan["steps"][4]["count"], 4);
    let items = plan["items"].as_array().unwrap();
    for key in [
        "main/lit:arc",
        "main/method:measure",
        "main/writing:lesson",
        "main/lit:page",
    ] {
        assert!(items.iter().any(|row| row["key"] == key));
    }
    let token = plan["confirmation"].as_str().unwrap();
    assert_eq!(token.len(), 64);
    let save = ["workflow", "save", "proof", "--confirm", token];
    let stored = run(root, &save);
    assert_eq!(stored["created"], true);
    assert_eq!(stored["path"], format!("collections/proof/{token}.md"));
    let path = root.join("Library").join(stored["path"].as_str().unwrap());
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("円弧") && !text.contains("Body not for export."));
    assert_eq!(run(root, &save)["created"], false);
    let history = run(root, &["workflow", "history", "proof"]);
    let runs = history["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["path"], stored["path"]);
    assert_eq!(runs[0]["confirmation"], token);
    assert_eq!(runs[0]["count"], 4);
    put(root, RECIPE, SELECT);
    let next = run(root, &["workflow", "plan", "proof", "--since", token]);
    assert_eq!(next["diff"]["removed"].as_array().unwrap().len(), 3);
    assert_eq!(next["diff"]["added"], json!([]));
    put(root, RECIPE, &recipe);
    fs::write(&path, "manual edit").unwrap();
    reject(root, &save);
    assert_eq!(fs::read_to_string(path).unwrap(), "manual edit");
}

#[test]
fn sibling_corpora_keep_distinct_keys_for_the_same_id() {
    let tmp = library();
    let root = tmp.path();
    put(root, "Second/harness.toml", "name='Other'\n");
    put(
        root,
        "Second/pool/claims/arc.md",
        "---\nid: arc\ntitle: Alternative proof\n---\n",
    );
    invoke(root, "Second", &["export"], true);
    put(
        root,
        RECIPE,
        &format!(
            "{SELECT}{}",
            r#"
[[steps]]
id='B'
op='filter'
from='A'
scope='main'
ids=['lit:arc']
[[steps]]
id='C'
op='intersect'
inputs=['A','B']
[[steps]]
id='D'
op='difference'
inputs=['A','C']
[[steps]]
id='E'
op='union'
inputs=['D','A']
"#
        ),
    );
    let plan = run(
        root,
        &["workflow", "plan", "proof", "--also", "other=Second"],
    );
    assert_eq!(plan["steps"][2]["count"], 1);
    assert_eq!(plan["steps"][3]["count"], 1);
    let items = plan["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items
        .iter()
        .any(|r| r["key"] == "other/lit:arc" && r["title"] == "Alternative proof"));
    let token = plan["confirmation"].as_str().unwrap();
    reject(root, &["workflow", "save", "proof", "--confirm", token]);
    put(
        root,
        "Second/pool/claims/arc.md",
        "---\nid: arc\ntitle: Revised proof\n---\n",
    );
    invoke(root, "Second", &["export"], true);
    reject(
        root,
        &[
            "workflow",
            "save",
            "proof",
            "--confirm",
            token,
            "--also",
            "other=Second",
        ],
    );
    assert!(!root.join("Library/collections").exists());
}

#[test]
fn confirmation_binds_the_recipe_and_index_generation() {
    let tmp = library();
    let root = tmp.path();
    put(root, RECIPE, SELECT);
    let plan = run(root, PLAN);
    let save = [
        "workflow",
        "save",
        "proof",
        "--confirm",
        plan["confirmation"].as_str().unwrap(),
    ];
    put(root, RECIPE, &format!("{SELECT}query='円弧'\n"));
    reject(root, &save);
    put(root, RECIPE, SELECT);
    put(
        root,
        "Library/pool/claims/line.md",
        "---\nid: line\ntitle: Lines\n---\n",
    );
    run(root, EXPORT);
    reject(root, &save);
    put(root, RECIPE, &format!("limit=1\n{SELECT}"));
    let big = run(root, PLAN);
    assert_eq!(big["over_limit"], true);
    assert_eq!(big["steps"][0]["count"], 2);
    reject(
        root,
        &[
            "workflow",
            "save",
            "proof",
            "--confirm",
            big["confirmation"].as_str().unwrap(),
        ],
    );
    assert!(!root.join("Library/collections").exists());
}

#[test]
fn shortlist_resumes_only_with_matching_candidates_without_reviewing_claims() {
    let tmp = library();
    let root = tmp.path();
    let recipe = format!(
        "{SELECT}[[steps]]\nid='choose'\nop='review'\nfrom='A'\ntask='Choose geometry examples'\nmodel='auto'\n\
         [[steps]]\nid='fallback'\nop='select'\nkind='source'\nunless='A'\n\
         [[steps]]\nid='all'\nop='union'\ninputs=['choose','fallback']\n"
    );
    put(root, RECIPE, &format!("max_reviews=0\n{recipe}"));
    reject(root, PLAN);
    put(root, RECIPE, &recipe);
    let plan = run(root, PLAN);
    assert_eq!(plan["blocked"], true);
    assert_eq!(plan["steps"][2]["state"], "skipped");
    assert_eq!(plan["steps"][3]["state"], "waiting");
    reject(
        root,
        &[
            "workflow",
            "save",
            "proof",
            "--confirm",
            plan["confirmation"].as_str().unwrap(),
        ],
    );
    let pending = &plan["pending"][0];
    assert_eq!(pending["id"], "choose");
    assert_eq!(pending["candidates"][0]["key"], "main/lit:arc");
    let basis = pending["basis"].as_str().unwrap();
    let decide = |key| {
        [
            "workflow", "decide", "proof", "choose", "--basis", basis, "--keep", key,
        ]
    };
    reject(root, &decide("main/lit:book"));
    put(root, RECIPE, &recipe.replace("geometry", "algebra"));
    reject(root, &decide("main/lit:arc"));
    put(root, RECIPE, &recipe);
    run(root, &decide("main/lit:arc"));
    let ready = run(root, PLAN);
    assert_eq!(ready["blocked"], false);
    assert_eq!(ready["items"][0]["key"], "main/lit:arc");
    assert!(!root.join("Library/pool/reviews.yaml").exists());
    assert!(!root.join("Library/collections").exists());
}

#[test]
fn reject_unsafe_paths_ambiguous_steps_and_unknown_options() {
    let tmp = library();
    let root = tmp.path();
    for invalid in [
        "[[steps]]\nid='A'\nop='select'\nkind='source'\n",
        "[[steps]]\nid='B'\nop='filter'\nfrom='missing'\nkind='source'\n",
        "querry='typo'\n",
        "[[steps]]\nid='B'\nop='shell'\n",
    ] {
        put(root, RECIPE, &format!("{SELECT}{invalid}"));
        reject(root, PLAN);
    }
    put(root, RECIPE, SELECT);
    reject(root, &["workflow", "init", "../escape"]);
    reject(root, &["workflow", "plan", "proof", "--online"]);
    reject(
        root,
        &["workflow", "plan", "proof", "--also", "other=../Library"],
    );
    reject(root, &["workflow", "save", "proof"]);
    assert!(!root.join("Library/escape.toml").exists());
}

#[cfg(unix)]
#[test]
fn reject_symlinks_even_when_the_content_would_match() {
    use std::os::unix::fs::symlink;
    let tmp = library();
    let root = tmp.path();
    put(root, RECIPE, SELECT);
    let plan = run(root, PLAN);
    let token = plan["confirmation"].as_str().unwrap();
    let outside = root.join("Outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, root.join("Library/collections")).unwrap();
    reject(root, &["workflow", "save", "proof", "--confirm", token]);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);

    for name in [RECIPE, "Library.fuzukue-literature.json"] {
        let path = root.join(name);
        let other = outside.join("copy");
        fs::rename(&path, &other).unwrap();
        symlink(&other, &path).unwrap();
        reject(root, PLAN);
        fs::remove_file(&path).unwrap();
        fs::rename(&other, &path).unwrap();
    }
}

#[test]
fn runtime_search_narrows_the_template_and_is_bound_to_the_save() {
    let tmp = library();
    let root = tmp.path();
    put(
        root,
        "Library/pool/claims/b.md",
        "---\nid: b\ntitle: Lines and angles\n---\n",
    );
    run(root, EXPORT);
    run(root, &["workflow", "init", "proof"]);
    let plan = run(
        root,
        &["workflow", "plan", "proof", "--query", "円弧", "--stats"],
    );
    assert_eq!(plan["count"], 2); // claim and the record reached by follow
    assert_eq!(plan["stats"]["model_calls"], 0);
    let save = [
        "workflow",
        "save",
        "proof",
        "--confirm",
        plan["confirmation"].as_str().unwrap(),
    ];
    reject(root, &save);
    reject(root, &[&save[..], &["--query", "angles"]].concat());
    let stored = run(root, &[&save[..], &["--query", "円弧"]].concat());
    assert_eq!(stored["created"], true);
    assert!(
        run(
            root,
            &["workflow", "plan", "proof", "--query", "lines ANGLES"]
        )["items"][0]["key"]
            == "main/lit:b"
    );
}
