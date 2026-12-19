use fuzukue_i18n::{FluentArgs, Locale};
use gpui_kit::{
    base::{Selectable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        v_flex, ActiveTheme as _, Theme, WindowExt as _,
    },
    div,
    prelude::*,
    px, uniform_list, App, Context, Entity, Global, Pixels, SharedString, UniformListScrollHandle,
    WeakEntity, Window,
};

pub(super) use super::font_preferences::FontChoice;
use super::font_preferences::{Preferences, SIZES};
use super::{files_tab::FilesTab, preferences};
use crate::{desk_ui, sizes::{touch_button, TARGET_GAP, TOUCH_TARGET}};

const DEFAULT_FONT: FontChoice = FontChoice {
    family: None,
    size: None,
};

impl FontChoice {
    pub(super) fn styled<E: Styled + IntoElement>(&self, element: E) -> E {
        element
            .when_some(self.family.as_deref(), |element, family| {
                element.font_family(family.to_owned())
            })
            .when_some(self.size(), |element, size| element.text_size(size))
    }

    pub(super) fn size(&self) -> Option<Pixels> {
        self.size
            .filter(|size| SIZES.contains(size))
            .map(|size| px(f32::from(size)))
    }
}

struct Fonts {
    preferences: Preferences,
    theme_family: SharedString,
    theme_size: Pixels,
}

impl Global for Fonts {}

pub(super) fn restore(cx: &mut App) {
    if !cx.has_global::<Fonts>() {
        cx.set_global(Fonts {
            preferences: Preferences::load(&super::client_state_dir()).unwrap_or_default(),
            theme_family: cx.theme().font_family.clone(),
            theme_size: cx.theme().font_size,
        });
        apply_ui(cx);
    }
}

pub(super) fn theme_changed(cx: &mut App) {
    if cx.has_global::<Fonts>() {
        let family = cx.theme().font_family.clone();
        let size = cx.theme().font_size;
        let fonts = cx.global_mut::<Fonts>();
        fonts.theme_family = family;
        fonts.theme_size = size;
        apply_ui(cx);
    }
}

fn apply_ui(cx: &mut App) {
    let fonts = cx.global::<Fonts>();
    let ui = &fonts.preferences.ui;
    let family = ui
        .family
        .clone()
        .map_or_else(|| fonts.theme_family.clone(), Into::into);
    let size = ui.size().unwrap_or(fonts.theme_size);
    Theme::update(cx, |theme| {
        theme.font_family = family;
        theme.font_size = size;
    });
}

pub(super) fn editing(cx: &App) -> &FontChoice {
    cx.try_global::<Fonts>()
        .map_or(&DEFAULT_FONT, |fonts| &fonts.preferences.editing)
}

pub(super) fn theme_size(cx: &App) -> Pixels {
    cx.try_global::<Fonts>()
        .map_or_else(|| cx.theme().font_size, |fonts| fonts.theme_size)
}

pub(super) fn prose_editor<E: Styled + IntoElement>(element: E, scale: f32, cx: &App) -> E {
    let family = cx.try_global::<Fonts>().map_or_else(
        || cx.theme().font_family.clone(),
        |fonts| fonts.theme_family.clone(),
    );
    editing(cx).styled(
        element
            .font_family(family)
            .text_size(theme_size(cx) * scale),
    )
}

#[derive(Clone)]
pub(super) enum Target {
    Ui,
    Editing,
    Files(WeakEntity<FilesTab>),
}

impl Target {
    fn id(&self) -> &'static str {
        match self {
            Self::Ui => "font-ui",
            Self::Editing => "font-editing",
            Self::Files(_) => "font-pane",
        }
    }

    fn title(&self, locale: Locale) -> &'static str {
        locale.text(match self {
            Self::Ui => "fuzukue-client-ui-font",
            Self::Editing => "fuzukue-client-editing-font",
            Self::Files(_) => "fuzukue-client-files-font",
        })
    }

    fn default_label(&self, locale: Locale) -> &'static str {
        locale.text(match self {
            Self::Files(_) => "fuzukue-client-font-follow-app",
            _ => "fuzukue-client-font-default",
        })
    }

    fn current(&self, cx: &App) -> FontChoice {
        match self {
            Self::Ui => cx
                .try_global::<Fonts>()
                .map_or_else(FontChoice::default, |fonts| fonts.preferences.ui.clone()),
            Self::Editing => editing(cx).clone(),
            Self::Files(pane) => pane
                .upgrade()
                .map_or_else(FontChoice::default, |pane| pane.read(cx).font().clone()),
        }
    }

    fn select(&self, value: Value, cx: &mut App) {
        let mut choice = self.current(cx);
        match value {
            Value::Family(family) => choice.family = family,
            Value::Size(size) => choice.size = size,
        }
        if let Self::Files(pane) = self {
            let _ = pane.update(cx, |pane, cx| pane.set_font(choice, cx));
            return;
        }
        restore(cx);
        let prefs = &mut cx.global_mut::<Fonts>().preferences;
        match self {
            Self::Ui => prefs.ui = choice,
            Self::Editing => prefs.editing = choice,
            Self::Files(_) => unreachable!(),
        }
        if let Err(error) = preferences::save(&Preferences::path(&super::client_state_dir()), prefs)
        {
            eprintln!("Could not save font preferences: {error:#}");
        }
        apply_ui(cx);
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Value {
    Family(Option<String>),
    Size(Option<u8>),
}

impl Value {
    fn kind(&self) -> (&'static str, &'static str) {
        match self {
            Self::Family(_) => ("family", "fuzukue-client-font-family"),
            Self::Size(_) => ("size", "fuzukue-client-font-size"),
        }
    }

    fn label(&self, default: &str, locale: Locale) -> String {
        match self {
            Self::Family(Some(name)) => name.clone(),
            Self::Size(Some(size)) => {
                let mut args = FluentArgs::new();
                args.set("size", i64::from(*size));
                locale.format("fuzukue-client-font-pixels", &args)
            }
            _ => default.to_owned(),
        }
    }
}

pub(super) fn controls(target: Target, locale: Locale, cx: &App) -> impl IntoElement {
    let choice = target.current(cx);
    let size = choice.size.filter(|size| SIZES.contains(size));
    v_flex()
        .w_full()
        .gap_1()
        .when(!matches!(&target, Target::Files(_)), |panel| {
            panel.child(div().font_semibold().child(target.title(locale)))
        })
        .child(h_flex().gap(TARGET_GAP).children(
            [Value::Family(choice.family), Value::Size(size)].map(|value| {
                let target = target.clone();
                let (id, key) = value.kind();
                let field = locale.text(key);
                let label = value.label(target.default_label(locale), locale);
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().child(field))
                    .child(
                        touch_button(format!("{}-{id}", target.id()))
                            .outline()
                            .w_full()
                            .overflow_hidden()
                            .dropdown_caret(true)
                            .accessibility_label(format!(
                                "{} · {field} · {label}",
                                target.title(locale)
                            ))
                            .label(label)
                            .on_click(move |_, window, cx| {
                                FontPicker::open(target.clone(), value.clone(), locale, window, cx)
                            }),
                    )
            }),
        ))
}

struct FontPicker {
    target: Target,
    options: Vec<Value>,
    selected: Value,
    locale: Locale,
    search: Option<Entity<InputState>>,
    scroll: UniformListScrollHandle,
}

impl FontPicker {
    fn open(target: Target, selected: Value, locale: Locale, window: &mut Window, cx: &mut App) {
        let (_, field) = selected.kind();
        let picker = cx.new(|cx| {
            let (options, search) = match &selected {
                Value::Family(_) => {
                    let mut options = vec![Value::Family(None)];
                    options.extend(
                        cx.text_system()
                            .all_font_names()
                            .into_iter()
                            .map(|family| Value::Family(Some(family))),
                    );
                    let search = cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(locale.text("fuzukue-client-font-search"))
                    });
                    cx.observe(&search, |picker: &mut Self, _, cx| {
                        picker.scroll = UniformListScrollHandle::new();
                        cx.notify();
                    })
                    .detach();
                    (options, Some(search))
                }
                Value::Size(_) => {
                    let mut options = vec![Value::Size(None)];
                    options.extend(SIZES.map(|size| Value::Size(Some(size))));
                    (options, None)
                }
            };
            Self {
                target,
                options,
                selected,
                locale,
                search,
                scroll: UniformListScrollHandle::new(),
            }
        });
        window.open_dialog(cx, move |dialog, w, cx| {
            dialog
                .close_button(false)
                .w(desk_ui::dialog_width(w, 440.))
                .title(desk_ui::dialog_title(desk_ui::SETTINGS, locale.text(field), locale, cx))
                .child(picker.clone())
        });
    }
}

impl Render for FontPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.as_ref().map_or_else(String::new, |search| {
            search.read(cx).value().trim().to_lowercase()
        });
        let default = self.target.default_label(self.locale);
        let rows: Vec<_> = self
            .options
            .iter()
            .enumerate()
            .filter_map(|(index, option)| {
                let label = option.label(default, self.locale);
                (index == 0 || query.is_empty() || label.to_lowercase().contains(&query))
                    .then(|| (index, label, option.clone(), *option == self.selected))
            })
            .collect();
        let target = self.target.clone();
        let (id, _) = self.selected.kind();
        let height = (TOUCH_TARGET * rows.len() as f32).min(window.viewport_size().height * 0.5);
        v_flex()
            .gap(TARGET_GAP)
            .children(self.search.as_ref().map(|input| {
                Input::new(input)
                    .h(TOUCH_TARGET)
                    .aria_label(self.locale.text("fuzukue-client-font-search"))
            }))
            .when(!query.is_empty() && rows.len() == 1, |panel| {
                panel.child(desk_ui::status(self.locale.text("fuzukue-client-search-empty"), false, cx))
            })
            .child(
                uniform_list("font-options", rows.len(), move |range, _, _| {
                    range
                        .map(|row| {
                            let (index, label, value, selected) = &rows[row];
                            let value = value.clone();
                            let target = target.clone();
                            touch_button(format!("{}-{id}-option-{index}", target.id()))
                                .ghost()
                                .selected(*selected)
                                .h(TOUCH_TARGET)
                                .w_full()
                                .justify_start()
                                .label(label.clone())
                                .on_click(move |_, window, cx| {
                                    target.select(value.clone(), cx);
                                    window.close_dialog(cx);
                                })
                        })
                        .collect::<Vec<Button>>()
                })
                .track_scroll(&self.scroll)
                .w_full()
                .h(height),
            )
    }
}

#[cfg(test)]
#[test]
fn font_preferences_round_trip() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let profile = temp.path().join("client");
    let path = Preferences::path(&profile);
    assert!(Preferences::load(&profile).is_none());
    preferences::save(&path, &serde_json::json!({"ui":{"family":"Inter"}}))?;
    let mut prefs = Preferences::load(&profile).unwrap();
    assert_eq!(
        prefs.ui,
        FontChoice {
            family: Some("Inter".into()),
            size: None
        }
    );
    assert_eq!(prefs.editing, DEFAULT_FONT);

    prefs.ui.size = Some(18);
    prefs.editing = FontChoice {
        family: Some("DejaVu Sans Mono".into()),
        size: Some(20),
    };
    preferences::save(&path, &prefs)?;
    assert_eq!(Preferences::load(&profile), Some(prefs));
    Ok(())
}

pub(super) fn desk_font(target: &str, family: &str, size: u32, cx: &mut App) -> bool {
    let Ok(size) = u8::try_from(size) else { return false };
    if !SIZES.contains(&size) || family != "default" && !cx.text_system().all_font_names().iter().any(|name| name == family) { return false; }
    let target = match target {
        "ui" => Target::Ui, "editing" => Target::Editing, _ => return false,
    };
    target.select(Value::Family((family != "default").then(||family.to_owned())), cx);
    target.select(Value::Size(Some(size)),cx);
    cx.refresh_windows();
    true
}
