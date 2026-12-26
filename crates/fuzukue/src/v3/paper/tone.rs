//! Display colors for the finished, opaque page and its temporary editor ink.
use gpui_kit::{rgb, App, RenderImage, Rgba, Window};
use image::RgbaImage;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Original,
    Inverted,
}

impl gpui_kit::Global for Tone {}

impl Tone {
    pub fn current(cx: &App) -> Self {
        cx.try_global().copied().unwrap_or_default()
    }

    pub(crate) fn color(self, light: u32, dark: u32) -> Rgba {
        rgb(match self {
            Self::Original => light,
            Self::Inverted => dark,
        })
    }

    pub(crate) fn background(self) -> Rgba {
        self.color(0xffffff, 0x000000)
    }

    pub(crate) fn display_rgb(self, ink: u32) -> u32 {
        match self {
            Self::Original => ink,
            Self::Inverted => inverted(ink),
        }
    }
}

// In HSL, L = (max + min) / 2. Moving all three channels by the same
// amount keeps hue and chroma. The new extrema are 255 - max and 255 - min,
// so L becomes 1 - L and saturation is unchanged. This is its own exact
// inverse, including on antialiased edges. Channel order (BGRA) is immaterial.
fn inverted(value: u32) -> u32 {
    const RGB: u32 = 0x01_01_01;
    let [b, g, r] = [value & 255, (value >> 8) & 255, (value >> 16) & 255];
    let low = b.min(g).min(r);
    let base = 255 - b.max(g).max(r);
    value - low * RGB + base * RGB
}

fn invert_lightness(pixels: &mut RgbaImage) {
    // Work on whole pixels so the compiler can vectorize even large pages.
    // Subtracting the minimum first leaves room for the new base in every
    // channel. No borrow or carry can cross a byte or affect alpha.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        *pixel = inverted(u32::from_le_bytes(*pixel)).to_le_bytes();
    }
}

/// Keep one texture per page. The worker normally delivers it in the
/// requested tone. A cached page or an in-flight job may have the old tone.
#[derive(Clone)]
pub struct Raster {
    pub(super) image: Arc<RenderImage>,
    tone: Tone,
}

impl Raster {
    pub(super) fn new(mut pixels: RgbaImage, tone: Tone) -> Self {
        if tone == Tone::Inverted {
            invert_lightness(&mut pixels);
        }
        Self {
            image: Arc::new(RenderImage::new([image::Frame::new(pixels)])),
            tone,
        }
    }

    fn switch(&mut self, tone: Tone) -> Option<Arc<RenderImage>> {
        if self.tone == tone {
            return None;
        }
        let size = self.image.size(0);
        let mut pixels = RgbaImage::from_raw(
            size.width.0 as u32,
            size.height.0 as u32,
            self.image.as_bytes(0)?.to_vec(),
        )?;
        invert_lightness(&mut pixels);
        let next = Arc::new(RenderImage::new([image::Frame::new(pixels)]));
        self.tone = tone;
        Some(std::mem::replace(&mut self.image, next))
    }

    pub(super) fn prepare(&mut self, tone: Tone, w: &mut Window, cx: &mut App) {
        if let Some(old) = self.switch(tone) {
            cx.drop_image(old, Some(w));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_ink_and_typeset_ink_have_the_same_lightness() {
        for (ink, expected) in [(0xffffff, 0), (0x246ac0, 0x3f85db), (0x006a72, 0x8df7ff)] {
            assert_eq!(Tone::Original.display_rgb(ink), ink);
            assert_eq!(Tone::Inverted.display_rgb(ink), expected);
            assert_eq!(Tone::Inverted.display_rgb(expected), ink);
        }
    }

    #[test]
    fn flips_lightness_without_complementing_colors_or_rounding_edges() {
        let mut pixels = RgbaImage::from_fn(256, 3, |n, row| {
            let t = n as u8;
            image::Rgba(match row {
                0 => [t, t, t, 255],
                1 => [0, t, 255, 255],
                _ => [t, 212, 49, t],
            })
        });
        let original = pixels.clone();
        invert_lightness(&mut pixels);
        for n in 0..256 {
            let t = 255 - n as u8;
            assert_eq!(pixels[(n, 0)].0, [t, t, t, 255]);
            assert_eq!(pixels[(n, 1)], original[(n, 1)]);
        }
        assert_eq!(pixels[(110, 2)].0, [104, 206, 43, 110]);
        invert_lightness(&mut pixels);
        assert_eq!(pixels, original);
    }

    #[test]
    fn a_late_page_changes_texture_once_per_switch() {
        let pixels = RgbaImage::from_pixel(3, 2, image::Rgba([5, 20, 110, 255]));
        let mut page = Raster::new(pixels.clone(), Tone::Inverted);
        let old = page.image.clone();
        assert_eq!(&old.as_bytes(0).unwrap()[..4], &[145, 160, 250, 255]);
        assert!(page.switch(Tone::Inverted).is_none());
        assert!(Arc::ptr_eq(&page.image, &old));
        assert!(Arc::ptr_eq(&page.switch(Tone::Original).unwrap(), &old));
        assert_ne!(page.image.id, old.id);
        assert_eq!(page.image.as_bytes(0), Some(pixels.as_raw().as_slice()));
        assert!(page.switch(Tone::Original).is_none());
        page.switch(Tone::Inverted);
        assert_eq!(page.image.as_bytes(0), old.as_bytes(0));
    }
}
