//! Renders the WirelessFiles icon to PNG and ICO files.
//!
//! Run with `cargo run -p wirelessfiles-icon-gen`. Output goes to
//! `assets/icons` next to the workspace root. The icon is drawn in code, so
//! this tool only exists to materialise the bitmaps that desktop launchers and
//! the Android resource folders expect.

use std::fs;
use std::path::PathBuf;

fn main() -> std::io::Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()?;
    let out = root.join("assets").join("icons");
    fs::create_dir_all(&out)?;

    for size in [16u32, 32, 48, 64, 128, 256, 512] {
        let png = wirelessfiles_icon::render_png(size)
            .map_err(std::io::Error::other)?;
        fs::write(out.join(format!("wirelessfiles-{size}.png")), png)?;
    }

    write_ico(&out.join("wirelessfiles.ico"))?;
    write_android(&root)?;

    println!("icons written to {}", out.display());
    Ok(())
}

/// Android launcher icons. A plain PNG per density keeps the manifest simple
/// and works on every Android version without an adaptive icon.
fn write_android(root: &std::path::Path) -> std::io::Result<()> {
    // mipmap directory to pixel size. 48dp at each density.
    let densities: [(&str, u32); 5] = [
        ("mipmap-mdpi", 48),
        ("mipmap-hdpi", 72),
        ("mipmap-xhdpi", 96),
        ("mipmap-xxhdpi", 144),
        ("mipmap-xxxhdpi", 192),
    ];
    let res = root
        .join("apps")
        .join("android")
        .join("app")
        .join("src")
        .join("main")
        .join("res");
    for (folder, size) in densities {
        let dir = res.join(folder);
        fs::create_dir_all(&dir)?;
        let png = wirelessfiles_icon::render_png(size)
            .map_err(std::io::Error::other)?;
        fs::write(dir.join("ic_launcher.png"), &png)?;
        fs::write(dir.join("ic_launcher_round.png"), png)?;
    }
    Ok(())
}

/// Minimal ICO container with PNG compressed entries. PNG inside ICO is
/// supported by every current desktop environment.
fn write_ico(path: &std::path::Path) -> std::io::Result<()> {
    let sizes: [u32; 5] = [16, 32, 48, 64, 256];
    let mut images = Vec::new();
    for size in sizes {
        let png = wirelessfiles_icon::render_png(size)
            .map_err(std::io::Error::other)?;
        images.push((size, png));
    }

    let count = images.len() as u16;
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset = 6 + 16 * images.len() as u32;
    for (size, png) in &images {
        let dim = if *size >= 256 { 0 } else { *size as u8 };
        out.push(dim);
        out.push(dim);
        out.push(0);
        out.push(0);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in &images {
        out.extend_from_slice(png);
    }

    fs::write(path, out)
}
