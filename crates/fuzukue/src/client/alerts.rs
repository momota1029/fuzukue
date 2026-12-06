use std::{fs, io, net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::{ensure, Result};
use fuzukue_server_protocol::{negotiation, Request, Response};
use gpui_kit::{App, Context, Task, Window};

use super::{wire::Connection, Client};

pub(super) struct SoundSetting {
    marker: PathBuf,
    pub(super) enabled: bool,
    pub(super) error: Option<String>,
}

impl SoundSetting {
    pub(super) fn load(marker: PathBuf) -> Self {
        Self {
            enabled: !marker.is_file(),
            marker,
            error: None,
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
                    return Ok(());
                }
                stream.send(&Request::WatchConversationAlerts).await?;
                ensure!(matches!(stream.bounded_receive().await?, Response::ConversationAlertsReady));
                while let Response::ConversationAlert = stream.receive().await? {
                    view.update_in(cx, |client, window, cx| {
                        if client.sound_setting.read(cx).enabled {
                            play(window, cx);
                        }
                    })?;
                }
                anyhow::bail!("Unexpected response from the conversation alert stream");
            }.await;
            if result.is_ok() {
                break;
            }
            smol::Timer::after(Duration::from_secs(2)).await;
        }
    })
}

fn play(window: &Window, cx: &mut App) {
    if cfg!(feature = "headless-shot") && std::env::var_os("FUZUKUE_SHOT_XVFB").is_some() {
        return;
    }
    #[cfg(target_os = "linux")]
    {
        use std::process::{Command, Stdio};
        use gpui_kit::AppContext as _;
        cx.background_spawn(async {
            let _ = Command::new("canberra-gtk-play")
                .args(["--id", "message-new-instant"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }).detach();
        let _ = window;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = cx;
        if !objc2_app_kit::NSSound::soundNamed(&objc2_foundation::NSString::from_str("Glass"))
            .is_some_and(|sound| sound.play())
        {
            window.play_system_bell();
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = cx;
        window.play_system_bell();
    }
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
