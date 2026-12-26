//! Exercise the Windows launcher -> PowerShell pipeline -> GUI -> updater
//! chain with a temporary payload. The GUI and launcher must both exit before
//! the updater can run, even though the launcher captures PowerShell output.
#![cfg(windows)]

#[path = "../src/v3/update/windows.rs"]
mod windows;

use std::{
    env, fs,
    path::PathBuf,
    process::{self, Command, Stdio},
    time::{Duration, Instant},
};

#[test]
fn update_on_exit() {
    let exe = env::current_exe().unwrap();
    if let Some(path) = env::var_os("TEST_UPDATE_PROFILE") {
        let profile = PathBuf::from(path);
        let stage = profile.join("fuzukue-update-test");
        if let Ok(pid) = env::var("TEST_UPDATE_SUPERVISOR") {
            let peer = env::var("TEST_UPDATE_PEER")
                .ok()
                .map(|p| p.parse().unwrap());
            windows::schedule(
                &stage,
                &profile,
                &env::var("TEST_HASH").unwrap(),
                pid.parse().unwrap(),
                peer.as_slice(),
            )
            .unwrap();
            return;
        }
        let output = Command::new("powershell.exe")
            .env("TEST_GUI", exe)
            .env("TEST_UPDATE_SUPERVISOR", process::id().to_string())
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(
                r#"
                $env:TEST_HASH = (Get-FileHash -LiteralPath $env:TEST_GUI).Hash
                & $env:TEST_GUI --exact update_on_exit | Out-Host
                exit $LASTEXITCODE
                "#,
            )
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }

    run_update(&exe, false);
    run_update(&exe, true);
}

fn run_update(exe: &std::path::Path, disabled: bool) {
    let tmp = tempfile::Builder::new()
        .prefix("update test 日本語 ")
        .tempdir()
        .unwrap();
    let stage = tmp.path().join("fuzukue-update-test");
    fs::create_dir(&stage).unwrap();
    if disabled {
        fs::write(tmp.path().join("disable-updates"), "").unwrap();
    }
    fs::write(stage.join("payload"), "verified-test-archive").unwrap();
    fs::write(
        stage.join("apply.ps1"),
        r#"
param([switch]$NoPath, [string]$ShortcutDirectory = 'unexpected')
if (!$NoPath -or $ShortcutDirectory) { throw 'Unexpected options' }
Write-Host (Get-Content -LiteralPath $env:FUZUKUE_VERIFIED_ARCHIVE -Raw)
"#,
    )
    .unwrap();

    // Keep another launcher alive on a pipe after the local GUI has exited.
    let mut launcher = Command::new(exe);
    let peer = (!disabled).then(|| {
        let peer = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::ReadLine()",
            ])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        launcher.env("TEST_UPDATE_PEER", peer.id().to_string());
        peer
    });
    let start = Instant::now();
    let status = launcher
        .env("TEST_UPDATE_PROFILE", tmp.path())
        .args(["--exact", "update_on_exit"])
        .status()
        .unwrap();
    assert!(status.success());
    if let Some(mut peer) = peer {
        std::thread::sleep(Duration::from_secs(2));
        assert!(peer.try_wait().unwrap().is_none());
        assert!(
            stage.exists(),
            "updater did not wait for the other launcher"
        );
        assert!(peer.wait().unwrap().success()); // wait closes stdin
    }
    while stage.exists() && start.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let log = fs::read_to_string(tmp.path().join("desktop-update.log")).unwrap();
    assert!(!stage.exists(), "updater did not finish: {log}");
    if disabled {
        assert!(log.is_empty(), "{log}");
    } else {
        assert!(log.contains("verified-test-archive"), "{log}");
    }
}
