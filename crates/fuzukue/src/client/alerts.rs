use std::{fs, io, net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::{ensure, Result};
use fuzukue_server_protocol::{negotiation, Request, Response};
use gpui_kit::{Context, Task, Window};

use super::{wire::Connection, Client};

#[derive(Clone, Copy)]
pub(super) enum WatchStatus {
    Connecting,
    Ready,
    Unsupported,
    Reconnecting,
}

#[derive(Clone)]
pub(super) enum Playback {
    #[cfg(target_os = "linux")]
    Playing,
    Requested,
    Failed(String),
}

pub(super) struct SoundSetting {
    marker: PathBuf,
    pub(super) enabled: bool,
    pub(super) error: Option<String>,
    pub(super) watch_status: WatchStatus,
    pub(super) event_count: u64,
    pub(super) playback: Option<Playback>,
    #[cfg(target_os = "linux")]
    playback_task: Option<Task<()>>,
}

impl SoundSetting {
    pub(super) fn load(marker: PathBuf) -> Self {
        Self {
            enabled: !marker.is_file(),
            marker,
            error: None,
            watch_status: WatchStatus::Connecting,
            event_count: 0,
            playback: None,
            #[cfg(target_os = "linux")]
            playback_task: None,
        }
    }

    pub(super) fn toggle(&mut self) {
        match self.store_muted(self.enabled) {
            Ok(()) => {
                self.enabled = !self.enabled;
                self.error = None;
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub(super) fn play(&mut self, window: &Window, cx: &mut Context<Self>) {
        if cfg!(feature = "headless-shot") && std::env::var_os("FUZUKUE_SHOT_XVFB").is_some() {
            self.playback = Some(Playback::Failed("Headless capture: audio disabled".into()));
            cx.notify();
            return;
        }

        #[cfg(target_os = "linux")]
        {
            let _ = window;
            self.playback = Some(Playback::Playing);
            self.playback_task = Some(cx.spawn(async move |setting, cx| {
                let result = smol::process::Command::new("canberra-gtk-play")
                    .args(["--id", "message-new-instant"])
                    .output()
                    .await;
                let playback = match result {
                    Ok(output) if output.status.success() => Playback::Requested,
                    Ok(output) => {
                        let detail = String::from_utf8_lossy(&output.stderr);
                        Playback::Failed(format!("canberra-gtk-play ({}): {}", output.status, detail.trim()))
                    }
                    Err(error) => Playback::Failed(format!("canberra-gtk-play: {error}")),
                };
                if let Playback::Failed(error) = &playback {
                    eprintln!("Notification sound playback failed: {error}");
                }
                let _ = setting.update(cx, |setting, cx| {
                    setting.playback = Some(playback);
                    cx.notify();
                });
            }));
        }
        #[cfg(target_os = "windows")]
        {
            use windows::Win32::{
                System::Diagnostics::Debug::MessageBeep, UI::WindowsAndMessaging::MB_OK,
            };
            let _ = window;
            self.playback = Some(match unsafe { MessageBeep(MB_OK) } {
                Ok(()) => Playback::Requested,
                Err(error) => Playback::Failed(format!("MessageBeep: {error}")),
            });
            if let Some(Playback::Failed(error)) = &self.playback {
                eprintln!("Notification sound playback failed: {error}");
            }
        }
        #[cfg(target_os = "macos")]
        {
            if !objc2_app_kit::NSSound::soundNamed(&objc2_foundation::NSString::from_str("Glass"))
                .is_some_and(|sound| sound.play())
            {
                eprintln!("Notification sound playback failed: could not play Glass; requesting system bell");
                window.play_system_bell();
            }
            self.playback = Some(Playback::Requested);
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            window.play_system_bell();
            self.playback = Some(Playback::Requested);
        }
        cx.notify();
    }

    fn store_muted(&self, muted: bool) -> io::Result<()> {
        if muted {
            fs::create_dir_all(self.marker.parent().expect("notification setting directory"))?;
            fs::OpenOptions::new().write(true).create(true).truncate(false).open(&self.marker)?;
        } else if let Err(error) = fs::remove_file(&self.marker) {
            if error.kind() != io::ErrorKind::NotFound {
                return Err(error);
            }
        }
        Ok(())
    }
}

pub(super) fn watch(address: SocketAddr, window: &mut Window, cx: &mut Context<Client>) -> Task<()> {
    cx.spawn_in(window, async move |view, cx| {
        loop {
            let result: Result<()> = async {
                let mut stream = Connection::connect(address).await?;
                if stream.supports(negotiation::CONVERSATION_ALERTS) != Some(true) {
                    view.update(cx, |client, cx| client.sound_setting.update(cx, |setting, cx| {
                        setting.watch_status = WatchStatus::Unsupported;
                        cx.notify();
                    }))?;
                    return Ok(());
                }
                stream.send(&Request::WatchConversationAlerts).await?;
                ensure!(matches!(stream.bounded_receive().await?, Response::ConversationAlertsReady));
                view.update(cx, |client, cx| client.sound_setting.update(cx, |setting, cx| {
                    setting.watch_status = WatchStatus::Ready;
                    cx.notify();
                }))?;
                loop {
                    match stream.receive().await? {
                        Response::ConversationAlert => view.update_in(cx, |client, window, cx| {
                            client.sound_setting.update(cx, |setting, cx| {
                                setting.event_count += 1;
                                if should_play_alert(setting.enabled) {
                                    setting.play(window, cx);
                                }
                                cx.notify();
                            });
                        })?,
                        Response::ThreadTitles { titles } => view.update(cx, |client, cx| {
                            for thread in &mut client.threads {
                                if let Some(title) = titles.get(&thread.id) {
                                    thread.title.clone_from(title);
                                }
                            }
                            cx.notify();
                        })?,
                        _ => anyhow::bail!("Unexpected response from the conversation alert stream"),
                    }
                }
            }.await;
            if result.is_ok() {
                break;
            }
            if let Err(error) = &result {
                eprintln!("Notification sound event watcher failed: {error:#}");
            }
            let _ = view.update(cx, |client, cx| client.sound_setting.update(cx, |setting, cx| {
                setting.watch_status = WatchStatus::Reconnecting;
                cx.notify();
            }));
            smol::Timer::after(Duration::from_secs(2)).await;
        }
    })
}

fn should_play_alert(enabled: bool) -> bool {
    enabled
}

#[cfg(test)]
#[test]
fn conversation_alert_respects_sound_setting() {
    assert!(should_play_alert(true));
    assert!(!should_play_alert(false));
}

#[cfg(test)]
#[test]
fn sound_preference_persists_in_both_directions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings/sounds-muted");
    let mut setting = SoundSetting::load(path.clone());
    assert!(setting.enabled);
    setting.toggle();
    assert!(!setting.enabled);
    assert!(!SoundSetting::load(path.clone()).enabled);
    setting.toggle();
    assert!(setting.enabled);
    assert!(SoundSetting::load(path).enabled);
    Ok(())
}
