//! Each v3 GUI has one native window. A normal close affects that window
//! alone. Only an explicit click can ask other clients to prepare to exit.
use super::*;
use gpui_kit::component::WindowExt as _;

enum Close {
    Single,
    All(group::Round),
    Peer(group::Request),
}

impl Close {
    fn reject(&self) {
        if let Self::Peer(request) = self {
            let _ = request.reply(false);
        }
    }

    async fn prepare(&self) -> Result<()> {
        match self {
            Self::Single => Ok(()),
            Self::All(round) => wait_until(|| round.ready()).await,
            Self::Peer(request) => {
                request.reply(true)?;
                wait_until(|| match request.decision()? {
                    None => Ok(false),
                    Some(true) => Ok(true),
                    Some(false) => bail!("update cancelled"),
                })
                .await
            }
        }
    }
}

async fn wait_until(mut done: impl FnMut() -> Result<bool>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !done()? {
        ensure!(Instant::now() < deadline, "window did not respond");
        smol::Timer::after(Duration::from_millis(100)).await;
    }
    Ok(())
}

// Only the launcher's local servers stop when we close. In particular a
// remote connection must never receive a shutdown request.
async fn idle(servers: Vec<(Endpoint, String)>) -> bool {
    smol::future::race(
        smol::unblock(move || {
            servers.into_iter().all(|(endpoint, key)| {
                matches!(
                    endpoint.connection().call(Request::DesktopIdle { key }),
                    Ok(Reply::Accepted)
                )
            })
        }),
        async {
            smol::Timer::after(Duration::from_secs(8)).await;
            false
        },
    )
    .await
}

impl Workspace {
    pub(crate) fn register_update_window(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.updates.current.is_none() {
            return;
        }
        let join = || -> Result<_> {
            let exe = env::current_exe()?.canonicalize()?;
            let id = stamp(exe.as_os_str().as_encoded_bytes());
            let dir = self.updates.profile.join("update-windows").join(id);
            group::Member::join(&dir, std::process::id(), supervisor())
        };
        let member = match join() {
            Ok(member) => member,
            Err(e) => {
                eprintln!("register update window: {e:#}");
                return;
            }
        };
        self.updates.member = Some(member);
        cx.spawn_in(w, async move |host, cx| loop {
            smol::Timer::after(Duration::from_millis(500)).await;
            if host
                .update_in(cx, |s, w, cx| {
                    let Some(member) = &s.updates.member else {
                        return;
                    };
                    if let Ok(Some(request)) = member.pending() {
                        s.start_close(Close::Peer(request), w, cx);
                    }
                })
                .is_err()
            {
                break;
            }
        })
        .detach();
    }

    fn update_status(&self, message: &str, cx: &mut Context<Self>) {
        self.desks[self.active].update(cx, |d, cx| {
            d.status = message.to_owned();
            cx.notify()
        });
    }

    fn owned_servers(&self, cx: &Context<Self>) -> Vec<(Endpoint, String)> {
        self.desks
            .iter()
            .filter_map(|d| {
                let endpoint = &d.read(cx).config.endpoint;
                roots::key(endpoint).map(|key| (endpoint.clone(), key))
            })
            .collect()
    }

    // A close-all request can arrive while this window is in the background.
    // Check unsent input on hidden desks and in other threads too.
    fn safe_for_update(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.saved(w, cx) {
            return false;
        }
        if self.links.connecting() {
            self.update_status(tr!("v3-update-busy"), cx);
            return false;
        }
        if let Some(index) = self.desks.iter().position(|desk| {
            let d = desk.read(cx);
            d.has_unsent_input(cx)
                || d.submission.is_some()
                || d.rename.is_some()
                || d.github.busy()
                || d.models.as_ref().is_some_and(|p| p.read(cx).unsaved(cx))
        }) {
            self.activate(index, w, cx);
            self.update_status(tr!("v3-connection-unsent"), cx);
            return false;
        }
        true
    }

    pub(crate) fn update_on_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.updates.closing {
            return false;
        }
        if self.updates.ready.is_none() {
            return true;
        }
        self.start_close(Close::Single, w, cx);
        false
    }

    fn start_close(&mut self, action: Close, w: &mut Window, cx: &mut Context<Self>) {
        let all = !matches!(action, Close::Single);
        if self.updates.closing
            || (matches!(action, Close::Peer(_))
                && (w.has_active_dialog(cx) || !self.safe_for_update(w, cx)))
        {
            action.reject();
            return;
        }
        let generation = self.updates.generation;
        let servers = self.owned_servers(cx);
        self.updates.closing = true;
        if all {
            // Keep input and shortcuts from racing the other windows' votes.
            w.open_dialog(cx, |dialog, _, _| {
                dialog
                    .title(tr!("v3-update-preparing"))
                    .child(tr!("v3-update-wait"))
                    .close_button(false)
                    .keyboard(false)
                    .overlay_closable(false)
                    .on_ok(|_, _, _| false)
            });
        }
        cx.spawn_in(w, async move |host, cx| {
            let valid = |s: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                generation == s.updates.generation
                    && s.owned_servers(cx)
                        .iter()
                        .map(|(e, k)| (e.address(), k))
                        .eq(servers.iter().map(|(e, k)| (e.address(), k)))
                    && if all {
                        s.safe_for_update(w, cx)
                    } else {
                        s.saved(w, cx)
                    }
            };
            let result = async {
                if !idle(servers.clone()).await {
                    return Err(tr!("v3-update-busy"));
                }
                action.prepare().await.map_err(|_| tr!("v3-update-other"))?;
                // Other clients may have submitted work to a shared local
                // server while we waited for all windows to respond.
                if all && !idle(servers.clone()).await {
                    return Err(tr!("v3-update-busy"));
                }
                if let Close::All(round) = &action {
                    if !host
                        .update_in(cx, |s, w, cx| {
                            valid(s, w, cx) && s.updates.preferences_current()
                        })
                        .unwrap_or(false)
                    {
                        return Err(tr!("v3-update-other"));
                    }
                    round.commit().map_err(|_| tr!("v3-update-other"))?;
                    wait_until(|| round.closed())
                        .await
                        .map_err(|_| tr!("v3-update-other"))?;
                }
                Ok(())
            }
            .await;
            let _ = host.update_in(cx, |s, w, cx| {
                s.updates.closing = false;
                if all {
                    w.close_dialog(cx);
                }
                if let Err(message) = result {
                    action.reject();
                    s.update_status(message, cx);
                    return;
                }
                if !valid(s, w, cx) {
                    action.reject();
                    return;
                }
                let mut others = Vec::new();
                match &action {
                    Close::Peer(request) => {
                        // The initiator may have gone away or a new window may
                        // have joined while we were rechecking the server.
                        if matches!(request.decision(), Ok(Some(true))) {
                            w.remove_window();
                        } else {
                            action.reject();
                            s.update_status(tr!("v3-update-other"), cx);
                        }
                        return;
                    }
                    Close::Single => {
                        if s.updates
                            .member
                            .as_ref()
                            .is_some_and(|m| !m.alone().unwrap_or(false))
                        {
                            w.remove_window();
                            return;
                        }
                    }
                    Close::All(round) => {
                        for (gui, supervisor) in round.peers() {
                            others.extend([gui, supervisor]);
                        }
                        others.sort_unstable();
                        others.dedup();
                    }
                }
                if !s.updates.preferences_current() {
                    if all {
                        s.update_status(tr!("v3-update-changed"), cx);
                    } else {
                        w.remove_window();
                    }
                    return;
                }
                let Some(ready) = s.updates.ready.take() else {
                    return;
                };
                if ready.schedule(&s.updates.profile, &others).is_err() {
                    s.updates.failed = true;
                    s.update_status(tr!("v3-update-failed"), cx);
                    return;
                }
                w.remove_window();
            });
        })
        .detach();
    }
}

impl Desk {
    pub(crate) fn apply_update(&self, generation: u64, w: &Window, cx: &mut Cx) {
        self.with_workspace(w, cx, move |s, w, cx| {
            // Don't turn a stale click into an ordinary close.
            if s.updates.apply_generation() != Some(generation) {
                return;
            }
            if !s.updates.preferences_current() {
                s.update_status(tr!("v3-update-changed"), cx);
                return;
            }
            if w.has_active_dialog(cx) || !s.safe_for_update(w, cx) {
                return;
            }
            let Some(round) = s.updates.member.as_ref().and_then(|m| m.begin().ok()) else {
                s.update_status(tr!("v3-update-other"), cx);
                return;
            };
            s.start_close(Close::All(round), w, cx);
        });
    }
}
