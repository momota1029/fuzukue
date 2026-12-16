//! ZnO only. Never feed Dev metadata into the distribution updater.
use super::*;
#[cfg(feature = "dev-relay")]
use fuzukue_server_protocol::enrollment::dev::control::Control;
#[cfg(any(test, feature = "dev-relay"))]
use fuzukue_server_protocol::enrollment::dev::control::Phase;
use fuzukue_server_protocol::enrollment::{
    dev::{
        control::{Hold, Progress},
        Current,
    },
    Id,
};

#[cfg_attr(not(feature = "dev-relay"), allow(dead_code))]
struct Intent {
    ticket: Id,
    base: Current,
    sent: bool,
    started: std::time::Instant,
}

#[cfg(any(test, feature = "dev-relay"))]
impl Intent {
    fn promoted(&self, image: &Current, progress: &Progress) -> bool {
        self.sent
            && progress.completed == Some(self.ticket)
            && self.base.promotion.checked_add(1) == Some(image.promotion)
            && progress.phase == Phase::Idle
    }
}

#[cfg(any(test, feature = "dev-relay"))]
fn ready(progress: &Progress) -> bool {
    progress.detail.is_none() && !progress.work && progress.host == Hold::Clear
}

#[cfg(feature = "dev-relay")]
mod restart;
#[cfg(feature = "dev-relay")]
pub(crate) use restart::{connected, restored, startup};

#[derive(Default)]
pub(crate) struct Notice {
    pub(crate) snapshot: Option<(Current, Progress)>,
    request: Option<Intent>,
    offer: Option<Current>,
    dismissed: Option<Current>,
    busy: bool,
    message: Option<&'static str>,
}

impl Notice {
    pub(crate) fn requested(&self) -> bool {
        self.request.is_some()
    }

    pub(crate) fn can_request(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|(_, p)| p.available())
            && self.request.is_none()
            && !self.busy
    }

    pub(crate) fn request_head(&mut self) {
        if let Some((base, state)) = &self.snapshot {
            if self.can_request() {
                self.request = Some(Intent {
                    ticket: state.ticket,
                    base: base.clone(),
                    sent: false,
                    started: std::time::Instant::now(),
                });
                self.message = None;
                #[cfg(feature = "dev-relay")]
                reconnected();
            }
        }
    }

    // Only fresh, authenticated snapshots are actionable. Keep the dismissal
    // across a disconnect, but not across a new promotion of the same image.
    pub(crate) fn observe(&mut self, running: (&str, &str), current: Option<Current>) -> bool {
        let offer = current.filter(|image| {
            image.validate().is_ok()
                && (image.commit.as_str(), image.sha256.as_str()) != running
                && self.dismissed.as_ref() != Some(image)
        });
        if self.offer == offer {
            return false;
        }
        self.offer = offer;
        if self.offer.is_some() || self.message != Some("dev-client-failed") {
            self.message = None;
        }
        true
    }

    fn dismiss(&mut self) {
        if self.message.take().is_none() {
            self.dismissed = self.offer.take();
        }
    }
}

#[cfg(feature = "dev-relay")]
static RECHECK: std::sync::OnceLock<(smol::channel::Sender<()>, smol::channel::Receiver<()>)> =
    std::sync::OnceLock::new();

#[cfg(feature = "dev-relay")]
pub(crate) fn reconnected() {
    if let Some((wake, _)) = RECHECK.get() {
        let _ = wake.try_send(());
    }
}

#[cfg(feature = "dev-relay")]
pub(super) fn watch(
    address: SocketAddr,
    window: &mut Window,
    cx: &mut Context<Client>,
) -> Task<()> {
    use fuzukue_server_protocol::enrollment::dev::digest;
    let (_, wake) = RECHECK.get_or_init(|| smol::channel::bounded(1));
    cx.spawn_in(window, async move |view, cx| {
        let Ok(hash) = smol::unblock(|| digest(&std::env::current_exe()?)).await else {
            return;
        };
        loop {
            let mut reply = async {
                // Connect first. A final vote is made from fresh UI state and
                // held only on this authenticated, short-lived connection.
                let mut stream = restart::connect(address).await?;
                let request = view.update_in(cx, |client, window, cx| {
                    let hold = client.dev_hold(window, cx);
                    let notice = &mut client.client_update.dev;
                    let Some(request) = notice.request.as_mut() else {
                        return Ok(Some(Control::PollDetails {}));
                    };
                    let Some((_, progress)) = &notice.snapshot else {
                        return Ok(Some(Control::PollDetails {}));
                    };
                    if request.ticket != progress.ticket {
                        return Ok(Some(Control::PollDetails {}));
                    }
                    if !request.sent {
                        if request.started.elapsed() > Duration::from_secs(15) {
                            notice.request = None;
                            notice.message = Some("dev-head-expired");
                            cx.notify();
                            return Ok(Some(Control::PollDetails {}));
                        }
                        request.sent = true;
                        return Ok(Some(Control::Head {
                            ticket: request.ticket,
                        }));
                    }
                    if !matches!(progress.phase, Phase::Waiting | Phase::Confirm) {
                        return Ok(Some(Control::PollDetails {}));
                    }
                    let vote = Control::Check {
                        ticket: request.ticket,
                        challenge: progress.challenge,
                        hold,
                    };
                    if progress.phase == Phase::Confirm && hold == Hold::Clear {
                        // Prevent a keystroke, new window or paste between the
                        // vote and host exit. Only this final round is synchronous.
                        let _guard = restart::reserve_window()?;
                        smol::block_on(restart::control(&mut stream, &vote))?;
                        return Ok::<_, anyhow::Error>(None);
                    }
                    Ok(Some(vote))
                })??;
                if let Some(message) = request {
                    if matches!(message, Control::PollDetails {}) {
                        return restart::poll(address, &mut stream).await;
                    }
                    let result = restart::control(&mut stream, &message).await;
                    if result.is_err() && matches!(message, Control::Check { .. }) {
                        return restart::progress(address).await;
                    }
                    result
                } else {
                    restart::progress(address).await
                }
            }
            .await;
            // Keep votes compatible with older relays. Only request an optional
            // job ID while waiting, and never replace the vote with a poll.
            if let Ok((_, state)) = &mut reply {
                if state.work && (state.phase == Phase::Waiting || state.completed.is_some()) {
                    if let Ok((_, detail)) = restart::poll_jobs(address).await {
                        if detail.ticket == state.ticket && detail.challenge == state.challenge {
                            state.waiting_job = detail.waiting_job;
                        }
                    }
                }
            }
            // Hosts predating the HEAD capability still offer normal updates.
            let current = match &reply {
                Ok((image, _)) => Some(image.clone()),
                Err(_) => restart::current(address).await.ok(),
            };
            let Ok(interval) = view.update_in(cx, |client, window, cx| {
                let running = (install::BUILD_ID, hash.as_str());
                let hold = client.dev_hold(window, cx);
                let notice = &mut client.client_update.dev;
                let changed = notice.observe(running, current);
                let mut snapshot = reply.ok();
                if let Some((_, progress)) = snapshot.as_mut() {
                    if notice.requested() {
                        progress.peer = hold;
                    } else if progress.completed.is_some() {
                        progress.completed = None;
                    }
                }
                let refreshed = notice.snapshot != snapshot;
                notice.snapshot = snapshot;
                let mut apply = false;
                if let Some(request) = &notice.request {
                    if let Some((image, progress)) = &notice.snapshot {
                        if request.promoted(image, progress) {
                            if (image.commit.as_str(), image.sha256.as_str()) == running {
                                notice.request = None;
                                notice.message = Some("dev-head-current");
                            } else if hold == Hold::Clear && ready(progress) && !notice.busy {
                                notice.offer = Some(image.clone());
                                apply = true;
                            }
                        } else if progress.phase == Phase::Local {
                            // A local action won the race with this HEAD request.
                            notice.request = None;
                            notice.message = Some("dev-head-local");
                        } else if request.ticket != progress.ticket
                            || image != &request.base
                            || (request.sent
                                && progress.available()
                                && request.started.elapsed() > Duration::from_secs(15))
                        {
                            notice.request = None;
                            notice.message = Some(
                                progress
                                    .detail
                                    .map(crate::developer::detail_key)
                                    .unwrap_or("dev-head-failed"),
                            );
                        }
                    }
                }
                let active = notice.request.is_some();
                let voting = active
                    && notice.snapshot.as_ref().is_some_and(|(_, state)| {
                        matches!(state.phase, Phase::Waiting | Phase::Confirm)
                    });
                if changed || refreshed || active {
                    cx.notify();
                }
                if apply {
                    client.restart_dev(window, cx);
                }
                if voting {
                    Duration::from_millis(450)
                } else if active {
                    Duration::from_secs(2)
                } else {
                    Duration::from_secs(30)
                }
            }) else {
                return;
            };
            smol::future::race(
                async {
                    let _ = wake.recv().await;
                },
                async {
                    smol::Timer::after(interval).await;
                },
            )
            .await;
        }
    })
}

impl Client {
    pub(crate) fn dev_hold(&self, window: &mut Window, cx: &mut Context<Self>) -> Hold {
        if cx.windows().len() != 1 || window.has_active_dialog(cx) {
            return Hold::Window;
        }
        #[cfg(feature = "dev-relay")]
        if crate::remote_enrollment::configured().is_some() && restart::other_windows() {
            return Hold::Window;
        }
        if self.list_error.is_some() || self.stream_error.is_some() {
            return Hold::Offline;
        }
        if self.tabs.iter().any(|tab| tab.is_saving(cx))
            || self.edit_reviews.values().any(|review| review.busy)
            || self
                .document_commands
                .values()
                .any(|command| command.sending)
            || self
                .drafts
                .values()
                .any(|draft| draft.post.is_some() || draft.action_pending)
        {
            return Hold::Saving;
        }
        if self.pending_compactions != 0
            || self.selected.as_ref().and_then(|id| self.drafts.get(id))
                .is_some_and(|draft| self.compacting(draft))
            || self.transcript.as_ref().is_some_and(|thread| thread.active)
            || self.dev_waiting_job().is_some()
        {
            return Hold::Work;
        }
        if self.restart_protected(window, cx)
            || self.tabs.iter().any(|tab| {
                tab.has_unsaved_changes(cx)
                    || tab
                        .memo
                        .as_ref()
                        .is_some_and(|memo| crate::composing(&memo.input, window, cx))
                    || tab.viewer.as_ref().is_some_and(|viewer| {
                        viewer.update(cx, |viewer, cx| viewer.editing_in_progress(window, cx))
                    })
            })
        {
            return Hold::Draft;
        }
        Hold::Clear
    }

    fn restart_dev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.client_update.dev.busy || self.client_update.dev.offer.is_none() {
            return;
        }
        if self.dev_hold(window, cx) != Hold::Clear {
            self.client_update.dev.message = Some("dev-client-protected");
            cx.notify();
            return;
        }
        #[cfg(feature = "dev-relay")]
        if cfg!(windows) {
            let notice = &mut self.client_update.dev;
            let expected = notice.offer.clone().unwrap();
            notice.busy = true;
            notice.message = None;
            cx.notify();
            let address = self.address;
            let fetch = expected.clone();
            let automatic = notice.request.as_ref().map(|intent| intent.ticket);
            let task = cx.background_spawn(async move {
                smol::unblock(move || restart::prepare(address, fetch)).await
            });
            cx.spawn_in(window, async move |view, cx| {
                let outcome = task.await;
                let fresh = if automatic.is_some() {
                    restart::progress(address).await.ok()
                } else {
                    None
                };
                let _ = view.update_in(cx, |client, window, cx| {
                    // Dropping the unreleased pipe cancels staging on new work.
                    let protected = client.dev_hold(window, cx) != Hold::Clear;
                    let notice = &mut client.client_update.dev;
                    notice.busy = false;
                    if automatic.is_some()
                        && (protected
                            || !fresh.as_ref().is_some_and(|(image, state)| {
                                image == &expected
                                    && ready(state)
                                    && notice.request.as_ref().is_some_and(|intent| {
                                        Some(intent.ticket) == automatic
                                            && intent.promoted(image, state)
                                    })
                            }))
                    {
                        reconnected();
                    } else if notice.offer.as_ref() != Some(&expected) {
                        if notice.offer.is_none() {
                            notice.message = Some("dev-client-failed");
                        }
                        reconnected();
                    } else if protected {
                        notice.message = Some("dev-client-protected");
                    } else {
                        match outcome.and_then(|handoff| handoff.release()) {
                            Ok(()) => cx.quit(),
                            Err(_) => {
                                notice.request = None;
                                notice.message = Some("dev-client-failed");
                                reconnected();
                            }
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(super) fn dev_update_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notice = &self.client_update.dev;
        if self.client_update.error.is_some()
            || (self.main_menu_open
                && self.main_menu_group == Some(crate::title_bar::MenuGroup::Developer))
        {
            return None;
        }
        if !notice.busy {
            if let Some(progress) = self.dev_progress_notice(cx) {
                return Some(progress);
            }
        }
        if notice.offer.is_none() && notice.message.is_none() && !notice.busy {
            return None;
        }
        let rollback = notice.offer.as_ref().is_some_and(|image| image.rollback);
        let title = self.locale.text(if notice.busy {
            "fuzukue-client-update-downloading"
        } else if matches!(notice.message, Some("dev-head-current" | "dev-head-local")) {
            "dev-title"
        } else if notice.message == Some("dev-client-protected") {
            "fuzukue-client-update-deferred-title"
        } else if notice.message.is_some() {
            "fuzukue-client-update-error"
        } else if rollback {
            "dev-client-rollback"
        } else {
            "dev-client-available"
        });
        let detail = if let Some(key) = notice.message {
            Some(self.locale.text(key).into())
        } else {
            notice.offer.as_ref().map(|image| {
                let mut args = fuzukue_i18n::FluentArgs::new();
                args.set("commit", image.commit[..12].to_owned());
                args.set("hash", image.sha256[..12].to_owned());
                self.locale.format("dev-client-version", &args)
            })
        };
        let controls = h_flex().justify_end().gap_2().when(!notice.busy, |row| {
            row.child(
                touch_button("dev-update-dismiss")
                    .label(self.locale.text("fuzukue-client-update-dismiss"))
                    .on_click(cx.listener(|client, _, _, cx| {
                        client.client_update.dev.dismiss();
                        cx.notify();
                    })),
            )
            .when(notice.message.is_none(), |row| {
                row.child(
                    touch_button("dev-update-apply")
                        .primary()
                        .label(self.locale.text(if rollback {
                            "dev-client-switch"
                        } else {
                            "fuzukue-client-update-apply"
                        }))
                        .on_click(
                            cx.listener(|client, _, window, cx| client.restart_dev(window, cx)),
                        ),
                )
            })
        });
        Some(popup(title, detail, controls, cx).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_update_auto_switch_requires_requested_promotion_and_both_idle() {
        let base = Current {
            commit: "a".repeat(40),
            sha256: "1".repeat(64),
            size: 10,
            promotion: 5,
            rollback: false,
        };
        let mut state = Progress {
            ticket: [8; 16],
            challenge: [4; 16],
            completed: None,
            phase: Phase::Idle,
            detail: None,
            peer: Hold::Offline,
            host: Hold::Offline,
            work: true,
            waiting_job: None,
            commit: None,
            compiled: 0,
            errors: 0,
            log: vec![],
        };
        let mut notice = Notice::default();
        notice.request_head();
        assert!(!notice.requested());
        notice.snapshot = Some((base.clone(), state.clone()));
        notice.request_head();
        assert!(!notice.can_request());
        let mut image = base.clone();
        image.promotion += 1;
        let intent = notice.request.as_mut().unwrap();
        state.completed = Some(intent.ticket);
        assert!(!intent.promoted(&image, &state));
        intent.sent = true;
        assert!(intent.promoted(&image, &state));
        assert!(!intent.promoted(&base, &state));
        assert!(!ready(&state));
        state.host = Hold::Clear;
        assert!(!ready(&state));
        state.work = false;
        assert!(ready(&state));
        state.detail = Some(fuzukue_server_protocol::enrollment::dev::control::Detail::IdentityRetry);
        assert!(!ready(&state));
        state.detail = None;
        state.host = Hold::Saving;
        assert!(!ready(&state));
        state.phase = Phase::Waiting;
        assert!(!intent.promoted(&image, &state));
        state.phase = Phase::Idle;
        state.completed = Some([9; 16]);
        assert!(!intent.promoted(&image, &state));
    }

    #[cfg(feature = "dev-relay")]
    #[test]
    fn dev_update_reconnections_coalesce_while_a_check_is_pending() {
        let (_, wake) = RECHECK.get_or_init(|| smol::channel::bounded(1));
        reconnected();
        reconnected();
        assert!(wake.try_recv().is_ok());
        assert!(wake.try_recv().is_err());
        reconnected();
        assert!(wake.try_recv().is_ok());
    }

    #[test]
    fn dev_update_reconnect_skips_missed_builds_deduplicates_and_marks_rollback() {
        let commit = "a".repeat(40);
        let hash = "1".repeat(64);
        let running = (commit.as_str(), hash.as_str());
        let mut state = Notice::default();
        let mut image = Current {
            commit: commit.clone(),
            sha256: hash.clone(),
            size: 11,
            promotion: 1,
            rollback: false,
        };
        assert!(!state.observe(running, None));
        assert!(!state.observe(running, Some(image.clone())));
        image.sha256 = "2".repeat(64); // same commit, different build
        image.promotion = 4;
        assert!(state.observe(running, Some(image.clone())));
        assert!(!state.observe(running, Some(image.clone())));
        assert!(state.observe(running, None));
        assert!(state.offer.is_none());
        assert!(state.observe(running, Some(image.clone())));
        state.dismiss();
        assert!(!state.observe(running, None));
        assert!(!state.observe(running, Some(image.clone())));
        image.promotion = 7;
        image.rollback = true;
        image.commit.replace_range(39.., "b"); // identical display prefix
        assert!(state.observe(running, Some(image)));
        assert!(state.offer.unwrap().rollback);
    }
}
