use std::{fs, io, net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::{ensure, Result};
use fuzukue_server_protocol::{negotiation, Request, Response};
use gpui_kit::{Context, Task, Window};

use super::{wire::Connection, Client};

#[cfg(any(target_os = "windows", test))]
mod chime;

#[derive(Clone, Copy)]
pub(super) enum WatchStatus {
    Connecting,
    Ready,
    Unsupported,
    Reconnecting,
}

#[derive(Clone)]
pub(super) enum Playback {
    #[cfg(any(target_os = "linux", target_os = "windows"))]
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
    #[cfg(any(target_os = "linux", target_os = "windows"))]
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
            #[cfg(any(target_os = "linux", target_os = "windows"))]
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

    // Count even muted events. An explicit test bypasses this preference.
    fn record_alert(&mut self) -> bool {
        self.event_count += 1;
        self.enabled
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    fn begin_playback(&mut self, coalesce: bool) -> bool {
        if coalesce && matches!(self.playback, Some(Playback::Playing)) {
            return false;
        }
        self.playback = Some(Playback::Playing);
        true
    }

    pub(super) fn play(&mut self, window: &Window, cx: &mut Context<Self>) {
        if cfg!(feature = "headless-shot") && std::env::var_os("FUZUKUE_SHOT_XVFB").is_some() {
            self.playback = Some(Playback::Failed("Headless capture: audio disabled".into()));
            cx.notify();
            return;
        }

        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            let _ = window;
            // Let a burst share the current chime. Replacing the task would
            // cancel its result while WinMM was still playing the sound.
            if !self.begin_playback(cfg!(target_os = "windows")) {
                return;
            }
            self.playback_task = Some(cx.spawn(async move |setting, cx| {
                #[cfg(target_os = "linux")]
                let playback = play_linux_sound().await;
                #[cfg(target_os = "windows")]
                let playback = smol::unblock(chime::play).await;
                if let Playback::Failed(error) = &playback {
                    eprintln!("Notification sound playback failed: {error}");
                }
                let _ = setting.update(cx, |setting, cx| {
                    setting.playback = Some(playback);
                    cx.notify();
                });
            }));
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

#[cfg(target_os = "linux")]
async fn play_linux_sound() -> Playback {
    let result = smol::process::Command::new("canberra-gtk-play")
        .args(["--id", "message-new-instant"])
        .output()
        .await;
    match result {
        Ok(output) if output.status.success() => Playback::Requested,
        Ok(output) => {
            let detail = String::from_utf8_lossy(&output.stderr);
            Playback::Failed(format!("canberra-gtk-play ({}): {}", output.status, detail.trim()))
        }
        Err(error) => Playback::Failed(format!("canberra-gtk-play: {error}")),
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
                                if setting.record_alert() {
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

#[cfg(test)]
#[test]
fn conversation_alerts_are_counted_even_when_muted() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut setting = SoundSetting::load(dir.path().join("sounds-muted"));
    assert!(setting.record_alert());
    setting.toggle();
    assert!(!setting.record_alert());
    setting.toggle();
    assert!(setting.record_alert());
    assert_eq!(setting.event_count, 3);
    Ok(())
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
#[test]
fn overlapping_chimes_share_one_request_and_can_retry_after_failure() {
    let mut setting = SoundSetting::load(PathBuf::new());
    assert!(setting.begin_playback(true));
    assert!(!setting.begin_playback(true));
    assert!(matches!(setting.playback, Some(Playback::Playing)));
    setting.playback = Some(Playback::Failed("no device".into()));
    assert!(setting.begin_playback(true));
    setting.playback = Some(Playback::Requested);
    assert!(setting.begin_playback(true));
    // Linux keeps its existing behavior of starting a new request.
    assert!(setting.begin_playback(false));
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
