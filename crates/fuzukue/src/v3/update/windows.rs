//! The updater must outlive the GUI, the PowerShell pipeline that runs it,
//! and Start.exe. Even with redirected stdio, Command::spawn can inherit a
//! writer for that pipeline and keep the launcher waiting for its own updater.
use anyhow::{Context, Result};
use std::{env, fs, path::Path};
use windows::{
    core::{HSTRING, PWSTR},
    Win32::{
        Foundation::CloseHandle,
        System::Threading::{CreateProcessW, CREATE_NO_WINDOW, PROCESS_INFORMATION, STARTUPINFOW},
    },
};

pub(super) fn schedule(
    stage: &Path,
    profile: &Path,
    incumbent: &str,
    supervisor: u32,
    other_pids: &[u32],
) -> Result<()> {
    let log = profile.join("desktop-update.log");
    fs::File::create(&log)?;
    let job = serde_json::json!({
        "gui": std::process::id(),
        "supervisor": supervisor,
        "other_pids": other_pids,
        "current": env::current_exe()?,
        "incumbent": incumbent,
        "off": std::path::absolute(profile.join("disable-updates"))?,
        "log": std::path::absolute(log)?,
    });
    fs::write(stage.join("job.json"), serde_json::to_vec(&job)?)?;
    fs::write(stage.join("wait.ps1"), include_bytes!("wait.ps1"))?;

    let shell = std::path::PathBuf::from(env::var_os("SystemRoot").context("SystemRoot")?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let cwd = stage.parent().context("update parent directory")?;
    // Only the generated ASCII directory name goes on the command line.
    let name = stage
        .file_name()
        .and_then(|n| n.to_str())
        .context("update directory")?;
    let mut command: Vec<_> =
        format!(r#"powershell.exe -NoProfile -NonInteractive -File ".\{name}\wait.ps1""#)
            .encode_utf16()
            .chain([0])
            .collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: command is writable and NUL-terminated. All buffers live through
    // CreateProcessW. On success we own both handles and need neither to wait.
    unsafe {
        CreateProcessW(
            &HSTRING::from(shell.as_path()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false, // bInheritHandles: do not keep any launcher's pipes open.
            CREATE_NO_WINDOW,
            None,
            &HSTRING::from(cwd),
            &startup,
            &mut process,
        )?;
        let _ = CloseHandle(process.hThread);
        let _ = CloseHandle(process.hProcess);
    }
    Ok(())
}
