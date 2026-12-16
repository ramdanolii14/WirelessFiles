//! Choosing the interface font.
//!
//! egui ships with Ubuntu-Light as its proportional font. It is a light weight,
//! which looks elegant on a desktop monitor at arm's length but turns thin and
//! patchy on a phone held close, at a fractional screen density. Strokes end up
//! two or three device pixels wide, the anti-aliasing varies from stem to stem,
//! and the result reads as torn or smeared.
//!
//! Android already has Roboto, a regular weight designed for exactly this
//! screen. Loading it from the system costs nothing (no font is bundled in the
//! binary) and makes the phone build look native. Where it cannot be read, the
//! built in fonts are used unchanged, so nothing breaks.

use std::sync::Arc;

use egui::{Context, FontData, FontDefinitions, FontFamily};

/// System fonts to try, in order. Roboto is present on every Android release;
/// the others cover builds that ship a different default.
const SYSTEM_FONTS: [&str; 4] = [
    "/system/fonts/Roboto-Regular.ttf",
    "/system/fonts/RobotoStatic-Regular.ttf",
    "/system/fonts/DroidSans.ttf",
    "/system/fonts/NotoSans-Regular.ttf",
];

/// Install the interface fonts on a context. Safe to call more than once: the
/// fonts are only set the first time, because `set_fonts` rebuilds the glyph
/// atlas and the theme is reinstalled every frame.
pub fn install(ctx: &Context) {
    // The marker lives in the context rather than a thread local, so a second
    // context created on the same thread still gets its fonts.
    let done = ctx.data_mut(|data| {
        let id = egui::Id::new("wirelessfiles_fonts_installed");
        let done = data.get_temp::<bool>(id).is_some();
        if !done {
            data.insert_temp(id, true);
        }
        done
    });
    if done {
        return;
    }

    let mut defs = FontDefinitions::default();

    if let Some((name, bytes)) = load_system_font() {
        let _ = ACTIVE_FONT.set(display_name(&name));
        defs.font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
        // Proportional text gets the system font first. The built in fonts stay
        // behind it as fallbacks, which is what carries emoji and unusual
        // scripts that Roboto does not cover.
        defs.families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, name.clone());
        // Monospace keeps its own typeface so code and keys line up, with the
        // system font only as a last resort.
        defs.families
            .entry(FontFamily::Monospace)
            .or_default()
            .push(name);
    }

    ctx.set_fonts(defs);
}

/// The user facing name of the loaded system font.
static ACTIVE_FONT: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

fn display_name(file_stem: &str) -> &'static str {
    if file_stem.starts_with("Roboto") {
        "Roboto"
    } else if file_stem.starts_with("DroidSans") {
        "Droid Sans"
    } else if file_stem.starts_with("NotoSans") {
        "Noto Sans"
    } else {
        "System font"
    }
}

/// Read the first system font that exists, as a name and its bytes.
fn load_system_font() -> Option<(String, Vec<u8>)> {
    // Only Android ships a usable system font at a known path. On the desktop
    // the bundled font is already appropriate, and reading an arbitrary system
    // font would change the look between machines.
    if !cfg!(target_os = "android") {
        return None;
    }
    for path in SYSTEM_FONTS {
        match std::fs::read(path) {
            Ok(bytes) if !bytes.is_empty() => {
                let name = std::path::Path::new(path)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("system")
                    .to_string();
                return Some((name, bytes));
            }
            Ok(_) => continue,
            Err(_) => continue,
        }
    }
    None
}

/// The display name of the font in use, for the settings screen.
pub fn active_font_name() -> &'static str {
    ACTIVE_FONT.get().copied().unwrap_or("Ubuntu Light")
}
