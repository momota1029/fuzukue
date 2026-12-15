use std::{path::Path, process::Command};

#[test]
fn pdf_audit_reports_independent_advisory_results_and_rejects_escape() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pdf-audit");
    for (name, status) in [("valid.pdf", "pass"), ("defects.pdf", "fail")] {
        let run = Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
            .arg("pdf-audit")
            .arg(&root)
            .arg(name)
            .output()
            .unwrap();
        assert!(run.status.success(), "{:?}", run.stderr);
        let value: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
        assert_eq!(value["links"]["status"], status);
        assert_eq!(value["bookmarks"]["status"], status);
        assert_eq!(value["synctex"]["findings"][0]["code"], "missing_synctex");
    }
    let outside = tempfile::tempdir().unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
        .arg("pdf-audit")
        .arg(outside.path())
        .arg(root.join("valid.pdf"))
        .output()
        .unwrap();
    assert!(!run.status.success());
}
