#[cfg(unix)]
fn main() -> std::process::ExitCode {
    fuzukue_server::dev_todo_complete()
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("Run inside the Unix Dev environment owning the server profile.");
    std::process::ExitCode::from(2)
}
