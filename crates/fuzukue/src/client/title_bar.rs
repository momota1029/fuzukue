use fuzukue_server_protocol::{
    DevelopmentEnvironment, EnvironmentConnection, ReferenceFolder, Request, Response,
};
use gpui_kit::{
    assets::IconName,
    base::{Disableable as _, Selectable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        popover::{Popover, PopoverState},
        v_flex, ActiveTheme as _, Icon, Sizable as _, Theme, ThemeMode, TitleBar, WindowExt as _,
    },
    div,
    prelude::*,
    px, Anchor, Context, Entity, WeakEntity, Window,
};

use super::{
    connections::ConnectionForm,
    document_browser::{document_roots, DocumentBrowser},
    unexpected, wire, Client, RightArea,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum EnvironmentKind {
    ThisPc,
    Wsl,
    Address,
}

#[derive(Default)]
struct EnvironmentDetails {
    expanded: bool,
    kind: Option<EnvironmentKind>,
    error: Option<String>,
}

const ENVIRONMENT_KINDS: [(EnvironmentKind, &str, &str); 3] = [
    (EnvironmentKind::ThisPc, "add-environment-local", "fuzukue-client-environment-local"),
    (EnvironmentKind::Wsl, "add-environment-wsl", "fuzukue-client-environment-wsl"),
    (EnvironmentKind::Address, "add-environment-address", "fuzukue-client-environment-address"),
];

impl Client {
    pub(super) fn title_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let view = cx.weak_entity();
        TitleBar::new()
            .h(px(44.))
            .bg(theme.sidebar)
            .border_color(theme.border)
            .on_close_window(move |_, window, cx| {
                if view.update(cx, |this, cx| this.window_can_close(cx)).unwrap_or(false) {
                    window.remove_window();
                }
            })
            .child(h_flex()
                .id("client-title-bar")
                .h_full()
                .min_w_0()
                .flex_1()
                .justify_between()
                .child(h_flex().h_full().gap_1().occlude()
                    .child(title_icon(
                        "title-main-menu",
                        self.locale.text("fuzukue-client-menu"),
                        Icon::new(IconName::Menu).data(include_bytes!("../../assets/icons/menu.svg")),
                    )
                    .selected(self.main_menu_open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.main_menu_open = !this.main_menu_open;
                        cx.notify();
                    })))
                    .child(self.title_add(cx)))
                .child(h_flex().h_full().gap_1().pr_1().occlude()
                    .child(title_icon(
                        "search-tabs",
                        self.locale.text("fuzukue-client-search"),
                        Icon::new(IconName::Search).data(include_bytes!("../../assets/icons/search.svg")),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_search(window, cx))))
                    .child(self.github_account())
                    .child(title_icon(
                        "title-settings",
                        self.locale.text("fuzukue-client-global-settings"),
                        Icon::new(IconName::Menu).data(include_bytes!("../../assets/icons/settings.svg")),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.global_settings(window, cx))))))
    }

    pub(super) fn main_menu_bar(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        self.main_menu_open.then(|| {
            div()
                .id("main-menu-bar")
                .h(px(28.))
                .flex_none()
                .border_b_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().sidebar)
        })
    }

    fn title_add(&self, cx: &Context<Self>) -> Popover {
        let view = cx.weak_entity();
        Popover::new("title-add-popover")
            .trigger(title_icon(
                "title-add",
                self.locale.text("fuzukue-client-add"),
                Icon::new(IconName::Plus).data(include_bytes!("../../assets/icons/plus.svg")),
            ))
            .content(move |_, _, cx| {
                let popup = cx.weak_entity();
                view.update(cx, |this, cx| this.title_add_menu(&popup, cx).into_any_element())
                    .unwrap_or_else(|_| div().into_any_element())
            })
    }

    fn github_account(&self) -> Popover {
        let locale = self.locale;
        Popover::new("title-github-account")
            .anchor(Anchor::TopRight)
            .trigger(title_icon(
                "title-github",
                locale.text("fuzukue-client-github-account"),
                Icon::default().path("icons/github.svg"),
            ).rounded_full())
            .content(move |_, _, cx| {
                v_flex().id("github-account-menu").w(px(240.)).gap_2()
                    .child(div().text_sm().font_semibold().child(locale.text("fuzukue-client-github-account")))
                    .child(Button::new("github-profile-settings").ghost().small()
                        .label(locale.text("fuzukue-client-github-profile-settings"))
                        .on_click(cx.listener(|menu, _, window, cx| {
                            menu.dismiss(window, cx);
                            cx.open_url("https://github.com/settings/profile");
                        })))
            })
    }

    fn title_add_menu(
        &self, popup: &WeakEntity<PopoverState>, cx: &Context<Self>,
    ) -> impl IntoElement {
        let locale = self.locale;
        v_flex().id("title-add-menu").w(px(238.)).gap_1()
            .child(
                Button::new("add-folder")
                    .ghost()
                    .small()
                    .label(locale.text("fuzukue-client-add-folder"))
                    .on_click(self.add_action(popup, cx, |this, window, cx| {
                        this.pick_reference_folder(window, cx);
                    })),
            )
            .child(
                Button::new("add-development-environment")
                    .ghost()
                    .small()
                    .label(locale.text("fuzukue-client-add-environment"))
                    .on_click(self.add_action(popup, cx, |this, window, cx| {
                        this.environment_dialog(window, cx);
                    })),
            )
            .child(
                Button::new("new-memo")
                    .ghost()
                    .small()
                    .label(locale.text("fuzukue-client-new-memo"))
                    .disabled(!self.tabs_available())
                    .on_click(self.add_action(popup, cx, |this, window, cx| {
                        this.create_memo(window, cx);
                    })),
            )
            .child(
                Button::new("open-file")
                    .ghost()
                    .small()
                    .label(locale.text("fuzukue-client-open-file"))
                    .on_click(self.add_action(popup, cx, |this, window, cx| {
                        this.pick_document(window, cx);
                    })),
            )
            .child(
                Button::new("new-thread")
                    .ghost()
                    .small()
                    .label(locale.text("fuzukue-client-new-thread"))
                    .disabled(!self.tabs_available())
                    .on_click(self.add_action(popup, cx, |this, window, cx| {
                        this.create_thread(window, cx);
                    })),
            )
    }

    fn add_action(
        &self,
        popup: &WeakEntity<PopoverState>,
        cx: &Context<Self>,
        action: impl Fn(&mut Client, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static {
        let popup = popup.clone();
        let view = cx.weak_entity();
        move |_, window, cx| {
            let _ = popup.update(cx, |menu, cx| menu.dismiss(window, cx));
            let _ = view.update(cx, |this, cx| action(this, window, cx));
        }
    }

    fn global_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.address;
        let locale = self.locale;
        let sounds = self.sound_setting.clone();
        let roots: Entity<Vec<String>> = cx.new(|_| Vec::new());
        let list = roots.clone();
        cx.spawn(async move |_, cx| {
            if let Ok(documents) = document_roots(address).await {
                let _ = roots.update(cx, |roots, cx| {
                    *roots = documents.into_iter().map(|root| root.name).collect();
                    cx.notify();
                });
            }
        })
        .detach();
        window.open_dialog(cx, move |dialog, _, cx| {
            let settings = sounds.read(cx);
            let enabled = settings.enabled;
            let sound_error = settings.error.clone();
            let watch_status = settings.watch_status;
            let event_count = settings.event_count;
            let playback = settings.playback.clone();
            let test_sounds = sounds.clone();
            let sounds = sounds.clone();
            dialog
                .title(locale.text("fuzukue-client-global-settings"))
                .w(px(380.))
                .child(
                    v_flex()
                        .gap_3()
                        .child(div().child(format!(
                            "{} · {address}",
                            locale.text("fuzukue-client-server-address")
                        )))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(locale.text("fuzukue-client-theme"))
                                .child(
                                    Button::new("theme-light")
                                        .ghost()
                                        .small()
                                        .label(locale.text("fuzukue-client-theme-light"))
                                        .on_click(|_, window, cx| {
                                            Theme::change(ThemeMode::Light, Some(window), cx)
                                        }),
                                )
                                .child(
                                    Button::new("theme-dark")
                                        .ghost()
                                        .small()
                                        .label(locale.text("fuzukue-client-theme-dark"))
                                        .on_click(|_, window, cx| {
                                            Theme::change(ThemeMode::Dark, Some(window), cx)
                                        }),
                                ),
                        )
                        .child(h_flex().gap_2()
                            .child(locale.text("fuzukue-client-notification-sounds"))
                            .child(Button::new("notification-sounds")
                                .label(locale.text(if enabled {
                                    "fuzukue-client-notification-sounds-on"
                                } else {
                                    "fuzukue-client-notification-sounds-off"
                                }))
                                .small()
                                .ghost()
                                .on_click(move |_, _, cx| {
                                    sounds.update(cx, |setting, cx| {
                                        setting.toggle();
                                        cx.notify();
                                    });
                                })))
                        .child(Button::new("test-notification-sound")
                            .label(locale.text("fuzukue-client-sound-test"))
                            .small()
                            .on_click(move |_, window, cx| {
                                test_sounds.update(cx, |setting, cx| setting.play(window, cx));
                            }))
                        .child(div().text_sm().child(format!("{}: {} · {}: {}",
                            locale.text("fuzukue-client-sound-watch"),
                            locale.text(match watch_status {
                                super::alerts::WatchStatus::Ready => "fuzukue-client-sound-watch-ready",
                                super::alerts::WatchStatus::Unsupported => "fuzukue-client-sound-watch-unsupported",
                                super::alerts::WatchStatus::Reconnecting => "fuzukue-client-sound-watch-reconnecting",
                                super::alerts::WatchStatus::Connecting => "fuzukue-client-sound-watch-connecting",
                            }),
                            locale.text("fuzukue-client-sound-events"), event_count)))
                        .children(playback.map(|status| {
                            use super::alerts::Playback;
                            let feedback = div().id("notification-sound-feedback").text_sm();
                            match status {
                                #[cfg(target_os = "linux")]
                                Playback::Playing => feedback.child(locale.text("fuzukue-client-sound-playing")),
                                Playback::Requested => feedback.child(locale.text("fuzukue-client-sound-requested")),
                                Playback::Failed(error) => feedback.text_color(cx.theme().danger).child(format!(
                                    "{}: {error}",
                                    locale.text("fuzukue-client-sound-failed"),
                                )),
                            }
                        }))
                        .children(sound_error.map(|error| div().text_sm().text_color(cx.theme().danger).child(error)))
                        .child(div().child(locale.text("fuzukue-client-environments")))
                        .children(
                            list.read(cx)
                                .iter()
                                .cloned()
                                .map(|root| div().text_sm().child(root)),
                        ),
                )
        });
    }

    fn environment_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.locale;
        let form = ConnectionForm::new(window, cx);
        let path = self.connection_file.clone();
        let details = cx.new(|_| EnvironmentDetails::default());
        let fields = [
            "fuzukue-client-environment-project",
            "fuzukue-client-worker-model",
            "fuzukue-client-owner-key-file",
            "fuzukue-client-local-endpoint",
            "fuzukue-client-wsl-distribution",
            "fuzukue-client-wsl-user",
            "fuzukue-client-ssh-address",
            "fuzukue-client-environment-socket",
        ];
        let inputs = fields.map(|_| cx.new(|cx| InputState::new(window, cx)));
        let view = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let state = details.read(cx);
            let expanded = state.expanded;
            let kind = state.kind;
            let error = state.error.clone();
            let active_fields: &[usize] = match kind {
                None => &[],
                Some(EnvironmentKind::ThisPc) => &[0, 1, 2, 3],
                Some(EnvironmentKind::Wsl) => &[0, 1, 2, 4, 5, 7],
                Some(EnvironmentKind::Address) => &[0, 1, 2, 6, 7],
            };
            let toggle = details.clone();
            let select = details.clone();
            let submit = details.clone();
            let form_for_submit = form.clone();
            let path = path.clone();
            let inputs_for_submit = inputs.clone();
            let view = view.clone();
            dialog
                .title(locale.text("fuzukue-client-add-environment"))
                .w(px(460.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(form.name_field(locale))
                        .when(kind.is_none(), |body| body.child(form.address_field(locale)))
                        .child(
                            Button::new("development-environment-details")
                                .ghost().small()
                                .label(locale.text(if expanded {
                                    "fuzukue-client-hide-environment-details"
                                } else {
                                    "fuzukue-client-environment-details"
                                }))
                                .on_click(move |_, _, cx| toggle.update(cx, |state, cx| {
                                    state.expanded = !state.expanded;
                                    state.kind = None;
                                    state.error = None;
                                    cx.notify();
                                })),
                        )
                        .when(expanded, |body| {
                            body.child(div().text_sm().child(locale.text("fuzukue-client-worker-setup")))
                                .child(h_flex().flex_wrap().gap_1().children(
                                    ENVIRONMENT_KINDS.into_iter().map(|(option, id, label)| {
                                        let select = select.clone();
                                        Button::new(id).ghost().small()
                                            .label(locale.text(label)).selected(kind == Some(option))
                                            .on_click(move |_, _, cx| select.update(cx, |state, cx| {
                                                state.kind = (state.kind != Some(option)).then_some(option);
                                                state.error = None;
                                                cx.notify();
                                            }))
                                    }),
                                ))
                        })
                        .children(active_fields.iter().map(|&index| {
                            v_flex().gap_1()
                                .child(div().text_sm().child(locale.text(fields[index])))
                                .child(Input::new(&inputs[index]))
                        }))
                        .children(error.map(|error| div().text_sm().text_color(cx.theme().danger).child(error))),
                )
                .footer(
                    h_flex().justify_end().child(
                        Button::new("confirm-development-environment")
                            .primary()
                            .label(locale.text("fuzukue-client-add"))
                            .on_click(move |_, window, cx| {
                                if let Some(kind) = kind {
                                    let value = |index: usize| inputs_for_submit[index].read(cx).value().trim().to_owned();
                                    let name = form_for_submit.name.read(cx).value().trim().to_owned();
                                    if name.is_empty() || active_fields.iter().any(|&index| value(index).is_empty()) {
                                        submit.update(cx, |state, cx| {
                                            state.error = Some(locale.text("fuzukue-client-worker-fields-required").into());
                                            cx.notify();
                                        });
                                        return;
                                    }
                                    let connection = match kind {
                                        EnvironmentKind::ThisPc => EnvironmentConnection::ThisPc { endpoint: value(3) },
                                        EnvironmentKind::Wsl => EnvironmentConnection::Wsl {
                                            distro: value(4), user: value(5), socket: value(7),
                                        },
                                        EnvironmentKind::Address => EnvironmentConnection::Address {
                                            address: value(6), socket: value(7),
                                        },
                                    };
                                    let environment = DevelopmentEnvironment {
                                        name, project: value(0), model: value(1), owner_key_file: value(2), connection,
                                    };
                                    let _ = view.update(cx, |this, cx| this.register_environment(environment, cx));
                                } else if let Err(error) = form_for_submit.save(&path, locale, cx) {
                                    submit.update(cx, |state, cx| {
                                        state.error = Some(error);
                                        cx.notify();
                                    });
                                    return;
                                }
                                window.close_dialog(cx);
                            }),
                    ),
                )
        });
    }

    fn register_environment(
        &mut self,
        environment: DevelopmentEnvironment,
        cx: &mut Context<Self>,
    ) {
        let address = self.address;
        cx.spawn(async move |view, cx| {
            let response =
                wire::command(address, &Request::AddDevelopmentEnvironment { environment }).await;
            let _ = view.update(cx, |this, cx| {
                this.document_error = Some(match response {
                    Ok(Response::DevelopmentEnvironmentAdded) => {
                        this.locale.text("fuzukue-client-environment-added").into()
                    }
                    Ok(response) => unexpected(response).to_string(),
                    Err(error) => error.to_string(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn pick_reference_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        DocumentBrowser::open_folder_picker(
            self.address,
            self.locale,
            window,
            cx,
            move |folder, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.select_right_area(Some(RightArea::References), cx);
                    this.save_reference_folder(folder, cx);
                });
            },
        );
    }

    fn save_reference_folder(&mut self, folder: ReferenceFolder, cx: &mut Context<Self>) {
        let address = self.address;
        cx.spawn(async move |view, cx| {
            let response = wire::command(address, &Request::AddReferenceFolder { folder }).await;
            let _ = view.update(cx, |this, cx| {
                match response {
                    Ok(Response::ReferenceFolders { folders }) => this.reference_folders = folders,
                    Ok(response) => this.document_error = Some(unexpected(response).to_string()),
                    Err(error) => this.document_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn title_icon(id: &'static str, label: &'static str, icon: Icon) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .icon(icon)
        .tooltip(label)
        .accessibility_label(label)
}
