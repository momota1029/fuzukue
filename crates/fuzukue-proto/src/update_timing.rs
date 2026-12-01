//! Clock and phase names shared by server and desktop handoff logs.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    DrainStart,
    AdmissionStop,
    DurableAdmissionStop,
    OldExit,
    CandidateReady,
    RollbackReady,
    AdmissionResume,
    ClientReconnect,
}

pub fn record(phase: Phase, wait: Option<i64>) {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let pid = std::process::id();
    let wait = wait.map_or_else(|| "-".into(), |wait| wait.to_string());
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(),
        "update_timing phase={phase:?} unix_ms={} pid={pid} wait={wait}", at.as_millis());
}
