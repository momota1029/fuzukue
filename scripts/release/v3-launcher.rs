// Finder and the CLI share a native, signable bundle entry point. The shell
// supervisor owns exactly the server it launches and waits for the GUI.
use std::{env, io, os::unix::process::CommandExt, process::Command};

fn main() -> io::Result<()> {
    let executable = env::current_exe()?;
    let contents = executable
        .ancestors()
        .nth(2)
        .ok_or_else(|| io::Error::other("Missing app bundle"))?;
    Err(Command::new("/bin/bash")
        .arg(contents.join("Resources/scripts/start-v3-linux.sh"))
        .args(env::args_os().skip(1))
        .exec())
}
