// Double-click and Start Menu entry point. The console launcher remains
// available for interactive GitHub login in an existing terminal.
#![windows_subsystem = "windows"]

use std::{env, io, os::windows::process::CommandExt, process::Command};

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
}

fn launch() -> io::Result<()> {
    let exe = env::current_exe()?;
    let root = exe
        .parent()
        .ok_or_else(|| io::Error::other("Missing installation directory"))?;
    let mut cmd = Command::new(
        std::path::PathBuf::from(
            env::var_os("SystemRoot").ok_or_else(|| io::Error::other("Missing SystemRoot"))?,
        )
        .join("System32/WindowsPowerShell/v1.0/powershell.exe"),
    );
    cmd.current_dir(root)
        .creation_flags(0x08000000) // CREATE_NO_WINDOW, including during startup
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-File",
            "data/scripts/fuzukue-v3.ps1",
            "Start",
            "-Yulang",
            "data",
            "-Fonts",
            "data/fonts",
        ]);
    match env::args_os().nth(1) {
        Some(arg) if arg == "--wsl" => {
            cmd.arg("-WithWsl");
        }
        None => {}
        _ => return Err(io::Error::other("Usage: Start.exe [--wsl]")),
    }
    let out = cmd.output()?;
    if out.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&out.stderr);
    Err(io::Error::other(if error.trim().is_empty() {
        format!("Fuzukue exited ({})", out.status)
    } else {
        error.chars().take(1600).collect()
    }))
}

fn main() {
    if let Err(error) = launch() {
        let text: Vec<_> = error.to_string().encode_utf16().chain([0]).collect();
        let title: Vec<_> = "Fuzukue v3".encode_utf16().chain([0]).collect();
        // Both buffers are NUL-terminated and live through the synchronous call.
        unsafe {
            MessageBoxW(0, text.as_ptr(), title.as_ptr(), 0x10);
        }
        std::process::exit(1);
    }
}
