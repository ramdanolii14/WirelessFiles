//! The application icon, drawn with tiny-skia at any size.
//!
//! No bitmap assets are checked in: the icon is geometry and colour, rendered
//! into RGBA8 pixels on demand. That keeps the repository free of binary files
//! and lets the window, the taskbar and the Android launcher all use the same
//! definition.

use tiny_skia::{
    Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform,
};

fn bg_top() -> Color {
    Color::from_rgba8(0x14, 0x2b, 0x4a, 0xff)
}

fn bg_bottom() -> Color {
    Color::from_rgba8(0x0a, 0x16, 0x28, 0xff)
}

fn accent() -> Color {
    Color::from_rgba8(0x4d, 0xd4, 0xa0, 0xff)
}

fn accent_soft() -> Color {
    Color::from_rgba8(0x4d, 0xd4, 0xa0, 0x66)
}

/// Render the icon as straight RGBA8 pixels, row major, ready for an egui
/// `ColorImage` or a PNG encoder.
pub fn render_rgba(size: u32) -> Vec<u8> {
    let size = size.max(8);
    let mut pixmap = Pixmap::new(size, size).expect("valid pixmap size");
    draw(&mut pixmap);
    pixmap.data().to_vec()
}

/// Render a square PNG.
pub fn render_png(size: u32) -> Result<Vec<u8>, String> {
    let size = size.max(8);
    let mut pixmap = Pixmap::new(size, size).ok_or("cannot allocate the icon surface")?;
    draw(&mut pixmap);
    pixmap.encode_png().map_err(|err| err.to_string())
}

fn draw(pixmap: &mut Pixmap) {
    let size = pixmap.width() as f32;
    let scale = size / 1024.0;

    paint_background(pixmap, size);
    paint_rounded_panel(pixmap, size, scale);
    paint_arrows(pixmap, size, scale);
    paint_device_dots(pixmap, size, scale);
    paint_border(pixmap, size, scale);
}

fn paint_background(pixmap: &mut Pixmap, size: f32) {
    let mut paint = Paint::default();
    let gradient = tiny_skia::LinearGradient::new(
        tiny_skia::Point::from_xy(0.0, 0.0),
        tiny_skia::Point::from_xy(size, size),
        vec![
            tiny_skia::GradientStop::new(0.0, bg_top()),
            tiny_skia::GradientStop::new(1.0, bg_bottom()),
        ],
        tiny_skia::SpreadMode::Pad,
        Transform::identity(),
    );
    match gradient {
        Some(shader) => paint.shader = shader,
        None => paint.set_color(bg_top()),
    }
    paint.anti_alias = true;
    let rect = Rect::from_xywh(0.0, 0.0, size, size).expect("valid rect");
    pixmap.fill_rect(rect, &paint, Transform::identity(), None);
}

fn paint_rounded_panel(pixmap: &mut Pixmap, size: f32, scale: f32) {
    let mut paint = Paint::default();
    paint.set_color(accent_soft());
    paint.anti_alias = true;

    let inset = 168.0 * scale;
    let radius = 148.0 * scale;
    if let Some(path) = rounded_rect(
        inset,
        inset,
        size - inset * 2.0,
        size - inset * 2.0,
        radius,
    ) {
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn paint_arrows(pixmap: &mut Pixmap, size: f32, scale: f32) {
    let stroke_width = 54.0 * scale;
    let mut paint = Paint::default();
    paint.set_color(accent());
    paint.anti_alias = true;
    let stroke = Stroke {
        width: stroke_width,
        line_cap: tiny_skia::LineCap::Round,
        line_join: tiny_skia::LineJoin::Round,
        ..Stroke::default()
    };

    let cx = size / 2.0;
    // Up arrow, right half.
    let right_x = cx + 132.0 * scale;
    let top_y = 336.0 * scale;
    let mid_y = 604.0 * scale;
    let head = 74.0 * scale;

    let mut up = PathBuilder::new();
    up.move_to(right_x, mid_y);
    up.line_to(right_x, top_y);
    up.move_to(right_x - head, top_y + head);
    up.line_to(right_x, top_y);
    up.line_to(right_x + head, top_y + head);
    if let Some(path) = up.finish() {
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }

    // Down arrow, left half.
    let left_x = cx - 132.0 * scale;
    let bottom_y = 688.0 * scale;
    let lower_y = 420.0 * scale;

    let mut down = PathBuilder::new();
    down.move_to(left_x, lower_y);
    down.line_to(left_x, bottom_y);
    down.move_to(left_x - head, bottom_y - head);
    down.line_to(left_x, bottom_y);
    down.line_to(left_x + head, bottom_y - head);
    if let Some(path) = down.finish() {
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn paint_device_dots(pixmap: &mut Pixmap, size: f32, scale: f32) {
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(0xff, 0xff, 0xff, 0xf2));
    paint.anti_alias = true;

    let r = 30.0 * scale;
    for (x, y) in [
        (size / 2.0 - 132.0 * scale, 336.0 * scale),
        (size / 2.0 + 132.0 * scale, 688.0 * scale),
    ] {
        if let Some(circle) = circle_path(x, y, r) {
            pixmap.fill_path(
                &circle,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }
}

fn paint_border(pixmap: &mut Pixmap, size: f32, scale: f32) {
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(0x4d, 0xd4, 0xa0, 0x40));
    paint.anti_alias = true;
    let stroke = Stroke {
        width: 10.0 * scale,
        ..Stroke::default()
    };
    let inset = 12.0 * scale;
    if let Some(path) = rounded_rect(
        inset,
        inset,
        size - inset * 2.0,
        size - inset * 2.0,
        220.0 * scale,
    ) {
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut builder = PathBuilder::new();
    builder.move_to(x + r, y);
    builder.line_to(x + w - r, y);
    builder.quad_to(x + w, y, x + w, y + r);
    builder.line_to(x + w, y + h - r);
    builder.quad_to(x + w, y + h, x + w - r, y + h);
    builder.line_to(x + r, y + h);
    builder.quad_to(x, y + h, x, y + h - r);
    builder.line_to(x, y + r);
    builder.quad_to(x, y, x + r, y);
    builder.close();
    builder.finish()
}

fn circle_path(cx: f32, cy: f32, r: f32) -> Option<tiny_skia::Path> {
    let mut builder = PathBuilder::new();
    builder.push_circle(cx, cy, r);
    builder.finish()
}

/// Encode straight RGBA8 pixels as a PNG using the icon crate's encoder.
pub fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or("image is too large")?;
    if rgba.len() != expected {
        return Err(format!(
            "expected {expected} bytes for {width}x{height}, got {}",
            rgba.len()
        ));
    }
    let mut pixmap =
        Pixmap::new(width, height).ok_or_else(|| format!("cannot allocate {width}x{height}"))?;
    pixmap.data_mut().copy_from_slice(rgba);
    pixmap.encode_png().map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_rgba_of_the_right_length() {
        let pixels = render_rgba(64);
        assert_eq!(pixels.len(), 64 * 64 * 4);
    }

    #[test]
    fn renders_png_signature() {
        let png = render_png(128).unwrap();
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    }

    #[test]
    fn colour_is_not_fully_transparent() {
        let pixels = render_rgba(32);
        let alpha_sum: u32 = pixels.chunks(4).map(|px| px[3] as u32).sum();
        assert!(alpha_sum > 0);
    }
}
