use anyhow::{bail, ensure, Context, Result};
use rustix::fs::{self as unix, Mode, OFlags};
use std::{
    fs::{self, File},
    os::unix::fs::MetadataExt,
    path::{Component, Path},
};

pub(super) fn secret(name: &[u8]) -> bool {
    let name = String::from_utf8_lossy(name).to_ascii_lowercase();
    matches!(
        name.as_str(),
        ".env" | ".envrc" | ".ssh" | "keystore.properties" | "remote-token"
    ) || name.starts_with(".env.")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name.ends_with(".p12")
        || name.ends_with(".pfx")
}
/// Open every component without following symlinks, including after a path check.
pub(crate) fn open(path: &Path) -> Result<File> {
    super::absolute(path)?;
    let mut parts = path.components().peekable();
    ensure!(
        parts.next() == Some(Component::RootDir),
        "Expected an absolute workspace path"
    );
    let mut file = File::from(unix::open(
        "/",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    while let Some(Component::Normal(name)) = parts.next() {
        let mut flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        if parts.peek().is_some() {
            flags |= OFlags::DIRECTORY;
        }
        file = File::from(unix::openat(&file, name, flags, Mode::empty())?);
    }
    Ok(file)
}

pub(super) fn regular(file: &File) -> Result<fs::Metadata> {
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "Only regular files can be read");
    ensure!(meta.nlink() == 1, "Access denied to a hard-linked file");
    Ok(meta)
}
pub(super) fn text(bytes: &[u8]) -> Result<&str> {
    if bytes.starts_with(b"%PDF-")
        || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
    {
        bail!("Image or PDF refused. Use the existing image viewer, open_file, or locate_pdf.");
    }
    ensure!(
        !bytes.contains(&0),
        "Binary file refused. Only UTF-8 text is supported."
    );
    std::str::from_utf8(bytes)
        .context("Binary or non-UTF-8 file refused. Only UTF-8 text is supported.")
}

pub(super) fn media(path: &Path) -> Result<()> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    ensure!(
        !matches!(
            extension.as_str(),
            "pdf"
                | "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "bmp"
                | "tif"
                | "tiff"
                | "ico"
                | "avif"
                | "heic"
                | "svg"
        ),
        "Image or PDF refused. Use the existing image viewer, open_file, or locate_pdf."
    );
    Ok(())
}
