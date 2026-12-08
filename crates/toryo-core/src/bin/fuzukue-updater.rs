//! The standalone Windows updater entry point reserved for the EXE migration.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::{ffi::OsStr, process::ExitCode};

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    if cfg!(windows)
        && args.next().as_deref() == Some(OsStr::new("--handoff-version"))
        && args.next().is_none()
    {
        println!("{}", fuzukue_server_protocol::updater::HANDOFF_VERSION);
        return ExitCode::SUCCESS;
    }

    eprintln!("Windows updater transaction execution is unavailable in this release.");
    ExitCode::from(2)
}
