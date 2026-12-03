use std::fs::File;
use std::path::{Path, PathBuf};
use toryo_core::{ArtifactKind, JobId, JobResult};

pub fn job_dir(management: &Path, job: &JobId) -> PathBuf {
    let state: serde_json::Value =
        serde_json::from_reader(File::open(management.join("state.json")).unwrap()).unwrap();
    let directory = state["jobs"][&job.0]["directory"].as_str().unwrap();
    management.join("jobs").join(directory)
}

pub fn assert_log_references(result: &JobResult) {
    let kinds: Vec<_> = result.artifacts.iter().map(|item| item.kind).collect();
    assert_eq!(kinds, [ArtifactKind::Stdout, ArtifactKind::Stderr]);
    assert_ne!(result.artifacts[0].id, result.artifacts[1].id);
    assert!(result
        .artifacts
        .iter()
        .all(|item| item.expires_at == result.expires_at));
}
