//! Windows v1 handoff entry point carried by schema 1 releases.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

#[cfg(windows)]
fn main() -> ExitCode {
    use std::{io, path::Path};
    use toryo_core::update_channel::handoff::{run_windows, Operation};

    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--handoff-version" {
        println!("{}", fuzukue_server_protocol::updater::HANDOFF_VERSION);
        return ExitCode::SUCCESS;
    }

    let [mode, flag, root] = args.as_slice() else {
        return usage();
    };
    if flag != "--install-root" {
        return usage();
    }
    let operation = match mode.to_str() {
        Some("--apply") => Operation::Apply,
        Some("--revert") => Operation::Revert,
        Some("--recover") => Operation::Recover,
        _ => return usage(),
    };
    match run_windows(
        operation,
        Path::new(root),
        io::stdin().lock(),
        io::stdout().lock(),
    ) {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Windows updater handoff failed: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn usage() -> ExitCode {
    eprintln!("Usage: fuzukue-updater --apply|--revert|--recover --install-root <absolute path>");
    ExitCode::from(2)
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("The Fuzukue updater requires Windows.");
    ExitCode::from(2)
}
