use crate::RunOutcome;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, OwnedFd};

const STDERR_LIMIT: usize = 2048;

#[derive(Default)]
pub(crate) struct StartupTrace {
    pub(crate) stage: Option<&'static str>,
    pub(crate) status: Option<i32>,
    pub(crate) errno: Option<i32>,
    #[cfg(target_os = "linux")]
    pub(crate) command_elapsed: Option<std::time::Duration>,
    #[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
    pub(crate) cleanup_group_errno: Option<i32>,
}

// Only use this with fixed system executables and a cleared environment. Job
// commands and their output never enter reports returned by workspace policy.
pub(crate) fn run(
    launch: impl FnOnce(&mut StartupTrace, File) -> io::Result<RunOutcome>,
) -> Result<(), String> {
    let (reader, writer) = io::pipe()
        .map_err(|error| format!("stage=stderr capture errno={:?}", error.raw_os_error()))?;
    // Never wait for EOF after cleanup could not confirm that all writers died.
    if unsafe { libc::fcntl(reader.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } == -1 {
        return Err(format!(
            "stage=stderr capture errno={:?}",
            io::Error::last_os_error().raw_os_error()
        ));
    }

    let mut trace = StartupTrace::default();
    let outcome = match launch(&mut trace, File::from(OwnedFd::from(writer))) {
        Ok(RunOutcome::Exit(0)) => return Ok(()),
        Ok(outcome) => outcome,
        Err(error) => {
            trace.errno = error.raw_os_error();
            RunOutcome::StartFailed
        }
    };
    let status = match outcome {
        RunOutcome::Exit(code) => Some(code),
        _ => trace.status,
    };
    let captured = summarize_stderr(reader).unwrap_or_else(|_| "<unavailable>".into());
    let mut report = format!(
        "stage={} outcome={outcome:?} status={status:?} errno={:?}",
        trace.stage.unwrap_or("prepare"),
        trace.errno,
    );
    #[cfg(target_os = "macos")]
    {
        use std::fmt::Write as _;
        let _ = write!(
            report,
            " cleanup_group_errno={:?}",
            trace.cleanup_group_errno
        );
    }
    report.push_str(" stderr=");
    report.push_str(&captured);
    Err(report)
}

fn summarize_stderr(source: impl Read) -> io::Result<String> {
    let mut bytes = Vec::new();
    let read = source.take(STDERR_LIMIT as u64 + 1).read_to_end(&mut bytes);
    let truncated = match read {
        Ok(_) => bytes.len() > STDERR_LIMIT,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => true,
        Err(error) => return Err(error),
    };
    bytes.truncate(STDERR_LIMIT);
    // Escape control characters and workflow command delimiters. Keep the
    // report on one line even when a launcher prints several diagnostics.
    let escaped =
        format!("{:?}", String::from_utf8_lossy(&bytes).trim_end()).replace("::", "\\x3a\\x3a");
    Ok(if truncated {
        format!("{escaped} (truncated)")
    } else {
        escaped
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn startup_report_retains_stage_status_and_bounded_stderr() {
        let report = run(|trace, mut stderr| {
            trace.stage = Some("ready");
            trace.status = Some(-6);
            #[cfg(target_os = "macos")]
            {
                trace.cleanup_group_errno = Some(libc::EPERM);
            }
            write!(
                stderr,
                "launcher error\n::warning::\x1b{}",
                "x".repeat(STDERR_LIMIT)
            )?;
            Ok(RunOutcome::StartFailed)
        })
        .unwrap_err();

        assert!(report.contains("stage=ready outcome=StartFailed status=Some(-6)"));
        #[cfg(target_os = "macos")]
        assert!(report.contains(&format!("cleanup_group_errno=Some({})", libc::EPERM)));
        assert!(report.contains(r"launcher error\n\x3a\x3awarning\x3a\x3a\u{1b}"));
        assert!(report.ends_with("(truncated)"));
        assert_eq!(report.lines().count(), 1);
    }
}
