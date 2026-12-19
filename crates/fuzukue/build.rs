#[allow(dead_code)]
#[path = "../fuzukue-proto/src/compat/env.rs"]
mod compat_env;

use std::{path::Path, process::Command};

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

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
            let output = Command::new("cc").arg(format!("-print-file-name={name}")).output().ok()?;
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
        println!("cargo:rustc-link-arg-bin=fuzukue-client={stack_arg}");
        println!("cargo:rustc-link-arg-bin=fuzukue-v3-client={stack_arg}");
    }
    println!("cargo:rustc-check-cfg=cfg(manuscript_fonts)");
    println!("cargo:rerun-if-env-changed=FUZUKUE_MANUSCRIPT_FONT_DIR");
    if let Some(dir) = std::env::var_os("FUZUKUE_MANUSCRIPT_FONT_DIR") {
        let dir = std::path::absolute(dir).expect("locate the manuscript font directory");
        for (name, file) in [
            ("FUZUKUE_MANUSCRIPT_MINCHO", "HaranoAjiMincho-Regular.otf"),
            ("FUZUKUE_MANUSCRIPT_MINCHO_BOLD", "HaranoAjiMincho-Bold.otf"),
            ("FUZUKUE_MANUSCRIPT_GOTHIC", "HaranoAjiGothic-Regular.otf"),
            ("FUZUKUE_MANUSCRIPT_GOTHIC_BOLD", "HaranoAjiGothic-Bold.otf"),
        ] {
            let path = dir.join(file);
            println!("cargo:rerun-if-changed={}", path.display());
            println!("cargo:rustc-env={name}={}", path.display());
        }
        println!("cargo:rustc-cfg=manuscript_fonts");
    }
    println!("cargo:rerun-if-env-changed=FUZUKUE_CLIENT_BUILD_ID");
    println!("cargo:rerun-if-env-changed=LABO_CLIENT_BUILD_ID");
    if let Some(head) = git(&["rev-parse", "--git-path", "HEAD"]) {
        println!("cargo:rerun-if-changed={head}");
        if let Ok(value) = std::fs::read_to_string(&head) {
            if let Some(reference) = value.trim().strip_prefix("ref: ") {
                if let Some(path) = git(&["rev-parse", "--git-path", reference]) {
                    if Path::new(&path).exists() {
                        println!("cargo:rerun-if-changed={path}");
                    }
                }
            }
        }
        if let Some(path) = git(&["rev-parse", "--git-path", "packed-refs"]) {
            if Path::new(&path).exists() {
                println!("cargo:rerun-if-changed={path}");
            }
        }
    }
    let commit = compat_env::env_os_with_warning("FUZUKUE_CLIENT_BUILD_ID", |message| println!("cargo:warning={message}"))
        .and_then(|value| value.into_string().ok())
        .or_else(|| git(&["rev-parse", "HEAD"]))
        .unwrap_or_default();
    assert!(
        commit.is_empty()
            || (matches!(commit.len(), 40 | 64) && commit.bytes().all(|b| b.is_ascii_hexdigit()))
    );
    println!("cargo:rustc-env=FUZUKUE_CLIENT_BUILD_ID={commit}");
}
