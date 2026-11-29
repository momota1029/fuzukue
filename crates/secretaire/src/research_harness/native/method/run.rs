use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};
use fuzukue_reading::external::external_command_for;
use serde::Serialize;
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

pub(super) fn run(root: &Root, args: &Args<'_>) -> Result<i32> {
    let id = args.pos[0];
    let card = root.card(id).filter(|card| card.kind() == "run")
        .with_context(|| message("not_run", &[id]))?;
    let directory = root.code_root(card.get("src").as_str()).with_context(|| message("run_missing_source", &[]))?;
    let directory = resolve(&directory)?;
    let invocation = card.get("command");
    let argv = match invocation {
        Yaml::String(command) => shlex::split(command),
        Yaml::Sequence(args) => args.iter().map(|arg| arg.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>(),
        _ => None,
    };
    let argv = argv.filter(|argv| !argv.is_empty()).with_context(|| message("run_command", &[]))?
        .into_iter().map(|arg| arg.replace("{python}", "python3")).collect::<Vec<_>>();
    let cwd = card.get("cwd").as_str().unwrap_or(".");
    let working = directory.join(cwd).components().collect::<PathBuf>();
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
