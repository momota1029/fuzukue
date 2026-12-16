use super::invalid;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Both configured and integration tests start at the root of the build copy.
/// Inspect argv only. Never execute Cargo or evaluate a shell to discover a lock.
pub(super) fn lock_path(work: &Path, argv: &[String]) -> io::Result<PathBuf> {
    let Some(path) = manifest_arg(argv)? else {
        // The root manifest is optional for existing non-Cargo commands.
        // Reject links here too, without requiring Cargo metadata.
        crate::git::open_regular(work, Path::new("Cargo.toml")).map_err(io::Error::other)?;
        return Ok("Cargo.lock".into());
    };
    let path = path.strip_prefix("./").unwrap_or(path);
    if !crate::paths::relative(Path::new(path))
        || path.contains(['\\', ':', '\0'])
        || path.split('/').next_back() != Some("Cargo.toml")
    {
        return Err(invalid("expected an in-project path to Cargo.toml"));
    }
    let package = Path::new(path).parent().unwrap();
    for dir in package.ancestors() {
        let manifest = dir.join("Cargo.toml");
        let Some(mut file) = crate::git::open_regular(work, &manifest)
            .map_err(|_| invalid("unsafe or unreadable Cargo.toml"))?
        else {
            if dir == package {
                return Err(invalid("missing --manifest-path Cargo.toml"));
            }
            continue;
        };
        let mut content = String::new();
        file.read_to_string(&mut content)?;
        let manifest: toml::Table = toml::from_str(&content)
            .map_err(|_| invalid("invalid Cargo.toml"))?;
        if manifest
            .get("package")
            .and_then(|p| p.get("workspace"))
            .is_some()
        {
            return Err(invalid("explicit package.workspace redirects are unsupported"));
        }
        if let Some(workspace) = manifest.get("workspace") {
            let workspace = workspace
                .as_table()
                .ok_or_else(|| invalid("invalid [workspace]"))?;
            if dir != package && excluded(workspace, package.strip_prefix(dir).unwrap())? {
                break;
            }
            return Ok(dir.join("Cargo.lock"));
        }
        if dir == package && !manifest.get("package").is_some_and(toml::Value::is_table) {
            return Err(invalid("expected [package] or [workspace] in Cargo.toml"));
        }
    }
    // Standalone package. A missing lock or bundle must never trigger a
    // second search in the outer workspace.
    Ok(package.join("Cargo.lock"))
}

fn excluded(workspace: &toml::Table, package: &Path) -> io::Result<bool> {
    let Some(exclude) = workspace.get("exclude") else {
        return Ok(false);
    };
    let error = || invalid("expected literal workspace.exclude paths");
    for entry in exclude.as_array().ok_or_else(error)? {
        let entry = entry.as_str().ok_or_else(error)?;
        let entry = entry.strip_prefix("./").unwrap_or(entry);
        if entry.is_empty()
            || !crate::paths::relative(Path::new(entry))
            || entry.contains(['*', '?', '['])
        {
            return Err(error());
        }
        if package.starts_with(entry) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn manifest_arg(argv: &[String]) -> io::Result<Option<&str>> {
    let mut args = argv.iter().map(String::as_str).peekable();
    let mut program = args.next();
    let mut overrides_paths = false;
    if matches!(program, Some("/usr/bin/env" | "env")) {
        args.next_if_eq(&"--");
        if args.peek().is_some_and(|s| s.starts_with('-'))
            && argv.iter().any(|arg| Path::new(arg).ends_with("cargo"))
        {
            return Err(invalid("unsupported env options for offline Cargo"));
        }
        while let Some(assignment) = args.next_if(|s| s.contains('=')) {
            let (key, _) = assignment.split_once('=').unwrap();
            overrides_paths |= matches!(
                key,
                "HOME" | "CARGO_HOME" | "CARGO_TARGET_DIR" | "CARGO_BUILD_BUILD_DIR"
            );
        }
        program = args.next();
    }
    if !program.is_some_and(|p| Path::new(p).ends_with("cargo")) {
        return Ok(None);
    }
    if overrides_paths {
        return Err(invalid("env cannot override private Cargo paths"));
    }

    let mut manifest = None;
    let mut command = None;
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if arg.starts_with("-C") || arg == "--lockfile-path" || arg.starts_with("--lockfile-path=") {
            return Err(invalid("cannot resolve an overridden Cargo directory or lockfile"));
        }
        let path = if arg == "--manifest-path" {
            args.next()
                .filter(|s| !s.starts_with('-'))
                .ok_or_else(|| invalid("missing --manifest-path value"))?
        } else if let Some(path) = arg.strip_prefix("--manifest-path=") {
            path
        } else {
            if command.is_none() && !arg.starts_with(['-', '+']) {
                command = Some(arg);
            }
            continue;
        };
        if !matches!(command, Some("test" | "build")) || manifest.replace(path).is_some() {
            return Err(invalid("expected a single --manifest-path for cargo test or build"));
        }
    }
    Ok(manifest)
}
