#![cfg(unix)]

//! End-to-end review desk, using only disposable local data.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};
fn sample_pdf() -> String {
    let data = "1 0 0 rg 0 20 60 20 re f\n0 0 0 rg 0 0 60 20 re f\n";
    let mut pdf = "%PDF-1.4\n".to_owned();
    let mut offsets = String::from("0000000000 65535 f \n");
    for (n, obj) in [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 60 40] /Contents 4 0 R /Resources << >> >>"
            .into(),
        format!("<< /Length {} >>\nstream\n{data}endstream", data.len()),
    ]
    .iter()
    .enumerate()
    {
        offsets.push_str(&format!("{:010} 00000 n \n", pdf.len()));
        pdf.push_str(&format!("{} 0 obj\n{obj}\nendobj\n", n + 1));
    }
    pdf.push_str(&format!(
        "xref\n0 5\n{offsets}trailer\n<< /Root 1 0 R /Size 5 >>\nstartxref\n{}\n%%EOF\n",
        pdf.len()
    ));
    pdf
}

fn put(root: &Path, path: &str, body: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}
fn invoke(root: &Path, args: &[&str], ok: bool) -> Value {
    let run = Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
        .current_dir(root)
        .env("PATH", "")
        .args([
            "research-harness",
            "method",
            "--root",
            ".",
            "rounds",
            "--job",
            "job",
        ])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        run.status.success(),
        ok,
        "{args:?} {}",
        String::from_utf8_lossy(&run.stderr)
    );
    if ok {
        serde_json::from_slice(&run.stdout).unwrap()
    } else {
        Value::Null
    }
}
fn commit(root: &Path, pair: &[&str]) {
    let plan = invoke(root, pair, true);
    assert_eq!(plan["written"], false);
    let mut args = pair.to_vec();
    args.extend(["--confirm", plan["confirmation"].as_str().unwrap()]);
    assert_eq!(invoke(root, &args, true)["written"], true);
}
fn seed(root: &Path) {
    let pdf = sample_pdf();
    let sha = format!("{:x}", Sha256::digest(pdf.as_bytes()));
    put(root, "source.pdf", &pdf);
    let card = format!("---\nkind: source\nsha256: {sha}\n---\n");
    put(root, "reading/one/src/p.md", &card);
    put(root, "writing/two/src/p.md", &card);
    put(
        root,
        "writing/two/route/basic/route.yaml",
        "order: strict\ntextbook: {prerequisites: true}\n",
    );
    let init = ["--start", "source.pdf", "--meter", "usage.jsonl"];
    let preview = invoke(root, &init, true);
    assert!(!root.join("job").exists());
    assert_eq!(preview["record"]["pages"], 1);
    assert_eq!(preview["record"]["existing"], json!(["reading/one"]));
    commit(root, &init);
    invoke(root, &init, false);
    let next = invoke(root, &["--next"], true);
    assert_eq!(next["state"], "HOLD");
    assert_eq!(next["lectures"][0]["route"], "basic");
    assert_eq!(next["lectures"][0]["prerequisites"], "missing");
    assert_eq!(invoke(root, &[], true)["stage"], "plan");
    let mut plan = json!({"sha256":sha,"units":[{"id":"intro","goal":"topic","first":1,"last":2}]});
    put(root, "draft.json", plan.to_string());
    invoke(root, &["--plan-file", "draft.json"], false);
    plan["units"][0]["last"] = json!(1);
    put(root, "draft.json", plan.to_string());
    commit(root, &["--plan-file", "draft.json"]);
}
#[test]
fn budget_and_assist_are_proposals_and_do_not_advance_the_queue() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    seed(root);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let row = |age: u64, used: f64| json!({"at":now-age,"used":used,"reset":now+50000}).to_string();
    let budget = |lines: Vec<String>| {
        put(root, "usage.jsonl", lines.join("\n"));
        invoke(root, &["--next"], true)
    };
    for (samples, reason) in [
        (vec![row(930, 4.)], "stale_reading"),
        (vec![row(30, 4.), row(1, 5.)], "method_hour_target"),
        (vec![row(30, 4.), row(1, 3.)], "usage_decreased"),
        (vec![row(6000, 4.), row(1, 8.)], "10h_reserve"),
        (vec!["{".to_owned()], "unreadable_meter"),
    ] {
        let task = budget(samples);
        assert_eq!(task["state"], "HOLD");
        assert!(
            task["budget"]["reasons"]
                .as_array()
                .unwrap()
                .contains(&json!(reason)),
            "{task}"
        );
    }
    let task = budget(vec![row(60, 4.), row(1, 4.1)]);
    assert_eq!(task["state"], "READY");
    assert!(task.get("model").is_none());
    assert_eq!(task["task_class"], "substantive");
    assert_eq!(task["family_hint"], "astra");
    for (role, family) in [("locate", "terra"), ("compare", "luna")] {
        let assist = invoke(root, &["--next", "--assist", role], true);
        assert!(assist.get("model").is_none());
        assert_eq!(assist["family_hint"], family);
        assert_eq!(assist["assistance_only"], true);
        assert_eq!(assist["basis"], task["basis"]);
    }
    invoke(root, &["--next", "--accept", "request.json"], false);
    assert!(!root.join("job/accepted").exists());
}

#[test]
fn old_standard_meter_keeps_boundary_evidence_and_weekly_resets() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    seed(&root);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let row = |age: u64, used: f64, reset: u64| {
        json!({"at":now-age,"used":used,"reset":reset}).to_string()
    };
    let budget = |lines: Vec<String>| {
        put(&root, "usage.jsonl", lines.join("\n"));
        invoke(&root, &["--next"], true)["budget"].clone()
    };
    let reset = now + 50000;
    // A point charged across the cutoff counts even though all readings
    // strictly inside the window are flat.
    let pace = budget(vec![
        row(3800, 1., reset),
        row(3200, 2., reset),
        row(1700, 2., reset),
        row(100, 2., reset),
    ]);
    let hour = &pace["windows"]["1h"];
    assert_eq!(pace["profile"], "standard");
    assert_eq!(pace["hold"], true);
    assert_eq!(hour["coverage"], "complete");
    assert_eq!(hour["baseline_at"].as_f64(), Some((now - 3800) as f64));
    assert_eq!(hour["first_inside_at"].as_f64(), Some((now - 3200) as f64));
    assert_eq!(hour["max_gap_seconds"], 1600.);
    assert_eq!(hour["observed_points"], 0.);
    assert_eq!(hour["possible_points"], 1.);
    assert_eq!(
        pace["reasons"],
        json!(["1h_pace", "10h_partial_history", "method_hour_target"])
    );

    let near_tie = budget(vec![row(80, 0., reset), row(10, 0.9999999995, reset)]);
    assert_eq!(near_tie["points"], 0.999999999);
    assert_eq!(near_tie["hold"], false);
    let mut samples = vec![
        row(600, 97., now - 60),
        row(600, 97., now - 30),
        row(120, 99., now),
    ];
    let expired = budget(samples.clone());
    assert_eq!(expired["windows"]["1h"]["sample_count"], 2);
    assert_eq!(expired["latest"]["reset"].as_f64(), Some((now - 60) as f64));
    assert_eq!(expired["reasons"][0], "awaiting_reset_reading");
    samples.push(row(15, 1., reset));
    let resumed = budget(samples);
    assert_eq!(resumed["hold"], false);
    assert_eq!(resumed["latest"]["reset_observed"], true);
    assert_eq!(resumed["windows"]["1h"]["sample_count"], 1);
    assert!(resumed["windows"]["1h"]["observed_points"].is_null());
    assert_eq!(resumed["reasons"][0], "limited_start");

    // A malformed pin must not silently select another valid shared meter.
    put(&root, "local/review/book-pace.jsonl", row(5, 2., reset));
    let mut source: Value =
        serde_json::from_slice(&fs::read(root.join("job/source.json")).unwrap()).unwrap();
    source["meter"] = Value::Null;
    put(&root, "job/source.json", source.to_string());
    invoke(&root, &["--next"], false);
    assert_eq!(invoke(&root, &[], true)["stage"], "write");
}
fn request(root: &Path, worker: &str) -> Value {
    let task = invoke(root, &[], true);
    let name = format!("{}.txt", task["stage"].as_str().unwrap());
    put(root, &name, "review");
    json!({"stage":task["stage"],"basis":task["basis"],"unit":task["unit"]["id"],"worker":worker,
    "model":"example-12.34-astra","result":"pass","report":name,"files":[name]})
}
#[test]
fn accepts_only_the_confirmed_version_preserves_history_and_checks_independence() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    seed(root);
    let save = |r: &Value| put(root, "request.json", r.to_string());
    let pair = ["--accept", "request.json"];
    let mut write = request(root, "author");
    save(&write);
    invoke(root, &pair, false);
    put(root, "text.md", "chapter");
    write["files"]
        .as_array_mut()
        .unwrap()
        .push(json!("text.md"));
    save(&write);
    let preview = invoke(root, &pair, true);
    assert!(!root.join("job/accepted").exists());
    put(root, "text.md", "second");
    invoke(
        root,
        &[
            "--accept",
            "request.json",
            "--confirm",
            preview["confirmation"].as_str().unwrap(),
        ],
        false,
    );
    assert!(!root.join("job/accepted").exists());
    commit(root, &pair);
    assert_eq!(invoke(root, &[], true)["stage"], "review");
    let old = fs::read(root.join("job/accepted/intro/write.json")).unwrap();
    put(root, "text.md", "third");
    assert_eq!(invoke(root, &[], true)["stage"], "write");
    commit(root, &pair);
    let archive = format!("job/accepted/intro/write.{:x}.json", Sha256::digest(&old));
    assert_eq!(fs::read(root.join(archive)).unwrap(), old);
    save(&request(root, "author"));
    invoke(root, &pair, false);
    for (key, value) in [
        ("result", "fail"),
        ("model", " "),
        ("role", "locate"),
        ("basis", "stale"),
        ("worker", " author "),
        ("worker", "au\nthor"),
    ] {
        let mut wrong = request(root, "reviewer");
        wrong[key] = json!(value);
        save(&wrong);
        invoke(root, &pair, false);
    }
    for flag in ["assistance_only", "proposal_only"] {
        let mut wrong = request(root, "reviewer");
        wrong[flag] = json!(true);
        save(&wrong);
        invoke(root, &pair, false);
    }
    let mut other = request(root, "reviewer");
    other["model"] = json!("example-99.10-sol");
    let review = invoke(root, &["--next"], true);
    assert_eq!(review["family_hint"], "sol");
    assert_eq!(review["task_class"], "analysis");
    save(&other);
    commit(root, &pair);
    let mut assemble = request(root, "editor");
    save(&assemble);
    invoke(root, &pair, false);
    for key in ["faithful", "reader", "appendices", "lecture", "checks"] {
        let name = format!("{key}.md");
        put(root, &name, key);
        assemble[key] = json!(name);
        assemble["files"].as_array_mut().unwrap().push(json!(name));
    }
    save(&assemble);
    commit(root, &pair);
    save(&request(root, "editor"));
    invoke(root, &pair, false);
    save(&request(root, "inspector"));
    commit(root, &pair);
    assert_eq!(invoke(root, &["--next"], true)["state"], "CHECKED");
    invoke(root, &pair, false);
    put(root, "checks.md", "modified");
    assert_eq!(invoke(root, &[], true)["stage"], "assemble");
}
#[cfg(unix)]
#[test]
fn aliases_links_and_unconfirmed_receipts_do_not_create_a_stage() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    seed(root);
    let mut data = request(root, "author");
    std::os::unix::fs::symlink("write.txt", root.join("linked.txt")).unwrap();
    fs::hard_link(root.join("write.txt"), root.join("other.txt")).unwrap();
    for name in [
        "write.txt",
        "./write.txt",
        "linked.txt",
        "other.txt",
        "job/source.json",
        "job/plan.json",
    ] {
        data["files"] = json!(["write.txt", name]);
        put(root, "request.json", data.to_string());
        invoke(root, &["--accept", "request.json"], false);
    }
    assert!(!root.join("job/accepted").exists());
}

#[test]
fn resuming_legacy_absolute_paths_rechecks_worker_and_file_independence() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    seed(&root);
    let mut source: Value =
        serde_json::from_slice(&fs::read(root.join("job/source.json")).unwrap()).unwrap();
    source["pdf"] = json!(root.join("source.pdf"));
    source["meter"] = json!(root.join("usage.jsonl"));
    put(&root, "job/source.json", source.to_string());
    let mut write = request(&root, "author");
    let text = root.join("chapter.md");
    put(&root, "chapter.md", "review");
    let digest = format!("{:x}", Sha256::digest(b"review"));
    write["model"] = json!("gpt-6.2-sol");
    write["files"] = json!({"write.txt":digest});
    write["files"][text.to_str().unwrap()] = json!(digest);
    put(&root, "job/accepted/intro/write.json", write.to_string());
    let mut review = request(&root, " author ");
    assert_eq!(review["stage"], "review");
    review["files"] = json!({"review.txt":digest});
    put(&root, "job/accepted/intro/review.json", review.to_string());
    invoke(&root, &[], false);
    review["worker"] = json!("reviewer");
    put(&root, "job/accepted/intro/review.json", review.to_string());
    assert_eq!(invoke(&root, &[], true)["stage"], "assemble");
    // An equal digest alone does not establish two different files.
    fs::rename(&text, root.join("original.md")).unwrap();
    fs::hard_link(root.join("write.txt"), &text).unwrap();
    invoke(&root, &["--next"], false);
    assert_eq!(
        fs::read_to_string(root.join("job/accepted/intro/write.json")).unwrap(),
        write.to_string()
    );
}

#[test]
fn batch_reads_never_accept_even_a_valid_confirmation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    seed(root);
    let mut r = request(root, "author");
    put(root, "text.md", "a chapter");
    r["files"].as_array_mut().unwrap().push(json!("text.md"));
    put(root, "request.json", r.to_string());
    let preview = invoke(root, &["--accept", "request.json"], true);
    let run = Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
        .current_dir(root)
        .env("PATH", "")
        .args([
            "research-harness",
            "read-batch",
            "method",
            "--root",
            ".",
            "rounds",
            "--job",
            "job",
            "--accept",
            "request.json",
            "--confirm",
            preview["confirmation"].as_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!run.status.success());
    assert!(!root.join("job/accepted").exists());
}
