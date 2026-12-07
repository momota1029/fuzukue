use anyhow::{bail, ensure, Context as _, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_server_protocol::{
    negotiation,
    update::{ClientIdentity, ClientUpdate, operator::State as UpdateState},
    Request, Response,
};
use gpui_kit::{
    base::StyledExt as _,
    component::{
        button::{Button, ButtonVariants as _},
        h_flex, v_flex, ActiveTheme as _, Sizable as _,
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

#[derive(Default)]
pub(super) struct Panel {
    offer: Option<ClientUpdate>,
    dismissed: Option<u64>,
    busy: bool,
    managed: bool,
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
        if self.error.take().is_none() {
            self.dismissed = self.offer.as_ref().map(|update| update.sequence);
        }
    }

    fn visible_offer(&self) -> Option<&ClientUpdate> {
        self.offer
            .as_ref()
            .filter(|update| Some(update.sequence) != self.dismissed)
    }
}

pub(super) fn init_requested(flag: &OsString) -> bool {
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

pub(super) fn watch(
    address: SocketAddr,
    window: &mut Window,
    cx: &mut Context<Client>,
) -> Task<()> {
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

impl Client {
    fn apply_client_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        self.client_update.busy = true;
        self.client_update.error = None;
        cx.notify();
        let address = self.address;
        let managed = self.client_update.managed;
        let update = cx.background_spawn(async move {
            let launched_by_supervisor = std::env::var_os("FUZUKUE_MANAGED_CLIENT").is_some();
            let handoff = if launched_by_supervisor && managed {
                None
            } else {
                Some(download(address, sequence).await?)
            };
            if managed {
                request_managed_update(address, sequence).await?;
            }
            Ok::<_, anyhow::Error>(handoff)
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = update.await;
            let _ = view.update_in(cx, |client, _, cx| {
                match result.and_then(|handoff| {
                    handoff.map(install::Handoff::release).transpose()
                }) {
                    Ok(Some(())) => cx.quit(),
                    Ok(None) => {
                        client.client_update.busy = false;
                        client.client_update.dismiss();
                        cx.notify();
                    }
                    Err(error) => {
                        client.client_update.busy = false;
                        client.client_update.error = Some(format!("{error:#}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn client_update_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = &self.client_update;
        let offer = panel.visible_offer();
        if panel.error.is_none() && offer.is_none() {
            return None;
        }
        let title = self.locale.text(if panel.error.is_some() {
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
        let controls = h_flex()
            .justify_end()
            .gap_2()
            .when(!panel.busy, |row| {
                row.child(
                    Button::new("client-update-dismiss")
                        .small()
                        .label(self.locale.text("fuzukue-client-update-dismiss"))
                        .on_click(cx.listener(|client, _, _, cx| {
                            client.client_update.dismiss();
                            cx.notify();
                        })),
                )
            })
            .when(apply, |row| {
                row.child(
                    Button::new("client-update-apply")
                        .small()
                        .primary()
                        .label(self.locale.text("fuzukue-client-update-apply"))
                        .on_click(cx.listener(|client, _, window, cx| {
                            client.apply_client_update(window, cx)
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

async fn request_managed_update(address: SocketAddr, sequence: u64) -> Result<()> {
    use super::wire::command;
    let result = command(address, &Request::ApplyManagedUpdate { sequence }).await?;
    match result {
        Response::ManagedUpdate { state: UpdateState::WaitingForIdle } => {}
        Response::ManagedUpdate { state: UpdateState::Completed } => return Ok(()),
        response => return Err(unexpected(response)),
    }
    let mut unavailable_since = None;
    loop {
        smol::Timer::after(Duration::from_secs(1)).await;
        match command(address, &Request::ManagedUpdateStatus).await {
            Ok(Response::ManagedUpdate { state: UpdateState::Completed }) => return Ok(()),
            Ok(Response::ManagedUpdate { state: UpdateState::WaitingForIdle }) => {
                unavailable_since = None;
            }
            Ok(Response::ManagedUpdate { state }) => bail!("Managed update ended with status {state:?}"),
            Ok(response) => return Err(unexpected(response)),
            Err(error) => {
                let since = unavailable_since.get_or_insert_with(std::time::Instant::now);
                if since.elapsed() > Duration::from_secs(180) {
                    return Err(error).context("Waiting for the updated server");
                }
            }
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
