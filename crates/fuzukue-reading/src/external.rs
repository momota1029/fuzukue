//! Locate the external programs used by research and reading commands.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

/// Find an executable on PATH, including the local macOS tool directories.
pub fn executable(name: &str) -> Option<PathBuf> {
    find_executable(name, &tool_search_paths(None))
}

fn tool_search_paths(cwd: Option<&Path>) -> Vec<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let directories = env::split_paths(&path)
        .map(|entry| cwd.map_or_else(|| entry.clone(), |cwd| cwd.join(&entry)))
        .collect::<Vec<_>>();
    #[cfg(target_os = "macos")]
    let directories = {
        let mut directories = directories;
        if let Some(prefix) = env::var_os("HOMEBREW_PREFIX") {
            directories.push(PathBuf::from(prefix).join("bin"));
        }
        directories.extend(mac_tool_paths(std::env::consts::ARCH).map(PathBuf::from));
        directories
    };
    let original = env::join_paths(&directories).ok();
    fuzukue_cards::tex_build::search_paths(original.as_deref())
}

#[cfg(any(target_os = "macos", test))]
fn mac_tool_paths(arch: &str) -> [&'static str; 3] {
    if arch == "x86_64" {
        ["/usr/local/bin", "/opt/homebrew/bin", "/Library/TeX/texbin"]
    } else {
        ["/opt/homebrew/bin", "/usr/local/bin", "/Library/TeX/texbin"]
    }
}

fn executable_file(path: PathBuf) -> Option<PathBuf> {
    #[cfg(windows)]
    let path = if path.extension().is_none() && !path.is_file() {
        path.with_extension("exe")
    } else {
        path
    };
    let meta = path.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    std::path::absolute(path).ok()
}

fn find_executable(name: &str, directories: &[PathBuf]) -> Option<PathBuf> {
    let name = Path::new(name);
    if name.is_absolute() || name.components().count() > 1 {
        return executable_file(name.to_path_buf());
    }
    directories.iter().find_map(|dir| executable_file(dir.join(name)))
}

fn tool_diagnostic(program: &str, japanese: bool, macos: bool) -> String {
    let basename = Path::new(program).file_stem().and_then(|s| s.to_str()).unwrap_or(program);
    let package = match (basename, macos) {
        ("pandoc", true) => "Pandoc (brew install pandoc)",
        ("pandoc", false) => "Pandoc",
        ("pdftotext" | "pdftoppm", true) => "Poppler (brew install poppler)",
        ("pdftotext" | "pdftoppm", false) => "Poppler",
        ("latexmk" | "lualatex" | "pdflatex" | "xelatex" | "latex" | "uplatex" | "dvipdfmx", true) => "MacTeX",
        ("latexmk" | "lualatex" | "pdflatex" | "xelatex" | "latex" | "uplatex" | "dvipdfmx", false) => "TeX Live",
        ("tectonic", true) => "Tectonic (brew install tectonic)",
        ("tectonic", false) => "Tectonic",
        ("python3", false | true) => "Python 3",
        _ => basename,
    };
    if japanese {
        include_str!("assets/missing-tool-ja.txt").trim().replace("{program}", program)
            .replace("{package}", package)
    } else {
        format!("{program} was not found. Install {package} and check PATH.")
    }
}

/// Resolve a tool and prepare its subprocess PATH with the host's application directories.
pub fn external_command(program: &str, cwd: Option<&Path>) -> Result<Command> {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter()
        .filter_map(|key| env::var(key).ok()).find(|value| !value.is_empty());
    let japanese = locale.as_deref().and_then(|lang| lang.split(['_', '-', '.']).next()) == Some("ja");
    external_command_for(program, cwd, japanese)
}

/// Resolve a tool with diagnostics in the harness's configured language.
pub fn external_command_for(program: &str, cwd: Option<&Path>, japanese: bool) -> Result<Command> {
    let directories = tool_search_paths(cwd);
    let path = Path::new(program);
    let executable = if !path.is_absolute() && path.components().count() > 1 && cwd.is_some() {
        executable_file(cwd.unwrap().join(path))
    } else {
        find_executable(program, &directories)
    };
    let executable = executable.with_context(|| {
        tool_diagnostic(program, japanese, cfg!(target_os = "macos"))
    })?;
    let mut command = Command::new(executable);
    command.env("PATH", env::join_paths(directories)?);
    Ok(command)
}

#[cfg(test)]
mod tool_tests {
    use super::*;

    #[test]
    fn macos_tool_locations_and_installation_diagnostics() {
        assert_eq!(mac_tool_paths("aarch64")[0], "/opt/homebrew/bin");
        assert_eq!(mac_tool_paths("x86_64")[0], "/usr/local/bin");
        assert!(mac_tool_paths("aarch64").contains(&"/Library/TeX/texbin"));
        assert!(tool_diagnostic("pdftotext", true, true).contains("brew install poppler"));
        assert!(tool_diagnostic("latexmk", false, true).contains("MacTeX"));
    }
}
