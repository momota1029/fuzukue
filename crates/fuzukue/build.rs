use std::path::Path;

#[path = "assets/app-icon/windows/embed.rs"]
mod app_icon;

// Native Linux tests may share the runtime-only X11 installation used by
// scripts/shot.sh. Keep the fallback linker names local to this build.
#[cfg(target_os = "linux")]
fn x11_link_names() {
    if std::env::var_os("HOST") != std::env::var_os("TARGET") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    for (lib, abi) in [("xcb", 1), ("xkbcommon", 0), ("xkbcommon-x11", 0)] {
        let find = |name: &str| {
            let output = std::process::Command::new("cc").arg(format!("-print-file-name={name}")).output().ok()?;
            let path = std::path::PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
            (path.is_absolute() && path.is_file()).then_some(path)
        };
        let name = format!("lib{lib}.so");
        if find(&name).is_none() {
            if let Some(runtime) = find(&format!("{name}.{abi}")) {
                let link = out.join(name);
                let _ = std::fs::remove_file(&link);
                std::os::unix::fs::symlink(runtime, link).unwrap();
                println!("cargo:rustc-link-search=native={}", out.display());
            }
        }
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    x11_link_names();
    println!("cargo:rerun-if-changed=build.rs");
    app_icon::embed_windows_icon(Path::new("assets/app-icon/windows"));
    // Document viewer startup in debug builds exceeds Windows' 1 MiB default
    // main-thread stack. GPUI must run on that thread, so set the PE
    // stack reservation rather than moving the event loop to a worker thread.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let stack_arg = if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            "/STACK:16777216"
        } else {
            "-Wl,--stack,16777216"
        };
        println!("cargo:rustc-link-arg-bin=fuzukue-v3-client={stack_arg}");
    }
}
