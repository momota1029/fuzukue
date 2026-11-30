#![cfg(target_os = "linux")]

use std::{
    fs,
    net::TcpListener,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use serde_json::json;

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn package_trial_admits_only_health_and_allows_the_next_update() -> Result<()> {
    let home = tempfile::tempdir()?;
    let project = home.path().join("project");
    let marker = home.path().join("package-update-trial");
    fs::create_dir(&project)?;
    fs::write(&marker, "first-nonce\n")?;

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    drop(listener);
    let mut server = Server(Command::new(env!("CARGO_BIN_EXE_secretaire"))
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FUZUKUE_ADDR", address.to_string())
        .env("FUZUKUE_LINUX_PACKAGE_TRIAL", &marker)
        .arg(&project)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?);
    let endpoint = format!("http://{address}");
    let http = ureq::AgentBuilder::new().timeout(Duration::from_secs(2)).build();
    let deadline = Instant::now() + Duration::from_secs(15);
    let health = loop {
        match http.get(&format!("{endpoint}/self-update/health")).call() {
            Ok(health) => break health,
            Err(error) if Instant::now() >= deadline => return Err(error).context("package health"),
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    };
    let pid = server.0.id();
    assert_eq!(health.header("x-fuzukue-build-id"), Some(env!("FUZUKUE_SERVER_BUILD_ID")));
    assert_eq!(health.into_string()?, pid.to_string());
    assert!(matches!(http.get(&format!("{endpoint}/ws")).call(), Err(ureq::Error::Status(503, _))));

    // Commit the trial, then reserve another update using the same marker path.
    fs::remove_file(&marker)?;
    fs::write(&marker, "next-nonce\n")?;
    let shutdown = http.post(&format!("{endpoint}/self-update/package-shutdown"))
        .set("Content-Type", "application/json")
        .send_string(&json!({"pid": pid, "token": "next-nonce"}).to_string())?;
    assert_eq!(shutdown.status(), 204);
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(status) = server.0.try_wait()? {
            assert!(status.success());
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!("server did not exit after reserving the next package update");
        }
        thread::sleep(Duration::from_millis(50));
    }
}
