use anyhow::{Context, Result};
use rustix::process::{kill_process_group, Pid, Signal};
use tokio::process::Child;
/// Kill the command's helpers and hooks as well when its future is dropped.
pub(crate) struct ProcessGroup(Option<Pid>);

impl ProcessGroup {
    pub(crate) fn new(child: &Child) -> Result<Self> {
        let pid = child
            .id()
            .and_then(|id| Pid::from_raw(id as i32))
            .context("Command has no valid PID")?;
        Ok(Self(Some(pid)))
    }

    pub(crate) fn finished(&mut self) {
        self.0 = None;
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
}
