use gpui_kit::{App, Application, AssetSource};
use std::sync::{Mutex, MutexGuard};

// Each headless app allocates a dispatcher and a worker pool. The component
// catalog also has one process-wide locale, so only one test app can own it.
static HEADLESS_APP: Mutex<()> = Mutex::new(());

pub(crate) struct HeadlessApp {
    app: Application,
    locale: ComponentLocale,
}

struct ComponentLocale {
    previous_app: fuzukue_i18n::Locale,
    previous_component: String,
    _guard: MutexGuard<'static, ()>,
}

impl Drop for ComponentLocale {
    fn drop(&mut self) {
        crate::i18n::set_test_locale(self.previous_app);
        gpui_kit::component::set_locale(&self.previous_component);
    }
}

pub(crate) fn headless() -> HeadlessApp {
    let guard = HEADLESS_APP.lock().unwrap_or_else(|error| error.into_inner());
    let locale = ComponentLocale {
        previous_app: crate::i18n::current(),
        previous_component: gpui_kit::component::locale().to_string(),
        _guard: guard,
    };
    crate::i18n::apply(fuzukue_i18n::Locale::JAPANESE.tag());
    HeadlessApp { app: gpui_kit::platform::headless(), locale }
}

impl HeadlessApp {
    pub(crate) fn with_assets(self, assets: impl AssetSource) -> Self {
        Self { app: self.app.with_assets(assets), locale: self.locale }
    }

    pub(crate) fn run(self, launch: impl FnOnce(&mut App) + 'static) {
        let Self { app, locale: _locale } = self;
        app.run(launch);
    }
}
