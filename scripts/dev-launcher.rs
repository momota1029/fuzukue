//! Built once by install-dev in a private staging directory. Keep the WSL
//! supervisor and its Windows children attached to pipes, never a console.
#![windows_subsystem = "windows"]

use std::{
    env, io,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
};

const CREATE_NO_WINDOW: u32 = 0x08000000;

fn child(args: &[String]) -> io::Result<Command> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    if args
        .iter()
        .map(String::as_str)
        .eq(include_str!("entry.txt").lines())
    {
        let system = PathBuf::from(env::var_os("SystemRoot").ok_or_else(invalid)?);
        let mut cmd = Command::new(system.join("System32/wsl.exe"));
        cmd.args(args)
            .env("WSLENV", "LOCALAPPDATA/u")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        return Ok(cmd);
    }
    let cwd = env::current_dir()?;
    let name = cwd
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(invalid)?;
    let id = |s: &str| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit());
    match args {
        [cargo] if cargo == "--cargo" && id(name) => {
            let mut cmd = Command::new(include_str!("cargo.txt"));
            cmd.args([
                "build",
                "--locked",
                "--release",
                "--manifest-path",
                "crates/fuzukue/Cargo.toml",
                "--features",
                "dev-relay",
                "--bin",
                "fuzukue-client",
                "--bin",
                "fuzukue-dev-relay",
                "--target-dir",
                "dev-target",
            ]);
            Ok(cmd)
        }
        [relay, build, flags @ ..]
            if name.starts_with("control-") && relay == "--relay" && id(build) =>
        {
            match flags {
                [one] if one == "run" || one == "--build-id" => {}
                [probe, feature]
                    if probe == "--build-id"
                        && matches!(feature.as_str(), "--dev-update" | "--dev-head") => {}
                _ => return Err(invalid()),
            }
            let mut cmd = Command::new(cwd.join(format!("{build}-fuzukue-dev-relay.exe")));
            cmd.args(flags);
            Ok(cmd)
        }
        _ => Err(invalid()),
    }
}

fn main() -> io::Result<()> {
    let mut cmd = child(&env::args().skip(1).collect::<Vec<_>>())?;
    let status = cmd.creation_flags(CREATE_NO_WINDOW).status()?;
    std::process::exit(status.code().unwrap_or(1))
}
