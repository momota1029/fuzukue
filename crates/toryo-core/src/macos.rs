use crate::{
    ControlReport, ControlStatus, IsolationCapabilities, Mode, RunContext, RunOutcome, Runner,
    StopToken,
};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::{ffi::OsStrExt, fs::DirBuilderExt};
use std::path::Path;
use std::time::Duration;

mod launch;

const BASE: &str = include_str!("macos/seatbelt_base_policy.sbpl");
const PREFERENCES: &str = include_str!("macos/seatbelt_preferences_policy.sbpl");
const NETWORK: &str = include_str!("macos/seatbelt_network_policy.sbpl");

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
    let mut rules = format!("{BASE}\n(allow file-read*)\n{PREFERENCES}");
    let mut parameters = Vec::new();
    for (key, path) in [("TORYO_WORK", work), ("TORYO_SCRATCH", scratch)] {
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
    // Preserve Codex's XPC and mutating-fcntl restrictions. Block hard links
    // so an existing host file cannot acquire a writable name in a job root.
    rules.push_str(
        "\n(deny mach-lookup (xpc-service-name-prefix \"\"))\
         \n(deny system-fcntl (fcntl-command 80 110))\
         \n(deny file-link)\n",
    );

    let mut args = vec![OsString::from("-p"), rules.into()];
    args.extend(parameters);
    args.push("--".into());
    args
}

/// macOS execution under the Codex-derived Seatbelt profile and a job process group.
/// Unconfirmed jobs remain quarantined after supervisor loss.
#[derive(Debug)]
pub struct MacosSeatbeltRunner {
    available: bool,
}

impl Default for MacosSeatbeltRunner {
    fn default() -> Self {
        Self {
            available: probe().is_ok_and(|outcome| outcome == RunOutcome::Exit(0)),
        }
    }
}

impl Runner for MacosSeatbeltRunner {
    fn name(&self) -> &'static str {
        "macos-seatbelt"
    }

    fn isolation(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            read_only_enforcement: self.available,
            network_isolation: self.available,
            process_group_termination: self.available,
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
        (!self.available)
            .then(|| "The system Seatbelt launcher did not pass its startup probe.".into())
    }

    fn run(&self, context: RunContext<'_>) -> RunOutcome {
        if !self.available {
            return RunOutcome::SandboxUnavailable { os_error: None };
        }
        if context.stop.reason().is_some() {
            return RunOutcome::Stopped { started: false };
        }

        run(&context).unwrap_or(RunOutcome::StartFailed)
    }
}

impl MacosSeatbeltRunner {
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
            status: if !self.available && status == ControlStatus::Applied {
                ControlStatus::Missing
            } else {
                status
            },
            reason: reason.into(),
        })
        .collect()
    }
}

fn probe() -> io::Result<RunOutcome> {
    let null = File::options().write(true).open("/dev/null")?;
    launch::run(
        profile(None, None, IpAccess::Off),
        &["/usr/bin/true".into()],
        Path::new("/"),
        Path::new("/var/empty"),
        &null,
        &null,
        &StopToken::default(),
        Duration::from_secs(5),
    )
}

fn run(context: &RunContext<'_>) -> io::Result<RunOutcome> {
    fs::DirBuilder::new().mode(0o700).create(context.scratch)?;
    let outcome = run_in_sandbox(context);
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

fn run_in_sandbox(context: &RunContext<'_>) -> io::Result<RunOutcome> {
    let work = context.working_tree.canonicalize()?;
    let scratch = context.scratch.canonicalize()?;
    let cwd = context.cwd.canonicalize()?;
    if !cwd.starts_with(&work) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let rules = profile(
        (context.command.mode == Mode::Writable).then_some(work.as_path()),
        Some(&scratch),
        IpAccess::from_permissions(context.allow_network, context.allow_local_connections),
    );

    // A detached descendant can retain an output descriptor. Publish private
    // copies so those descriptors cannot change logs after they have been saved.
    let log_dir = scratch.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let (stdout_read, stdout_write) = log_handles(log_dir)?;
    let (stderr_read, stderr_write) = log_handles(log_dir)?;
    let outcome = launch::run(
        rules,
        &context.command.argv,
        &cwd,
        &scratch,
        &stdout_write,
        &stderr_write,
        context.stop,
        Duration::from_millis(context.command.timeout),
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
    use std::ffi::CString;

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
