use std::path::Path;

// Link the same Explorer and GPUI icon into each Windows executable.
pub fn embed_windows_icon(resources: &Path) {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    for file in ["fuzukue.rc", "fuzukue.ico"] {
        println!("cargo:rerun-if-changed={}", resources.join(file).display());
    }
    embed_resource::compile(
        resources.join("fuzukue.rc"),
        embed_resource::ParamsIncludeDirs([resources]),
    )
    .manifest_required()
    .expect("compile the Windows icon resource");
}
