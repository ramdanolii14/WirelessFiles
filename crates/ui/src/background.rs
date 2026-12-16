//! Painting the custom background image and the loading animations.
//!
//! The background image is drawn behind everything, dimmed by the opacity the
//! user chose, and covered by a translucent wash of the background colour so the
//! text on top always stays readable. Keeping the wash tied to the background
//! colour means a dark theme dims a bright photo, while a light theme does not
//! make text unreadable over a dark one.

use egui::{Color32, ColorImage, Context, Rect, TextureHandle, TextureOptions};

use crate::theme::Palette;

/// Load a PNG from disk into a texture. Returns `None` when the file is missing
/// or is not a PNG this build can decode, so the caller can fall back silently.
pub fn load_background(ctx: &Context, path: &str) -> Option<TextureHandle> {
    if path.trim().is_empty() {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let decoder = png::Decoder::new(std::io::BufReader::new(file));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];

    // Normalise to RGBA8. Most PNGs are already RGBA or RGB; greyscale and
    // palette images are expanded by the decoder.
    let rgba = match info.color_type {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => {
            let (pixels, _) = bytes.as_chunks::<3>();
            pixels.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect()
        }
        png::ColorType::Grayscale => bytes.iter().flat_map(|g| [*g, *g, *g, 255]).collect(),
        png::ColorType::GrayscaleAlpha => {
            let (pixels, _) = bytes.as_chunks::<2>();
            pixels.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect()
        }
        png::ColorType::Indexed => return None,
    };

    // Downscale very large images once. A 4K photo as a texture is wasteful and
    // can exceed the texture size limit on a phone.
    let (width, height) = (info.width as usize, info.height as usize);
    let (pixels, w, h) = downscale(&rgba, width, height, 1600);
    let image = ColorImage::from_rgba_unmultiplied([w, h], &pixels);
    Some(ctx.load_texture("background-image", image, TextureOptions::LINEAR))
}

/// Box filter downscale to a maximum width, preserving aspect ratio.
fn downscale(rgba: &[u8], width: usize, height: usize, max_width: usize) -> (Vec<u8>, usize, usize) {
    if width <= max_width || width == 0 || height == 0 {
        return (rgba.to_vec(), width, height);
    }
    let target_w = max_width;
    let target_h = (height * max_width / width).max(1);
    let mut out = vec![0u8; target_w * target_h * 4];
    for y in 0..target_h {
        let sy = y * height / target_h;
        for x in 0..target_w {
            let sx = x * width / target_w;
            let src = (sy * width + sx) * 4;
            let dst = (y * target_w + x) * 4;
            out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
        }
    }
    (out, target_w, target_h)
}

/// Paint the background image, if one is set, behind the interface.
///
/// This must be called before any panel is shown so it lands underneath. The
/// image is drawn to cover the whole screen, cropped rather than stretched, and
/// then washed with the background colour at a strength that follows the opacity.
pub fn paint(ctx: &Context) {
    let Some((texture, opacity)) = Palette::background() else {
        return;
    };
    let screen = ctx.screen_rect();
    let painter = ctx.layer_painter(egui::LayerId::background());

    let size = texture.size_vec2();
    if size.x <= 0.0 || size.y <= 0.0 {
        return;
    }
    // Cover: scale so the image fills the screen, then centre the overflow.
    let scale = (screen.width() / size.x).max(screen.height() / size.y);
    let drawn = size * scale;
    let offset = (drawn - screen.size()) * 0.5;
    let uv = Rect::from_min_max(
        egui::pos2(offset.x / drawn.x, offset.y / drawn.y),
        egui::pos2(
            1.0 - offset.x / drawn.x,
            1.0 - offset.y / drawn.y,
        ),
    );

    painter.image(texture.id(), screen, uv, Color32::WHITE);
    // Wash so text stays readable regardless of the photo behind it.
    let wash = 0.35 + (1.0 - opacity) * 0.5;
    painter.rect_filled(
        screen,
        0.0,
        Color32::from_rgba_unmultiplied(
            Palette::bg().r(),
            Palette::bg().g(),
            Palette::bg().b(),
            (wash.clamp(0.0, 1.0) * 255.0) as u8,
        ),
    );
}
