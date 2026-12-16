use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use fuzukue_reading::external::external_command_for;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::check::message;
use super::{hash, read, resolve, Args, Root, Yaml};

#[derive(Serialize)]
struct Record<'a> {
    id: &'a str,
    command: &'a Yaml,
    cwd: &'a str,
    exit: i32,
    stdout_fp: String,
    stdout: String,
    stderr: String,
    date: String,
    platform: &'static str,
    files: BTreeMap<&'a str, Option<String>>,
}

#[derive(Serialize)]
struct Preview {
    id: String,
    argv: Vec<String>,
    cwd: String,
    token: String,
    #[serde(skip)]
    previous: Option<[u8; 32]>,
}

fn safe_child(base: &Path, relative: &str) -> Result<PathBuf> {
    use std::path::Component;
    let path = Path::new(relative);
    ensure!(!path.is_absolute() && path.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir)), "Unsafe Method path");
    let mut child = base.to_owned();
    for part in path.components() {
        if let Component::Normal(name) = part {
            child.push(name);
            ensure!(!child.symlink_metadata()?.file_type().is_symlink(), "Method path contains a symlink");
        }
    }
    ensure!(child.canonicalize()?.starts_with(base), "Method path escapes its root");
    Ok(child)
}

fn digest_file(path: &Path, digest: &mut Sha256) -> Result<()> {
    ensure!(path.is_file() && path.canonicalize()? == path && !path.symlink_metadata()?.file_type().is_symlink(), "Unsafe Method input: {}", path.display());
    effective_access(path, libc::R_OK)?;
    // Frame each path and file separately. Adjacent files may contain one
    // another's path bytes, and the executable can be large.
    let path_bytes = path.as_os_str().as_encoded_bytes();
    digest.update((path_bytes.len() as u64).to_le_bytes());
    digest.update(path_bytes);
    let mut file_digest = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut file_digest)?;
    digest.update(file_digest.finalize());
    Ok(())
}

fn effective_access(path: &Path, mode: i32) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    ensure!(unsafe { libc::faccessat(libc::AT_FDCWD, c_path.as_ptr(), mode, libc::AT_EACCESS) } == 0,
        "Method effective permission is unavailable or denied: {}", path.to_string_lossy());
    Ok(())
}

fn arguments(invocation: &Yaml) -> Result<Vec<String>> {
    let argv = match invocation {
        Yaml::String(command) => shlex::split(command),
        Yaml::Sequence(args) => args.iter().map(|arg| arg.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>(),
        _ => None,
    };
    Ok(argv.filter(|argv| !argv.is_empty()).with_context(|| message("run_command", &[]))?
        .into_iter().map(|arg| arg.replace("{python}", "python3")).collect())
}

fn record_revision(root: &Path, id: &str) -> Result<Option<[u8; 32]>> {
    let records = root.join("runs");
    if records.is_symlink() || records.try_exists()? {
        ensure!(records.symlink_metadata()?.is_dir(), "Unsafe Method records directory");
        effective_access(&records, libc::W_OK | libc::X_OK)?;
    } else {
        effective_access(root, libc::W_OK | libc::X_OK)?;
    }
    let record = records.join(format!("{id}.json"));
    if record.is_symlink() || record.try_exists()? {
        ensure!(record.symlink_metadata()?.is_file(), "Unsafe Method record target");
        let mut digest = Sha256::new();
        digest_file(&record, &mut digest)?;
        Ok(Some(digest.finalize().into()))
    } else {
        Ok(None)
    }
}

fn preview(root: &Root, id: &str) -> Result<Preview> {
    ensure!(root.errors.is_empty(), "Method card index is ambiguous or invalid");
    ensure!(super::ID.is_match(id), "Invalid run ID");
    let card = root.card(id).filter(|card| card.kind() == "run")
        .with_context(|| message("not_run", &[id]))?;
    ensure!(!root.path.join("harness.toml").symlink_metadata()?.file_type().is_symlink(), "Method config is a symlink");
    let source = root.card(card.get("src").as_str().context("Missing Method source")?).context("Missing Method source card")?;
    ensure!(source.kind() == "source", "Invalid Method source card");
    let code_root = source.get("code_root").as_str().filter(|root| !root.is_empty()).context("Missing Method code root")?;
    let directory = safe_child(&root.path, code_root)?.canonicalize()?;
    ensure!(directory.starts_with(&root.path) && directory.is_dir(), "Unsafe Method code root");
    ensure!(card.path.canonicalize()? == card.path, "Method card path contains a symlink");
    let cwd = card.get("cwd").as_str().unwrap_or(".");
    let working = safe_child(&directory, cwd)?.canonicalize()?;
    ensure!(working.is_dir(), "Method working directory is unavailable");
    effective_access(&working, libc::R_OK | libc::X_OK)?;
    let mut argv = arguments(card.get("command"))?;
    let command = external_command_for(&argv[0], Some(&working), true)?;
    let executable = PathBuf::from(command.get_program()).canonicalize()?;
    ensure!(executable.is_file(), "Method executable is unavailable");
    effective_access(&executable, libc::X_OK)?;
    #[cfg(unix)] {
        use std::os::unix::fs::PermissionsExt;
        ensure!(executable.metadata()?.permissions().mode() & 0o111 != 0, "Method executable lacks execute permission");
    }
    argv[0] = executable.to_string_lossy().into_owned();
    let previous = record_revision(&root.path, id)?;
    let mut digest = Sha256::new();
    digest.update(serde_json::to_vec(&(id, &argv, &working, cwd, card.get("command"), previous))?);
    for path in [&root.path.join("harness.toml"), &card.path, &source.path, &executable] {
        digest_file(path, &mut digest)?;
    }
    for path in card.refs("files") {
        let input = safe_child(&directory, path)?;
        digest_file(&input, &mut digest)?;
    }
    Ok(Preview { id: id.into(), argv, previous, cwd: working.to_string_lossy().into_owned(), token: format!("{:x}", digest.finalize()) })
}

pub(super) fn run(root: &Root, args: &Args<'_>) -> Result<i32> {
    let id = args.pos[0];
    ensure!(!(args.flags.contains("--preview") && args.get("--approved-plan").is_some()), "Choose preview or approval");
    if args.flags.contains("--preview") {
        println!("{}", serde_json::to_string(&preview(root, id)?)?);
        return Ok(0);
    }
    let approved = if let Some(token) = args.get("--approved-plan") {
        ensure!(token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()), "Invalid Method approval token");
        let plan = preview(root, id)?;
        ensure!(plan.token == token, "Method inputs changed after confirmation");
        Some(plan)
    } else { None };
    let card = root.card(id).filter(|card| card.kind() == "run")
        .with_context(|| message("not_run", &[id]))?;
    let directory = root.code_root(card.get("src").as_str()).with_context(|| message("run_missing_source", &[]))?;
    let directory = resolve(&directory)?;
    let invocation = card.get("command");
    let cwd = card.get("cwd").as_str().unwrap_or(".");
    let (argv, working) = if let Some(plan) = &approved {
        (plan.argv.clone(), PathBuf::from(&plan.cwd))
    } else {
        (arguments(invocation)?, directory.join(cwd).components().collect::<PathBuf>())
    };
    println!("{}", message("run_start", &[&shell_display(&argv)]));
    println!("{}", message("run_directory", &[&working.to_string_lossy()]));
    std::io::stdout().flush()?;
    let start = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
    let timeout = card.get("timeout").as_f64().unwrap_or(600.0);
    let timeout = Duration::try_from_secs_f64(timeout.max(0.0)).context("run timeout is outside the supported range")?;
    let result = external_command_for(&argv[0], Some(&working), true).and_then(|mut command| {
        command.args(&argv[1..]).current_dir(&working);
        capture(command, timeout, None)
    });
    let (exit, stdout, stderr) = result.unwrap_or_else(|error| (127, String::new(), format!("{error:#}")));

    let mut files = BTreeMap::new();
    for path in card.refs("files") {
        let input = directory.join(path);
        let fingerprint = if input.is_file() { Some(hash(read(&input)?)[..8].to_owned()) } else { None };
        files.insert(path, fingerprint);
    }
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let record = Record {
        id, command: invocation, cwd, exit, stdout_fp: hash(&stdout)[..8].to_owned(),
        stdout: stdout.chars().take(4000).collect(), stderr: stderr.chars().take(1000).collect(),
        date: start, platform, files,
    };
    if let Some(plan) = approved {
        ensure!(record_revision(&root.path, id)? == plan.previous,
            "Method record changed during execution. Preserved the existing record.");
    }
    write_record(&root.path.join("runs"), &record)?;
    println!("{}", message("run_exit", &[&exit.to_string()]));
    println!("{}", stdout.chars().take(600).collect::<String>());
    println!("{}", message("run_recorded", &[id]));
    Ok(i32::from(exit != 0))
}

fn write_record(directory: &Path, record: &Record<'_>) -> Result<()> {
    fs::create_dir_all(directory)?;
    let path = directory.join(format!("{}.json", record.id));
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    let formatting = serde_json::ser::PrettyFormatter::with_indent(b" ");
    record.serialize(&mut serde_json::Serializer::with_formatter(&mut temporary, formatting))?;
    temporary.persist(&path).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

fn shell_display(args: &[String]) -> String {
    args.iter().map(|arg| {
        if !arg.is_empty() && arg.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&byte)) {
            arg.clone()
        } else {
            format!("'{}'", arg.replace('\'', "'\"'\"'"))
        }
    }).collect::<Vec<_>>().join(" ")
}

pub(super) fn capture(mut command: Command, timeout: Duration, input: Option<&str>) -> Result<(i32, String, String)> {
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    runtime.block_on(async {
        let mut child = tokio::process::Command::from(command)
            .stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).kill_on_drop(true).spawn()?;
        let mut group = crate::cancellation::ProcessGroup::new(&child)?;
        let mut stdout = child.stdout.take().context("run has no stdout pipe")?;
        let mut stderr = child.stderr.take().context("run has no stderr pipe")?;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let stdin = child.stdin.take();
        let send_input = async {
            if let Some((mut stdin, input)) = stdin.zip(input) {
                if let Err(error) = stdin.write_all(input.as_bytes()).await {
                    if error.kind() != std::io::ErrorKind::BrokenPipe {
                        return Err(error);
                    }
                }
            }
            Ok(())
        };
        let result = tokio::time::timeout(timeout, async {
            tokio::try_join!(child.wait(), stdout.read_to_end(&mut out), stderr.read_to_end(&mut err), send_input)
        }).await;
        match result {
            Ok(result) => {
                let (status, _, _, _) = result?;
                group.finished();
                let code = status.code().or_else(|| status.signal().map(|signal| -signal)).unwrap_or(1);
                Ok((code, decoded(&out, true), decoded(&err, true)))
            }
            Err(_) => {
                drop(group);
                let _ = child.wait().await;
                Ok((-9, decoded(&out, false), "timeout".to_owned()))
            }
        }
    })
}

fn decoded(bytes: &[u8], normalize_newlines: bool) -> String {
    let text = String::from_utf8_lossy(bytes);
    if normalize_newlines {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(command: &str) -> (tempfile::TempDir, Root) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("pool/toy")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("code")).unwrap();
        fs::write(root.join("harness.toml"), "language = 'en'\n").unwrap();
        fs::write(root.join("src/source.md"), "---\nid: source\nkind: source\ncode_root: code\n---\n").unwrap();
        fs::write(root.join("code/input.txt"), "original\n").unwrap();
        fs::write(root.join("pool/toy/check.md"), format!("---\nid: check\nkind: run\nsrc: source\ncommand: ['{}']\nfiles: [input.txt]\n---\n", command)).unwrap();
        let loaded = Root::load(root).unwrap();
        (temp, loaded)
    }

    #[test]
    fn preview_denies_missing_executable_and_unsafe_working_directory() {
        let (_temp, root) = fixture("/missing/synthetic-executable");
        assert!(preview(&root, "check").is_err());
        let mock = tempfile::tempdir().unwrap();
        let executable = mock.path().join("mock.sh");
        fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
        let (_temp, root) = fixture(&executable.to_string_lossy());
        assert!(preview(&root, "check").is_err());
        let (_temp, root) = fixture("/bin/true");
        let card = root.card("check").unwrap();
        fs::write(&card.path, "---\nid: check\nkind: run\nsrc: source\ncommand: ['/bin/true']\ncwd: ../outside\n---\n").unwrap();
        assert!(preview(&Root::load(&root.path).unwrap(), "check").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn approved_run_rejects_changed_input_before_mock_executes() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let script = temp.path().join("mock.sh");
        let marker = temp.path().join("called");
        fs::write(&script, format!("#!/bin/sh\nprintf called >> '{}'\n", marker.display())).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let (_fixture, root) = fixture(&script.to_string_lossy());
        let plan = preview(&root, "check").unwrap();
        fs::write(root.path.join("code/input.txt"), "changed\n").unwrap();
        assert_ne!(preview(&Root::load(&root.path).unwrap(), "check").unwrap().token, plan.token);
        let mut args = Args::default();
        args.pos.push("check");
        args.values.insert("--approved-plan", plan.token.as_str());
        assert!(run(&root, &args).is_err());
        assert!(!marker.exists());
        fs::write(root.path.join("code/input.txt"), "original\n").unwrap();
        assert_eq!(run(&root, &args).unwrap(), 0);
        assert_eq!(fs::read_to_string(&marker).unwrap(), "called");
    }
}
