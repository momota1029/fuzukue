//! Detect installed binaries without starting the CLI, signing in or opening a manuscript.
use std::{
    env,
    path::{Path, PathBuf},
};

fn executable(path: &Path) -> bool {
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(windows)]
    {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    }
}

pub fn find() -> Option<PathBuf> {
    if let Some(path) = env::var_os("FUZUKUE_SERVER_CODEX") {
        return Some(PathBuf::from(path)).filter(|p| executable(p));
    }
    let mut dirs: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .collect();
    #[cfg(unix)]
    {
        if let Some(home) = env::var_os("HOME") {
            dirs.push(Path::new(&home).join(".local/bin"));
        }
        dirs.extend(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]);
    }
    #[cfg(windows)]
    if let Some(home) = env::var_os("USERPROFILE") {
        dirs.push(Path::new(&home).join(".local/bin"));
    }
    for dir in dirs {
        let bin = dir.join(if cfg!(windows) { "codex.exe" } else { "codex" });
        if executable(&bin) {
            return Some(bin);
        }
        #[cfg(windows)]
        {
            // Resolve npm's native Windows distribution, never launch a .cmd wrapper.
            let npm = dir.join("node_modules/@openai");
            for base in [npm.join("codex/node_modules/@openai"), npm.clone()] {
                let path =
                    base.join("codex-win32-x64/vendor/x86_64-pc-windows-msvc/codex/codex.exe");
                if executable(&path) {
                    return Some(path);
                }
            }
        }
    }
    None
}
