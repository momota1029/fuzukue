use crate::sizes::touch_button;

use anyhow::{bail, ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_server_protocol::{
    negotiation,
    update::{ClientIdentity, ClientUpdate, operator::State as UpdateState},
    Request, Response,
};
use gpui_kit::{
    base::StyledExt as _,
    component::{
        button::ButtonVariants as _,
        h_flex, v_flex, ActiveTheme as _, WindowExt as _,
    },
    div,
    prelude::*,
    px, AnyElement, Context, Task, Window,
};
use std::{
    ffi::OsString,
    io::{Seek as _, Write as _},
    net::SocketAddr,
    time::Duration,
};

use super::{unexpected, wire::Connection, Client};

mod install;
#[cfg(any(feature = "dev-relay", all(target_os = "linux", feature = "headless-shot")))]
pub(super) mod dev;

#[derive(Default)]
pub(super) struct Panel {
    #[cfg(any(feature = "dev-relay", all(target_os = "linux", feature = "headless-shot")))]
    pub(super) dev: dev::Notice,
    offer: Option<ClientUpdate>,
    dismissed: Option<u64>,
    failed_sequence: Option<u64>,
    busy: bool,
    managed: bool,
    deferred: bool,
    pub(super) distribution: Option<std::path::PathBuf>,
    pub(super) error: Option<String>,
}

impl Panel {
    pub(super) fn receive(&mut self, identity: &ClientIdentity, response: Response) -> Result<()> {
        let update = match response {
            Response::ClientUpdatesReady { update } => update,
            Response::UpdateAvailable { update } => Some(update),
            response => return Err(unexpected(response)),
        };
        if let Some(update) = update.filter(|update| update.is_newer_than(identity)) {
            if self
                .offer
                .as_ref()
                .is_none_or(|current| update.sequence > current.sequence)
            {
                self.offer = Some(update);
            }
        }
        Ok(())
    }

    fn dismiss(&mut self) {
        self.deferred = false;
        if self.error.take().is_none() {
            self.dismissed = self.offer.as_ref().map(|update| update.sequence);
        }
    }

    pub(super) fn review(&mut self, dismiss: bool) -> bool {
        if self.busy || self.offer.is_none() { return false; }
        if dismiss {
            if self.visible_offer().is_none() { return false; }
            self.dismiss();
        } else {
            self.dismissed = None;
        }
        true
    }

    pub(super) fn visible_offer(&self) -> Option<&ClientUpdate> {
        self.offer
            .as_ref()
            .filter(|update| Some(update.sequence) != self.dismissed)
    }
}

pub(super) fn update_command_requested(flag: &OsString) -> bool {
    flag == install::INIT_ARG || flag == install::HELPER_ARG
}

pub(super) fn command(flag: OsString, args: impl Iterator<Item = OsString>) -> Result<()> {
    if flag == install::INIT_ARG {
        install::initialize(args)
    } else {
        install::helper(args)
    }
}

pub(super) fn connected() -> Result<()> {
    install::connected()
}

pub(super) fn startup_error() -> Option<String> {
    install::startup_error()
}

// A local offer is only a hint. The launcher independently authenticates the
// exact staged bytes after this process has released its runtime lease.
fn local_offer(root: &std::path::Path) -> Option<ClientUpdate> {
    let bytes = std::fs::read(root.join("github-ready.json")).ok()?;
    let hint: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let revision = hint["commit"].as_str()?;
    if revision == install::BUILD_ID || hint["installed"].as_str()? != install::BUILD_ID {
        return None;
    }
    Some(ClientUpdate {
        platform: fuzukue_server_protocol::signed_update::Platform::native().ok()?,
        sequence: hint["sequence"].as_u64()?,
        revision: revision.into(),
        sha256: hint["manifest"].as_str()?.into(),
        location: String::new(),
    })
}

fn idle(root: &std::path::Path) -> bool {
    ["server", "toryo", "wsl"].iter().all(|role| {
        if *role == "wsl" && !cfg!(windows) {
            return true;
        }
        std::fs::metadata(root.join(format!("github-{role}.idle")))
            .and_then(|meta| meta.modified()).ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age < Duration::from_secs(2))
    })
}

pub(super) fn watch(
    address: SocketAddr,
    window: &mut Window,
    cx: &mut Context<Client>,
) -> Task<()> {
    #[cfg(feature = "dev-relay")]
    if cfg!(windows) {
        return if std::env::var_os("FUZUKUE_REMOTE_ENROLLED").is_some() {
            dev::watch(address, window, cx)
        } else {
            Task::ready(())
        };
    }
    if let Some(profile) = std::env::var_os("FUZUKUE_V2_PROFILE") {
        let root = std::path::PathBuf::from(profile);
        return cx.spawn_in(window, async move |view, cx| loop {
            let offer = local_offer(&root);
            if view.update_in(cx, |client, _, cx| {
                let panel = &mut client.client_update;
                if panel.offer != offer {
                    panel.distribution = Some(root.clone());
                    panel.offer = offer;
                    cx.notify();
                }
            }).is_err() {
                break;
            }
            smol::Timer::after(Duration::from_secs(3)).await;
        });
    }
    cx.spawn_in(window, async move |view, cx| loop {
        let result: Result<()> = async {
            let identity = install::identity()?;
            let mut stream = Connection::connect(address).await?;
            if stream.supports(negotiation::CLIENT_PUSH_UPDATE) != Some(true) {
                return Ok(());
            }
            let managed = stream.supports(negotiation::MANAGED_UPDATE) == Some(true);
            let response = stream
                .exchange(&Request::WatchClientUpdates {
                    client: identity.clone(),
                })
                .await?;
            ensure!(
                matches!(response, Response::ClientUpdatesReady { .. }),
                "Expected initial update status"
            );
            view.update_in(cx, |client, _, cx| {
                client.client_update.managed = managed;
                let result = client.client_update.receive(&identity, response);
                cx.notify();
                result
            })??;
            loop {
                let response = stream.receive().await?;
                view.update_in(cx, |client, _, cx| {
                    let result = client.client_update.receive(&identity, response);
                    cx.notify();
                    result
                })??;
            }
        }
        .await;
        if result.is_ok() {
            break;
        }
        smol::Timer::after(Duration::from_secs(2)).await;
    })
}

enum Restart {
    Supervisor,
    Helper(install::Handoff),
    AlreadyUpdated,
}

impl Client {
    fn restart_protected(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        cx.windows().len() != 1 || window.has_active_dialog(cx)
            || self.pending_client_edits(window, cx)
    }

    pub(super) fn pending_client_edits(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.research.writing() || self.research.unsaved()
            || self.tab_busy || self.close_request.is_some() || self.list_error.is_some()
            || self.activating.is_some() || !self.pending_created_tabs.is_empty() || !self.pending_papers.is_empty()
            || self.edit_reviews.values().any(|review| review.busy)
            || self.stream_error.is_some() || self.fetching || self.closing_tab.is_some()
            || self.tabs.iter().any(|tab| self.tab_has_draft(tab, cx))
            || self.drafts.values().any(|draft| {
                draft.post.is_some() || draft.action_pending || draft.picking_attachments
                    || draft.followup_edit.is_some() || !draft.attachments.pending.is_empty() || !draft.input.read(cx).value().is_empty()
                    || super::composing(&draft.input, window, cx)
            })
            || self.document_commands.values().any(|command| command.sending
                || !command.input.read(cx).value().is_empty()
                || super::composing(&command.input, window, cx))
    }

    fn restart_to_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sequence) = self
            .client_update
            .visible_offer()
            .map(|offer| offer.sequence)
        else {
            return;
        };
        if self.client_update.busy {
            return;
        }
        if let Some(root) = &self.client_update.distribution {
            // Do not yield between the last draft check and quitting.
            if self.restart_protected(window, cx) || !idle(root) || local_offer(root) != self.client_update.offer {
                self.client_update.deferred = true;
                self.client_update.error = Some(self.locale.text("fuzukue-client-update-deferred").into());
                cx.notify();
                return;
            }
            let request = root.join("github-restart");
            match std::fs::write(request, sequence.to_string()) {
                Ok(()) => cx.quit(),
                Err(error) => {
                    self.client_update.error = Some(error.to_string());
                    cx.notify();
                }
            }
            return;
        }
        self.client_update.busy = true;
        self.client_update.error = None;
        cx.notify();
        let address = self.address;
        let managed = self.client_update.managed;
        let launched_by_supervisor = std::env::var_os("FUZUKUE_MANAGED_CLIENT").is_some();
        let update = cx.background_spawn(prepare_restart(
            address,
            sequence,
            managed,
            launched_by_supervisor,
        ));
        cx.spawn_in(window, async move |view, cx| {
            let result = update.await;
            let _ = view.update_in(cx, |client, _, cx| {
                match result.and_then(|restart| match restart {
                    Restart::Supervisor => {
                        use fuzukue_server_protocol::resident;
                        if let Some(root) = std::env::var_os(resident::PROFILE_ENV) {
                            // Preserve the client's intent through the supervisor's
                            // server drain and signed release switch.
                            if let Err(error) = resident::request_client(std::path::Path::new(&root)) {
                                eprintln!("Could not request the updated client: {error}");
                            }
                        }
                        Ok(true)
                    }
                    Restart::Helper(handoff) => {
                        handoff.release()?;
                        Ok(true)
                    }
                    Restart::AlreadyUpdated => Ok(false),
                }) {
                    Ok(true) => cx.quit(),
                    Ok(false) => {
                        client.client_update.busy = false;
                        client.client_update.dismiss();
                        cx.notify();
                    }
                    Err(error) => {
                        client.client_update.busy = false;
                        client.client_update.failed_sequence = Some(sequence);
                        client.client_update.error = Some(format!("{error:#}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn client_update_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        #[cfg(any(feature = "dev-relay", all(target_os = "linux", feature = "headless-shot")))]
        if let Some(notice) = self.dev_update_notice(cx) {
            return Some(notice);
        }
        let panel = &self.client_update;
        let offer = panel.visible_offer();
        if panel.error.is_none() && offer.is_none() {
            return None;
        }
        let title = self.locale.text(if panel.deferred {
            "fuzukue-client-update-deferred-title"
        } else if panel.error.is_some() {
            "fuzukue-client-update-error"
        } else if panel.busy && panel.managed {
            "fuzukue-client-update-waiting"
        } else if panel.busy {
            "fuzukue-client-update-downloading"
        } else {
            "fuzukue-client-update-available"
        });
        let detail = panel.error.clone().or_else(|| {
            offer.map(|update| {
                let mut args = fuzukue_i18n::FluentArgs::new();
                args.set("sequence", update.sequence.to_string());
                args.set(
                    "revision",
                    update.revision.chars().take(12).collect::<String>(),
                );
                self.locale.format("fuzukue-client-update-version", &args)
            })
        });
        let apply = !panel.busy && panel.error.is_none() && offer.is_some();
        let retry = offer.is_some_and(|update| panel.failed_sequence == Some(update.sequence));
        let controls = h_flex()
            .justify_end()
            .gap_2()
            .when(!panel.busy, |row| {
                row.child(
                    touch_button("client-update-dismiss")
                        .label(self.locale.text("fuzukue-client-update-dismiss"))
                        .on_click(cx.listener(|client, _, _, cx| {
                            client.client_update.dismiss();
                            cx.notify();
                        })),
                )
            })
            .when(apply, |row| {
                row.child(
                    touch_button("client-update-apply")
                        .primary()
                        .label(self.locale.text(if retry {
                            "fuzukue-client-update-retry"
                        } else {
                            "fuzukue-client-update-apply"
                        }))
                        .on_click(cx.listener(|client, _, window, cx| {
                            client.restart_to_update(window, cx)
                        })),
                )
            });
        Some(popup(title, detail, controls, cx).into_any_element())
    }
}

pub(super) fn popup(
    title: &'static str,
    detail: Option<String>,
    controls: impl IntoElement,
    cx: &gpui_kit::App,
) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .id("client-update-popup")
        .absolute()
        .top(px(48.))
        .right_4()
        .max_w(px(400.))
        .occlude()
        .gap_2()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .text_color(theme.foreground)
        .shadow_md()
        .child(div().font_semibold().child(title))
        .children(detail.map(|detail| div().text_sm().child(detail)))
        .child(controls)
}

async fn prepare_restart(
    address: SocketAddr,
    sequence: u64,
    managed: bool,
    launched_by_supervisor: bool,
) -> Result<Restart> {
    if launched_by_supervisor && managed {
        // The supervisor takes over once this process releases its runtime lease.
        return Ok(if queue_managed_update(address, sequence).await? {
            Restart::Supervisor
        } else {
            Restart::AlreadyUpdated
        });
    }

    let handoff = download(address, sequence).await?;
    if managed && queue_managed_update(address, sequence).await? {
        wait_for_managed_update(address).await?;
    }
    Ok(Restart::Helper(handoff))
}

async fn queue_managed_update(address: SocketAddr, sequence: u64) -> Result<bool> {
    let result = super::wire::command(address, &Request::ApplyManagedUpdate { sequence }).await?;
    match result {
        Response::ManagedUpdate { state: UpdateState::WaitingForIdle } => Ok(true),
        Response::ManagedUpdate { state: UpdateState::Completed } => Ok(false),
        response => Err(unexpected(response)),
    }
}

async fn wait_for_managed_update(address: SocketAddr) -> Result<()> {
    use super::wire::command;

    loop {
        smol::Timer::after(Duration::from_secs(1)).await;
        match command(address, &Request::ManagedUpdateStatus).await {
            Ok(Response::ManagedUpdate { state: UpdateState::Completed }) => return Ok(()),
            Ok(Response::ManagedUpdate { state: UpdateState::WaitingForIdle }) | Err(_) => {}
            Ok(Response::ManagedUpdate { state }) => bail!("Managed update ended with status {state:?}"),
            Ok(response) => return Err(unexpected(response)),
        }
    }
}

async fn download(address: SocketAddr, sequence: u64) -> Result<install::Handoff> {
    let install = install::Install::open()?;
    let state = install.state()?;
    let key = install.public_key()?;
    let platform = fuzukue_server_protocol::signed_update::Platform::native()?;
    let mut stream = Connection::connect(address).await?;
    ensure!(
        stream.supports(negotiation::CLIENT_PUSH_UPDATE) == Some(true),
        "The server does not support client updates"
    );
    let response = stream
        .exchange(&Request::FetchClientUpdate { platform, sequence })
        .await?;
    let Response::ClientUpdateMetadata { metadata } = response else {
        return Err(unexpected(response));
    };
    let (channel, release) = metadata.verify(&state.channel, &key)?;
    ensure!(
        channel.sequence == sequence,
        "The signed release does not match the requested sequence"
    );
    let next = state.next(channel, &release)?;
    let artifact = release
        .client_artifact(platform)
        .ok_or_else(|| anyhow::anyhow!("No signed client artifact for this platform"))?;
    let mut staging = tempfile::NamedTempFile::new_in(&install.root)?;
    let mut remaining = artifact.size;
    loop {
        match stream.bounded_receive().await? {
            Response::ClientUpdateChunk { data } => {
                let data = STANDARD.decode(data)?;
                remaining = remaining
                    .checked_sub(data.len() as u64)
                    .ok_or_else(|| anyhow::anyhow!("Client artifact exceeds the signed size"))?;
                staging.write_all(&data)?;
            }
            Response::ClientUpdateComplete => break,
            Response::Error { message, .. } => bail!("{message}"),
            response => return Err(unexpected(response)),
        }
    }
    staging.as_file_mut().rewind()?;
    artifact.copy_verified(staging.as_file_mut(), std::io::sink())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        staging
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o755))?;
    }
    staging.as_file().sync_all()?;
    install.launch(staging.into_temp_path(), next, address)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_server_protocol::signed_update::{LINUX_X64, WINDOWS_X64};

    #[test]
    fn supervised_client_restarts_after_the_update_is_queued() -> Result<()> {
        use smol::{
            io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
            net::TcpListener,
        };

        smol::block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let address = listener.local_addr()?;
            let server = async {
                let (socket, _) = listener.accept().await?;
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await?;
                let Request::Hello { offer } = serde_json::from_str(&line)? else {
                    bail!("Expected the client hello");
                };
                let ack = negotiation::Hello::local(&[negotiation::MANAGED_UPDATE])
                    .negotiate(&offer)
                    .expect("compatible client");
                socket.get_mut().write_all(&serde_json::to_vec(&Response::HelloAck { ack })?).await?;
                socket.get_mut().write_all(b"\n").await?;
                line.clear();
                socket.read_line(&mut line).await?;
                assert!(matches!(
                    serde_json::from_str::<Request>(&line)?,
                    Request::ApplyManagedUpdate { sequence: 8 }
                ));
                let pending = Response::ManagedUpdate { state: UpdateState::WaitingForIdle };
                socket.get_mut().write_all(&serde_json::to_vec(&pending)?).await?;
                socket.get_mut().write_all(b"\n").await?;
                Ok::<_, anyhow::Error>(())
            };

            smol::future::race(
                async {
                    let (served, restart) =
                        smol::future::zip(server, prepare_restart(address, 8, true, true)).await;
                    served?;
                    assert!(matches!(restart?, Restart::Supervisor));
                    Ok(())
                },
                async {
                    smol::Timer::after(Duration::from_secs(5)).await;
                    bail!("The supervised client waited for update completion before restarting")
                },
            )
            .await
        })
    }

    #[test]
    fn update_panel_applies_initial_and_push_offers_in_sequence_order() -> Result<()> {
        let client = ClientIdentity {
            platform: WINDOWS_X64,
            sequence: 7,
            revision: "installed".into(),
            build_id: "running".into(),
        };
        let notice = |sequence| ClientUpdate {
            platform: WINDOWS_X64,
            sequence,
            revision: format!("release-{sequence}"),
            location: "artifact".into(),
            sha256: "advertised digest".into(),
        };
        let mut panel = Panel::default();
        panel.receive(
            &client,
            Response::ClientUpdatesReady {
                update: Some(notice(8)),
            },
        )?;
        assert_eq!(panel.visible_offer().unwrap().sequence, 8);
        panel.failed_sequence = Some(8);
        panel.error = Some("artifact transfer failed".into());
        panel.dismiss();
        panel.receive(&client, Response::ClientUpdatesReady { update: Some(notice(8)) })?;
        assert!(panel.error.is_none());
        assert_eq!(panel.visible_offer().unwrap().sequence, 8);
        assert_eq!(panel.failed_sequence, Some(8));
        panel.dismiss();
        for update in [
            notice(7),
            notice(8),
            ClientUpdate {
                platform: LINUX_X64,
                ..notice(9)
            },
            ClientUpdate {
                revision: client.build_id.clone(),
                ..notice(9)
            },
        ] {
            panel.receive(&client, Response::UpdateAvailable { update })?;
            assert!(panel.visible_offer().is_none());
        }
        panel.receive(&client, Response::UpdateAvailable { update: notice(9) })?;
        panel.receive(&client, Response::UpdateAvailable { update: notice(8) })?;
        assert_eq!(panel.visible_offer().unwrap().sequence, 9);
        Ok(())
    }
}
