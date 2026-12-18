use crate::{desk_ui, sizes::touch_button};

use gpui_kit::component::scroll::ScrollableElement as _;
use std::{
    fs::{self, File},
    io::{ErrorKind, Write as _},
    net::SocketAddr,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result};
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{Request, Response};
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::ButtonVariants as _,
        h_flex,
        input::{Input, InputState},
        v_flex, ActiveTheme as _,
    },
    div,
    prelude::*,
    px, App, Context, Entity, FocusHandle, Task, Window,
};
use serde::{Deserialize, Serialize};

use super::{client_locale, client_push, unexpected, wire, Client};

pub(super) const FILE_NAME: &str = "connections.toml";

#[derive(Clone, Deserialize, Serialize)]
struct Destination {
    name: String,
    address: SocketAddr,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Connections {
    default: Option<SocketAddr>,
    connections: Vec<Destination>,
}

impl Connections {
    fn load(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(content) => {
                toml::from_str(&content).with_context(|| format!("Reading {}", path.display()))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("Reading {}", path.display())),
        }
    }

    fn save_destination(path: &Path, entry: Destination, make_default: bool) -> Result<Self> {
        Self::update(path, entry, make_default)
            .with_context(|| format!("Saving {}", path.display()))
    }

    fn update(path: &Path, entry: Destination, make_default: bool) -> Result<Self> {
        let directory = path
            .parent()
            .context("Missing connection settings directory")?;
        fs::create_dir_all(directory)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.try_lock()?;

        let mut file = Self::load(path)?;
        if make_default {
            file.default = Some(entry.address);
        }
        if let Some(saved) = file
            .connections
            .iter_mut()
            .find(|saved| saved.address == entry.address)
        {
            *saved = entry;
        } else {
            file.connections.push(entry);
        }
        let mut temp = tempfile::NamedTempFile::new_in(directory)?;
        temp.write_all(toml::to_string_pretty(&file)?.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        Ok(file)
    }
}

#[derive(Clone)]
pub(super) struct ConnectionForm {
    pub(super) name: Entity<InputState>,
    address: Entity<InputState>,
}

impl ConnectionForm {
    pub(super) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            name: cx.new(|cx| InputState::new(window, cx)),
            address: cx.new(|cx| InputState::new(window, cx).placeholder("100.x.y.z:49964")),
        }
    }

    pub(super) fn name_field(&self, locale: Locale) -> impl IntoElement {
        connection_field(
            "connection-name",
            locale.text("fuzukue-client-environment-name"),
            &self.name,
        )
    }

    pub(super) fn address_field(&self, locale: Locale) -> impl IntoElement {
        connection_field(
            "connection-address",
            locale.text("fuzukue-client-connection-address"),
            &self.address,
        )
    }

    fn destination(&self, locale: Locale, cx: &App) -> Result<Destination, String> {
        let address: SocketAddr = self.address.read(cx).value().trim().parse().map_err(|_| {
            locale
                .text("fuzukue-client-connection-invalid-address")
                .to_owned()
        })?;
        let name = self.name.read(cx).value();
        let name = name.trim();
        let name = if name.is_empty() {
            address.to_string()
        } else {
            name.to_owned()
        };
        Ok(Destination { name, address })
    }

    pub(super) fn save(&self, path: &Path, locale: Locale, cx: &App) -> Result<SocketAddr, String> {
        let destination = self.destination(locale, cx)?;
        let address = destination.address;
        Connections::save_destination(path, destination, false)
            .map(|_| address)
            .map_err(|error| format!("{error:#}"))
    }
}

fn connection_field(
    id: &'static str,
    label: &'static str,
    input: &Entity<InputState>,
) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(div().text_sm().child(label))
        .child(div().id(id).child(Input::new(input).aria_label(label).h(crate::sizes::CONTROL_HEIGHT)))
}

pub(super) struct Launcher {
    path: PathBuf,
    document: Option<PathBuf>,
    locale: Locale,
    saved: Connections,
    form: ConnectionForm,
    config_error: Option<String>,
    error: Option<String>,
    update_error: Option<String>,
    pending: Option<Task<()>>,
    connecting_to: Option<SocketAddr>,
    retrying: bool,
    client: Option<Entity<Client>>,
    picker: Option<Picker>,
}

struct Picker {
    focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
}

impl Launcher {
    pub(super) fn with_startup_error(
        path: PathBuf,
        address: Option<SocketAddr>,
        document: Option<PathBuf>,
        failure: Option<String>,
        choose_connection: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut launcher = Self {
            path,
            document,
            locale: client_locale(),
            saved: Connections::default(),
            form: ConnectionForm::new(window, cx),
            config_error: None,
            error: None,
            update_error: client_push::startup_error(),
            pending: None,
            connecting_to: None,
            retrying: false,
            client: None,
            picker: None,
        };
        #[cfg(feature = "dev-relay")]
        if client_push::dev::restored() {
            launcher.update_error = Some(launcher.locale.text("dev-client-restored").into());
        }
        launcher.reload();
        if let Some(error) = failure {
            launcher.error = Some(error);
        } else if let Some(address) = address.or_else(|| launcher.saved.default.filter(|_| !choose_connection)) {
            launcher.connect(address, None, window, cx);
        }
        launcher
    }

    fn reload(&mut self) {
        match Connections::load(&self.path) {
            Ok(saved) => {
                self.saved = saved;
                self.config_error = None;
            }
            Err(error) => self.config_error = Some(format!("{error:#}")),
        }
    }

    fn connect(
        &mut self,
        address: SocketAddr,
        destination: Option<Destination>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        self.error = None;
        if self.client.as_ref().is_some_and(|client| client.read(cx).address == address) {
            match self.save_selection(destination) {
                Ok(()) => self.back(window, cx),
                Err(error) => self.error = Some(format!("{error:#}")),
            }
            cx.notify();
            return;
        }
        self.connecting_to = Some(address);
        self.pending = Some(cx.spawn_in(window, async move |view, cx| {
            let result = loop {
                let result = match wire::command(address, &Request::ListThreads).await {
                    Ok(Response::Threads { .. }) => Ok(()),
                    Ok(response) => Err(unexpected(response)),
                    Err(error) if super::remote_enrollment::configured().is_some()
                        && !super::remote_enrollment::permanent(&error) && wire::transient(&error) => {
                        let remote = super::remote_enrollment::configured().expect("enrolled client");
                        remote.observe(&Err::<(), _>(error));
                        if view.update_in(cx, |this, _, cx| {
                            this.retrying = true;
                            cx.notify();
                        }).is_err() {
                            return;
                        }
                        continue;
                    }
                    Err(error) => Err(error),
                };
                break result;
            };
            let _ = view.update_in(cx, |this, window, cx| {
                this.pending = None;
                this.connecting_to = None;
                this.retrying = false;
                if let Err(error) = result {
                    this.error = Some(format!(
                        "{} · {address}\n{}",
                        this.locale.text("fuzukue-client-connection-failed"),
                        error.root_cause(),
                    ));
                } else if let Err(error) = this.save_selection(destination) {
                    this.error = Some(format!("{error:#}"));
                } else {
                    if this.picker.take().is_some() {
                        window.blur(cx);
                        let mut args = fuzukue_i18n::FluentArgs::new();
                        args.set("address", address.to_string());
                        desk_ui::feedback::<Launcher>(
                            this.locale.format("workspace-server-switched", &args), true, window, cx,
                        );
                    }
                    let document = this.document.take();
                    #[cfg(any(windows, all(target_os = "linux", feature = "headless-shot")))]
                    let launcher = cx.weak_entity();
                    this.client = Some(cx.new(|cx| {
                        let mut client = Client::new(address, document, window, cx);
                        client.connection_file = this.path.clone();
                        #[cfg(any(windows, all(target_os = "linux", feature = "headless-shot")))]
                        {
                            client.launcher = Some(launcher);
                        }
                        #[cfg(feature = "dev-relay")]
                        if let Err(error) = client_push::dev::connected() {
                            eprintln!("Dev trial failed: {error:#}");
                            cx.quit();
                        }
                        client.client_update.error = this.update_error.take();
                        if let Err(error) = client_push::connected() {
                            client.client_update.error = Some(format!("{error:#}"));
                        }
                        client
                    }));
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn save_selection(&mut self, destination: Option<Destination>) -> Result<()> {
        if let Some(destination) = destination {
            self.saved = Connections::save_destination(&self.path, destination, true)?;
            self.config_error = None;
        }
        Ok(())
    }

    #[cfg(any(windows, all(target_os = "linux", feature = "headless-shot")))]
    pub(super) fn choose_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = Picker {
            focus: cx.focus_handle(),
            previous_focus: window.focused(cx),
        };
        picker.focus.focus(window, cx);
        self.picker = Some(picker);
        self.form = ConnectionForm::new(window, cx);
        self.error = None;
        self.reload();
        cx.notify();
    }

    #[cfg(any(windows, all(target_os = "linux", feature = "headless-shot")))]
    pub(super) fn connection_picker_open(&self) -> bool {
        self.picker.is_some()
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        self.pending = None;
        self.connecting_to = None;
        self.retrying = false;
        self.error = None;
        if let Some(focus) = picker.previous_focus {
            focus.focus(window, cx);
        } else {
            window.blur(cx);
        }
        cx.notify();
    }

    #[cfg(windows)]
    fn receive_key(&mut self, command: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        if super::remote_enrollment::configured().is_some() {
            self.error = Some("This window already has an enrolled identity".to_owned());
            cx.notify();
            return;
        }
        self.error = None;
        let profile = super::client_state_dir();
        let (tx, rx) = smol::channel::bounded(1);
        std::thread::spawn(move || {
            let result = fuzukue_server::enrollment_receiver::receive_client_key(&profile, &command, |dir| {
                tx.send_blocking(Ok(dir)).context("The enrollment window closed")
            });
            if let Err(error) = result {
                let _ = tx.send_blocking(Err(error));
            }
        });
        self.pending = Some(cx.spawn_in(window, async move |view, cx| {
            let result = match rx.recv().await {
                Ok(Ok(dir)) => super::remote_enrollment::activate(dir, None),
                Ok(Err(error)) => Err(error),
                Err(error) => Err(error.into()),
            };
            let _ = view.update_in(cx, |this, window, cx| {
                this.pending = None;
                match result {
                    Ok(address) => this.connect(address, None, window, cx),
                    Err(error) => this.error = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            let command = self.form.address.read(cx).value();
            if command.split_whitespace().next() == Some("receive-key") {
                self.receive_key(command.to_string(), window, cx);
                return;
            }
        }
        match self.form.destination(self.locale, cx) {
            Ok(destination) => self.connect(destination.address, Some(destination), window, cx),
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(client) = self.client.as_ref().filter(|_| self.picker.is_none()) {
            return client.clone().into_any_element();
        }
        let title = super::title_bar::touch_title_bar(
            super::title_bar::title_drag_region(window, cx),
            window,
            cx,
            |window, _| window.remove_window(),
        );
        let locale = self.locale;
        let theme = cx.theme();
        let connecting = self.pending.is_some();
        let current = self.client.as_ref().map(|client| client.read(cx).address);
        let unsent = self.client.as_ref().is_some_and(|client| {
            client.read(cx).drafts.values().any(|draft| {
                !draft.input.read(cx).value().is_empty() || draft.followup_edit.is_some()
                    || !draft.attachments.pending.is_empty()
            })
        });
        let connecting_label = locale.text(if self.retrying { "sidebar-reconnecting" } else { "fuzukue-client-connecting" });
        let saved = &self.saved.connections;
        let update_popup = self.update_error.clone().map(|error| {
            let dismiss = touch_button("client-update-dismiss")
                .label(locale.text("fuzukue-client-update-dismiss"))
                .on_click(cx.listener(|launcher, _, _, cx| {
                    launcher.update_error = None;
                    cx.notify();
                }));
            client_push::popup(locale.text("fuzukue-client-update-error"), Some(error), h_flex().justify_end().child(dismiss), cx)
        });
        v_flex()
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .when_some(self.picker.as_ref(), |screen, picker| {
                screen.track_focus(&picker.focus).on_key_down(cx.listener(
                    |this, event: &gpui_kit::KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape"
                            && event.keystroke.modifiers.number_of_modifiers() == 0
                        {
                            this.back(window, cx);
                            cx.stop_propagation();
                        }
                    },
                ))
            })
            .child(title)
            .child(
                v_flex()
                    .id("client-connection-screen")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar().id("client-connection-screen")
                    .items_center()
                    .p_5()
                    .pt_8()
                    .child(
                        v_flex()
                            .w(px(540.))
                            .max_w_full().min_w_0().flex_none()
                            .gap_3()
                            .child(
                                h_flex().justify_between().gap_2().flex_wrap()
                                    .child(desk_ui::heading(desk_ui::SERVER,
                                        div().text_xl().font_semibold().child(locale.text(if self.picker.is_some() {
                                            "fuzukue-client-choose-connection"
                                        } else { "fuzukue-client-connection-title" })), cx))
                                    .when(self.picker.is_some(), |heading| {
                                        heading.child(touch_button("client-connection-back")
                                            .ghost()
                                            .icon(desk_ui::icon(include_bytes!("../../assets/icons/arrow-left.svg"), cx))
                                            .label(locale.text("fuzukue-client-connection-back"))
                                            .on_click(cx.listener(|this, _, window, cx| this.back(window, cx))))
                                    }),
                            )
                            .when_some(current.filter(|address| !saved.iter().any(|d| d.address == *address)), |body, address| {
                                body.child(desk_ui::group(cx).p_2().child(desk_ui::context(
                                    desk_ui::SERVER, address.to_string(), None,
                                    locale.text("workspace-current-server").into(), cx)))
                            })
                            .child(div().text_sm().whitespace_normal().text_color(theme.muted_foreground)
                                .child(locale.text("workspace-connect-hint")))
                            .when(unsent, |body| body.child(
                                div().id("connection-draft-warning").text_sm().whitespace_normal()
                                    .child(locale.text("workspace-switch-draft"))
                            ))
                            .when_some(self.connecting_to, |body, address| {
                                body.child(div().text_sm().text_color(desk_ui::ink(cx))
                                    .child(format!("{connecting_label} · {address}")))
                            })
                            .children(self.config_error.iter().chain(self.error.iter()).map(
                                |error| {
                                    div()
                                        .text_sm()
                                        .text_color(theme.danger)
                                        .child(error.clone())
                                },
                            ))
                            .when(!saved.is_empty(), |body| {
                                body.child(div().font_semibold().child(locale.text("workspace-saved-servers")))
                                    .child(desk_ui::group(cx).children(saved.iter().enumerate().map(|(index, destination)| {
                                        let destination = destination.clone();
                                        let status = if current == Some(destination.address) {
                                            Some(locale.text("workspace-current-server"))
                                        } else if self.connecting_to == Some(destination.address) {
                                            Some(connecting_label)
                                        } else { None };
                                        let label = format!("{} · {}", destination.name, destination.address);
                                        touch_button(("saved-connection", index))
                                            .ghost().h(px(58.)).flex_none().w_full()
                                            .accessibility_label(format!("{} {label}", status.unwrap_or_default()))
                                            .tooltip(label)
                                            .child(desk_ui::context(desk_ui::SERVER, destination.name.clone(), status,
                                                destination.address.to_string(), cx))
                                            .disabled(connecting)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.connect(destination.address, Some(destination.clone()), window, cx);
                                            }))
                                    })))
                                    .child(div().pt_2().font_semibold().child(locale.text("workspace-other-server")))
                            })
                            .child(self.form.name_field(locale))
                            .child(self.form.address_field(locale))
                            .child(
                                desk_ui::actions().child(
                                    touch_button("connect-client")
                                        .primary()
                                        .label(locale.text(if self.retrying {
                                            "sidebar-reconnecting"
                                        } else if connecting {
                                            "fuzukue-client-connecting"
                                        } else {
                                            "fuzukue-client-connect"
                                        }))
                                        .disabled(connecting)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.submit(window, cx)
                                        })),
                                ),
                            ),
                    ),
            )
            .children(update_popup)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_updates_keep_saved_connections_and_default_from_hand_edits() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let first = "100.94.101.24:49964".parse()?;
        let second = "[::1]:7878".parse()?;
        fs::write(&path, "default = \"100.94.101.24:49964\"\n\n[[connections]]\nname = \"Remote\"\naddress = \"100.94.101.24:49964\"\n")?;
        let state = Connections::save_destination(
            &path,
            Destination {
                name: "Local".into(),
                address: second,
            },
            false,
        )?;
        assert_eq!(state.default, Some(first));
        assert_eq!(state.connections.len(), 2);
        Connections::save_destination(
            &path,
            Destination {
                name: "Desk".into(),
                address: second,
            },
            true,
        )?;
        let state = Connections::load(&path)?;
        assert_eq!(state.default, Some(second));
        assert_eq!(state.connections.len(), 2);
        assert_eq!(state.connections[1].name, "Desk");
        Ok(())
    }

    #[test]
    fn invalid_hand_edits_are_not_overwritten() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let malformed = "default = \"not an address\"";
        fs::write(&path, malformed)?;
        let entry = Destination {
            name: "Desk".into(),
            address: "127.0.0.1:7878".parse()?,
        };
        assert!(Connections::save_destination(&path, entry, true).is_err());
        assert_eq!(fs::read_to_string(path)?, malformed);
        Ok(())
    }
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
pub(super) async fn verify_startup(
    address: SocketAddr,
    output: &Path,
    check_picker: bool,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<()> {
    use std::time::{Duration, Instant};

    use anyhow::ensure;
    use gpui_kit::AnyWindowHandle;

    let dir = tempfile::tempdir()?;
    let path = dir.path().join(FILE_NAME);
    let open = |path: PathBuf,
                cx: &mut gpui_kit::AsyncApp|
     -> Result<(AnyWindowHandle, Entity<Launcher>)> {
        Ok(cx.update(|cx| {
            gpui_kit::open_window(super::window_options(cx), cx, |window, cx| {
                cx.new(|cx| Launcher::with_startup_error(path, None, None, None, false, window, cx))
            })
        })?)
    };
    let (handle, view) = open(path.clone(), cx)?;
    ensure!(view.update(cx, |view, _| view.pending.is_none()
        && view.client.is_none()));
    cx.update_window(handle, |_, window, cx| {
        window.draw(cx).clear(cx);
        ensure!(window.shot_element_bounds("client-connection-back").is_none());
        Ok::<_, anyhow::Error>(())
    })??;
    super::shot::capture(
        cx,
        handle,
        &output.join("fuzukue-client-connection-startup.png"),
    )?;
    super::shot::click(cx, handle, "connect-client")?;
    ensure!(view.update(cx, |view, _| view.error.is_some()));
    cx.update_window(handle, |_, window, _| window.remove_window())?;

    let unavailable = "127.0.0.1:0".parse()?;
    Connections::save_destination(
        &path,
        Destination {
            name: "Offline fixture".into(),
            address: unavailable,
        },
        true,
    )?;
    let (handle, view) = open(path.clone(), cx)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while view.update(cx, |view, _| view.pending.is_some()) {
        ensure!(Instant::now() < deadline, "Startup probe did not finish");
        smol::Timer::after(Duration::from_millis(10)).await;
    }
    ensure!(view.update(cx, |view, _| view.error.is_some() && view.client.is_none()));
    super::shot::capture(
        cx,
        handle,
        &output.join("fuzukue-client-connection-failed.png"),
    )?;
    cx.update_window(handle, |_, window, cx| {
        let form = view.read(cx).form.clone();
        form.name.update(cx, |input, cx| {
            input.set_value("Fixture server", window, cx)
        });
        form.address.update(cx, |input, cx| {
            input.set_value(address.to_string(), window, cx)
        });
    })?;
    super::shot::click(cx, handle, "connect-client")?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while view.update(cx, |view, _| view.pending.is_some()) {
        ensure!(
            Instant::now() < deadline,
            "Manual connection did not finish"
        );
        smol::Timer::after(Duration::from_millis(10)).await;
    }
    ensure!(view.update(cx, |view, _| view.client.is_some()));
    let saved = Connections::load(&path)?;
    ensure!(saved.default == Some(address) && saved.connections.len() == 2);
    cx.update_window(handle, |_, window, _| window.remove_window())?;

    let (handle, view) = open(path, cx)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while view.update(cx, |view, _| view.pending.is_some()) {
        ensure!(Instant::now() < deadline, "Saved connection did not finish");
        smol::Timer::after(Duration::from_millis(10)).await;
    }
    ensure!(view.update(cx, |view, _| view.client.is_some()));
    if check_picker {
        verify_picker(address, output, handle, &view, cx).await?;
    }
    cx.update_window(handle, |_, window, _| window.remove_window())?;
    Ok(())
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
async fn verify_picker(
    address: SocketAddr,
    output: &Path,
    handle: gpui_kit::AnyWindowHandle,
    view: &Entity<Launcher>,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<()> {
    use std::time::{Duration, Instant};

    use anyhow::ensure;
    use gpui_kit::{AsyncApp, Focusable as _, Keystroke, OperatingSystem};
    use smol::net::{TcpListener, TcpStream};

    use super::shot::{capture, click};

    let title = "Connection picker fixture";
    let draft_text = "Draft to keep when returning from the connection picker";
    let Response::Thread { thread } = wire::command(address, &Request::CreateThread {
        title: title.into(),
    }).await? else {
        anyhow::bail!("Could not create the fixture conversation");
    };
    let client = view.update(cx, |view, _| view.client.as_ref().map(Entity::downgrade))
        .context("Missing client before opening the picker")?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while client.update(cx, |client, _| client.tab_busy)? {
        ensure!(Instant::now() < deadline, "Client tabs did not load");
        smol::Timer::after(Duration::from_millis(10)).await;
    }
    cx.update_window(handle, |_, window, cx| {
        client.update(cx, |client, cx| client.open_conversation(thread.id.clone(), window, cx))
    })??;
    let deadline = Instant::now() + Duration::from_secs(8);
    while !client.update(cx, |client, _| client.selected.as_ref() == Some(&thread.id)
        && client.transcript.is_some() && client.drafts.contains_key(&thread.id))? {
        ensure!(Instant::now() < deadline, "Fixture conversation did not open");
        smol::Timer::after(Duration::from_millis(10)).await;
    }
    let composer_focus = cx.update_window(handle, |_, window, cx| {
        client.update(cx, |client, cx| {
            client.drafts[&thread.id].input.update(cx, |input, cx| {
                input.set_value(draft_text, window, cx);
                let focus = input.focus_handle(cx);
                focus.focus(window, cx);
                focus
            })
        })
    })??;

    let open_picker = |cx: &mut AsyncApp| -> Result<()> {
        click(cx, handle, "title-main-menu")?;
        click(cx, handle, "fuzukue-client-menu-connection")?;
        click(cx, handle, "choose-client-connection")
    };
    let check_session = |cx: &mut AsyncApp, picker_open: bool| -> Result<()> {
        view.update(cx, |view, cx| {
            ensure!(view.connection_picker_open() == picker_open);
            let active = view.client.as_ref().context("Missing active client")?;
            ensure!(*active == client, "Client entity changed");
            let active = active.read(cx);
            ensure!(active.address == address && active.selected.as_ref() == Some(&thread.id));
            ensure!(active.drafts[&thread.id].input.read(cx).value().as_ref() == draft_text);
            Ok(())
        })
    };
    let submit = |cx: &mut AsyncApp, name: &str, address: SocketAddr| -> Result<()> {
        cx.update_window(handle, |_, window, cx| {
            let form = view.read(cx).form.clone();
            form.name.update(cx, |input, cx| input.set_value(name, window, cx));
            form.address.update(cx, |input, cx| input.set_value(address.to_string(), window, cx));
        })?;
        click(cx, handle, "connect-client")
    };

    open_picker(cx)?;
    check_session(cx, true)?;
    capture(cx, handle, &output.join("fuzukue-client-connection-picker.png"))?;
    super::shot::entry_variants(cx, handle, output, "connections", &["client-connection-back", "connect-client"]).await?;
    ensure!(cx.update_window(handle, |_, w, _| w.shot_element_bounds("connection-draft-warning").is_some())?,
        "The picker did not warn about unsent work");
    click(cx, handle, "client-connection-back")?;
    check_session(cx, false)?;
    capture(cx, handle, &output.join("fuzukue-client-connection-back.png"))?;

    open_picker(cx)?;
    cx.update_window(handle, |_, window, cx| {
        view.read(cx).form.address.read(cx).focus_handle(cx).focus(window, cx);
        window.draw(cx).clear(cx);
        let esc = Keystroke::parse_with_os("escape", OperatingSystem::Linux)
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        window.dispatch_keystroke(esc, cx);
        ensure!(window.focused(cx).as_ref() == Some(&composer_focus), "Esc did not restore composer focus");
        Ok::<_, anyhow::Error>(())
    })??;
    check_session(cx, false)?;

    open_picker(cx)?;
    submit(cx, "Unreachable fixture", "127.0.0.1:0".parse()?)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while view.update(cx, |v, _| v.pending.is_some()) {
        ensure!(Instant::now() < deadline, "Connection error did not settle");
        smol::Timer::after(Duration::from_millis(10)).await;
    }
    check_session(cx, true)?;
    ensure!(view.update(cx, |v, _| v.error.is_some() && v.saved.default == Some(address)));
    click(cx, handle, "client-connection-back")?;
    open_picker(cx)?;
    submit(cx, "Fixture server", address)?;
    check_session(cx, false)?;

    // Hold the new probe open so Back can cancel it before the fixture relay starts forwarding.
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let alternate = listener.local_addr()?;
    open_picker(cx)?;
    submit(cx, "Fixture relay", alternate)?;
    ensure!(view.update(cx, |view, _| view.pending.is_some()));
    check_session(cx, true)?;
    click(cx, handle, "client-connection-back")?;
    check_session(cx, false)?;
    ensure!(view.update(cx, |view, _| view.pending.is_none() && view.saved.default == Some(address)));

    let _relay = smol::spawn(async move {
        while let Ok((incoming, _)) = listener.accept().await {
            smol::spawn(async move {
                let Ok(outgoing) = TcpStream::connect(address).await else { return };
                let _ = smol::future::race(
                    smol::io::copy(incoming.clone(), outgoing.clone()),
                    smol::io::copy(outgoing, incoming),
                ).await;
            }).detach();
        }
    });
    open_picker(cx)?;
    submit(cx, "Fixture relay", alternate)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while view.update(cx, |view, _| view.pending.is_some()) {
        ensure!(Instant::now() < deadline, "Switching to the relay did not finish");
        smol::Timer::after(Duration::from_millis(10)).await;
    }
    let relay_client = view.update(cx, |view, cx| {
        ensure!(!view.connection_picker_open(), "Switch failed: {:?}", view.error);
        ensure!(Connections::load(&view.path)?.default == Some(alternate));
        let active = view.client.as_ref().context("Missing client after switching")?;
        ensure!(*active != client && active.read(cx).address == alternate);
        Ok::<_, anyhow::Error>(active.downgrade())
    })?;
    open_picker(cx)?;
    click(cx, handle, "client-connection-back")?;
    ensure!(view.update(cx, |view, _| !view.connection_picker_open()
        && view.client.as_ref().is_some_and(|active| *active == relay_client)));

    // Return via the saved row. The first row is the offline fixture.
    open_picker(cx)?;
    click(cx, handle, "saved-connection-1")?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while view.update(cx, |v, _| v.pending.is_some()) {
        ensure!(Instant::now() < deadline, "Returning to the first server did not finish");
        smol::Timer::after(Duration::from_millis(10)).await;
    }
    view.update(cx, |v, cx| {
        ensure!(!v.connection_picker_open() && v.client.as_ref().is_some_and(|c| c.read(cx).address == address));
        let saved = Connections::load(&v.path)?;
        ensure!(saved.default == Some(address) && saved.connections.len() == 3);
        Ok::<_, anyhow::Error>(())
    })?;
    Ok(())
}
