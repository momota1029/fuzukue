//! The worker copies one local image to the manuscript owner. Only a successful
//! receipt supplies the name for the editor's single insertion.
use std::{
    fs::File,
    io::{Cursor, Read as _},
    path::{Path, PathBuf},
};

use anyhow::{bail, ensure, Context as _, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fuzukue_v3::{
    wire::Remote,
    yumark_images::{matches_image, valid_name, MAX_YUMARK_IMAGE_BYTES},
    Reply, Request,
};
use image::ImageReader;

struct Picture {
    name: String,
    bytes: Vec<u8>,
    dimensions: (u32, u32),
}

fn local_picture(path: &Path) -> Result<Picture> {
    let format_hint = tr!("v3-image-type");
    ensure!(path.symlink_metadata()?.is_file(), "{format_hint}");
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .context(format_hint)?;
    // Reserve room for the owner's collision suffix (-999) within 180 bytes.
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| s.len() <= 176 && valid_name(s))
        .map(str::to_owned)
        .unwrap_or_else(|| format!("image.{ext}"));
    ensure!(valid_name(&name), "{format_hint}");

    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_YUMARK_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_YUMARK_IMAGE_BYTES, tr!("v3-image-limit"));
    ensure!(matches_image(&name, &bytes), tr!("v3-image-extension"));
    let format = image::ImageFormat::from_path(&name)?;
    let (w, h) = ImageReader::with_format(Cursor::new(&bytes), format).into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && w <= 8192 && h <= 8192 && w * h <= 16_777_216,
        tr!("v3-image-size")
    );
    // A header alone is insufficient. Reject damaged data before creating
    // a file on the remote host, using the same decoder as the paper.
    image::load_from_memory_with_format(&bytes, format)?;
    Ok(Picture {
        name,
        bytes,
        dimensions: (w, h),
    })
}

pub fn upload(
    remote: &mut Remote,
    file: &str,
    path: PathBuf,
    sheet: (f32, f32),
    center: (f32, f32),
    source: &str,
    at: usize,
) -> Result<String> {
    ensure!(
        sheet.0.is_finite()
            && sheet.1.is_finite()
            && sheet.0 >= 1.
            && sheet.1 >= 1.
            && center.0.is_finite()
            && center.1.is_finite(),
        tr!("v3-image-position")
    );
    let (name, dimensions) = import(remote, file, path)?;
    Ok(command(&name, dimensions, sheet, center, source, at))
}

/// Use the name assigned by the owner, including any collision suffix.
pub fn import(remote: &mut Remote, file: &str, path: PathBuf) -> Result<(String, (u32, u32))> {
    let picture = local_picture(&path)?;
    let Reply::Imported { name } = remote.call(Request::Import {
        file: file.to_owned(),
        name: picture.name,
        bytes: STANDARD.encode(&picture.bytes),
    })?
    else {
        bail!(tr!("v3-image-unconfirmed"))
    };
    ensure!(matches_image(&name, &picture.bytes), tr!("v3-image-name"));
    Ok((name, picture.dimensions))
}

// The v3 drop event already carries the center in paper points.
fn command(
    name: &str,
    dimensions: (u32, u32),
    sheet: (f32, f32),
    center: (f32, f32),
    source: &str,
    at: usize,
) -> String {
    let (w, h) = (dimensions.0 as f32, dimensions.1 as f32);
    let factor = (sheet.0 / 3. / w).min(sheet.1 / 2. / h);
    let width = (w * factor).round().max(1.) as u32;
    let height = (h * factor).round().max(1.) as u32;
    let axis = |page: f32, pos: f32, size: u32| {
        ((pos - size as f32 / 2.).round() as u32).min((page as u32).saturating_sub(size))
    };
    let (x, y) = (
        axis(sheet.0, center.0, width),
        axis(sheet.1, center.1, height),
    );
    let nl = if source.contains("\r\n") {
        "\r\n"
    } else if source.contains('\r') {
        "\r"
    } else {
        "\n"
    };
    let command = if fuzukue_v3::layout::uses_frames(source) {
        "overlay"
    } else {
        "place"
    };
    let spacing = crate::indent::panel(source, at, nl);
    format!(
        r#"{}\{command}(x={x}, y={y}, width={width}, height={height}, wrap=false){{\image("{name}")}}{}"#,
        spacing.before, spacing.after
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_v3::wire::{self, Endpoint};
    use std::{fs, net::TcpListener};

    #[test]
    fn copy_uses_confirmed_name_and_paper_points() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("図.png");
        image::RgbImage::new(20, 10).save(&path)?;
        let expected = fs::read(&path)?;
        let server = TcpListener::bind("127.0.0.1:0")?;
        let mut remote = Endpoint::new(server.local_addr()?, None)?.connection();
        let thread = std::thread::spawn(move || -> Result<()> {
            let mut io: wire::Pipe = Box::new(server.accept()?.0);
            let Request::Import { file, name, bytes } = wire::read(&mut io)? else {
                bail!("expected import")
            };
            assert_eq!(file, "main.yu");
            assert_eq!(name, "図.png");
            assert_eq!(STANDARD.decode(bytes)?, expected);
            wire::write(
                &mut io,
                &Reply::Imported {
                    name: "図-2.png".into(),
                },
            )
        });
        let text = upload(
            &mut remote,
            "main.yu",
            path,
            (720., 405.),
            (300., 120.),
            "a\r\nb",
            4,
        )?;
        thread.join().unwrap()?;
        assert_eq!(text,"\r\n\r\n\\place(x=180, y=60, width=240, height=120, wrap=false){\\image(\"図-2.png\")}\r\n\r\n");
        assert_eq!(
            command("x.png", (1200, 600), (720., 405.), (720., 405.), "", 0),
            "\n\n\\place(x=480, y=285, width=240, height=120, wrap=false){\\image(\"x.png\")}\n\n"
        );
        assert!(command(
            "x.png",
            (1200, 600),
            (720., 405.),
            (720., 405.),
            "\\frame[題]{}",
            0
        )
        .contains(r"\overlay(x=480, y=285,"));
        Ok(())
    }

    #[test]
    fn dropped_image_stays_in_the_current_stage() {
        let source = "...\r\n\r\n\\slide[図]:\r\n    写真\r\n    \\pause()\r\n    説明";
        let at = source.find("\\pause").unwrap();
        let panel = command("x.png", (100, 85), (720., 405.), (60., 60.), source, at);
        assert!(panel.starts_with("\\place("));
        assert!(panel.ends_with("\r\n\r\n    "));
    }

    #[test]
    fn validate_before_upload() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("a (1).JPG");
        image::RgbImage::new(10, 20).save(&path)?;
        let photo = local_picture(&path)?;
        assert_eq!(photo.name, "image.JPG");
        assert_eq!(photo.dimensions, (10, 20));
        let wrong = dir.path().join("bad.png");
        fs::copy(&path, &wrong)?;
        assert!(local_picture(&wrong).is_err());
        fs::write(&wrong, b"\x89PNG\r\n\x1a\n")?;
        assert!(local_picture(&wrong).is_err());
        File::create(&wrong)?.set_len(MAX_YUMARK_IMAGE_BYTES as u64 + 1)?;
        assert!(local_picture(&wrong).is_err());
        #[cfg(unix)]
        {
            let link = dir.path().join("alias.jpg");
            std::os::unix::fs::symlink(path, &link)?;
            assert!(local_picture(&link).is_err());
        }
        Ok(())
    }
}
