use std::{
    env, io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
}

// Explorer launches the GUI subsystem without a console. Only the explicit
// terminal login needs the caller's console for gh's interactive prompts.
pub(super) fn attach_terminal() {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    // ATTACH_PARENT_PROCESS. If already attached there is nothing to do.
    unsafe {
        AttachConsole(u32::MAX);
    }
}

fn launch(root: &Path, wsl: bool) -> io::Result<()> {
    let mut cmd = Command::new(
        PathBuf::from(
            env::var_os("SystemRoot").ok_or_else(|| io::Error::other("Missing SystemRoot"))?,
        )
        .join("System32/WindowsPowerShell/v1.0/powershell.exe"),
    );
    cmd.env("FUZUKUE_SUPERVISOR_PID", std::process::id().to_string())
        .current_dir(root)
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
    if wsl {
        cmd.arg("-WithWsl");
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

pub(super) fn run(root: &Path, wsl: bool) {
    if let Err(error) = launch(root, wsl) {
        let text: Vec<_> = error.to_string().encode_utf16().chain([0]).collect();
        let title: Vec<_> = "Fuzukue v3".encode_utf16().chain([0]).collect();
        // Both buffers are NUL-terminated and live through the synchronous call.
        unsafe {
            MessageBoxW(0, text.as_ptr(), title.as_ptr(), 0x10);
        }
        std::process::exit(1);
    }
}
