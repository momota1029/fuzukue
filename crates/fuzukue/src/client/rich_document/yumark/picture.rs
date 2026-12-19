//! Copy the bytes first. A drop produces exactly one source edit, guarded by
//! the same revision, editor and paper session that received the pointer.
use std::{io::Read as _, path::PathBuf};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{yumark_images::valid_name, MAX_YUMARK_IMAGE_BYTES};

use super::*;

struct Picture {
    name: String,
    bytes: Vec<u8>,
    width: u32,
    height: u32,
}

fn local_picture(path: PathBuf) -> Result<Picture> {
    ensure!(path.symlink_metadata()?.is_file(), "Yumark · PNG / JPEG");
    let raw = path
        .file_name()
        .context("Yumark · PNG / JPEG")?
        .to_string_lossy();
    let name = if valid_name(&raw) {
        raw.into_owned()
    } else {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .context("Yumark · PNG / JPEG")?;
        format!("image.{ext}")
    };
    let mut bytes = Vec::new();
    std::fs::File::open(&path)?
        .take(MAX_YUMARK_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let image = raster::decode(&name, &bytes)?;
    Ok(Picture {
        name,
        bytes,
        width: image.width(),
        height: image.height(),
    })
}

fn command(
    name: &str,
    dimensions: (u32, u32),
    sheet: (f32, f32),
    center: (f32, f32),
    source: &str,
) -> String {
    let (w, h) = (dimensions.0 as f32, dimensions.1 as f32);
    let factor = (sheet.0 / 3. / w).min(sheet.1 / 2. / h);
    let width = (w * factor).round().max(1.) as u32;
    let height = (h * factor).round().max(1.) as u32;
    let axis = |page: f32, pos: f32, size: u32| {
        ((page * pos - size as f32 / 2.).round() as u32).min((page as u32).saturating_sub(size))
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
    format!(
        r#"{nl}{nl}\place(x={x}, y={y}, width={width}, height={height}, wrap=false){{\image("{name}")}}{nl}{nl}"#
    )
}

fn insertion(page: &Page) -> Option<usize> {
    let normalized = page.slides.insertion(page.index)?;
    let offset = mapping::original_offset(&page.source)(normalized)?;
    let suffix = page.source.get(offset..)?;
    (suffix.starts_with('}') || suffix.starts_with("\\pause()")).then_some(offset)
}

impl Viewer {
    pub(super) fn drop_picture(
        &mut self,
        frame: (Request, u64),
        paths: &[PathBuf],
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = &self.remote else { return };
        let (address, file, locale) = (remote.address, remote.file.clone(), remote.locale);
        let Some(ws) = self.workspace.as_mut() else {
            return;
        };
        let Some(input) = ws.source_input().cloned() else {
            return;
        };
        let Some(preview) = ws.yumark.as_mut() else {
            return;
        };
        let Some(page) = &preview.page else { return };
        if self.read_only
            || !input.read(cx).is_editable()
            || (preview.requested, preview.draft.generation) != frame
            || !preview.ready()
            || preview.reveal.is_some()
            || window.has_marked_text(cx)
            || input.read(cx).text() != page.source.as_ref()
        {
            return;
        }
        let [path] = paths else {
            preview.message = Some(locale.text("editor-yumark-one-picture").to_string());
            cx.notify();
            return;
        };
        let Some(at) = insertion(page) else {
            preview.message = Some(locale.text("editor-yumark-no-insertion").to_string());
            cx.notify();
            return;
        };
        let point = window.mouse_position();
        let center = (
            (point.x - bounds.left()) / bounds.size.width,
            (point.y - bounds.top()) / bounds.size.height,
        );
        let sheet = (page.width_pt, page.height_pt);
        let source = page.source.clone();
        let owner = preview.wake.clone();
        let path = path.clone();
        preview.message = Some(locale.text("editor-yumark-importing").to_string());
        cx.notify();
        cx.spawn_in(window, async move |viewer, cx| {
            let result: Result<_> = cx
                .background_spawn(async move {
                    let image = smol::unblock(move || local_picture(path)).await?;
                    let name = assets::import(address, &file, &image.name, &image.bytes).await?;
                    ensure!(valid_name(&name), "Yumark · invalid image name");
                    Ok((name, (image.width, image.height)))
                })
                .await;
            let _ = viewer.update_in(cx, |this, window, cx| {
                let Some(ws) = this.workspace.as_mut() else {
                    return;
                };
                if ws.source_input() != Some(&input) {
                    return;
                }
                let Some(preview) = ws.yumark.as_mut().filter(|p| p.wake.same_channel(&owner))
                else {
                    return;
                };
                cx.notify();
                let (name, size) = match result {
                    Ok(copied) => copied,
                    Err(error) => {
                        preview.message = Some(format!("{error:#}"));
                        return;
                    }
                };
                if this.read_only
                    || !input.read(cx).is_editable()
                    || window.has_marked_text(cx)
                    || !preview.ready()
                    || preview.reveal.is_some()
                    || (preview.requested, preview.draft.generation) != frame
                    || input.read(cx).text() != source.as_ref()
                    || preview.page.as_ref().and_then(insertion) != Some(at)
                {
                    preview.message = Some(format!(
                        "{} {name}",
                        locale.text("editor-yumark-picture-saved")
                    ));
                    return;
                }
                preview.selected = None;
                preview.message = None;
                let text = command(&name, size, sheet, center, &source);
                input.update(cx, |state, cx| {
                    state.focus(window, cx);
                    state.replace_range_atomically(at..at, &text, window, cx)
                });
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn at_bottom_right_keeps_ratio_and_line_endings() {
        assert_eq!(command("図.png",(1200,600),(720.,405.),(1.,1.),"a\r\nb"),
            "\r\n\r\n\\place(x=480, y=285, width=240, height=120, wrap=false){\\image(\"図.png\")}\r\n\r\n");
    }
}
