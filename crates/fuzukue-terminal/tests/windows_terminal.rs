#![cfg(windows)]

use fuzukue_terminal::{TerminalEvent, TerminalSession, TerminalSize, TerminalTarget};
use std::{
    future::Future,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
};

const TIMEOUT: Duration = Duration::from_secs(30);

#[tokio::test]
async fn terminal_windows_uses_selected_directory_and_reports_resize_and_exit() {
    let workspace = tempfile::Builder::new()
        .prefix("fuzukue terminal ")
        .tempdir()
        .unwrap();
    let session = TerminalSession::open(
        TerminalTarget::Native {
            working_directory: workspace.path().to_owned(),
        },
        TerminalSize::default(),
    )
    .unwrap();
    let name = workspace.path().file_name().unwrap().to_str().unwrap();
    let size = TerminalSize::new(132, 36).unwrap();

    // PowerShell loads its line editor before it starts reading commands.
    tokio::time::timeout(TIMEOUT, read_until(&session, b"PS "))
        .await
        .expect("PowerShell prompt did not appear");
    let commands = async {
        session.resize(size).await.unwrap();
        session
            .write_input(b"Write-Output ('cwd=' + (Get-Item .).Name); Write-Output ('size=' + [Console]::WindowWidth + 'x' + [Console]::WindowHeight); exit 17\r")
            .await
            .unwrap();
    };
    let (output, exit) = run_to_exit(&session, commands).await;
    assert!(output.contains(&format!("cwd={name}")), "{output:?}");
    assert!(output.contains("size=132x36"), "{output:?}");
    assert_eq!(exit, 17);
}

#[tokio::test]
async fn terminal_windows_close_rejects_further_input_and_resize() {
    let session = TerminalSession::open(
        TerminalTarget::Native {
            working_directory: std::env::current_dir().unwrap(),
        },
        TerminalSize::default(),
    )
    .unwrap();
    tokio::time::timeout(TIMEOUT, read_until(&session, b"PS "))
        .await
        .expect("PowerShell prompt did not appear");
    let pid = shell_pid(&session, b"Write-Output ('fz-' + 'pid=' + $PID)\r").await;
    // SAFETY: OpenProcess returns a new handle for the reported shell PID.
    let process = unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid.parse().unwrap());
        assert!(!handle.is_null(), "{}", io::Error::last_os_error());
        OwnedHandle::from_raw_handle(handle)
    };
    session.close();
    session.close();
    assert_eq!(
        session.write_input(b"\r").await.unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    assert_eq!(
        session
            .resize(TerminalSize::default())
            .await
            .unwrap_err()
            .kind(),
        io::ErrorKind::BrokenPipe
    );
    tokio::time::timeout(TIMEOUT, async {
        while session.read_event().await.unwrap().is_some() {}
    })
    .await
    .expect("terminal event stream stayed open after close");
    // SAFETY: process owns a live handle with synchronization rights.
    let wait = unsafe { WaitForSingleObject(process.as_raw_handle(), 30_000) };
    assert_eq!(wait, WAIT_OBJECT_0, "PowerShell survived terminal close");
}

#[tokio::test]
#[ignore = "requires WSL and a distro with a POSIX-style default shell"]
async fn terminal_wsl_uses_distribution_directory_and_forwards_resize() {
    let distribution = std::env::var("FUZUKUE_TEST_WSL_DISTRIBUTION").ok();
    let directory = WslTestDirectory::new(distribution.clone());
    let session = TerminalSession::open(
        TerminalTarget::Wsl {
            distribution,
            working_directory: directory.path.clone(),
        },
        TerminalSize::default(),
    )
    .unwrap();
    enter_posix_shell(&session).await;
    let commands = async {
        session
            .resize(TerminalSize::new(132, 36).unwrap())
            .await
            .unwrap();
        session
            .write_input(b"printf 'cwd=%s\\n' \"$(pwd)\"; while [ \"$(stty size)\" != '36 132' ]; do sleep 0.1; done; printf 'size=%s\\n' \"$(stty size)\"; exit 23\r")
            .await
            .unwrap();
    };
    let (output, exit) = run_to_exit(&session, commands).await;
    assert!(
        output.contains(&format!("cwd={}", directory.path)),
        "{output:?}"
    );
    assert!(output.contains("size=36 132"), "{output:?}");
    assert_eq!(exit, 23);
}

#[tokio::test]
#[ignore = "requires WSL and a distro with a POSIX-style default shell"]
async fn terminal_wsl_drop_hangs_up_the_linux_shell() {
    let distribution = std::env::var("FUZUKUE_TEST_WSL_DISTRIBUTION").ok();
    let session = TerminalSession::open(
        TerminalTarget::Wsl {
            distribution: distribution.clone(),
            working_directory: "/tmp".into(),
        },
        TerminalSize::default(),
    )
    .unwrap();
    enter_posix_shell(&session).await;
    let pid = shell_pid(&session, b"printf 'fz-%s=%s\\n' pid \"$$\"\r").await;
    drop(session);

    let result = wsl(distribution.as_deref())
        .args([
            "--cd",
            "/",
            "--exec",
            "/bin/sh",
            "-c",
            "for i in $(seq 1 50); do kill -0 \"$1\" 2>/dev/null || exit 0; sleep 0.1; done; exit 1",
            "check-terminal-exit",
            &pid,
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "WSL shell {pid} survived close: {result:?}"
    );
}

struct WslTestDirectory {
    distribution: Option<String>,
    parent: String,
    path: String,
}

impl WslTestDirectory {
    fn new(distribution: Option<String>) -> Self {
        let output = wsl(distribution.as_deref())
            .args([
                "--exec",
                "mktemp",
                "-d",
                "/var/tmp/fuzukue-terminal.XXXXXXXX",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let parent = String::from_utf8(output.stdout)
            .unwrap()
            .trim_end()
            .to_owned();
        let directory = Self {
            distribution,
            path: format!(r"{parent}/作業 & notes\"),
            parent,
        };
        assert!(wsl(directory.distribution.as_deref())
            .args(["--exec", "mkdir", "--", &directory.path])
            .status()
            .unwrap()
            .success());
        directory
    }
}

impl Drop for WslTestDirectory {
    fn drop(&mut self) {
        let _ = wsl(self.distribution.as_deref())
            .args(["--exec", "rmdir", "--", &self.path, &self.parent])
            .status();
    }
}

fn wsl(distribution: Option<&str>) -> std::process::Command {
    let mut command = std::process::Command::new("wsl.exe");
    if let Some(distribution) = distribution {
        command.args(["--distribution", distribution]);
    }
    command
}

async fn shell_pid(session: &TerminalSession, command: &[u8]) -> String {
    let (_, pid) = tokio::time::timeout(TIMEOUT, async {
        tokio::join!(
            async { session.write_input(command).await.unwrap() },
            async {
                let mut output = Vec::new();
                while let Some(TerminalEvent::Output(bytes)) = session.read_event().await.unwrap() {
                    output.extend(bytes);
                    let output_text = String::from_utf8_lossy(&output);
                    if let Some((_, tail)) = output_text.split_once("fz-pid=") {
                        let suffix = tail.trim_start_matches(|ch: char| ch.is_ascii_digit());
                        let pid = &tail[..tail.len() - suffix.len()];
                        if !pid.is_empty() && !suffix.is_empty() {
                            return pid.to_owned();
                        }
                    }
                }
                panic!("terminal did not report its shell PID");
            },
        )
    })
    .await
    .expect("waiting for the terminal shell PID timed out");
    pid
}

async fn enter_posix_shell(session: &TerminalSession) {
    // Some interactive shells flush pending input during exec. Wait for the
    // replacement shell's prompt before sending commands. The quotes keep the
    // prompt marker out of the echoed command.
    tokio::time::timeout(TIMEOUT, async {
        tokio::join!(
            async {
                session
                    .write_input(b"exec env PS1='fuzukue'':ready> ' /bin/sh -i\r")
                    .await
                    .unwrap();
            },
            read_until(session, b"fuzukue:ready>"),
        );
    })
    .await
    .expect("WSL test shell prompt did not appear");
}

async fn read_until(session: &TerminalSession, marker: &[u8]) {
    let mut output = Vec::new();
    while let Some(TerminalEvent::Output(bytes)) = session.read_event().await.unwrap() {
        output.extend(bytes);
        if output.windows(marker.len()).any(|window| window == marker) {
            return;
        }
    }
    panic!(
        "terminal exited before prompt: {:?}",
        String::from_utf8_lossy(&output)
    );
}

async fn run_to_exit(
    session: &TerminalSession,
    commands: impl Future<Output = ()>,
) -> (String, u32) {
    let mut output = Vec::new();
    let (_, exit) = tokio::time::timeout(TIMEOUT, async {
        tokio::join!(commands, async {
            loop {
                match session.read_event().await.unwrap() {
                    Some(TerminalEvent::Output(bytes)) => output.extend(bytes),
                    Some(TerminalEvent::Exited(code)) => {
                        assert!(session.read_event().await.unwrap().is_none());
                        return code;
                    }
                    None => panic!(
                        "missing exit event after {:?}",
                        String::from_utf8_lossy(&output)
                    ),
                }
            }
        })
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "terminal I/O timed out after {:?}",
            String::from_utf8_lossy(&output)
        )
    });
    (String::from_utf8_lossy(&output).into_owned(), exit)
}
