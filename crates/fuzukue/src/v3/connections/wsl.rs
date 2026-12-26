//! The WSL launcher owns its temporary executable copies. The server can
//! outlive this window when another desktop is still connected.
use super::*;
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc,
};

pub(super) struct Service {
    pub addr: SocketAddr,
    key: Option<String>,
    attached: bool,
    child: Option<Child>,
}
impl Service {
    pub fn attach(&mut self) {
        if let Some(key) = self.key.take() {
            roots::attach(self.addr, key);
            self.attached = true;
        }
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        if self.attached {
            roots::detach(self.addr);
        }
        if let Some(mut child) = self.child.take() {
            drop(child.stdin.take());
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

fn announcement(line: &str) -> Option<(SocketAddr, Option<String>)> {
    let mut words = line.split_whitespace();
    let mode = words.next()?;
    let addr = words.next()?.parse::<SocketAddr>().ok()?;
    let key = words.next()?;
    if words.next().is_some() || !addr.ip().is_loopback() || addr.port() == 0 {
        return None;
    }
    // A separately launched local server has no desktop privileges. TLS
    // endpoints must be registered explicitly with a client identity.
    match mode {
        "LISTEN" if key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Some((addr, Some(key.into())))
        }
        "CONNECT" if key == "plain" => Some((addr, None)),
        _ => None,
    }
}
pub(super) fn start(dir: &Path, codex: bool) -> Result<Service> {
    ensure!(
        cfg!(windows) && dir.join("scripts/demo-v3-wsl.sh").is_file(),
        tr!("v3-connection-wsl-error")
    );
    let mut command = Command::new(
        PathBuf::from(std::env::var_os("SystemRoot").context("Windows")?).join("System32/wsl.exe"),
    );
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .current_dir(dir)
        .args([
            "--exec",
            "/bin/bash",
            "scripts/demo-v3-wsl.sh",
            if codex { "--auto-codex" } else { "--demo" },
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let line = BufReader::new(stdout).lines().next().and_then(Result::ok);
        let _ = tx.send(line.as_deref().and_then(announcement));
    });
    let Some((addr, key)) = rx.recv_timeout(Duration::from_secs(30)).ok().flatten() else {
        drop(child.stdin.take());
        let _ = child.kill();
        let _ = child.wait();
        bail!(tr!("v3-connection-wsl-error"))
    };
    Ok(Service {
        addr,
        key,
        attached: false,
        child: Some(child),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_announcement_requires_a_loopback_address_and_a_full_key() {
        let key = "0123456789abcdef".repeat(2);
        assert!(announcement(&format!("LISTEN 127.0.0.1:321 {key}")).is_some());
        assert!(announcement(&format!("LISTEN 192.0.2.1:321 {key}")).is_none());
        assert!(announcement("LISTEN 127.0.0.1:321").is_none());
        assert_eq!(
            announcement("CONNECT 127.0.0.1:321 plain"),
            Some(("127.0.0.1:321".parse().unwrap(), None))
        );
        for line in [
            "CONNECT 127.0.0.1:321 tls",
            "CONNECT 192.0.2.1:321 plain",
            "CONNECT 127.0.0.1:0 plain",
            "CONNECT 127.0.0.1:321 plain extra",
            "LISTEN 127.0.0.1:321 plain",
        ] {
            assert!(announcement(line).is_none());
        }
    }
}
