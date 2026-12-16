#![cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};
use tempfile::TempDir;

const EXAMPLE: &str = include_str!("../../../tests/fixtures/inhibitor-case/inhibitors/demo.json");
const STAGES: [&str; 8] = [
    "00_今回の実験",
    "01_製品情報",
    "02_Background",
    "03_Citations",
    "04_関連する基礎研究",
    "05_実験条件の比較",
    "06_作用機序と予想",
    "07_報告書の論点整理",
];

fn example() -> Value {
    serde_json::from_str(EXAMPLE).unwrap()
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .arg("--root")
        .arg(root)
        .args(["literature", "inhibitor"])
        .args(args)
        .output()
        .unwrap()
}

fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn failed(output: Output) -> String {
    assert!(
        !output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(output.stdout.is_empty());
    String::from_utf8(output.stderr).unwrap()
}

fn case_root() -> TempDir {
    tempfile::Builder::new()
        .prefix(".inhibitor-case-test-")
        .tempdir_in(std::env::current_dir().unwrap())
        .unwrap()
}

fn put(root: &Path, value: &Value) {
    fs::create_dir_all(root.join("inhibitors")).unwrap();
    fs::write(
        root.join("inhibitors/demo.json"),
        serde_json::to_vec_pretty(value).unwrap(),
    )
    .unwrap();
}

fn plan(root: &Path) -> Value {
    success(run(root, &["plan", "demo"]))
}
fn token(plan: &Value) -> &str {
    plan["sha256"].as_str().unwrap()
}

fn save(root: &Path, plan: &Value) -> PathBuf {
    success(run(root, &["save", "demo", "--confirm", token(plan)]));
    root.join(plan["destination"].as_str().unwrap())
}

fn study(dir: &Path) -> Value {
    let text = fs::read_to_string(dir.join("demo.study.md")).unwrap();
    assert!(text.len() <= 64 * 1024);
    serde_json::from_str(
        text.strip_prefix("```fuzukue-study\n")
            .unwrap()
            .strip_suffix("\n```\n")
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn inhibitor_case_pilot_comparison_and_report() {
    let root = case_root();
    put(root.path(), &example());
    let first = plan(root.path());
    assert_eq!(first, plan(root.path()));
    assert!(!root.path().join("collections").exists());
    assert_eq!(first["counts"]["experiments"], 2);
    assert_eq!(first["readiness"]["mrna"], false);
    let out = save(root.path(), &first);
    assert_eq!(fs::read_dir(&out).unwrap().count(), 9);
    for stage in STAGES {
        assert_eq!(fs::read_dir(out.join(stage)).unwrap().count(), 1);
        assert!(out.join(stage).join("README.md").is_file());
    }
    let comparison = fs::read_to_string(out.join(STAGES[5]).join("README.md")).unwrap();
    for phrase in [
        "モデル条件は一致",
        "増殖中に添加",
        "文献実験の薬剤は該当なし",
        "添加段階",
        "洗浄・除去の操作：今回 未確認",
        "記載なし",
        "該当なし",
        "差あり",
        "共通",
    ] {
        assert!(comparison.contains(phrase), "{phrase}");
    }
    let report = fs::read_to_string(out.join(STAGES[7]).join("README.md")).unwrap();
    for phrase in [
        "報告書 01",
        "先行実験",
        "架空 著者イ",
        "パネル A",
        "タンパク質",
        "mRNA：方向の判断を保留",
        "不足情報と適用上の注意",
    ] {
        assert!(report.contains(phrase), "{phrase}");
    }
    let data = study(&out);
    let sections = data["sections"].as_array().unwrap();
    assert_eq!(sections[0]["chapter"], "第0講");
    assert_eq!(sections[7]["chapter"], "第7講");
    assert!(sections[0]["lecture"]
        .as_str()
        .unwrap()
        .contains("DEMO-SAMPLE"));
    assert!(sections[7]["lecture"]
        .as_str()
        .unwrap()
        .contains("DEMO-RUN"));
    let evidence = sections
        .iter()
        .find(|s| s["id"] == "evidence-switch-q")
        .unwrap();
    assert_eq!(
        evidence["source"]["url"],
        "https://example.invalid/demo-switch"
    );
    assert!(evidence["translation"].as_str().unwrap().contains("\n\n"));
    assert!(evidence["notes"]
        .as_str()
        .unwrap()
        .contains("論証ブロック 1"));
}

#[test]
fn inhibitor_case_ready_chain_preserves_uncertain_direction() {
    let root = case_root();
    let mut value = example();
    let conditions = value["current"].as_object_mut().unwrap();
    for item in conditions
        .values_mut()
        .filter(|item| item["status"] == "not_checked")
    {
        *item = json!({"status":"not_applicable"});
    }
    for (key, val) in [
        ("final_concentration", "合成記号 X"),
        ("continued_exposure", "誘導後の採取まであり"),
        ("wash_removal", "操作なし"),
        ("sampling", "架空採取"),
    ] {
        conditions.insert(key.into(), json!({"status":"observed","value":val}));
    }
    conditions.insert(
        "addition_minute".into(),
        json!({"status":"observed","value":-12}),
    );
    conditions.insert(
        "stimulus_minute".into(),
        json!({"status":"observed","value":4}),
    );
    let conditions = value["current"].clone();
    let source = &mut value["sources"][2];
    source["experiments"][0]["conditions"] = conditions;
    source["experiments"][0]["fit"] = json!("matched");
    source["experiments"][0]["fit_reason"] = json!("合成例の比較条件は共通。");
    let endpoints = [
        "target_activity",
        "pathway",
        "transcription",
        "mrna",
        "differentiation",
    ];
    for step in endpoints {
        source["evidence"].as_array_mut().unwrap().push(json!({
            "id": format!("trace-{step}"), "experiment": "switch", "measure": step,
            "strength": "direct", "verified":true, "summary":"架空の比較で測定した項目。",
            "location":{"figure":"9","methods":"架空の観察","results":"架空の記録"}
        }));
    }
    value["report"]["links"] = json!(endpoints.map(|step| json!({
        "step": step, "strength":"direct", "reasoning":"架空記録の確認範囲に限る。",
        "evidence":[format!("trace-{step}")]
    })));
    value["report"]["phenotype"] = json!({
        "outcome":"架空分化指標","direction":"uncertain","rationale":"架空の指標間で方向がそろわない。"
    });
    put(root.path(), &value);
    let first = plan(root.path());
    assert_eq!(first["readiness"], json!({"mrna":true,"phenotype":true}));
    let out = save(root.path(), &first);
    let data = study(&out);
    assert!(data["sections"][5]["lecture"]
        .as_str()
        .unwrap()
        .contains("-16 分"));
    assert!(data["sections"][7]["lecture"]
        .as_str()
        .unwrap()
        .contains("方向は不確実"));
}

#[test]
fn inhibitor_case_mismatched_direct_and_missing_primary_are_held() {
    let root = case_root();
    let mut value = example();
    value["report"]["links"][0]["evidence"] = json!(["alternate-q"]);
    value["report"]["links"][0]["strength"] = json!("direct");
    value["report"]["links"][0]["reasoning"] = json!("この直接性を今回へ外挿した草稿。");
    value["report"]["mrna"]["direction"] = json!("increase");
    value["report"]["mrna"]["rationale"] = json!("根拠不足の方向草稿。");
    put(root.path(), &value);
    let first = plan(root.path());
    let out = save(root.path(), &first);
    let data = study(&out);
    let lecture = data["sections"][6]["lecture"].as_str().unwrap();
    assert!(lecture.contains("不明・適用保留（入力時の評価：直接）"));
    assert!(lecture.contains("今回への適用：不一致"));
    assert!(!lecture.contains("方向草稿"));
    assert!(!lecture.contains("外挿した草稿"));
    value["report"] = json!({});
    value["sources"].as_array_mut().unwrap().pop();
    value["product"]["claims"][0]["related_evidence"] = json!(["background-q"]);
    put(root.path(), &value);
    let missing = plan(root.path());
    assert!(missing["missing_evidence"]
        .as_array()
        .unwrap()
        .iter()
        .any(|g| g["code"] == "primary_evidence_missing"));
}

#[test]
fn inhibitor_case_permissions_and_optional_fields() {
    let root = case_root();
    let mut value = example();
    value["sources"][1]["evidence"][0]["lecture_notes"] = json!("RESTRICTED_LECTURE");
    value["sources"][1]["evidence"][0]["blocks"] = json!([{
        "original":"RESTRICTED_RAW", "translation":"RESTRICTED_TRANSLATION", "translation_notes":"RESTRICTED_NOTES"
    }]);
    let evidence = &mut value["sources"][2]["evidence"][0];
    evidence["verified"] = json!(false);
    evidence["summary"] = json!("UNVERIFIED_SUMMARY");
    evidence["lecture_notes"] = json!("UNVERIFIED_LECTURE");
    evidence["blocks"][0]["original"] = json!("UNVERIFIED_RAW");
    value["sources"][2]["url"] = json!(" ");
    put(root.path(), &value);
    let first = plan(root.path());
    let out = save(root.path(), &first);
    for item in first["files"].as_array().unwrap() {
        let text = fs::read_to_string(out.join(item["path"].as_str().unwrap())).unwrap();
        assert!(!text.contains("RESTRICTED") && !text.contains("UNVERIFIED"));
    }
    let data = study(&out);
    let item = data["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "evidence-switch-q")
        .unwrap();
    assert!(item.get("translation").is_none() && item.get("notes").is_none());
    assert!(item["source"].get("original").is_none() && item["source"].get("url").is_none());
}

#[test]
fn inhibitor_case_template_explicit_root_and_stale_confirmation() {
    let root = case_root();
    let implicit = Command::new(env!("CARGO_BIN_EXE_fuzukue-cards"))
        .args(["literature", "inhibitor", "plan", "demo"])
        .output()
        .unwrap();
    assert!(failed(implicit).contains("explicit --root"));
    assert!(failed(run(root.path(), &["init", "../escape"])).contains("identifier"));
    success(run(root.path(), &["init", "demo"]));
    assert!(!root.path().join("harness.toml").exists());
    let first = plan(root.path());
    failed(run(root.path(), &["init", "demo"]));
    assert_eq!(first, plan(root.path()));
    put(root.path(), &example());
    assert!(failed(run(
        root.path(),
        &["save", "demo", "--confirm", token(&first)]
    ))
    .contains("stale"));
    assert!(!root.path().join("collections").exists());
    fs::write(
        root.path().join("harness.toml"),
        "[schema]\ncontext = \"system\"\n",
    )
    .unwrap();
    let updated = plan(root.path());
    let target = root.path().join(updated["destination"].as_str().unwrap());
    fs::create_dir_all(&target).unwrap();
    assert!(failed(run(
        root.path(),
        &["save", "demo", "--confirm", token(&updated)]
    ))
    .contains("no overwrite"));
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn inhibitor_case_symlink_escape_and_concurrent_save() {
    use std::os::unix::fs::symlink;
    use std::sync::Arc;
    let root = Arc::new(case_root());
    let outside = case_root();
    symlink(outside.path(), root.path().join("inhibitors")).unwrap();
    failed(run(root.path(), &["init", "demo"]));
    fs::write(outside.path().join("demo.json"), EXAMPLE).unwrap();
    failed(run(root.path(), &["plan", "demo"]));
    fs::remove_file(root.path().join("inhibitors")).unwrap();
    put(root.path(), &example());
    let planned = plan(root.path());
    symlink(outside.path(), root.path().join("collections")).unwrap();
    failed(run(
        root.path(),
        &["save", "demo", "--confirm", token(&planned)],
    ));
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
    fs::remove_file(root.path().join("collections")).unwrap();
    let threads = (0..2)
        .map(|_| {
            let (root, hash) = (Arc::clone(&root), token(&planned).to_owned());
            std::thread::spawn(move || {
                run(root.path(), &["save", "demo", "--confirm", &hash])
                    .status
                    .success()
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .filter(|ok| *ok)
            .count(),
        1
    );
    assert_eq!(
        fs::read_dir(root.path().join("collections/demo"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn inhibitor_case_rejects_malformed_passages_and_size_limits() {
    let root = case_root();
    let mut value = example();
    value["current"]["addition_minute"] = json!({"status":"observed","value":10});
    value["current"]["removal_minute"] = json!({"status":"observed","value":0});
    put(root.path(), &value);
    assert!(failed(run(root.path(), &["plan", "demo"])).contains("precedes"));
    let mut value = example();
    value["sources"][2]["evidence"][0]["blocks"][0]["translation"] = json!("段落不足");
    put(root.path(), &value);
    assert!(failed(run(root.path(), &["plan", "demo"])).contains("aligned paragraphs"));
    let mut value = example();
    value["sources"][2]["url"] = json!("https://private@example.invalid/");
    put(root.path(), &value);
    assert!(failed(run(root.path(), &["plan", "demo"])).contains("without credentials"));
    let mut value = example();
    value["title"] = json!("<script>private</script>");
    put(root.path(), &value);
    assert!(failed(run(root.path(), &["plan", "demo"])).contains("without HTML"));
    value["title"] = json!("長い合成例");
    value["sources"][2]["evidence"][0]["blocks"][0]["translation"] = json!("あ".repeat(24_000));
    value["sources"][2]["evidence"][0]["blocks"][0]["original"] = json!("One paragraph.");
    put(root.path(), &value);
    assert!(failed(run(root.path(), &["plan", "demo"])).contains("64 KiB"));
    fs::write(
        root.path().join("inhibitors/demo.json"),
        vec![b' '; 262_145],
    )
    .unwrap();
    assert!(failed(run(root.path(), &["plan", "demo"])).contains("256 KiB"));
    assert!(!root.path().join("collections").exists());
}

fn lecture() -> Value {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/inhibitor-case/inhibitors/lecture.json"
    ))
    .unwrap()
}

fn has_gap(plan: &Value, code: &str) -> bool {
    plan["missing_evidence"]
        .as_array()
        .unwrap()
        .iter()
        .any(|gap| gap["code"] == code)
}

fn second_paper(value: &mut Value) {
    let mut other = value["sources"][2].clone();
    other["id"] = json!("other");
    other["title"] = json!("別の架空論文");
    other["pmid"] = Value::Null;
    other["tocris"] = Value::Null;
    other["experiments"][0]["use_evidence"] = json!("other-use-z");
    for e in other["evidence"].as_array_mut().unwrap() {
        e["id"] = json!(format!("other-{}", e["id"].as_str().unwrap()));
    }
    value["sources"].as_array_mut().unwrap().insert(2, other);
}

#[test]
fn inhibitor_case_bibliographic_leads_in_overview_and_report() {
    let root = case_root();
    let mut value = lecture();
    value["sources"].as_array_mut().unwrap().truncate(1);
    value["product"]["claims"][0]["related_evidence"] = json!([]);
    value["report"] = json!({});
    for (role, id, kind, product, page, verified) in [
        (
            "background",
            "bg",
            "primary",
            "虚構阻害剤 Z",
            "https://www.tocris.com/products/fake",
            true,
        ),
        (
            "citation",
            "foreign",
            "primary",
            "別薬",
            "https://www.tocris.com/products/fake",
            true,
        ),
        (
            "citation",
            "spoof",
            "primary",
            "虚構阻害剤 Z",
            "https://www.tocris.com.example.invalid/products/fake",
            true,
        ),
        (
            "citation",
            "unchecked",
            "primary",
            "虚構阻害剤 Z",
            "https://www.tocris.com/products/fake",
            false,
        ),
        (
            "basic",
            "basic",
            "secondary",
            "虚構阻害剤 Z",
            "https://www.tocris.com/products/fake",
            true,
        ),
    ] {
        value["sources"].as_array_mut().unwrap().push(json!({
            "id": id, "role": role, "kind": kind, "title": "架空の候補",
            "authors": ["架空 著者リ"], "year": 2002, "pmid": "12345", "doi": "10.1234/lead",
            "url": "https://example.invalid/lead", "provenance": "検索記録ロ",
            "rights": "restricted", "rights_note": "RESTRICTED_NOTE_OUTSIDE_OVERVIEW",
            "tocris": {"product": product, "page": page, "locator": format!("項目 {id}"), "verified": verified}
        }));
    }
    put(root.path(), &value);
    let planned = plan(root.path());
    assert!(planned["selection"]["primary"].is_null());
    let saved = study(&save(root.path(), &planned));
    for (stage, kind) in [(2, "一次研究"), (3, "一次研究"), (4, "二次資料")] {
        let body = saved["sections"][stage]["lecture"].as_str().unwrap();
        for text in [
            kind,
            "架空 著者リ（2002）",
            "PMID 12345",
            "DOI 10.1234/lead",
            "https://example.invalid/lead",
            "由来：検索記録ロ",
            "書誌候補",
            "根拠箇所は未登録",
        ] {
            assert!(body.contains(text), "stage {stage}: {text}");
        }
        assert_eq!(body.contains("Tocris 掲載（確認済み）"), stage == 2);
        assert!(!body.contains("RESTRICTED_NOTE_OUTSIDE_OVERVIEW"));
    }
    let bg = saved["sections"][2]["lecture"].as_str().unwrap();
    assert!(bg.contains("Background References／項目 bg"));
    let citations = saved["sections"][3]["lecture"].as_str().unwrap();
    assert!(citations.contains("別製品の記録"));
    assert_eq!(citations.matches("Tocris 掲載（未確認）").count(), 2);
    let report = saved["sections"][7]["lecture"].as_str().unwrap();
    assert!(report.contains("書誌候補と確認状況は 02（Background）・03（Citations）"));
    assert!(!report.contains("参考資料（先行実験の候補）"));
}

#[test]
fn inhibitor_case_selected_lecture_and_auditable_report() {
    let root = case_root();
    let value = lecture();
    put(root.path(), &value);
    let first = plan(root.path());
    let primary = &first["selection"]["primary"];
    assert_eq!(primary["source_id"], "invented");
    assert_eq!(primary["experiment_id"], "bud");
    assert_eq!(
        primary["comparison"],
        value["sources"][2]["experiments"][0]["comparison"]
    );
    assert!(primary["listing"].as_str().unwrap().contains("第イ項"));
    assert_eq!(first["readiness"], json!({"mrna":true,"phenotype":true}));
    let out = save(root.path(), &first);
    let data = study(&out);
    let section = data["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "evidence-use-z")
        .unwrap();
    let chapter = fs::read_to_string(out.join(STAGES[3]).join("README.md")).unwrap();
    for phrase in [
        "主論文の講義",
        "図イ A 説明 第2文",
        "色の意味",
        "著者の解釈",
        "口頭で伝えるなら",
        "横線は平均",
        "講義メモ",
        "記載なし",
    ] {
        assert!(
            chapter.contains(phrase) && section["lecture"].as_str().unwrap().contains(phrase),
            "{phrase}"
        );
    }
    assert!(section["translation"].as_str().unwrap().contains("\n\n"));
    let (brief, audit) = data["sections"][7]["lecture"]
        .as_str()
        .unwrap()
        .split_once("\n\n今回の処置")
        .unwrap();
    for phrase in [
        "芽由来細胞に虚構阻害剤 Z",
        "12 分前",
        "PMID 000000000／Figure イ パネル A",
        "+30 分",
        "条件は一致",
        "Q 活性が低かった［use-z］。",
        "下流の架空信号が小さかった［signal］。",
        "標的活性の変化が下流応答の原因かは確かめられません。",
        "架空芽 X の mRNA は減少すると予想します［message、rna］。",
    ] {
        assert!(brief.contains(phrase), "{phrase}");
    }
    assert!(audit.contains("判定の境界：確認した範囲に記載なし"));
    assert!(!audit.contains("cutoffs") && !audit.contains("は方向は"));
    let report = fs::read_to_string(out.join(STAGES[7]).join("README.md")).unwrap();
    for phrase in [
        "PMID 000000000",
        "12 分前",
        "パネル A",
        "補足表ロ 行ニ",
        "減少方向",
        "Q の働き",
        "架空の掲載欄",
    ] {
        assert!(
            report.contains(phrase)
                && data["sections"][7]["lecture"]
                    .as_str()
                    .unwrap()
                    .contains(phrase),
            "{phrase}"
        );
    }
}

#[test]
fn inhibitor_case_prefer_verified_tocris_then_same_comparison_deg() {
    let root = case_root();
    let mut v = lecture();
    second_paper(&mut v);
    put(root.path(), &v);
    assert_eq!(
        plan(root.path())["selection"]["primary"]["source_id"],
        "invented"
    );
    for field in ["verified", "product", "page"] {
        let mut changed = v.clone();
        changed["sources"][3]["tocris"][field] = match field {
            "verified" => json!(false),
            "page" => json!("https://www.tocris.com.example.invalid/products/fake"),
            _ => json!("別薬"),
        };
        put(root.path(), &changed);
        let fallback = plan(root.path());
        assert_eq!(fallback["selection"]["primary"]["source_id"], "other");
        assert!(has_gap(&fallback, "listing_unconfirmed"));
        assert_eq!(fallback["readiness"]["mrna"], false);
    }
    v["sources"][3]["tocris"] = Value::Null;
    v["sources"][2]["evidence"][3]["deg"] = json!({"status":"unreported"});
    put(root.path(), &v);
    assert_eq!(
        plan(root.path())["selection"]["primary"]["source_id"],
        "invented"
    );
    v["sources"][3]["evidence"][3]["deg"] = json!({"status":"unreported"});
    put(root.path(), &v);
    assert!(has_gap(&plan(root.path()), "deg_missing"));
}

#[test]
fn inhibitor_case_no_cross_paper_or_experiment_or_group_splice() {
    let root = case_root();
    for mode in [
        "paper",
        "experiment",
        "treated",
        "control",
        "minute",
        "unchecked",
        "protein",
    ] {
        let mut v = lecture();
        let mut extra = v["sources"][2]["evidence"][3].clone();
        extra["id"] = json!("foreign");
        extra["summary"] = json!("FOREIGN_OBSERVATION");
        extra.as_object_mut().unwrap().remove("deg");
        v["report"]["links"][3]["reasoning"] = json!("FOREIGN_DRAFT");
        v["report"]["links"][3]["evidence"] = json!(["rna", "foreign"]);
        match mode {
            "paper" => second_paper(&mut v),
            "experiment" => {
                let mut exp = v["sources"][2]["experiments"][0].clone();
                exp["id"] = json!("later");
                exp["use_evidence"] = Value::Null;
                v["sources"][2]["experiments"]
                    .as_array_mut()
                    .unwrap()
                    .push(exp);
                extra["experiment"] = json!("later");
            }
            "unchecked" => extra["verified"] = json!(false),
            "protein" => {
                extra["measure"] = json!("protein");
                v["report"]["links"][3]["strength"] = json!("inference");
                v["report"]["links"][3]["evidence"] = json!(["foreign"]);
            }
            "minute" => extra["comparison"]["minute"] = json!(31),
            field => extra["comparison"][field] = json!("異なる群"),
        }
        v["sources"][2]["evidence"]
            .as_array_mut()
            .unwrap()
            .push(extra);
        put(root.path(), &v);
        let planned = plan(root.path());
        assert_eq!(planned["readiness"]["mrna"], false, "{mode}");
        let data = study(&save(root.path(), &planned));
        let report = data["sections"][7]["lecture"].as_str().unwrap();
        let (brief, _) = report.split_once("\n\n今回の処置").unwrap();
        assert!(brief.contains("「転写 → mRNA 量」を今回に結びつける根拠が不足"));
        assert!(!brief.contains("減少すると予想"));
        for n in [6, 7] {
            let body = data["sections"][n]["lecture"].as_str().unwrap();
            assert!(!body.contains("FOREIGN_DRAFT"), "{mode}");
            if mode != "protein" {
                assert!(!body.contains("FOREIGN_OBSERVATION"), "{mode}");
            }
        }
    }
}

#[test]
fn inhibitor_case_wrong_compound_and_missing_legend_are_not_primary() {
    let root = case_root();
    for path in [
        "/product/compound",
        "/sources/2/experiments/0/conditions/drug/value",
        "/sources/2/experiments/0/comparison/drug",
    ] {
        let mut v = lecture();
        *v.pointer_mut(path).unwrap() = json!("別の架空薬");
        put(root.path(), &v);
        let held = plan(root.path());
        assert!(held["selection"]["primary"].is_null());
        assert_eq!(held["readiness"]["mrna"], false);
    }
    let mut v = lecture();
    v["sources"][2]["evidence"][0]["panel"]
        .as_object_mut()
        .unwrap()
        .remove("legend");
    put(root.path(), &v);
    let held = plan(root.path());
    assert!(has_gap(&held, "panel_unchecked"));
    assert!(held["selection"]["primary"].is_null());
    assert_eq!(held["readiness"]["mrna"], false);
}

#[test]
fn inhibitor_case_timing_difference_is_readable_but_not_transferable() {
    let root = case_root();
    let mut v = lecture();
    v["current"]["addition_minute"]["value"] = json!(-20);
    v["current"]["duration_minutes"]["value"] = json!(50);
    put(root.path(), &v);
    let held = plan(root.path());
    assert_eq!(held["selection"]["primary"]["source_id"], "invented");
    assert_eq!(held["readiness"]["mrna"], false);
    let data = study(&save(root.path(), &held));
    let report = data["sections"][7]["lecture"].as_str().unwrap();
    let (brief, _) = report.split_once("\n\n今回の処置").unwrap();
    assert!(brief.contains("添加時刻（今回 -20 分／文献 -12 分）"));
    assert!(brief.contains("今回と条件が一致する比較での根拠が必要"));
    assert!(report.contains("8 分早く") && report.contains("mRNA：方向の判断を保留"));
    assert!(!report.contains("今回も少なく"));
}

#[test]
fn inhibitor_case_deg_direction_locator_and_gene_checks() {
    let root = case_root();
    for (field, value) in [
        ("effect", json!(1)),
        ("locator", json!("")),
        ("statistics", json!("")),
    ] {
        let mut v = lecture();
        v["sources"][2]["evidence"][3]["deg"]["value"][0][field] = value;
        put(root.path(), &v);
        failed(run(root.path(), &["plan", "demo"]));
    }
    let mut v = lecture();
    v["sources"][2]["evidence"][3]["deg"]["value"][0]["comparison"]["minute"] = json!(35);
    put(root.path(), &v);
    assert!(failed(run(root.path(), &["plan", "demo"])).contains("DEG comparison"));
    for (field, value) in [("gene", "別遺伝子"), ("direction", "increase")] {
        let mut v = lecture();
        v["report"]["mrna"][field] = json!(value);
        put(root.path(), &v);
        assert_eq!(plan(root.path())["readiness"]["mrna"], false);
    }
}

#[test]
fn inhibitor_case_panel_rights_and_unverified_evidence() {
    let root = case_root();
    let mut v = lecture();
    let paper = &mut v["sources"][2];
    paper["rights"] = json!("restricted");
    paper["evidence"][0]["panel"]["oral"]["value"]["text"] = json!("HIDDEN_ORAL");
    paper["evidence"][0]["blocks"][0]["original"] = json!("HIDDEN_BLOCK");
    paper["evidence"][0]["lecture_notes"] = json!("HIDDEN_NOTES");
    paper["evidence"][3]["verified"] = json!(false);
    paper["evidence"][3]["deg"]["value"][0]["locator"] = json!("HIDDEN_DEG");
    v["report"]["links"][3]["strength"] = json!("indirect");
    put(root.path(), &v);
    let held = plan(root.path());
    assert_eq!(held["readiness"]["mrna"], false);
    let out = save(root.path(), &held);
    for file in held["files"].as_array().unwrap() {
        assert!(
            !fs::read_to_string(out.join(file["path"].as_str().unwrap()))
                .unwrap()
                .contains("HIDDEN")
        );
    }
}

fn legacy() -> Value {
    let mut v = lecture();
    let source = &mut v["sources"][2];
    source.as_object_mut().unwrap().remove("tocris");
    let experiment = source["experiments"][0].as_object_mut().unwrap();
    experiment.remove("use_evidence");
    experiment.remove("comparison");
    for evidence in source["evidence"].as_array_mut().unwrap() {
        for key in ["comparison", "gene", "panel", "deg", "deg_search"] {
            evidence.as_object_mut().unwrap().remove(key);
        }
    }
    v["report"]["mrna"].as_object_mut().unwrap().remove("gene");
    v
}

#[test]
fn inhibitor_case_legacy_requires_unambiguous_use_and_control() {
    let root = case_root();
    let v = legacy();
    put(root.path(), &v);
    let initial = plan(root.path());
    assert!(has_gap(&initial, "legacy_comparison"));
    assert_eq!(initial["readiness"]["mrna"], true);
    for (key, value) in [
        ("drug", json!("別薬")),
        ("control", json!("別薬")),
        ("sampling_minutes", json!([30, 60])),
        ("sampling_minutes", json!([-30])),
    ] {
        let mut changed = v.clone();
        changed["sources"][2]["experiments"][0]["conditions"][key]["value"] = value;
        changed["sources"][2]["experiments"][0]["fit"] = json!("partial");
        put(root.path(), &changed);
        let held = plan(root.path());
        assert!(held["selection"]["primary"].is_null(), "{key}");
        assert_eq!(held["readiness"]["mrna"], false);
    }
}

#[test]
fn inhibitor_case_legacy_split_chain_cannot_pass() {
    let root = case_root();
    for across_papers in [true, false] {
        let mut v = legacy();
        if across_papers {
            second_paper(&mut v);
            v["sources"][2]["experiments"][0]
                .as_object_mut()
                .unwrap()
                .remove("use_evidence");
            v["report"]["links"][3]["evidence"] = json!(["other-rna"]);
        } else {
            let mut second = v["sources"][2]["experiments"][0].clone();
            second["id"] = json!("second");
            v["sources"][2]["experiments"]
                .as_array_mut()
                .unwrap()
                .push(second);
            v["sources"][2]["evidence"][3]["experiment"] = json!("second");
        }
        put(root.path(), &v);
        let held = plan(root.path());
        assert!(held["selection"]["primary"].is_null());
        assert_eq!(held["readiness"]["mrna"], false);
    }
}

#[test]
fn inhibitor_case_unchecked_and_contradictory_readings() {
    let root = case_root();
    let mut v = lecture();
    v["sources"][2]["evidence"][2]["gene"] = json!("別の架空遺伝子");
    put(root.path(), &v);
    assert_eq!(plan(root.path())["readiness"]["mrna"], false);
    let mut v = lecture();
    v["sources"][2]["experiments"][0]["conditions"]["addition_minute"] =
        json!({"status":"not_checked"});
    put(root.path(), &v);
    assert!(plan(root.path())["selection"]["primary"].is_null());
    let mut v = lecture();
    v["sources"][2]["experiments"][0]["conditions"]["removal_minute"] =
        json!({"status":"observed","value":20});
    put(root.path(), &v);
    assert!(failed(run(root.path(), &["plan", "demo"])).contains("duration_minutes"));
    let mut v = lecture();
    v["sources"][2]["evidence"][0]["panel"]["legend"]["value"]["locator"] = json!("");
    put(root.path(), &v);
    failed(run(root.path(), &["plan", "demo"]));
}

#[test]
fn inhibitor_case_deg_optional_but_direct_gene_identification_required() {
    let root = case_root();
    let mut v = lecture();
    v["sources"][2]["evidence"][3]["deg"] = json!({"status":"unreported"});
    put(root.path(), &v);
    let without_deg = plan(root.path());
    assert!(has_gap(&without_deg, "deg_missing"));
    assert_eq!(without_deg["readiness"]["mrna"], true);
    let mut indirect = v["sources"][2]["evidence"][3].clone();
    indirect["id"] = json!("mention");
    indirect["strength"] = json!("indirect");
    v["sources"][2]["evidence"]
        .as_array_mut()
        .unwrap()
        .push(indirect);
    v["sources"][2]["evidence"][3]
        .as_object_mut()
        .unwrap()
        .remove("gene");
    v["report"]["links"][3]["evidence"] = json!(["rna", "mention"]);
    put(root.path(), &v);
    let held = plan(root.path());
    assert!(has_gap(&held, "mrna_outcome_unconfirmed"));
    assert_eq!(held["readiness"]["mrna"], false);
    let mut v = lecture();
    v["sources"][2]["evidence"][3]["deg"]["status"] = json!("not_checked");
    put(root.path(), &v);
    failed(run(root.path(), &["plan", "demo"]));
}

#[test]
fn inhibitor_case_background_preference_and_eligibility() {
    let root = case_root();
    let mut v = lecture();
    second_paper(&mut v);
    v["sources"][3]["role"] = json!("background");
    v["sources"][3]["experiments"][0]["fit"] = json!("partial");
    put(root.path(), &v);
    let listed = plan(root.path());
    assert!(listed["selection"]["primary"]["listing"]
        .as_str()
        .unwrap()
        .contains("Background References"));
    assert_eq!(listed["readiness"]["mrna"], false);
    v["sources"][3]["experiments"][0]["conditions"]["drug"]["value"] = json!("別薬");
    put(root.path(), &v);
    let fallback = plan(root.path());
    assert_eq!(fallback["selection"]["primary"]["source_id"], "other");
    assert!(has_gap(&fallback, "listing_unconfirmed"));
    assert_eq!(fallback["readiness"]["mrna"], false);
}
