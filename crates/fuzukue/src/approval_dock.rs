//! The selected workspace's opt-in approval queue and its controls above the composer.

use std::collections::{HashMap, HashSet};

use fuzukue_i18n::Locale;
use fuzukue_proto::{
    ApprovalDecision, ApprovalGrantScope, ApprovalRisk, ApprovalState, ApprovalSummary,
    ApprovalUnattended, ClientMsg, NotificationKind,
};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::{
    point, prelude::*, px, Context, FocusHandle, Focusable as _, ScrollHandle, Window,
};
use serde_json::Value;

use crate::Workbench;

const ALLOW: ApprovalDecision = ApprovalDecision::Grant { scope: ApprovalGrantScope::Once };
const DENY: ApprovalDecision = ApprovalDecision::Deny;

#[derive(Default)]
pub(super) struct ApprovalDock {
    pub(super) available: bool,
    next_request: u64,
    fetching: Option<u64>,
    ready: bool,
    queue_error: Option<String>,
    // The server supplies registration order, including ties in created_at.
    pending: Vec<ApprovalSummary>,
    resolved: HashMap<(String, String), (ApprovalState, i64)>,
    collapsed: bool,
    detail: Option<String>,
    /// Live approvals whose full summary is expanded.
    live_details: HashSet<String>,
    selected: HashSet<String>,
    review: Option<Review>,
    submitted: Option<Submission>,
    feedback: HashMap<String, Feedback>,
    scroll: ScrollHandle,
    focus: HashMap<(String, &'static str), FocusHandle>,
    last_focus: Option<FocusHandle>,
    shortcut: shortcut::Shortcut,
}

struct Review {
    decision: ApprovalDecision,
    requests: Vec<ApprovalSummary>,
}

struct Submission {
    thread: String,
    outstanding: HashSet<u64>,
    feedback: Feedback,
}

#[derive(Default)]
struct Feedback {
    applied: usize,
    conflicts: usize,
    errors: Vec<String>,
    interrupted: usize,
    bulk: bool,
}

impl ApprovalDock {
    fn request(&mut self) -> u64 {
        self.next_request += 1;
        self.next_request
    }

    pub(super) fn ready(&self) -> bool {
        self.ready
    }

    pub(super) fn clear_controls(&mut self) {
        self.collapsed = false;
        self.detail = None;
        self.selected.clear();
        self.review = None;
        self.scroll = ScrollHandle::new();
        self.focus.clear();
        self.last_focus = None;
    }

    pub(super) fn disconnect(&mut self) {
        self.available = false;
        self.ready = false;
        self.fetching = None;
        self.queue_error = None;
        self.pending.clear();
        self.review = None;
        self.detail = None;
        self.selected.clear();
        self.shortcut.disconnect();
        self.interrupt_submission();
    }

    fn interrupt_submission(&mut self) {
        if let Some(mut submission) = self.submitted.take() {
            submission.feedback.interrupted += submission.outstanding.len();
            self.feedback.insert(submission.thread, submission.feedback);
        }
    }

    pub(super) fn snapshot(&mut self, request: u64, result: Result<Vec<ApprovalSummary>, String>) {
        if self.fetching != Some(request) {
            return;
        }
        self.fetching = None;
        match result {
            Ok(items) => {
                self.pending = items.into_iter().filter(|item| item.state == ApprovalState::Pending).collect();
                self.ready = true;
            }
            Err(error) => self.queue_error = Some(error),
        }
    }

    fn thread<'a, 'b>(&'a self, thread: &'b str) -> impl Iterator<Item = &'a ApprovalSummary> + use<'a, 'b> {
        self.pending.iter().filter(move |item| item.owner.thread == thread)
    }

    fn groups(&self, thread: &str) -> Vec<Vec<&ApprovalSummary>> {
        let mut jobs = HashMap::new();
        let mut groups = Vec::<Vec<_>>::new();
        for item in self.thread(thread) {
            let index = *jobs.entry(&item.owner.job).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[index].push(item);
        }
        groups
    }

    fn pending_change(&mut self, approval: ApprovalSummary) -> bool {
        if let Some(previous) = self.pending.iter_mut().find(|item| item.approval_id == approval.approval_id) {
            if approval.updated_at > previous.updated_at {
                *previous = approval;
            }
            return false;
        }
        self.pending.push(approval);
        true
    }

    fn resolve(&mut self, approval: ApprovalSummary) -> bool {
        let id = &approval.approval_id;
        self.pending.retain(|item| &item.approval_id != id);
        self.selected.remove(id);
        self.focus.retain(|(key, _), _| key != id);
        if self.detail.as_ref() == Some(id) {
            self.detail = None;
        }
        let key = (approval.workspace, approval.approval_id);
        if self.resolved.get(&key).is_some_and(|&(state, updated_at)| {
            state == approval.state || updated_at > approval.updated_at
        }) {
            return false;
        }
        self.resolved.insert(key, (approval.state, approval.updated_at));
        true
    }

    fn selected_requests(&self, thread: &str) -> Vec<&ApprovalSummary> {
        self.thread(thread)
            .filter(|item| self.selected.contains(&item.approval_id))
            .collect()
    }

    fn decision_candidates(&self, thread: &str, reviewed: &[ApprovalSummary]) -> Vec<String> {
        self.thread(thread)
            .filter(|current| reviewed.iter().any(|item| {
                item.approval_id == current.approval_id && item.action == current.action && same_batch(item, current)
            }))
            .map(|item| item.approval_id.clone())
            .collect()
    }
}

fn same_batch(first: &ApprovalSummary, second: &ApprovalSummary) -> bool {
    [first, second].iter().all(|item| {
        item.risk != ApprovalRisk::High && item.unattended != ApprovalUnattended::NeverUnattended
    }) && first.workspace == second.workspace
        && first.owner.thread == second.owner.thread
        && first.action.tool == second.action.tool
        && first.action.scope == second.action.scope
}

fn risk_label(risk: ApprovalRisk, locale: Locale) -> &'static str {
    locale.text(match risk {
        ApprovalRisk::Low => "approval-dock-risk-low",
        ApprovalRisk::Mid => "approval-dock-risk-mid",
        ApprovalRisk::High => "approval-dock-risk-high",
    })
}

fn decision_label(decision: ApprovalDecision) -> &'static str {
    if decision == ALLOW {
        tr!("approval-dock-allow")
    } else {
        tr!("approval-dock-deny")
    }
}

fn json(value: &Value) -> String {
    value.as_str().map(str::to_owned).unwrap_or_else(|| value.to_string())
}

/// The readable parts of a deferred patch integration, shown in place of its raw arguments.
struct IntegrateCard {
    explanation: &'static str,
    privacy: Option<String>,
    workspace: String,
    /// The branch or detached HEAD the request was made on.
    checkout: Option<String>,
    files: Vec<String>,
    flagged: Vec<String>,
    /// Flagged lines beyond the ones the server lists.
    unlisted: usize,
    patch: String,
    head: String,
}

fn integrate_card(item: &ApprovalSummary) -> Option<IntegrateCard> {
    if item.action.tool != "git_integrate_patch" {
        return None;
    }
    let args = &item.action.args;
    let strings = |key: &str| -> Option<Vec<String>> {
        args.get(key)?.as_array()?.iter().map(|value| value.as_str().map(str::to_owned)).collect()
    };
    let short = |key: &str| {
        args.get(key).and_then(Value::as_str).unwrap_or_default().chars().take(12).collect::<String>()
    };
    let text = |key: &str| args.get(key).and_then(Value::as_str);
    let checkout = match text("branch") {
        Some(branch) => Some(tr!("approval-dock-branch", branch = branch)),
        None => text("detached_head").map(|_| {
            let head = short("detached_head");
            tr!("approval-dock-detached-head", head = head.as_str())
        }),
    };
    let files = strings("paths")?;
    let flagged = strings("locations").unwrap_or_default();
    let count = args.get("privacy_findings").and_then(Value::as_u64).unwrap_or_default() as usize;
    Some(IntegrateCard {
        explanation: tr!("approval-dock-integrate-explanation"),
        privacy: (count > 0).then(|| tr!("approval-dock-integrate-privacy", count = count)),
        workspace: item.action.scope.get("workspace").and_then(Value::as_str).unwrap_or_default().to_owned(),
        unlisted: count.saturating_sub(flagged.len()),
        checkout,
        files,
        flagged,
        patch: short("patch_sha256"),
        head: short("head"),
    })
}

fn target(item: &ApprovalSummary) -> String {
    if let Some(card) = integrate_card(item) {
        if let [first, rest @ ..] = card.files.as_slice() {
            return if rest.is_empty() {
                first.clone()
            } else {
                tr!("approval-dock-target-more", path = first.as_str(), count = rest.len())
            };
        }
    }
    let keys = ["target", "paths", "path", "destination", "url", "repo", "cwd"];
    [&item.action.args, &item.action.scope]
        .into_iter()
        .find_map(|value| {
            keys.iter().find_map(|key| value.get(key).filter(|value| !value.is_null()))
        })
        .map(json)
        .unwrap_or_else(|| tr!("approval-dock-no-target").to_owned())
}

fn expiry(item: &ApprovalSummary) -> String {
    let Some(deadline) = item.deadline() else {
        return tr!("approval-dock-no-deadline").to_owned();
    };
    chrono::DateTime::from_timestamp_millis(deadline)
        .map(|time| time.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M %Z").to_string())
        .unwrap_or_else(|| deadline.to_string())
}

/// A readable title for tools that have one. Other tools show their name.
pub(super) fn tool_title(tool: &str) -> String {
    match tool {
        "git_integrate_patch" => tr!("approval-dock-tool-integrate").to_owned(),
        _ => tool.to_owned(),
    }
}

impl Workbench {
    pub(super) fn refresh_approvals(&mut self) {
        if !self.approvals.available || self.workspaces.active.is_none() {
            return;
        }
        self.approvals.interrupt_submission();
        self.approvals.ready = false;
        self.approvals.pending.clear();
        self.approvals.queue_error = None;
        let request = self.approvals.request();
        if self.out.send(ClientMsg::ListPendingApprovals { request }).is_ok() {
            self.approvals.fetching = Some(request);
        } else {
            self.approvals.fetching = None;
            self.approvals.queue_error = Some(tr!("approval-dock-fetch-error").to_owned());
        }
    }

    pub(super) fn approval_snapshot(&mut self, request: u64, result: Result<Vec<ApprovalSummary>, String>) {
        if self.protocol < fuzukue_proto::SIDEBAR_ATTENTION_PROTOCOL && self.approvals.fetching == Some(request) {
            if let Ok(items) = &result {
                for approval in items.iter().filter(|item| item.state == ApprovalState::Pending) {
                    self.legacy_sidebar_input(&approval.owner.thread, Some(approval.created_at));
                }
            }
        }
        self.approvals.snapshot(request, result);
    }

    pub(super) fn approval_changed(
        &mut self, approval: ApprovalSummary, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if !self.approvals.ready || self.workspaces.active.as_ref() != Some(&approval.workspace) {
            return;
        }
        let thread = approval.owner.thread.clone();
        if approval.state == ApprovalState::Pending {
            let workspace = approval.workspace.clone();
            let created_at = approval.created_at;
            if self.approvals.pending_change(approval) {
                self.legacy_sidebar_input(&thread, Some(created_at));
                self.notify_thread(workspace, thread, NotificationKind::Approval, None, window, cx);
            }
            return;
        }
        if let Some(receipt) = approval.receipt() {
            if let Some(chat) = self.chats.get_mut(&thread) {
                chat.record_approval_receipt(receipt, cx);
            }
        }
        let focused_action = self.approvals.focus.iter().find_map(|((id, action), handle)| {
            handle.is_focused(window).then_some((id == &approval.approval_id, *action))
        });
        self.approvals.resolve(approval);
        let count = self.approval_count(&self.active);
        if !window.has_active_dialog(cx) && focused_action.is_some_and(|(removed, action)| {
            removed || count == 0 && action == "toggle"
        }) {
            let target = if self.approvals.review.is_some() {
                self.approval_focus("", "back", cx)
            } else if count > 0 {
                self.approval_focus("", "toggle", cx)
            } else {
                self.input.read(cx).focus_handle(cx)
            };
            target.focus(window, cx);
        }
    }

    pub(super) fn approval_result(
        &mut self, request: u64, result: Result<ApprovalSummary, String>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(submission) = self.approvals.submitted.as_mut() else { return };
        if !submission.outstanding.remove(&request) {
            return;
        }
        match &result {
            Ok(_) => submission.feedback.applied += 1,
            Err(error) if error == "approval request has already been decided or consumed" => {
                submission.feedback.conflicts += 1;
            }
            Err(error) => submission.feedback.errors.push(error.clone()),
        }
        if submission.outstanding.is_empty() {
            let submission = self.approvals.submitted.take().unwrap();
            self.approvals.feedback.insert(submission.thread, submission.feedback);
        }
        if let Ok(approval) = result {
            self.approval_changed(approval, window, cx);
        }
    }

    fn can_decide(&self) -> bool {
        self.approvals.ready && self.approvals.submitted.is_none() && !self.workspaces.pending
    }

    fn submit_approvals(&mut self, ids: Vec<String>, decision: ApprovalDecision, mut feedback: Feedback) {
        if !self.can_decide() {
            return;
        }
        let thread = self.active.clone();
        self.approvals.feedback.remove(&thread);
        let mut outstanding = HashSet::new();
        for approval_id in ids {
            let request = self.approvals.request();
            let message = ClientMsg::DecideApproval { request, approval_id, decision, reason: None };
            if self.out.send(message).is_ok() {
                outstanding.insert(request);
            } else {
                feedback.interrupted += 1;
            }
        }
        if outstanding.is_empty() {
            self.approvals.feedback.insert(thread, feedback);
        } else {
            self.approvals.submitted = Some(Submission { thread, outstanding, feedback });
        }
    }

    fn toggle_selection(&mut self, id: &str) {
        if self.approvals.selected.remove(id) {
            return;
        }
        let Some(item) = self.approvals.thread(&self.active).find(|item| item.approval_id == id) else { return };
        if same_batch(item, item) && self.approvals.selected_requests(&self.active)
            .iter().all(|selected| same_batch(selected, item))
        {
            self.approvals.selected.insert(id.to_owned());
        }
    }

    fn review_batch(&mut self, decision: ApprovalDecision, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.approvals.selected_requests(&self.active);
        let [first, _, ..] = selected.as_slice() else { return };
        if !self.can_decide() || !selected.iter().all(|item| same_batch(first, item)) {
            return;
        }
        self.approvals.review = Some(Review {
            requests: selected.into_iter().cloned().collect(),
            decision,
        });
        self.approvals.scroll.set_offset(point(px(0.), px(0.)));
        let focus = self.approval_focus("", "back", cx);
        window.defer(cx, move |window, cx| focus.focus(window, cx));
    }

    fn cancel_batch(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(review) = self.approvals.review.take() else { return false };
        if self.approvals.selected_requests(&self.active).len() >= 2 {
            let button = if review.decision == ALLOW { "bulk-allow" } else { "bulk-deny" };
            self.focus_dock_button(button, window, cx);
        } else {
            self.focus_dock_button("toggle", window, cx);
        }
        true
    }

    fn focus_dock_button(&mut self, button: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let focus = if self.approval_count(&self.active) > 0 {
            self.approval_focus("", button, cx)
        } else {
            self.input.read(cx).focus_handle(cx)
        };
        window.defer(cx, move |window, cx| focus.focus(window, cx));
    }

    fn confirm_batch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_decide() {
            return;
        }
        if let Some(review) = self.approvals.review.take() {
            let ids = self.approvals.decision_candidates(&self.active, &review.requests);
            let feedback = Feedback { bulk: true, conflicts: review.requests.len() - ids.len(), ..Feedback::default() };
            self.approvals.selected.clear();
            self.submit_approvals(ids, review.decision, feedback);
            self.focus_dock_button("toggle", window, cx);
        }
    }

    /// Queue requests plus live approvals of the thread, as shown in its dock.
    pub(super) fn approval_count(&self, thread: &str) -> usize {
        self.approvals.thread(thread).count()
            + self.chats.get(thread).map_or(0, |chat| chat.pending_live_approvals().len())
    }

    pub(super) fn reveal_approval_dock(&mut self) {
        self.approvals.collapsed = false;
    }

    fn approval_focus(&mut self, id: &str, button: &'static str, cx: &mut Context<Self>) -> FocusHandle {
        self.approvals.focus.entry((id.to_owned(), button)).or_insert_with(|| cx.focus_handle().tab_stop(true)).clone()
    }
}

mod shortcut;
mod view;
#[cfg(all(target_os = "linux", feature = "headless-shot"))]
mod shot_fixture;
#[cfg(test)]
mod tests;
