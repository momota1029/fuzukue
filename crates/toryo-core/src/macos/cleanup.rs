use crate::startup_probe::StartupTrace;
use crate::{RunOutcome, StopToken};
use std::io;
use std::time::{Duration, Instant};

const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(10);

pub(crate) enum GroupMembers {
    LeaderOnly,
    OtherMembers,
    Unverified,
}

pub(crate) trait ProcessGroup {
    // Observe the direct child without reaping it, even when it has exited.
    fn poll_leader(&mut self) -> io::Result<Option<i32>>;
    fn signal_group(&mut self) -> io::Result<()>;
    fn signal_leader(&mut self) -> io::Result<()>;
    fn group_members(&mut self) -> GroupMembers;
    fn reap_leader(&mut self) -> io::Result<i32>;
    // Read-only and best effort. True means the query found no current members.
    // A pending join can still complete after the probe.
    fn group_is_empty(&mut self) -> io::Result<bool>;

    fn pause(&mut self, began: Instant, timeout: Duration) -> bool {
        let remaining = timeout.saturating_sub(began.elapsed());
        if remaining.is_zero() {
            return false;
        }
        std::thread::sleep(POLL_INTERVAL.min(remaining));
        true
    }
}

pub(crate) fn wait_for_job(
    process: &mut impl ProcessGroup,
    stop: &StopToken,
    timeout: Duration,
    trace: &mut StartupTrace,
) -> RunOutcome {
    let began = Instant::now();
    loop {
        match poll_leader(process, trace) {
            Ok(Some(code)) => {
                return finish(process, true, RunOutcome::Exit(code), trace);
            }
            Ok(None) => {}
            Err(_) => return RunOutcome::Unknown { started: true },
        }
        if stop.reason().is_some() {
            return finish(process, true, RunOutcome::Stopped { started: true }, trace);
        }
        if !process.pause(began, timeout) {
            return finish(process, true, RunOutcome::TimedOut, trace);
        }
    }
}

pub(crate) fn finish(
    process: &mut impl ProcessGroup,
    started: bool,
    outcome: RunOutcome,
    trace: &mut StartupTrace,
) -> RunOutcome {
    match stop_group(process, trace) {
        Ok(()) => outcome,
        Err(_) => RunOutcome::Unknown { started },
    }
}

fn stop_group(process: &mut impl ProcessGroup, trace: &mut StartupTrace) -> io::Result<()> {
    let began = Instant::now();
    // The unreaped child reserves the numeric PID through the last signal.
    let mut signaled_after_exit = poll_leader(process, trace)?.is_some();
    let mut group_signal = process.signal_group();
    trace.cleanup_group_errno = signal_errno(&group_signal);
    if !signaled_after_exit {
        // The leader may have moved out of the original process group.
        let leader_signal = process.signal_leader();
        while poll_leader(process, trace)?.is_none() {
            if !process.pause(began, CLEANUP_TIMEOUT) {
                let error = leader_signal
                    .err()
                    .unwrap_or_else(|| io::ErrorKind::TimedOut.into());
                return Err(cleanup_error(trace, "stop leader", error));
            }
        }
    }

    loop {
        // libproc can miss a child that already belongs to the group. Use
        // this snapshot only to decide whether to retry while the PID is pinned.
        match process.group_members() {
            GroupMembers::LeaderOnly => break,
            GroupMembers::Unverified
                if signaled_after_exit && signal_errno(&group_signal) == Some(libc::ESRCH) =>
            {
                break;
            }
            _ => {}
        }
        if signaled_after_exit && !process.pause(began, CLEANUP_TIMEOUT) {
            break;
        }
        if poll_leader(process, trace)?.is_none() {
            return Err(cleanup_error(
                trace,
                "observe exiting leader",
                io::ErrorKind::InvalidData.into(),
            ));
        }
        group_signal = process.signal_group();
        signaled_after_exit = true;
    }

    // Reaping removes the exited leader from the kernel's group membership.
    // After this point the numeric ID may be recycled. Only query it.
    let status = process
        .reap_leader()
        .map_err(|error| cleanup_error(trace, "reap leader", error))?;
    trace.status = Some(status);

    // Finish best-effort cleanup when the probe observes no members.
    while !process
        .group_is_empty()
        .map_err(|error| cleanup_error(trace, "check process group after reaping", error))?
    {
        if !process.pause(began, CLEANUP_TIMEOUT) {
            return Err(cleanup_error(
                trace,
                "check process group after reaping",
                io::ErrorKind::TimedOut.into(),
            ));
        }
    }
    Ok(())
}

fn poll_leader(
    process: &mut impl ProcessGroup,
    trace: &mut StartupTrace,
) -> io::Result<Option<i32>> {
    let status = process
        .poll_leader()
        .map_err(|error| cleanup_error(trace, "observe leader", error))?;
    if let Some(code) = status {
        trace.status = Some(code);
    }
    Ok(status)
}

fn signal_errno(result: &io::Result<()>) -> Option<i32> {
    result.as_ref().err().and_then(io::Error::raw_os_error)
}

fn cleanup_error(trace: &mut StartupTrace, stage: &'static str, error: io::Error) -> io::Error {
    trace.stage = Some(stage);
    trace.errno = error.raw_os_error();
    error
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StopReason;
    use std::collections::VecDeque;

    enum Step {
        Poll(Result<Option<i32>, i32>),
        Group(Result<(), i32>),
        Leader(Result<(), i32>),
        Members(GroupMembers),
        Reap(i32),
        Empty(Result<bool, i32>),
        Pause(bool),
    }

    use GroupMembers::{LeaderOnly, OtherMembers, Unverified};
    use Step::{Empty, Group, Leader, Members, Pause, Poll, Reap};

    struct Script(VecDeque<Step>);

    impl ProcessGroup for Script {
        fn poll_leader(&mut self) -> io::Result<Option<i32>> {
            let Some(Poll(result)) = self.0.pop_front() else {
                panic!("unexpected leader observation");
            };
            result.map_err(io::Error::from_raw_os_error)
        }

        fn signal_group(&mut self) -> io::Result<()> {
            let Some(Group(result)) = self.0.pop_front() else {
                panic!("unexpected group signal");
            };
            result.map_err(io::Error::from_raw_os_error)
        }

        fn signal_leader(&mut self) -> io::Result<()> {
            let Some(Leader(result)) = self.0.pop_front() else {
                panic!("unexpected leader signal");
            };
            result.map_err(io::Error::from_raw_os_error)
        }

        fn group_members(&mut self) -> GroupMembers {
            let Some(Members(members)) = self.0.pop_front() else {
                panic!("unexpected group membership check");
            };
            members
        }

        fn reap_leader(&mut self) -> io::Result<i32> {
            let Some(Reap(code)) = self.0.pop_front() else {
                panic!("unexpected reap");
            };
            Ok(code)
        }

        fn group_is_empty(&mut self) -> io::Result<bool> {
            let Some(Empty(result)) = self.0.pop_front() else {
                panic!("unexpected group emptiness check");
            };
            result.map_err(io::Error::from_raw_os_error)
        }

        fn pause(&mut self, _: Instant, _: Duration) -> bool {
            let Some(Pause(remaining)) = self.0.pop_front() else {
                panic!("unexpected wait");
            };
            remaining
        }
    }

    fn check_cancel_and_timeout<const N: usize>(
        cleanup: impl Fn() -> [Step; N],
        complete: bool,
        expected_status: Option<i32>,
    ) {
        for cancel in [true, false] {
            let stop = StopToken::default();
            let mut script = Script([Poll(Ok(None))].into());
            let requested = if cancel {
                stop.request(StopReason::Cancel);
                RunOutcome::Stopped { started: true }
            } else {
                script.0.push_back(Pause(false));
                RunOutcome::TimedOut
            };
            let cleanup = cleanup();
            let first_group_errno = cleanup.iter().find_map(|step| match step {
                Group(result) => Some(result.as_ref().err().copied()),
                _ => None,
            });
            script.0.extend(cleanup);
            let mut trace = StartupTrace::default();
            let outcome = wait_for_job(&mut script, &stop, Duration::ZERO, &mut trace);
            let expected = if complete {
                requested
            } else {
                RunOutcome::Unknown { started: true }
            };
            assert_eq!(outcome, expected, "request was {requested:?}");
            assert!(script.0.is_empty());
            assert_eq!(trace.cleanup_group_errno, first_group_errno.flatten());
            assert_eq!(trace.status, expected_status);
        }
    }

    #[test]
    fn cleanup_regression_live_leader_leaves_cleanup_unresolved() {
        check_cancel_and_timeout(
            || {
                [
                    Poll(Ok(None)),
                    Group(Err(libc::EPERM)),
                    Leader(Ok(())),
                    Poll(Ok(None)),
                    Pause(false),
                ]
            },
            false,
            None,
        );
    }

    #[test]
    fn cleanup_regression_checks_membership_only_after_leader_exit() {
        check_cancel_and_timeout(
            || {
                [
                    Poll(Ok(None)),
                    Group(Err(libc::EPERM)),
                    Leader(Ok(())),
                    Poll(Ok(None)),
                    Pause(true),
                    Poll(Ok(Some(-9))),
                    Members(LeaderOnly),
                    Reap(-9),
                    Empty(Ok(true)),
                ]
            },
            true,
            Some(-9),
        );
    }

    #[test]
    fn cleanup_regression_delayed_child_leaves_cleanup_unresolved() {
        for signal in [Err(libc::EPERM), Ok(())] {
            check_cancel_and_timeout(
                || {
                    [
                        Poll(Ok(Some(-9))),
                        Group(signal),
                        Members(LeaderOnly),
                        Reap(-9),
                        Empty(Ok(false)),
                        Pause(false),
                    ]
                },
                false,
                Some(-9),
            );
        }
    }

    #[test]
    fn cleanup_regression_surviving_member_leaves_cleanup_unresolved() {
        check_cancel_and_timeout(
            || {
                [
                    Poll(Ok(None)),
                    Group(Err(libc::EPERM)),
                    Leader(Ok(())),
                    Poll(Ok(Some(-9))),
                    Members(OtherMembers),
                    Poll(Ok(Some(-9))),
                    Group(Ok(())),
                    Members(OtherMembers),
                    Pause(false),
                    Reap(-9),
                    Empty(Ok(false)),
                    Pause(false),
                ]
            },
            false,
            Some(-9),
        );
    }

    #[test]
    fn cleanup_regression_rechecks_group_after_retry() {
        check_cancel_and_timeout(
            || {
                [
                    Poll(Ok(None)),
                    Group(Err(libc::EPERM)),
                    Leader(Err(libc::ESRCH)),
                    Poll(Ok(Some(-9))),
                    Members(OtherMembers),
                    Poll(Ok(Some(-9))),
                    Group(Ok(())),
                    Members(LeaderOnly),
                    Reap(-9),
                    Empty(Ok(false)),
                    Pause(true),
                    Empty(Ok(true)),
                ]
            },
            true,
            Some(-9),
        );
    }

    #[test]
    fn cleanup_regression_lost_ownership_prevents_further_signals() {
        check_cancel_and_timeout(
            || {
                [
                    Poll(Ok(None)),
                    Group(Err(libc::EPERM)),
                    Leader(Ok(())),
                    Poll(Err(libc::ECHILD)),
                ]
            },
            false,
            None,
        );
        let mut script = Script([Poll(Err(libc::ECHILD))].into());
        let mut trace = StartupTrace::default();
        assert_eq!(
            finish(&mut script, false, RunOutcome::StartFailed, &mut trace),
            RunOutcome::Unknown { started: false }
        );
        assert!(script.0.is_empty());
    }

    #[test]
    fn cleanup_regression_startup_requires_kernel_emptiness_check() {
        let mut script = Script(
            [
                Poll(Ok(Some(0))),
                Poll(Ok(Some(0))),
                Group(Err(libc::EPERM)),
                Members(Unverified),
                Pause(false),
                Reap(0),
                Empty(Err(libc::EIO)),
            ]
            .into(),
        );
        let probe = crate::startup_probe::run(|trace, _| {
            Ok(wait_for_job(
                &mut script,
                &StopToken::default(),
                Duration::ZERO,
                trace,
            ))
        });
        assert!(probe.unwrap_err().contains("outcome=Unknown"));
        assert!(script.0.is_empty());

        check_cancel_and_timeout(
            || {
                [
                    Poll(Ok(None)),
                    Group(Err(libc::EPERM)),
                    Leader(Ok(())),
                    Poll(Ok(Some(-9))),
                    Members(Unverified),
                    Poll(Ok(Some(-9))),
                    Group(Err(libc::ESRCH)),
                    Members(Unverified),
                    Reap(-9),
                    Empty(Ok(true)),
                ]
            },
            true,
            Some(-9),
        );
    }
}
