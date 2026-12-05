use gpui_kit::{
    component::{
        input::{Textarea, TextareaState},
        Sizable as _,
    },
    prelude::*,
    px, App, Entity, EntityInputHandler, Rems, SharedString, Window,
};

pub(crate) fn composer_textarea(
    input: &Entity<TextareaState>,
    label: impl Into<SharedString>,
) -> Textarea {
    Textarea::new(input)
        .appearance(false)
        .xsmall()
        .pl_0()
        .pr(px(6.))
        .aria_label(label.into())
        .text_base()
}

pub(crate) fn composing<I: EntityInputHandler>(
    input: &Entity<I>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    input.update(cx, |input, cx| {
        input.marked_text_range(window, cx).is_some()
    })
}

// Clockwise from the top left, matching the physical right-aligned bubble.
fn user_bubble_radii(radius: Rems) -> [Rems; 4] {
    [radius, radius, gpui_kit::rems(0.), radius]
}

pub(crate) fn style_user_bubble<E: Styled>(bubble: E, radius: Rems) -> E {
    let [top_left, top_right, bottom_right, bottom_left] = user_bubble_radii(radius);
    bubble
        .rounded_tl(top_left)
        .rounded_tr(top_right)
        .rounded_br(bottom_right)
        .rounded_bl(bottom_left)
}

pub(crate) fn write_clipboard_png(
    image: gpui_kit::Image,
    output: &mut (impl std::io::Write + std::io::Seek),
) -> anyhow::Result<()> {
    use gpui_kit::ImageFormat;
    if image.format == ImageFormat::Png {
        anyhow::ensure!(
            image::guess_format(&image.bytes).ok() == Some(image::ImageFormat::Png),
            "Invalid PNG on the clipboard"
        );
        output.write_all(&image.bytes)?;
        return Ok(());
    }
    // On Windows the clipboard may supply a bitmap instead of PNG.
    let format = image::ImageFormat::from_extension(image.format.extension())
        .ok_or_else(|| anyhow::anyhow!("Unsupported clipboard image"))?;
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(image.bytes), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    reader.decode()?.write_to(output, image::ImageFormat::Png)?;
    Ok(())
}

#[cfg(test)]
#[test]
fn user_bubbles_only_square_the_bottom_right_corner() {
    use gpui_kit::rems;
    for radius in [rems(0.75), rems(0.5)] {
        assert_eq!(
            user_bubble_radii(radius),
            [radius, radius, rems(0.), radius]
        );
    }
}
