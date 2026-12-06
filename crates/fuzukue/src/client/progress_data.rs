use std::collections::HashMap;

#[derive(Default)]
pub(super) struct JobProgress {
    pub(super) estimate: Option<(u64, u64)>,
    pub(super) milestone: Option<String>,
    pub(super) activity: Option<String>,
    pub(super) tools: Vec<String>,
    pub(super) commands: Vec<String>,
    pub(super) denied: Vec<String>,
    pub(super) pending: HashMap<String, PendingApproval>,
}

pub(super) struct PendingApproval {
    pub(super) row: usize,
    pub(super) text: String,
}

impl JobProgress {
    pub(super) fn milestone(
        &mut self,
        message: Option<String>,
        step: Option<u64>,
        total: Option<u64>,
    ) {
        self.milestone = message;
        if let (Some(step), Some(total)) = (step, total) {
            self.estimate = (total > 0 && step <= total).then_some((step, total));
        }
    }

    pub(super) fn tool(&mut self, name: String) {
        self.activity = Some(name.clone());
        self.tools.push(name);
    }
}
