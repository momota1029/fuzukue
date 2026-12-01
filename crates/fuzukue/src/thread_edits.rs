use std::{borrow::Cow, collections::{BTreeMap, HashMap}, time::{Duration, Instant}};

use fuzukue_proto::{ClientMsg, SidebarRow, ThreadEdit, ThreadView};
use gpui_kit::{div, prelude::*, Context};
use gpui_kit::base::Disableable as _;
use gpui_kit::component::{button::Button, h_flex, v_flex, ActiveTheme as _, Sizable as _};

use crate::Workbench;

const SHOW_PENDING_AFTER: Duration = Duration::from_millis(350);

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
enum Field { Closed, Title, Pinned, Archived }

impl Field {
    fn of(edit: &ThreadEdit) -> Self {
        match edit {
            ThreadEdit::Closed(_) => Self::Closed,
            ThreadEdit::Title(_) => Self::Title,
            ThreadEdit::Pinned(_) => Self::Pinned,
            ThreadEdit::Archived(_) => Self::Archived,
        }
    }

    fn value(self, thread: &ThreadView) -> Option<ThreadEdit> {
        Some(match self {
            Self::Closed => return None,
            Self::Title => ThreadEdit::Title(thread.title.clone()),
            Self::Pinned => ThreadEdit::Pinned(thread.pinned),
            Self::Archived => ThreadEdit::Archived(thread.archived),
        })
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
struct Target {
    workspace: String,
    id: String,
    field: Field,
}

impl Target {
    fn new(workspace: &str, id: &str, field: Field) -> Self {
        Self { workspace: workspace.into(), id: id.into(), field }
    }
}

enum Phase {
    Sending,
    Confirmed(u64),
    ConfirmedBeforeReconnect,
    Rejected(String),
    Unknown,
}

struct Pending {
    operation: u64,
    expected: ThreadEdit,
    desired: ThreadEdit,
    next: Option<ThreadEdit>,
    since: Instant,
    phase: Phase,
}

impl Pending {
    fn visible(&self) -> &ThreadEdit {
        self.next.as_ref().unwrap_or(&self.desired)
    }

    fn ready(&self, revision: Option<u64>) -> bool {
        // The reply and the authoritative sidebar snapshot can arrive in either order.
        match &self.phase {
            Phase::Sending => false,
            Phase::Confirmed(required) => revision.is_some_and(|seen| seen >= *required),
            Phase::Rejected(_) => true,
            Phase::Unknown | Phase::ConfirmedBeforeReconnect => revision.is_some(),
        }
    }
}

enum Outcome {
    Done,
    Send(ThreadEdit, ThreadEdit),
    Failed(ThreadEdit, String),
}

fn normalized_title(title: &str) -> String {
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn matches_value(actual: &ThreadEdit, desired: &ThreadEdit) -> bool {
    match (actual, desired) {
        (ThreadEdit::Title(actual), ThreadEdit::Title(desired)) => *actual == normalized_title(desired),
        _ => actual == desired,
    }
}

fn settle(pending: Pending, actual: Option<ThreadEdit>) -> Outcome {
    let desired = pending.next.as_ref().unwrap_or(&pending.desired);
    match (&pending.phase, pending.next.as_ref(), actual) {
        (Phase::Rejected(reason), None, _) => Outcome::Failed(pending.desired, reason.clone()),
        (_, _, Some(actual)) if matches_value(&actual, desired) => Outcome::Done,
        (Phase::Confirmed(_) | Phase::ConfirmedBeforeReconnect, None, _) => Outcome::Done,
        (Phase::Confirmed(_), Some(next), Some(actual)) if matches_value(&actual, &pending.desired) =>
            Outcome::Send(actual, next.clone()),
        (Phase::Rejected(_), Some(next), Some(actual)) if actual == pending.expected =>
            Outcome::Send(actual, next.clone()),
        // A differing reconnect snapshot can be a conflicting edit. Keep the input
        // for an explicit retry against the new base.
        (Phase::Unknown, _, _) =>
            Outcome::Failed(desired.clone(), tr!("sidebar-thread-edit-unknown").into()),
        (Phase::Rejected(reason), _, _) =>
            Outcome::Failed(desired.clone(), reason.clone()),
        _ => Outcome::Failed(desired.clone(), tr!("sidebar-thread-edit-conflict").into()),
    }
}

#[derive(Default)]
pub(super) struct ThreadEdits {
    connection: Option<String>,
    negotiated: bool,
    next_operation: u64,
    pending: HashMap<Target, Pending>,
    failures: BTreeMap<Target, (ThreadEdit, String)>,
    rows_revision: Option<u64>,
    thread_revisions: HashMap<String, u64>,
}

impl ThreadEdits {
    pub(super) fn set_connection(&mut self, connection: Option<String>) {
        self.negotiated = connection.is_some();
        self.connection = connection;
    }

    pub(super) fn disconnected(&mut self) {
        self.connection = None;
        self.rows_revision = None;
        self.thread_revisions.clear();
        for pending in self.pending.values_mut() {
            pending.phase = match pending.phase {
                Phase::Sending | Phase::Unknown => Phase::Unknown,
                Phase::Confirmed(_) | Phase::ConfirmedBeforeReconnect => Phase::ConfirmedBeforeReconnect,
                Phase::Rejected(_) => unreachable!("Rejections are settled immediately"),
            };
        }
    }

    pub(super) fn accept_rows(&mut self, revision: u64) -> bool {
        accept_revision(&mut self.rows_revision, revision)
    }

    pub(super) fn accept_threads(&mut self, workspace: &str, revision: u64) -> bool {
        let mut current = self.thread_revisions.get(workspace).copied();
        if !accept_revision(&mut current, revision) {
            return false;
        }
        self.thread_revisions.insert(workspace.into(), revision);
        true
    }

    fn revision(&self, target: &Target) -> Option<u64> {
        if target.field == Field::Closed {
            self.rows_revision
        } else {
            self.thread_revisions.get(&target.workspace).copied()
        }
    }

    pub(super) fn watches(&self, workspace: &str) -> bool {
        self.pending.keys().any(|key| key.workspace == workspace && key.field != Field::Closed)
    }

    pub(super) fn watched_workspaces(&self) -> impl Iterator<Item = &str> {
        self.pending.keys().filter(|key| key.field != Field::Closed).map(|key| key.workspace.as_str())
    }

    pub(super) fn slow(&self) -> Option<&'static str> {
        let slow = |pending: &&Pending| pending.since.elapsed() >= SHOW_PENDING_AFTER;
        let mut pending = self.pending.values().filter(slow).peekable();
        pending.peek()?;
        Some(if pending.any(|pending| matches!(pending.phase, Phase::Unknown | Phase::ConfirmedBeforeReconnect)) {
            tr!("sidebar-thread-edit-checking")
        } else {
            tr!("sidebar-thread-edit-saving")
        })
    }

    pub(super) fn closed(&self, workspace: &str, id: &str) -> Option<bool> {
        let (_, pending) = self.pending.iter().find(|(target, _)| {
            target.field == Field::Closed && target.workspace == workspace && target.id == id
        })?;
        match pending.visible() {
            ThreadEdit::Closed(closed) => Some(*closed),
            _ => None,
        }
    }

    pub(super) fn draft(&self, workspace: &str, id: &str) -> Option<&str> {
        match self.failures.get(&Target::new(workspace, id, Field::Title))? {
            (ThreadEdit::Title(title), _) => Some(title),
            _ => None,
        }
    }

    pub(super) fn visible_thread<'a>(&self, workspace: Option<&str>, thread: &'a ThreadView) -> Cow<'a, ThreadView> {
        let mut view = Cow::Borrowed(thread);
        if let Some(workspace) = workspace {
            for (target, pending) in &self.pending {
                if target.workspace != workspace || target.id != thread.id {
                    continue;
                }
                match pending.visible() {
                    ThreadEdit::Title(title) => {
                        view.to_mut().title = normalized_title(title);
                        view.to_mut().untitled = false;
                    }
                    ThreadEdit::Pinned(pinned) => view.to_mut().pinned = *pinned,
                    ThreadEdit::Archived(archived) => view.to_mut().archived = *archived,
                    ThreadEdit::Closed(_) => {}
                }
            }
        }
        view
    }
}

fn accept_revision(current: &mut Option<u64>, revision: u64) -> bool {
    if current.is_some_and(|seen| revision < seen) { return false; }
    *current = Some(revision);
    true
}

impl Workbench {
    fn confirmed_thread_edit(&self, target: &Target) -> Option<ThreadEdit> {
        if target.field == Field::Closed {
            return self.syncs_sidebar_rows().then(|| ThreadEdit::Closed(
                self.server_sidebar_rows(Some(&target.workspace)).is_some_and(|rows| rows.threads.contains(&target.id)),
            ));
        }
        target.field.value(self.confirmed_thread(target)?)
    }

    fn confirmed_thread(&self, target: &Target) -> Option<&ThreadView> {
        let threads = if self.workspaces.active.as_ref() == Some(&target.workspace) {
            &self.threads
        } else {
            &self.workspaces.sidebar_listings.get(&target.workspace)?.threads
        };
        threads.iter().find(|thread| thread.id == target.id)
    }

    pub(super) fn edit_thread(&mut self, background: Option<&str>, id: &str, desired: ThreadEdit, cx: &mut Context<Self>) {
        let workspace = background.or(self.workspaces.active.as_deref()).unwrap_or_default();
        let target = Target::new(workspace, id, Field::of(&desired));
        if let Some(pending) = self.thread_edits.pending.get_mut(&target) {
            pending.next = (pending.desired != desired).then_some(desired);
            cx.notify();
        } else if self.thread_edits.connection.is_some() {
            if let Some(expected) = self.confirmed_thread_edit(&target) {
                self.send_thread_edit(target, expected, desired, cx);
            } else {
                self.thread_edit_failed(target, desired, tr!("sidebar-thread-edit-unavailable").into());
                cx.notify();
            }
        } else if self.thread_edits.negotiated {
            self.thread_edit_failed(target, desired, tr!("sidebar-thread-edit-unavailable").into());
            cx.notify();
        } else if !target.workspace.is_empty() || target.field != Field::Closed {
            let id = target.id.clone();
            let command = match desired {
                ThreadEdit::Closed(closed) => ClientMsg::SetSidebarRows {
                    id: target.workspace.clone(), rows: vec![SidebarRow::Thread(id)], closed,
                },
                ThreadEdit::Title(title) => ClientMsg::RenameThread { id, title: title.trim().into() },
                ThreadEdit::Pinned(pinned) => ClientMsg::PinThread { id, pinned },
                ThreadEdit::Archived(archived) => ClientMsg::ArchiveThread { id, archived },
            };
            if self.out.send(command).is_ok() {
                self.thread_edits.failures.remove(&target);
            }
        }
    }

    pub(super) fn negotiated_thread_edits(&self) -> bool {
        self.thread_edits.negotiated
    }

    fn send_thread_edit(&mut self, target: Target, expected: ThreadEdit, desired: ThreadEdit, cx: &mut Context<Self>) {
        let Some((connection, base_revision)) = self.thread_edits.connection.clone()
            .zip(self.thread_edits.revision(&target).filter(|revision| *revision > 0))
        else {
            self.thread_edit_failed(target, desired, tr!("sidebar-thread-edit-unavailable").into());
            cx.notify();
            return;
        };
        self.thread_edits.next_operation += 1;
        let operation = self.thread_edits.next_operation;
        let request = ClientMsg::EditThread {
            connection, operation, workspace: target.workspace.clone(), id: target.id.clone(),
            base_revision, expected: expected.clone(), desired: desired.clone(),
        };
        if self.out.send(request).is_err() {
            self.thread_edit_failed(target, desired, tr!("sidebar-thread-edit-unknown").into());
        } else {
            self.thread_edits.failures.remove(&target);
            self.thread_edits.pending.insert(target, Pending {
                operation, expected, desired, next: None, since: Instant::now(), phase: Phase::Sending,
            });
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(SHOW_PENDING_AFTER).await;
                let _ = weak.update(cx, |_, cx| cx.notify());
            }).detach();
        }
        cx.notify();
    }

    pub(super) fn thread_edit_result(&mut self, operation: u64, result: Result<u64, String>, cx: &mut Context<Self>) {
        if let Some(pending) = self.thread_edits.pending.values_mut().find(|pending| {
            pending.operation == operation && matches!(pending.phase, Phase::Sending)
        }) {
            pending.phase = match result {
                Ok(revision) => Phase::Confirmed(revision),
                Err(reason) => Phase::Rejected(reason),
            };
            self.reconcile_thread_edits(cx);
        }
    }

    pub(super) fn reconcile_thread_edits(&mut self, cx: &mut Context<Self>) {
        let ready: Vec<_> = self.thread_edits.pending.iter().filter_map(|(key, pending)| {
            pending.ready(self.thread_edits.revision(key)).then(|| key.clone())
        }).collect();
        if ready.is_empty() { return; }
        for key in ready {
            let pending = self.thread_edits.pending.remove(&key).unwrap();
            match settle(pending, self.confirmed_thread_edit(&key)) {
                Outcome::Done => {}
                Outcome::Send(expected, desired) => self.send_thread_edit(key, expected, desired, cx),
                Outcome::Failed(desired, reason) => self.thread_edit_failed(key, desired, reason),
            }
        }
        cx.notify();
    }

    pub(super) fn thread_edit_protocol_changed(&mut self) {
        let unavailable: Vec<_> = self.thread_edits.pending.keys().filter(|target| {
            if target.field == Field::Closed {
                self.protocol < fuzukue_proto::SIDEBAR_ROWS_PROTOCOL
            } else {
                self.protocol < fuzukue_proto::WORKSPACE_SIDEBAR_PROTOCOL
                    && self.workspaces.active.as_deref() != Some(target.workspace.as_str())
            }
        }).cloned().collect();
        for target in unavailable {
            let pending = self.thread_edits.pending.remove(&target).unwrap();
            let desired = pending.next.unwrap_or(pending.desired);
            self.thread_edit_failed(target, desired, tr!("sidebar-thread-edit-unavailable").into());
        }
    }

    fn thread_edit_failed(&mut self, target: Target, desired: ThreadEdit, reason: String) {
        self.thread_edits.failures.insert(target, (desired, reason));
    }

    pub(super) fn thread_edit_failures(&self, cx: &mut Context<Self>) -> Vec<gpui_kit::AnyElement> {
        let theme = cx.theme().clone();
        self.thread_edits.failures.iter().map(|(target, (desired, reason))| {
            let current = self.confirmed_thread_edit(target);
            let workspace = Some(target.workspace.as_str());
            let can_retry = self.thread_edits.connection.is_some()
                && self.thread_edits.revision(target).is_some_and(|revision| revision > 0)
                && current.is_some()
                && !(matches!(desired, ThreadEdit::Archived(true))
                    && self.sidebar_thread_busy(
                        workspace.filter(|id| self.workspaces.active.as_deref() != Some(*id)),
                        &target.id, cx,
                    ));
            let (retry, dismiss) = (target.clone(), target.clone());
            let desired = desired.clone();
            let label = self.confirmed_thread(target)
                .map(crate::thread_title).unwrap_or(&target.id);
            let describe = |edit: &ThreadEdit| match edit {
                ThreadEdit::Title(title) => title.clone(),
                ThreadEdit::Closed(true) => tr!("sidebar-close-thread").into(),
                ThreadEdit::Closed(false) => tr!("sidebar-thread-edit-reopen").into(),
                ThreadEdit::Pinned(true) => tr!("threads-pinned").into(),
                ThreadEdit::Pinned(false) => tr!("threads-unpin").into(),
                ThreadEdit::Archived(true) => tr!("threads-archive").into(),
                ThreadEdit::Archived(false) => tr!("threads-restore-from-archive").into(),
            };
            let details = current.map(|current| tr!("sidebar-thread-edit-values",
                current = describe(&current), desired = describe(&desired)));
            v_flex().id(format!("sidebar-thread-edit-failure-{}-{}-{:?}", target.workspace, target.id, target.field))
                .px_2().py_1().text_xs()
                .child(div().text_color(theme.danger).child(format!("{label} · {reason}")))
                .children(details.map(|details| div().text_color(theme.muted_foreground).child(details)))
                .child(h_flex().gap_2()
                    .child(Button::new("thread-edit-retry").small().label(tr!("sidebar-thread-edit-retry"))
                        .disabled(!can_retry)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.edit_thread(Some(&retry.workspace), &retry.id, desired.clone(), cx);
                        })))
                    .child(Button::new("thread-edit-dismiss").small().label(tr!("sidebar-thread-edit-dismiss"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.thread_edits.failures.remove(&dismiss);
                            cx.notify();
                        }))))
                .into_any_element()
        }).collect()
    }
}
