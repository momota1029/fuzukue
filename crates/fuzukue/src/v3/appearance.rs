//! The application palette is shared by the GPUI windows. The paper
//! preference only affects the on-screen preview.
use super::*;
use gpui_kit::component::{
    button::Button,
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    switch::Switch,
    v_flex, ActiveTheme as _,
};
use gpui_kit::{base::StyledExt as _, div};
use std::{cell::Cell, path::Path};

thread_local! {static DARK:Cell<bool>=const{Cell::new(false)};}

pub fn rgb(color: u32) -> gpui_kit::Rgba {
    let night = match color {
        0xffffff => 0x1e252b,
        0x203138 | 0x223c38 => 0xe5edf0,
        0x657876 | 0x516469 => 0xa9bdbb,
        0x126759 | 0x0e584b | 0x08463b => 0x79d7bc,
        0xdfe6e3 | 0xe1e8e5 | 0xd4e3de | 0xc9e5d7 => 0x37454d,
        0xf6f8f7 | 0xf7f9f8 | 0xf8faf9 | 0xf5f8f6 | 0xf5f8f7 => 0x181f25,
        0xe9eeeb | 0xe9efec => 0x11171c,
        0xf3f6f5 | 0xedf3f0 | 0xeff6f4 | 0xf0f8f5 => 0x27343b,
        0xe2f1eb | 0xe5f3ee | 0xddeee7 => 0x20453f,
        0xfff4dc | 0xfff5e9 | 0xfff0ea => 0x49342d,
        0xa2372b | 0x983d2d | 0xb42318 | 0x883f1d | 0x9a462a => 0xffac99,
        0x4167a0 | 0x276780 | 0x1463d0 => 0x8acaff,
        0x754999 => 0xc6abff,
        0x995322 => 0xfeb475,
        _ => color,
    };
    gpui_kit::rgb(if DARK.get() { night } else { color })
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Style {
    pub dark: bool,
    #[serde(default)]
    invert_pdf_lightness: bool,
    ui: String,
    code: String,
    #[serde(skip)]
    defaults: [String; 2],
}

impl Style {
    fn paper_tone(&self) -> paper::Tone {
        if self.dark && self.invert_pdf_lightness {
            paper::Tone::Inverted
        } else {
            paper::Tone::Original
        }
    }

    pub fn load(profile: &Path, w: &mut Window, cx: &mut gpui_kit::App) -> Self {
        let mut style: Self = std::fs::read(profile.join("appearance.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        style.defaults = [
            cx.theme().font_family.to_string(),
            cx.theme().mono_font_family.to_string(),
        ];
        style.apply(w, cx);
        style
    }
    fn apply(&self, w: &mut Window, cx: &mut gpui_kit::App) {
        DARK.set(self.dark);
        cx.set_global(self.paper_tone());
        Theme::change(
            if self.dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            Some(w),
            cx,
        );
        Theme::update(cx, |theme| {
            theme.font_family = if self.ui.is_empty() {
                self.defaults[0].clone()
            } else {
                self.ui.clone()
            }
            .into();
        });
        cx.refresh_windows();
    }
    pub fn code_family(&self) -> String {
        if self.code.is_empty() {
            self.defaults[1].clone()
        } else {
            self.code.clone()
        }
    }
}

impl Desk {
    fn apply_appearance(&mut self, w: &mut Window, cx: &mut Cx) {
        self.appearance.apply(w, cx);
        let save = || -> Result<()> {
            let mut tmp = tempfile::NamedTempFile::new_in(&self.config.profile)?;
            serde_json::to_writer(&mut tmp, &self.appearance)?;
            tmp.persist(self.config.profile.join("appearance.json"))?;
            Ok(())
        };
        if let Err(err) = save() {
            self.status = err.to_string()
        }
        cx.notify()
    }
    pub fn appearance_panel(&self, cx: &Cx) -> impl IntoElement {
        let mut panel = v_flex()
            .gap_4()
            .child(div().font_semibold().child(tr!("v3-appearance")));
        let mut choices = h_flex().gap_2();
        for (is_dark, title) in [(false, tr!("v3-light")), (true, tr!("v3-dark"))] {
            choices = choices.child(
                Button::new(format!("mode-{is_dark}"))
                    .label(format!(
                        "{}{}",
                        if self.appearance.dark == is_dark {
                            "✓ "
                        } else {
                            ""
                        },
                        title
                    ))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.appearance.dark = is_dark;
                        s.apply_appearance(w, cx)
                    })),
            );
        }
        panel = panel.child(choices).child(
            v_flex()
                .gap_1()
                .child(
                    Switch::new("invert-pdf-lightness")
                        .label(tr!("v3-invert-pdf-lightness"))
                        .color(rgb(0x126759))
                        .checked(self.appearance.invert_pdf_lightness)
                        .on_change(cx.listener(|s, checked: &bool, w, cx| {
                            s.appearance.invert_pdf_lightness = *checked;
                            s.apply_appearance(w, cx)
                        })),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(0x657876))
                        .child(tr!("v3-invert-pdf-tip")),
                ),
        );
        for (is_code, title, current) in [
            (false, tr!("v3-font-ui"), &self.appearance.ui),
            (true, tr!("v3-font-code"), &self.appearance.code),
        ] {
            let owner = cx.weak_entity();
            let selected = current.clone();
            let default = tr!("v3-font-default");
            panel = panel.child(
                v_flex().gap_1().child(title).child(
                    Button::new(format!("font-{is_code}"))
                        .w(px(300.))
                        .label(format!(
                            "{}  ▾",
                            if current.is_empty() { default } else { current }
                        ))
                        .dropdown_menu(move |mut menu, _, cx| {
                            let mut names = cx.text_system().all_font_names();
                            names.sort();
                            names.dedup();
                            for name in std::iter::once(String::new()).chain(names) {
                                let desk = owner.clone();
                                let label = if name.is_empty() {
                                    default.to_string()
                                } else {
                                    name.clone()
                                };
                                menu = menu.item(
                                    PopupMenuItem::new(label)
                                        .checked(selected == name)
                                        .on_click(move |_, w, cx| {
                                            let _ = desk.update(cx, |s, cx| {
                                                if is_code {
                                                    s.appearance.code = name.clone()
                                                } else {
                                                    s.appearance.ui = name.clone()
                                                }
                                                s.apply_appearance(w, cx)
                                            });
                                        }),
                                );
                            }
                            menu
                        }),
                ),
            );
        }
        panel.child(div().text_color(rgb(0x657876)).child(tr!("v3-font-tip")))
    }
}

#[test]
fn pdf_inversion_is_opt_in_and_remembered_across_theme_changes() {
    let mut style: Style =
        serde_json::from_str(r#"{"dark":true,"ui":"Sans","code":"Mono"}"#).unwrap();
    assert_eq!(style.paper_tone(), paper::Tone::Original);
    assert_eq!(style.code_family(), "Mono");
    style.invert_pdf_lightness = true;
    assert_eq!(style.paper_tone(), paper::Tone::Inverted);
    style.dark = false;
    let mut loaded: Style = serde_json::from_slice(&serde_json::to_vec(&style).unwrap()).unwrap();
    assert_eq!(loaded.paper_tone(), paper::Tone::Original);
    loaded.dark = true;
    assert_eq!(loaded.paper_tone(), paper::Tone::Inverted);
    assert_eq!(loaded.ui, "Sans");
}
