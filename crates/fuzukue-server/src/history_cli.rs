#[cfg(target_os = "linux")]
fn main() {
    use std::path::Path;
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    let source_v23 = args.get(1).is_some_and(|arg| arg == "--source-v23");
    if source_v23 {
        args.remove(1);
    }
    if !(3..=4).contains(&args.len()) || !matches!(args[0].as_str(), "--dry-run" | "--import") {
        eprintln!("Usage: dev-history-import (--dry-run|--import) [--source-v23] WINDOWS_ROOT NEW_STAGE [WORKSPACE_TO_DEVELOPER]");
        std::process::exit(2);
    }
    if let Err(error) = fuzukue_server::import_history(
        Path::new(&args[1]),
        Path::new(&args[2]),
        args[0] == "--import",
        args.get(3).map(String::as_str),
        source_v23,
    ) {
        // Only the outer, static phase label is safe. Causes can contain user content.
        eprintln!("Import stopped ({error})");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Run inside WSL");
    std::process::exit(2);
}
