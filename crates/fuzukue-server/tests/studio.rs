#![cfg(unix)]

//! Exercise the real loopback boundary against disposable, synthetic projects.
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

fn put(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn cli() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fuzukue-server"));
    cmd.arg("research-harness")
        .env("PATH", "")
        .stdin(Stdio::null());
    cmd
}

struct Studio {
    child: Child,
    host: String,
    token: String,
}
impl Drop for Studio {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Studio {
    fn start(root: &Path, family: &str, args: &[&str]) -> Self {
        let mut child = cli()
            .args(["studio", family, "--root"])
            .arg(root)
            .args(args)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut url = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut url)
            .unwrap();
        let (host, token) = url
            .trim()
            .strip_prefix("http://")
            .unwrap()
            .split_once("/#")
            .unwrap();
        assert!(host.starts_with("127.0.0.1:"));
        assert_eq!(token.len(), 64);
        Self {
            child,
            host: host.to_owned(),
            token: token.to_owned(),
        }
    }
    fn http(
        &self,
        method: &str,
        path: &str,
        host: &str,
        origin: &str,
        token: &str,
        body: &str,
    ) -> (u16, String) {
        let mut stream = TcpStream::connect(&self.host).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        write!(stream,"{method} {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{origin}\r\nX-Fuzukue-Session: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let status = answer.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, answer)
    }
    fn api(&self, body: Value, status: u16) -> Value {
        let (actual, answer) = self.http(
            "POST",
            "/api",
            &self.host,
            &self.host,
            &self.token,
            &body.to_string(),
        );
        assert_eq!(actual, status, "{answer}");
        serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap()
    }
}

const SOURCE: &str = "---\r\nid: toy\r\nkind: definition\r\nstatus: stated\r\nx: 1 # keep\r\n---\r\n## Statement\r\nA synthetic set.\r\n";
const CARD: &str = "cards/def/toy.md";

#[test]
fn only_the_launch_session_can_preview_and_save_selected_cards() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    put(
        &root,
        "harness.toml",
        "[build]\npdf_command = ['must-never-run']\n",
    );
    put(&root, CARD, SOURCE);
    put(&root, "cards/def/other.md", &SOURCE.replace("toy", "other"));
    put(
        &root,
        "structure.yaml",
        "sections:\n- title: A toy paper\n  items: [toy, other]\n",
    );
    put(&root, "reviews/prior.md", "Private");
    let s = Studio::start(&root, "writing", &["toy"]);
    let (code, html) = s.http("GET", "/", &s.host, &s.host, "", "");
    assert_eq!(code, 200);
    assert!(html.contains("default-src 'none'") && html.contains("no-store"));
    assert!(!html.contains(&s.token) && !html.contains("synthetic"));
    assert_eq!(
        s.http("GET", "/harness.toml", &s.host, &s.host, &s.token, "")
            .0,
        404
    );
    for (host, origin, token) in [
        ("other.invalid", s.host.as_str(), s.token.as_str()),
        (s.host.as_str(), "other.invalid", s.token.as_str()),
        (s.host.as_str(), s.host.as_str(), "wrong"),
    ] {
        assert_eq!(
            s.http("POST", "/api", host, origin, token, r#"{"action":"open"}"#)
                .0,
            403
        );
    }
    assert_eq!(s.api(json!({"action":"open"}), 200)["ids"], json!(["toy"]));
    for id in ["other", "../toy", "--help"] {
        s.api(json!({"action":"inspect","id":id}), 422);
    }
    let info = s.api(json!({"action":"inspect","id":"toy"}), 200);
    assert_eq!(info["content"], SOURCE);
    let next = SOURCE.replace("synthetic", "new");
    let mut body =
        json!({"action":"preview","id":"toy","revision":info["revision"],"content":next});
    let preview = s.api(body.clone(), 200);
    assert_eq!(preview["valid"], true);
    assert!(preview["html"].as_str().unwrap().contains("new"));
    assert_eq!(fs::read_to_string(root.join(CARD)).unwrap(), SOURCE);
    body["action"] = "save".into();
    let mut bad = body.clone();
    bad["content"] = next.replace("# keep", "# changed").into();
    s.api(bad, 422);
    let receipt = s.api(body.clone(), 200);
    assert_eq!(receipt["changed"], true);
    assert_eq!(fs::read_to_string(root.join(CARD)).unwrap(), next);
    s.api(body, 409);
    let mut note = json!({"action":"note","id":"toy","revision":info["revision"],"text":"A comment","quote":"new"});
    s.api(note.clone(), 409);
    note["revision"] = receipt["revision"].clone();
    let a = s.api(note.clone(), 200);
    let b = s.api(note, 200);
    assert_ne!(a["path"], b["path"]);
    assert!(
        fs::read_to_string(root.join(a["path"].as_str().unwrap()))
            .unwrap()
            .contains("A comment")
    );
    assert_eq!(
        fs::read_to_string(root.join("reviews/prior.md")).unwrap(),
        "Private"
    );
    assert!(!root.join("paper").exists());
    assert!(!root.join("html").exists());
}

#[test]
fn slide_preview_and_comments_are_bound_to_the_checked_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let cfg = "talk/slide-harness.toml";
    put(&root, cfg, "plan='PLAN.md'\n[html]\nslides='html'\n");
    put(
        &root,
        "talk/PLAN.md",
        "- **1. Start**\n  - **Slide ID**: \x60z\x60\n  - **Structural**: Opening\n",
    );
    put(
        &root,
        "talk/html/z.html",
        r#"<p data-target="eq" onclick="alert(1)">Text</p>"#,
    );
    let setup = cli()
        .args(["slide", "--root"])
        .arg(&root)
        .args(["anchor", cfg, "--all", "--html"])
        .output()
        .unwrap();
    assert!(setup.status.success(), "{setup:?}");
    let old = "talk/reviews/html-comments/existing.json";
    let record = r#"{"slide":"z","version":"0000000000000000","state":"resolved","created":"yesterday","text":"old"}"#;
    put(&root, old, record);
    let s = Studio::start(&root, "slide", &[cfg]);
    let page = s.api(json!({"action":"open"}), 200);
    assert_eq!(page["frames"][0]["targets"], json!(["eq"]));
    let html = page["html"].as_str().unwrap();
    assert!(html.contains("old") && !html.contains("onclick"));
    let mut note = json!({"action":"note","id":"z","revision":page["revision"],"target":"missing","text":"<script>private</script>","point":[0.25,0.5]});
    s.api(note.clone(), 422);
    note["target"] = "eq".into();
    note["image"] = 0.into();
    s.api(note.clone(), 422); // No image in this frame.
    note["image"] = Value::Null;
    note["kind"] = "tex".into();
    note["quote"] = "x^2".into();
    let response = s.api(note.clone(), 200);
    assert!(root.join(response["path"].as_str().unwrap()).is_file());
    s.api(note.clone(), 409);
    let updated = s.api(json!({"action":"open"}), 200);
    assert_eq!(updated["comments"][0]["kind"], "tex");
    assert_eq!(updated["comments"][0]["quote"], "x^2");
    assert_eq!(updated["comments"].as_array().unwrap().len(), 2);
    assert_eq!(updated["comments"][1]["id"], page["comments"][0]["id"]);
    let html = updated["html"].as_str().unwrap();
    assert!(
        html.contains("25.0%")
            && html.contains("&lt;script&gt;private")
            && html.contains("スライド同版")
    );
    note["revision"] = updated["revision"].clone();
    put(&root, "talk/html/z.html", "<p>new version</p>");
    s.api(note, 409);
    assert_eq!(fs::read_to_string(root.join(old)).unwrap(), record);
    assert_eq!(
        fs::read_dir(root.join("talk/reviews/html-comments"))
            .unwrap()
            .filter(|e| e
                .as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|x| x == "json"))
            .count(),
        2
    );
    assert!(!fs::read_dir(root).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".studio-")
    }));
}

#[test]
fn studio_edits_legacy_comments_preserves_unknown_fields_and_detects_conflicting_versions() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let cfg = "talk/slide-harness.toml";
    put(&root, cfg, "plan='PLAN.md'\n[html]\nslides='html'\n");
    put(
        &root,
        "talk/PLAN.md",
        "- **1. Start**\n  - **Slide ID**: \x60intro\x60\n  - **Structural**: Opening\n- **2. Next**\n  - **Slide ID**: \x60last\x60\n  - **Structural**: Closing\n",
    );
    put(
        &root,
        "talk/html/intro.html",
        r#"<div data-target="eq" data-math>x^2</div>"#,
    );
    put(&root, "talk/html/last.html", "<p>End</p>");
    let setup = cli()
        .args(["slide", "--root"])
        .arg(&root)
        .args(["anchor", cfg, "--all", "--html"])
        .output()
        .unwrap();
    assert!(setup.status.success(), "{setup:?}");
    let id = "0123456789abcdef0123456789abcdef";
    let sub = "talk/reviews/html-comments";
    let file = format!("{sub}/{id}.json");
    let original = json!({"id":id,"slide":"intro","version":"a1234567890abcde",
        "kind":"tex","quote":"x^2","state":"open","text":"check this",
        "created":"yesterday","updated":"yesterday","signature":"7".repeat(64),
        "target":"eq","point":null,"future":{ "data":[1,2] }});
    put(&root, &file, &original.to_string());
    let s = Studio::start(&root, "slide", &[cfg]);
    let open = || s.api(json!({"action":"open"}), 200);
    let read = || serde_json::from_slice::<Value>(&fs::read(root.join(&file)).unwrap()).unwrap();
    let mut edit = json!({"action":"slide_note","revision":open()["revision"],"id":"intro","note":id,"op":"edit","text":"Look again."});
    let mut wrong = edit.clone();
    wrong["id"] = "last".into();
    s.api(wrong, 422);
    let mut bad = edit.clone();
    bad["note"] = "../../PLAN".into();
    s.api(bad, 422);
    let mut blank = edit.clone();
    blank["text"] = "   ".into();
    s.api(blank, 422);
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.join(sub).join(".lock"))
        .unwrap();
    lock.try_lock().unwrap();
    s.api(edit.clone(), 409);
    drop(lock);
    assert_eq!(read(), original);
    let mut concurrent = original.clone();
    concurrent["updated"] = "new time".into();
    let raw = format!("{}\n", concurrent);
    put(&root, &file, &raw);
    s.api(edit.clone(), 409); // timestamp changed, rendered HTML is identical.
    assert_eq!(fs::read_to_string(root.join(&file)).unwrap(), raw);
    edit["revision"] = open()["revision"].clone();
    s.api(edit.clone(), 200);
    s.api(edit.clone(), 409);
    let edited = read();
    assert_eq!(edited["text"], "Look again.");
    assert_ne!(edited["updated"], "new time");
    for key in [
        "future",
        "id",
        "signature",
        "version",
        "quote",
        "kind",
        "target",
        "created",
    ] {
        assert_eq!(edited[key], original[key]);
    }
    let versions = root.join(sub).join(".history").join(id);
    let before = fs::read_dir(&versions)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(fs::read_to_string(before).unwrap(), raw);
    let transition = |op: &str, expected: &str| {
        let req = json!({"action":"slide_note","revision":open()["revision"],"id":"intro","note":id,"op":op});
        assert_eq!(s.api(req, 200)["state"], expected);
        assert_eq!(read()["state"], expected);
    };
    transition("resolve", "resolved");
    edit["revision"] = open()["revision"].clone();
    s.api(edit, 422);
    transition("delete", "deleted");
    let hidden = open();
    assert_eq!(hidden["comments"][0]["state"], "deleted");
    assert!(!hidden["html"].as_str().unwrap().contains("Look again."));
    transition("restore", "resolved");
    assert!(read().get("previous").is_none());
    transition("reopen", "open");
    transition("delete", "deleted");
    transition("restore", "open");
    assert!(open()["html"].as_str().unwrap().contains("Look again."));
    assert_eq!(fs::read_dir(versions).unwrap().count(), 7);
}

fn simple_slide(root: &Path) -> Studio {
    let cfg = "talk/slide-harness.toml";
    put(root, cfg, "plan='PLAN.md'\n[html]\nslides='html'\n");
    put(
        root,
        "talk/PLAN.md",
        "- **1. Start**\n  - **Slide ID**: \x60z\x60\n  - **Structural**: Opening\n",
    );
    put(root, "talk/html/z.html", "<p>Test</p>");
    let setup = cli()
        .args(["slide", "--root"])
        .arg(root)
        .args(["anchor", cfg, "--all", "--html"])
        .output()
        .unwrap();
    assert!(setup.status.success(), "{setup:?}");
    Studio::start(root, "slide", &[cfg])
}

#[test]
fn historical_exports_without_ids_or_timestamps_keep_their_paths_and_original_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let s = simple_slide(&root);
    let open = || s.api(json!({"action":"open"}), 200);
    let sub = "talk/reviews/html-comments";
    let file = format!("{sub}/a.json");
    let other = format!("{sub}/b.json");
    let mut row = json!({"slide":"z","version":open()["frames"][0]["version"],"state":"open",
        "target":"old","point":[0.2,0.5],"quote":"prior","signature":"d".repeat(64),
        "text":"check","foreign":{"field":true}});
    let raw = format!("  {row}\n");
    put(&root, &file, &raw);
    put(&root, &other, &raw);
    let conflicting = format!("{sub}/conflict.json");
    row["id"] = "../../PLAN".into();
    put(&root, &conflicting, &row.to_string());
    let page = open();
    let notes = page["comments"].as_array().unwrap();
    assert_eq!(notes.len(), 2);
    let id = notes[0]["id"].as_str().unwrap();
    assert!(id.starts_with("legacy-"));
    assert_ne!(notes[1]["id"], id);
    assert!(notes[0].get("relative").is_none());
    assert!(notes[0]["point"].is_null());
    assert!(page["html"].as_str().unwrap().contains("20.0%"));
    assert_eq!(fs::read_to_string(root.join(&file)).unwrap(), raw);
    let edit = json!({"action":"slide_note","id":"z","revision":page["revision"],
        "note":id,"op":"edit","text":"new text"});
    let mut forged = edit.clone();
    forged["note"] = "legacy-../../PLAN".into();
    s.api(forged, 422);
    assert_eq!(s.api(edit.clone(), 200)["path"], file);
    s.api(edit, 409);
    let updated = open();
    assert_eq!(updated["comments"][0]["id"], id);
    let changed: Value = serde_json::from_slice(&fs::read(root.join(&file)).unwrap()).unwrap();
    assert!(changed.get("id").is_none() && changed.get("created").is_none());
    assert!(changed["updated"].is_string());
    assert_eq!(changed["text"], "new text");
    for key in ["target", "point", "quote", "signature", "foreign"] {
        assert_eq!(changed[key], row[key]);
    }
    let backup = fs::read_dir(root.join(sub).join(".history").join(id))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(fs::read_to_string(backup).unwrap(), raw);
    assert_eq!(fs::read_to_string(root.join(other)).unwrap(), raw);
    assert_eq!(
        fs::read_to_string(root.join(conflicting)).unwrap(),
        row.to_string()
    );
}

#[test]
fn restoring_invalid_legacy_notes_leaves_the_preview_usable() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let s = simple_slide(&root);
    let id = "0123456789abcdef0123456789abcdef";
    let sub = root.join("talk/reviews/html-comments");
    let filename = format!("talk/reviews/html-comments/{id}.json");
    let open = || s.api(json!({"action":"open"}), 200);
    for (version, point) in [
        ("abcd", json!(null)),
        ("0123456789abcdeg", json!(null)),
        ("0123456789abcdef", json!([-0.1, 0.5])),
        ("0123456789abcdef", json!([0.5, 1.1])),
    ] {
        let raw = json!({"id":id,"slide":"z","version":version,"point":point,"state":"deleted",
            "previous":"resolved","created":"yesterday","updated":"today","text":"Hidden note"})
        .to_string();
        put(&root, &filename, &raw);
        let before = open();
        let result=s.api(json!({"action":"slide_note","id":"z","note":id,"op":"restore","revision":before["revision"]}),422);
        assert!(result["error"].as_str().unwrap().contains("cannot restore"));
        assert_eq!(fs::read_to_string(root.join(&filename)).unwrap(), raw);
        assert!(!sub.join(".history").exists());
        let after = open();
        assert_eq!(after["revision"], before["revision"]);
        assert!(!after["html"].as_str().unwrap().contains("Hidden note"));
    }
}

#[cfg(unix)]
#[test]
fn slide_studio_rejects_redirected_comments_and_history() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let s = simple_slide(&root);
    let read = || s.api(json!({"action":"open"}), 200);
    let saved = s.api(
        json!({"action":"note","id":"z","revision":read()["revision"],"text":"safe"}),
        200,
    );
    let row = read();
    let file = root.join(saved["path"].as_str().unwrap());
    let original = fs::read(&file).unwrap();
    let history = file.parent().unwrap().join(".history");
    let unrelated = root.join("unrelated");
    fs::create_dir(&unrelated).unwrap();
    symlink(&unrelated, &history).unwrap();
    s.api(json!({"action":"slide_note","id":"z","note":row["comments"][0]["id"],"op":"resolve","revision":row["revision"]}),422);
    assert_eq!(fs::read(&file).unwrap(), original);
    assert_eq!(fs::read_dir(&unrelated).unwrap().count(), 0);
    let other = unrelated.join("other.json");
    fs::rename(&file, &other).unwrap();
    symlink(&other, &file).unwrap();
    s.api(json!({"action":"open"}), 422);
    assert_eq!(fs::read(other).unwrap(), original);
}
