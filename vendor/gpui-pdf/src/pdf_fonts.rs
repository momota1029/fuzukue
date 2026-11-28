use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicBool, Ordering},
};

use hayro::hayro_interpret::{
    InterpreterSettings,
    font::{FontData, FontQuery},
    hayro_cmap::CidFamily,
};

#[cfg(pdf_japanese_fonts)]
static JAPANESE: LazyLock<Option<(FontData, FontData)>> = LazyLock::new(|| {
    let mincho = include_bytes!(concat!(
        env!("FUZUKUE_PDF_FONT_DIR"),
        "/HaranoAjiMincho-Regular.otf"
    ));
    let gothic = include_bytes!(concat!(
        env!("FUZUKUE_PDF_FONT_DIR"),
        "/HaranoAjiGothic-Medium.otf"
    ));
    Some((Arc::new(mincho.as_slice()), Arc::new(gothic.as_slice())))
});

#[cfg(not(pdf_japanese_fonts))]
static JAPANESE: LazyLock<Option<(FontData, FontData)>> = LazyLock::new(|| None);

/// Hayro's default substitutions cover the standard Latin fonts. Preserve the
/// Adobe-Japan1 character collection when a PDF omits its Japanese font.
pub(crate) fn interpreter_settings(missing_font: Option<Arc<AtomicBool>>) -> InterpreterSettings {
    let mut settings = InterpreterSettings::default();
    let default = settings.font_resolver;
    settings.font_resolver = Arc::new(move |query| {
        if let FontQuery::Fallback(font) = query
            && font.character_collection.as_ref().is_some_and(|cc| cc.family == CidFamily::AdobeJapan1)
        {
            if let Some((mincho, gothic)) = JAPANESE.as_ref() {
                let sans = font.post_script_name.as_deref()
                    .is_some_and(|name| name.to_ascii_lowercase().contains("gothic"));
                return Some((if sans { gothic.clone() } else { mincho.clone() }, 0));
            }
            if let Some(missing_font) = &missing_font {
                missing_font.store(true, Ordering::Relaxed);
            }
            return None;
        }
        default(query)
    });
    settings
}
