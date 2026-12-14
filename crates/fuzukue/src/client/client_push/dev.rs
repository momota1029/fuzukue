//! ZnO only. Never feed Dev metadata into the distribution updater.
use super::*;
use fuzukue_server_protocol::enrollment::dev::Current;

#[cfg(feature = "dev-relay")]
mod restart;
#[cfg(feature = "dev-relay")]
pub(crate) use restart::{connected, restored, startup};

#[derive(Default)]
pub(crate) struct Notice {
    offer: Option<Current>,
    dismissed: Option<Current>,
    busy: bool,
    message: Option<&'static str>,
}

impl Notice {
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
            // Do not wait for an edge. The first query also covers an offline
            // startup, and the timer covers missed or pooled reconnections.
            let snapshot = restart::current(address).await.ok();
            if view
                .update_in(cx, |client, _, cx| {
                    if client
                        .client_update
                        .dev
                        .observe((install::BUILD_ID, &hash), snapshot)
                    {
                        cx.notify();
                    }
                })
                .is_err()
            {
                return;
            }
            smol::Timer::after(Duration::from_secs(2)).await;
            smol::future::race(
                async {
                    let _ = wake.recv().await;
                },
                async {
                    smol::Timer::after(Duration::from_secs(28)).await;
                },
            )
            .await;
        }
    })
}

impl Client {
    fn dev_restart_protected(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.restart_protected(window, cx)
            || self.tabs.iter().any(|tab| {
                tab.memo
                    .as_ref()
                    .is_some_and(|memo| crate::composing(&memo.input, window, cx))
                    || tab.viewer.as_ref().is_some_and(|viewer| {
                        viewer.update(cx, |viewer, cx| viewer.editing_in_progress(window, cx))
                    })
            })
    }

    fn restart_dev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.client_update.dev.busy || self.client_update.dev.offer.is_none() {
            return;
        }
        if self.dev_restart_protected(window, cx) {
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
            let task = cx.background_spawn(async move {
                smol::unblock(move || restart::prepare(address, fetch)).await
            });
            cx.spawn_in(window, async move |view, cx| {
                let outcome = task.await;
                let _ = view.update_in(cx, |client, window, cx| {
                    // The user can keep typing throughout download and staging.
                    // Never await or auto-retry after this final safety check.
                    let protected = client.dev_restart_protected(window, cx);
                    let notice = &mut client.client_update.dev;
                    notice.busy = false;
                    if notice.offer.as_ref() != Some(&expected) {
                        if notice.offer.is_none() {
                            notice.message = Some("dev-client-failed");
                        }
                        reconnected();
                    } else if protected {
                        notice.message = Some("dev-client-protected");
                    } else {
                        match outcome.and_then(|handoff| handoff.release()) {
                            Ok(()) => cx.quit(),
                            Err(error) => {
                                eprintln!("Dev update failed: {error:#}");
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
        if self.client_update.error.is_some() {
            return None;
        }
        if notice.offer.is_none() && notice.message.is_none() && !notice.busy {
            return None;
        }
        let rollback = notice.offer.as_ref().is_some_and(|image| image.rollback);
        let title = self.locale.text(if notice.busy {
            "fuzukue-client-update-downloading"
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
