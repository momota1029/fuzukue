use crate::sizes::touch_button;

use std::path::PathBuf;

use gpui_kit::{
    base::Disableable as _,
    component::{
        button::ButtonVariants as _,
        h_flex,
        input::{Input, InputState},
        v_flex, ActiveTheme as _, WindowExt as _,
    },
    div, prelude::*, Context, Entity, Global, Window,
};

use super::Client;

pub(super) struct NativeEnrollment(pub(super) PathBuf);

impl Global for NativeEnrollment {}

#[derive(Default)]
enum SendStatus {
    #[default]
    Ready,
    Sending,
    Delivered(String),
    Failed(String),
}

impl Client {
    pub(super) fn send_key_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let install = cx.global::<NativeEnrollment>().0.clone();
        let locale = self.locale;
        let input = cx.new(|cx| InputState::new(window, cx)
            .placeholder("send-key RECEIVER_IP:PORT RECEIVER_NODE RECEIVER_LOGIN"));
        let status: Entity<SendStatus> = cx.new(|_| SendStatus::default());
        window.open_dialog(cx, move |dialog, _, cx| {
            let (text, failed) = match status.read(cx) {
                SendStatus::Ready => (None, false),
                SendStatus::Sending => (Some(locale.text("fuzukue-client-sending-key").into()), false),
                SendStatus::Delivered(id) => (
                    Some(format!("{} · {id}", locale.text("fuzukue-client-key-delivered"))),
                    false,
                ),
                SendStatus::Failed(error) => (Some(error.clone()), true),
            };
            let sending = matches!(status.read(cx), SendStatus::Sending);
            let input = input.clone();
            let status = status.clone();
            let install = install.clone();
            dialog.close_button(false).title(crate::sizes::dialog_title(
                    locale.text("fuzukue-client-send-key"), locale.text("fuzukue-client-close"),
                ))
                .on_ok(|_, _, _| false)
                .child(v_flex().gap_2()
                    .child(div().text_sm().child(install.display().to_string()))
                    .child(Input::new(&input).h(crate::sizes::CONTROL_HEIGHT))
                    .children(text.map(|text| {
                        div().text_sm().when(failed, |row| row.text_color(cx.theme().danger)).child(text)
                    }))
                    .child(h_flex().justify_end().child(touch_button("deliver-client-key")
                        .primary()
                        .label(locale.text("fuzukue-client-send-key"))
                        .disabled(sending)
                        .on_click(move |_, _, cx| {
                            if matches!(status.read(cx), SendStatus::Sending) {
                                return;
                            }
                            let command = input.read(cx).value().to_string();
                            status.update(cx, |status, cx| {
                                *status = SendStatus::Sending;
                                cx.notify();
                            });
                            let install = install.clone();
                            let (tx, rx) = smol::channel::bounded(1);
                            std::thread::spawn(move || {
                                let result = fuzukue_server::remote_enrollment::send_native_client_key(&install, &command);
                                let _ = tx.send_blocking(result);
                            });
                            let status = status.clone();
                            cx.spawn(async move |cx| {
                                let result = match rx.recv().await {
                                    Ok(Ok(id)) => SendStatus::Delivered(id),
                                    Ok(Err(error)) => SendStatus::Failed(format!("{error:#}")),
                                    Err(error) => SendStatus::Failed(error.to_string()),
                                };
                                let _ = status.update(cx, |status, cx| {
                                    *status = result;
                                    cx.notify();
                                });
                            }).detach();
                        }))))
        });
    }
}
