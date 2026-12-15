use fuzukue_i18n::Locale;

#[cfg(not(test))]
static CURRENT: std::sync::RwLock<Locale> = std::sync::RwLock::new(Locale::JAPANESE);

#[cfg(test)]
thread_local! {
    static CURRENT: std::cell::Cell<Locale> = const { std::cell::Cell::new(Locale::JAPANESE) };
}

#[cfg(not(test))]
pub(crate) fn current() -> Locale {
    *CURRENT.read().unwrap()
}

#[cfg(test)]
pub(crate) fn current() -> Locale {
    CURRENT.get()
}

#[cfg(test)]
pub(crate) fn set_test_locale(locale: Locale) {
    CURRENT.set(locale);
}

pub(crate) fn apply(preference: &str) {
    let locale = if preference == "system" {
        sys_locale::get_locales().find_map(|tag| Locale::supported(&tag))
    } else {
        Locale::supported(preference)
    }
    .unwrap_or(Locale::JAPANESE);
    #[cfg(not(test))]
    {
        *CURRENT.write().unwrap() = locale;
    }
    #[cfg(test)]
    set_test_locale(locale);
    gpui_kit::component::set_locale(locale.tag());
}

