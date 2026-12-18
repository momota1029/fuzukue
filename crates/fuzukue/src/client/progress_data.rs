use std::collections::HashMap;

#[derive(Default)]
pub(super) struct JobProgress {
    pub(super) title: Option<String>,
    pub(super) model: Option<String>,
    pub(super) estimate: Option<(u64, u64)>,
    pub(super) milestone: Option<String>,
    // The original chat row is the source of both the report and its evidence.
    pub(super) outcome_row: Option<usize>,
    pub(super) reported_milestone: Option<String>,
    pub(super) activity: Option<String>,
    pub(super) tools: Vec<String>,
    active_tools: Vec<(Option<String>, String)>,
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

    pub(super) fn tool(&mut self, id: Option<String>, name: String) {
        self.active_tools.push((id, name.clone()));
        self.activity = Some(name.clone());
        self.tools.push(name);
    }

    pub(super) fn finish_tool(&mut self, id: Option<&str>) {
        if let Some(index) = self.active_tools.iter().rposition(|(active, _)| active.as_deref() == id) {
            self.active_tools.remove(index);
            self.activity = self.active_tools.last().map(|(_, name)| name.clone());
        }
    }
}
