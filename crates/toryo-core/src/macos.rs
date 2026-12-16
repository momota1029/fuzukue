use crate::startup_probe::{self, StartupTrace};
use crate::{
    ControlReport, ControlStatus, IsolationCapabilities, Mode, RunContext, RunOutcome, Runner,
    StopToken,
};
use std::ffi::{CString, OsString};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::{ffi::OsStrExt, fs::DirBuilderExt};
use std::path::Path;
use std::time::Duration;

mod launch;
#[cfg(test)]
mod directory_tests;
pub(crate) use launch::stop_agent_group;

const BASE: &str = include_str!("macos/seatbelt_base_policy.sbpl");
const PREFERENCES: &str = include_str!("macos/seatbelt_preferences_policy.sbpl");
const NETWORK: &str = include_str!("macos/seatbelt_network_policy.sbpl");
const FULL_READ: &str = "(allow file-read*)";

// Preserve Codex's XPC and mutating-fcntl restrictions. Block hard links so
// an existing host file cannot acquire a writable name in a job root.
const DENIALS: [&str; 3] = [
    "(deny mach-lookup (xpc-service-name-prefix \"\"))",
    "(deny system-fcntl (fcntl-command 80 110))",
    "(deny file-link)",
];

#[derive(Clone, Copy)]
enum IpAccess {
    Off,
    Loopback,
    Full,
}

impl IpAccess {
    fn from_permissions(allow_network: bool, allow_local_connections: bool) -> Self {
        match (allow_network, allow_local_connections) {
            (true, _) => Self::Full,
            (false, true) => Self::Loopback,
            (false, false) => Self::Off,
        }
    }
}

// Based on Codex's full-read profile. The work and scratch paths are passed as
// parameters, so filesystem names cannot change the profile's source.
fn profile(work: Option<&Path>, scratch: Option<&Path>, ip_access: IpAccess) -> Vec<OsString> {
    profile_with_output(work, scratch, None, ip_access)
}

fn profile_with_output(work: Option<&Path>, scratch: Option<&Path>, output: Option<&Path>, ip_access: IpAccess) -> Vec<OsString> {
    let mut rules = format!("{BASE}\n{FULL_READ}\n{PREFERENCES}");
    let mut parameters = Vec::new();
    for (key, path) in [("TORYO_WORK", work), ("TORYO_SCRATCH", scratch), ("TORYO_OUTPUT", output)] {
        let Some(path) = path else { continue };
        rules.push_str(&format!(
            "\n(allow file-write* (subpath (param \"{key}\")))\
             \n(deny file-write-unlink (require-all (literal (param \"{key}\")) (vnode-type DIRECTORY)))\n"
        ));
        let mut parameter = OsString::from(format!("-D{key}="));
        parameter.push(path);
        parameters.push(parameter);
    }
    match ip_access {
        IpAccess::Off => {}
        IpAccess::Loopback => {
            // Seatbelt's localhost filter is scoped to IP loopback. Jobs and
            // host services share the Mac's loopback interface.
            rules.push_str(
                "\n(allow network-outbound (remote ip \"localhost:*\"))\
                 \n(allow network-inbound (local ip \"localhost:*\"))\
                 \n(allow network-bind (local ip \"localhost:*\"))\n",
            );
        }
        IpAccess::Full => {
            // Use Codex's platform service rules with IP grants. Keep filesystem
            // sockets closed even when IP connections are enabled.
            rules.push_str(&format!(
                "\n(allow network-outbound (remote ip \"*:*\"))\
                 \n(allow network-inbound (local ip \"*:*\"))\
                 \n(allow network-bind (local ip \"*:*\"))\
                 \n{NETWORK}\n(allow mach-lookup (global-name \"com.apple.TrustEvaluationAgent\"))\n"
            ));
        }
    }
    for rule in DENIALS {
        rules.push('\n');
        rules.push_str(rule);
    }
    rules.push('\n');
    profile_args(rules, parameters)
}

fn profile_args(rules: String, parameters: Vec<OsString>) -> Vec<OsString> {
    let mut args = vec![OsString::from("-p"), rules.into()];
    args.extend(parameters);
    args.push("--".into());
    args
}

/// macOS execution under the Codex-derived Seatbelt profile and a job process group.
/// Process-group cleanup is best effort. Jobs with unresolved cleanup are
/// quarantined. Descendants that leave the group can survive cleanup. A
/// pending join to the original group can also complete after the final probe.
///
/// The embedding process must leave this runner's direct children to the
/// runner to reap and must keep SIGCHLD auto-reaping disabled.
#[derive(Debug)]
pub struct MacosSeatbeltRunner {
    unavailable: Option<String>,
}

impl Default for MacosSeatbeltRunner {
    fn default() -> Self {
        Self {
            unavailable: probe(profile(None, None, IpAccess::Off), launch::Start::Handshake)
                .err()
                .map(|report| {
                    format!("The system Seatbelt launcher did not pass its startup probe. {report}")
                }),
        }
    }
}

impl Runner for MacosSeatbeltRunner {
    fn name(&self) -> &'static str {
        "macos-seatbelt"
    }

    fn isolation(&self) -> IsolationCapabilities {
        let available = self.unavailable.is_none();
        IsolationCapabilities {
            read_only_enforcement: available,
            network_isolation: available,
            process_group_termination: available,
            ..IsolationCapabilities::default()
        }
    }

    fn controls(&self, mode: Mode) -> Vec<ControlReport> {
        self.control_reports(mode, IpAccess::Off)
    }

    fn controls_with_network(&self, mode: Mode) -> Option<Vec<ControlReport>> {
        Some(self.control_reports(mode, IpAccess::Full))
    }

    fn controls_with_local_connections(
        &self,
        mode: Mode,
        allow_network: bool,
    ) -> Option<Vec<ControlReport>> {
        Some(self.control_reports(mode, IpAccess::from_permissions(allow_network, true)))
    }

    fn unavailable(&self) -> Option<String> {
        self.unavailable.clone()
    }

    fn run(&self, context: RunContext<'_>) -> RunOutcome {
        self.execute(context, None, None, false)
    }

    fn run_shared(&self, context: RunContext<'_>, output: &Path) -> RunOutcome {
        self.execute(context, Some(output), None, false)
    }

    fn run_configured_test(
        &self,
        context: RunContext<'_>,
        output: &Path,
        target: &Path,
    ) -> RunOutcome {
        // The shared cache lease does not make its target writable in Seatbelt.
        // Only offline configured tests may use the sibling vendor bundle.
        let cache = if !context.allow_network && !context.allow_local_connections {
            target.parent()
        } else {
            None
        };
        self.execute(context, Some(output), cache, true)
    }
}

impl MacosSeatbeltRunner {
    fn execute(
        &self,
        context: RunContext<'_>,
        output: Option<&Path>,
        offline_cache: Option<&Path>,
        configured_test: bool,
    ) -> RunOutcome {
        if self.unavailable.is_some() {
            return RunOutcome::SandboxUnavailable { os_error: None };
        }
        if context.stop.reason().is_some() {
            return RunOutcome::Stopped { started: false };
        }
        if configured_test {
            let Some(program) = context.command.argv.first() else {
                return RunOutcome::StartFailed;
            };
            if !test_executable_exists(program, context.cwd) {
                let _ = fs::write(
                    context.stderr,
                    format!(
                        "Configured test command {program:?} was not found or is not executable. \
                         Bare commands are searched on the job's PATH ({}). \
                         For tools outside that PATH, such as in ~/.cargo/bin, configure an absolute executable path.\n",
                        launch::SANDBOX_PATH,
                    ),
                );
                return RunOutcome::StartFailed;
            }
        }

        run(&context, output, offline_cache).unwrap_or(RunOutcome::StartFailed)
    }

    fn control_reports(&self, mode: Mode, ip_access: IpAccess) -> Vec<ControlReport> {
        [
            (
                "IP loopback",
                ControlStatus::Applied,
                match ip_access {
                    IpAccess::Off => "Seatbelt denies IP loopback, including connections to test servers started by the job.",
                    IpAccess::Loopback | IpAccess::Full => "Commands can reach services listening on the Mac host's loopback interface. A local proxy could relay traffic outward.",
                },
            ),
            (
                "host filesystem reads",
                ControlStatus::Missing,
                "Commands can read host files available to the launcher account, including credentials.",
            ),
            (
                "filesystem write confinement",
                ControlStatus::Applied,
                match mode {
                    Mode::ReadOnly => "Seatbelt grants file writes to job-private scratch and device I/O provided by the base profile. The working tree is read-only.",
                    Mode::Writable => "Seatbelt grants file writes to the job working tree, job-private scratch, and device I/O provided by the base profile.",
                },
            ),
            (
                "environment and descriptor allowlist",
                ControlStatus::Applied,
                "The command receives a fixed system PATH, private home and temporary paths, and only standard input, output and error descriptors.",
            ),
            (
                "detached descendants",
                ControlStatus::Unverified,
                "The supervisor signals the initial process group. Descendants that leave it may survive the job.",
            ),
        ]
        .into_iter()
        .map(|(control, status, reason)| ControlReport {
            control: control.into(),
            status: if self.unavailable.is_some() && status == ControlStatus::Applied {
                ControlStatus::Missing
            } else {
                status
            },
            reason: reason.into(),
        })
        .collect()
    }
}

fn test_executable_exists(program: &str, cwd: &Path) -> bool {
    let executable = |path: &Path| {
        path.is_file()
            && CString::new(path.as_os_str().as_bytes()).is_ok_and(|path| {
                // SAFETY: CString supplies a valid, NUL-terminated path.
                unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 }
            })
    };
    if program.contains('/') {
        executable(&cwd.join(program))
    } else {
        std::env::split_paths(launch::SANDBOX_PATH)
            .any(|directory| executable(&cwd.join(directory).join(program)))
    }
}

#[cfg(test)]
#[test]
fn configured_test_reports_a_command_missing_from_the_job_path() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let work = temp.path();
    let program = "toryo-test-command-in-job-only";
    let script = work.join(program);
    fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
    assert!(!test_executable_exists(&format!("./{program}"), work));
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(test_executable_exists(&format!("./{program}"), work));
    assert!(test_executable_exists(script.to_str().unwrap(), work));
    assert!(test_executable_exists("sh", work));

    let stderr = work.join("stderr");
    let context = RunContext {
        job: &"job".into(),
        input: &crate::Version {
            id: "snapshot".into(),
            ws: "workspace".into(),
            document_limits: None,
            source: crate::Source::Registered,
            base_commit: None,
            excluded_inputs: Vec::new(),
            expires_at: crate::Time(0),
        },
        command: &crate::Command {
            argv: vec![program.into()],
            cwd: ".".into(),
            mode: Mode::Writable,
            placement: crate::Placement::SharedBuild,
            timeout: 10_000,
        },
        skills: &crate::SkillSnapshot::default(),
        mcp: &crate::McpSnapshot::default(),
        allow_network: false,
        allow_local_connections: false,
        working_tree: work,
        cwd: work,
        scratch: &work.join("scratch"),
        interruption: None,
        stdout: &work.join("stdout"),
        stderr: &stderr,
        stop: &StopToken::default(),
    };
    let runner = MacosSeatbeltRunner { unavailable: None };
    let (outcome, elapsed) = runner.run_configured_test_timed(context, work, work);
    assert_eq!(outcome, RunOutcome::StartFailed);
    assert!(elapsed.is_none());
    let diagnostic = fs::read_to_string(stderr).unwrap();
    assert!(diagnostic.contains(program));
    assert!(diagnostic.contains(launch::SANDBOX_PATH));
    assert!(diagnostic.contains("~/.cargo/bin"));
}

fn probe(args: Vec<OsString>, start: launch::Start) -> Result<(), String> {
    startup_probe::run(|trace, stderr| {
        let null = File::options().write(true).open("/dev/null")?;
        launch::run(
            args,
            start,
            launch::Launch {
                argv: &["/usr/bin/true".into()],
                cwd: Path::new("/"),
                scratch: Path::new("/var/empty"),
                output: [&null, &stderr],
                stop: &StopToken::default(),
                timeout: Duration::from_secs(5),
            },
            trace,
        )
    })
}

#[cfg(test)]
#[test]
#[ignore = "diagnostic observation for native CI"]
fn macos_startup_probe_diagnostics() {
    // Compare each adjacent profile with one added group. Also omit each
    // individual group from production to catch interactions between rules.
    use sha2::{Digest, Sha256};

    let groups = [
        ("preferences", PREFERENCES),
        ("deny-xpc", DENIALS[0]),
        ("deny-fcntl", DENIALS[1]),
        ("deny-hardlink", DENIALS[2]),
    ];
    let base = format!("{BASE}\n{FULL_READ}");
    let rules = |included: &[(&str, &str)]| {
        let mut profile = base.clone();
        for (_, group) in included {
            profile.push('\n');
            profile.push_str(group);
        }
        profile.push('\n');
        profile
    };

    let observe = |label: &str, rules: String| {
        let digest = Sha256::digest(rules.as_bytes());
        let args = profile_args(rules, Vec::new());
        for start in [
            launch::Start::Direct,
            launch::Start::Shell,
            launch::Start::Handshake,
        ] {
            let report = match probe(args.clone(), start) {
                Ok(()) => "status=0".into(),
                Err(report) => report,
            };
            println!("profile={label} sha256={digest:x} invocation={start:?}: {report}");
        }
    };

    observe(
        "allow-default-control",
        "(version 1)\n(allow default)\n".into(),
    );
    observe("pinned-base", BASE.into());
    observe("pinned-base-plus-file-read", rules(&[]));
    for (index, (name, _)) in groups.iter().enumerate() {
        observe(&format!("add-{name}"), rules(&groups[..=index]));
    }
    for (name, _) in groups {
        let included: Vec<_> = groups
            .into_iter()
            .filter(|(group, _)| *group != name)
            .collect();
        observe(&format!("production-without-{name}"), rules(&included));
    }
    assert_eq!(
        profile_args(rules(&groups), Vec::new()),
        profile(None, None, IpAccess::Off)
    );
}

fn run(
    context: &RunContext<'_>,
    output: Option<&Path>,
    offline_cache: Option<&Path>,
) -> io::Result<RunOutcome> {
    fs::DirBuilder::new().mode(0o700).create(context.scratch)?;
    let outcome = run_in_sandbox(context, output, offline_cache);
    if matches!(outcome, Ok(RunOutcome::Unknown { .. })) {
        return outcome;
    }
    if let Err(error) = fs::remove_dir_all(context.scratch) {
        if error.kind() != io::ErrorKind::NotFound {
            return Ok(RunOutcome::Unknown {
                started: outcome.as_ref().is_ok_and(started),
            });
        }
    }
    outcome
}

fn run_in_sandbox(
    context: &RunContext<'_>,
    output: Option<&Path>,
    offline_cache: Option<&Path>,
) -> io::Result<RunOutcome> {
    let work = context.working_tree.canonicalize()?;
    let scratch = context.scratch.canonicalize()?;
    let cwd = context.cwd.canonicalize()?;
    if !cwd.starts_with(&work) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let output = output.map(Path::canonicalize).transpose()?;
    if let Some(output) = output.as_deref().filter(|_| context.command.mode == Mode::Writable) {
        let relative = cwd.strip_prefix(&work).map_err(io::Error::other)?;
        crate::build_copies::link_outputs(&work, relative, output)?;
    }
    let mut env = Vec::new();
    if let Some(output) = &output {
        env.extend(crate::build_copies::build_env(
            &output.join("target"),
            &cwd.join(crate::build_copies::LATEX),
        ));
    }
    if let Some(cache) = offline_cache {
        match crate::offline_cargo::configure(cache, &work, &scratch, &context.command.argv) {
            Ok(Some(home)) => {
                env.push(("CARGO_HOME", home.into_os_string()));
                env.push(("CARGO_NET_OFFLINE", "true".into()));
            }
            Ok(None) => {}
            Err(error) => {
                fs::write(context.stderr, format!("Could not prepare offline Cargo sources: {error}\n"))?;
                return Ok(RunOutcome::StartFailed);
            }
        }
    }
    let rules = profile_with_output(
        (context.command.mode == Mode::Writable).then_some(work.as_path()),
        Some(&scratch),
        output.as_deref(),
        IpAccess::from_permissions(context.allow_network, context.allow_local_connections),
    );

    // A detached descendant can retain an output descriptor. Publish private
    // copies so those descriptors cannot change logs after they have been saved.
    let log_dir = scratch.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let (stdout_read, stdout_write) = log_handles(log_dir)?;
    let (stderr_read, stderr_write) = log_handles(log_dir)?;
    let outcome = launch::run_with_env(
        rules,
        launch::Start::Handshake,
        &env,
        launch::Launch {
            argv: &context.command.argv,
            cwd: &cwd,
            scratch: &scratch,
            output: [&stdout_write, &stderr_write],
            stop: context.stop,
            timeout: Duration::from_millis(context.command.timeout),
        },
        &mut StartupTrace::default(),
    )?;
    drop((stdout_write, stderr_write));
    if started(&outcome) {
        // Missing logs are reported by the core's normal artifact collection.
        let _ = save_log(stdout_read, context.stdout);
        let _ = save_log(stderr_read, context.stderr);
    }
    Ok(outcome)
}

fn started(outcome: &RunOutcome) -> bool {
    matches!(
        outcome,
        RunOutcome::Exit(_) | RunOutcome::TimedOut | RunOutcome::Stopped { started: true }
    )
}

fn log_handles(dir: &Path) -> io::Result<(File, File)> {
    let log = tempfile::NamedTempFile::new_in(dir)?;
    let reader = log.reopen()?;
    Ok((reader, log.into_file()))
}

fn save_log(source: File, path: &Path) -> io::Result<()> {
    let len = source.metadata()?.len();
    let mut destination = File::create_new(path)?;
    let copied = io::copy(&mut source.take(len), &mut destination);
    if !matches!(copied, Ok(bytes) if bytes == len) {
        drop(destination);
        fs::remove_file(path)?;
        return Err(copied
            .err()
            .unwrap_or_else(|| io::ErrorKind::UnexpectedEof.into()));
    }
    Ok(())
}

/// Saved results have their own inodes even if a detached descendant holds work files open.
pub(crate) fn save_working_tree(work: &Path, output: &Path) -> io::Result<()> {
    let parent = output.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let staging = tempfile::tempdir_in(parent)?;
    let staged_output = staging.path().join("output");
    let source = CString::new(work.as_os_str().as_bytes())?;
    let staged = CString::new(staged_output.as_os_str().as_bytes())?;
    let destination = CString::new(output.as_os_str().as_bytes())?;
    // Recursive copyfile can copy into an existing directory even with COPYFILE_EXCL.
    // Copy to a private, nonexistent path, then publish it with an exclusive rename.
    let flags = libc::COPYFILE_DATA
        | libc::COPYFILE_STAT
        | libc::COPYFILE_XATTR
        | libc::COPYFILE_RECURSIVE
        | libc::COPYFILE_NOFOLLOW
        | libc::COPYFILE_EXCL;
    let result = unsafe {
        libc::copyfile(
            source.as_ptr(),
            staged.as_ptr(),
            std::ptr::null_mut(),
            flags,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    let result =
        unsafe { libc::renamex_np(staged.as_ptr(), destination.as_ptr(), libc::RENAME_EXCL) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
