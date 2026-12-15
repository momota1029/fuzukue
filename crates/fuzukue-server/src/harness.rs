//! Language selection for server-authored agent instructions.

pub(crate) fn japanese() -> bool {
    fuzukue_proto::compat::env_os("FUZUKUE_HARNESS_LANG").is_some_and(|lang| lang == "ja")
}

macro_rules! harness_text {
    ($en:expr, $ja:expr $(,)?) => {
        if crate::harness::japanese() { $ja } else { $en }
    };
}
