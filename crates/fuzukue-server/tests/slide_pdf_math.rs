#![cfg(unix)]

use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn sample(extra: &str, hex: &str) -> String {
    let mut pdf = "%PDF-1.4\n".to_owned();
    let mut offsets = String::from("0000000000 65535 f \n");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        format!(
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 \
             /MediaBox [0 0 600 800] /CropBox [10 20 210 120] {extra} >>"
        ),
        "<< /Type /Page /Parent 2 0 R /Resources << >> >>".into(),
        "<< /Type /Page /Parent 2 0 R /Resources << >> /Annots 5 0 R >>".into(),
        "[6 0 R << /Rect [1 2 3 4] >>]".into(),
        format!("<< /Type /Annot /Rect [30 40 90 60] /LaboTeX ({hex}) >>"),
    ];
    for (n, obj) in objects.iter().enumerate() {
        offsets.push_str(&format!("{:010} 00000 n \n", pdf.len()));
        pdf.push_str(&format!("{} 0 obj\n{obj}\nendobj\n", n + 1));
    }
    let n = objects.len() + 1;
    pdf.push_str(&format!(
        "xref\n0 {n}\n{offsets}trailer\n<< /Root 1 0 R /Size {n} >>\nstartxref\n{}\n%%EOF\n",
        pdf.len()
    ));
    pdf
}

fn run(root: &Path, name: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fuzukue-server"))
        .current_dir(root)
        .args(["research-harness", "slide", "--root", ".", "pdf-math", name])
        .env("PATH", "")
        .output()
        .unwrap()
}

#[test]
fn extracts_inherited_crop_and_indirect_tags() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("review.pdf"), sample("", "783d31")).unwrap();
    let out = run(dir.path(), "review.pdf");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        json!({"2":[[0.1,0.6,0.3,0.2,"x=1"]]})
    );
    assert!(!run(dir.path(), "../review.pdf").status.success());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("review.pdf", dir.path().join("link.pdf")).unwrap();
        assert!(!run(dir.path(), "link.pdf").status.success());
    }
}

#[test]
fn rejects_invalid_formulas_and_rotated_pages() {
    let dir = tempfile::tempdir().unwrap();
    for (extra, hex) in [("/Rotate 90", "78"), ("", "gg"), ("", "1"), ("", "ff")] {
        fs::write(dir.path().join("review.pdf"), sample(extra, hex)).unwrap();
        let out = run(dir.path(), "review.pdf");
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
}
