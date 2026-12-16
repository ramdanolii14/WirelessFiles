//! Colours and the overall look.
//!
//! The palette is no longer a fixed set of constants. The user can pick an
//! accent colour, a background colour, and an optional background image, so the
//! values live in a [`Theme`] built from the saved settings and installed once
//! per frame. Every widget reads the active theme through [`Palette`], which
//! looks it up from the egui context, so nothing has to thread a theme handle
//! through every call site.

use egui::{Color32, Context, Visuals};

/// The resolved look of the interface.
#[derive(Clone)]
pub struct Theme {
    pub accent: Color32,
    pub bg: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub input: Color32,
    pub text: Color32,
    pub muted: Color32,
    /// Optional background image, already uploaded as a texture.
    pub background: Option<egui::TextureHandle>,
    /// How strongly the background image shows, 0.0 to 1.0.
    pub background_opacity: f32,
}

thread_local! {
    /// The theme installed for the frame currently being built.
    ///
    /// egui builds one frame at a time on the UI thread, and every widget reads
    /// the palette while that frame is being built, so a thread local is the
    /// right place for it. The context itself cannot hold it because reading it
    /// back would need a `Context` reference that the plain `Palette::bg()` style
    /// getters do not have.
    static ACTIVE: std::cell::RefCell<Option<Theme>> = const { std::cell::RefCell::new(None) };
}

impl Theme {
    /// Built in dark colours, the default look.
    pub fn dark() -> Self {
        Self {
            accent: Color32::from_rgb(0x4d, 0xd4, 0xa0),
            bg: Color32::from_rgb(0x0b, 0x12, 0x1e),
            panel: Color32::from_rgb(0x11, 0x1a, 0x2a),
            card: Color32::from_rgb(0x16, 0x21, 0x34),
            input: Color32::from_rgb(0x0d, 0x16, 0x24),
            text: Color32::from_rgb(0xe6, 0xec, 0xf5),
            muted: Color32::from_rgb(0x8b, 0x9a, 0xb0),
            background: None,
            background_opacity: 0.45,
        }
    }

    /// Build a theme from the saved appearance settings, falling back to the
    /// defaults for anything unset or unparseable.
    pub fn from_settings(settings: &wirelessfiles_core::config::Settings) -> Self {
        let mut theme = Self::dark();
        if let Some(color) = parse_hex(&settings.accent_color) {
            theme.accent = color;
        }
        if let Some(color) = parse_hex(&settings.background_color) {
            theme.bg = color;
            // Derive the surfaces from the chosen background so a light custom
            // background does not leave dark panels that no longer match.
            theme.panel = mix(theme.bg, theme.accent, 0.06);
            theme.card = mix(theme.bg, theme.accent, 0.10);
            theme.input = mix(theme.bg, Color32::BLACK, 0.18);
            theme.text = readable_on(theme.bg);
            theme.muted = mix(theme.text, theme.bg, 0.55);
        }
        theme.background_opacity =
            (settings.background_image_opacity as f32 / 100.0).clamp(0.0, 1.0);
        // The image itself is loaded separately, since it needs a texture and
        // therefore the egui context.
        theme
    }

    /// True when the accent needs dark text on top of it, which is the case for
    /// every light accent a user is likely to pick.
    pub fn accent_is_light(&self) -> bool {
        luminance(self.accent) > 0.55
    }

    /// Text colour that reads well on the accent, for filled buttons.
    pub fn on_accent(&self) -> Color32 {
        if self.accent_is_light() {
            Color32::from_rgb(0x06, 0x14, 0x10)
        } else {
            Color32::from_rgb(0xf6, 0xfb, 0xff)
        }
    }

    /// A dimmed accent for strokes and hover states.
    pub fn accent_dim(&self) -> Color32 {
        mix(self.accent, self.bg, 0.35)
    }

    pub fn danger(&self) -> Color32 {
        Color32::from_rgb(0xe0, 0x6c, 0x6c)
    }

    pub fn warn(&self) -> Color32 {
        Color32::from_rgb(0xe0, 0xb8, 0x6c)
    }

    /// Install a theme in the context so [`Palette`] can find it, and apply the
    /// egui visuals that go with it.
    pub fn install(self, ctx: &Context) {
        let mut visuals = Visuals::dark();
        if luminance(self.bg) > 0.55 {
            visuals = Visuals::light();
        }
        visuals.panel_fill = self.bg;
        visuals.window_fill = self.panel;
        visuals.extreme_bg_color = self.input;
        visuals.widgets.noninteractive.bg_fill = self.panel;
        visuals.widgets.inactive.bg_fill = self.card;
        visuals.widgets.inactive.weak_bg_fill = self.card;
        visuals.text_cursor.stroke.color = self.accent;
        visuals.widgets.inactive.bg_stroke =
            egui::Stroke::new(1.0_f32, mix(self.bg, self.text, 0.18));
        visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, self.accent_dim());
        visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0_f32, self.accent);
        visuals.widgets.open.bg_fill = self.card;
        visuals.widgets.hovered.bg_fill = self.accent_dim();
        visuals.widgets.active.bg_fill = self.accent_dim();
        visuals.selection.bg_fill = self.accent_dim();
        visuals.selection.stroke.color = self.text;
        visuals.widgets.inactive.fg_stroke.color = self.text;
        visuals.widgets.hovered.fg_stroke.color = self.on_accent();

        ctx.set_visuals(visuals);
        ACTIVE.with(|cell| *cell.borrow_mut() = Some(self.clone()));

        // Pick the font before the text sizes are set, since sizes below are
        // chosen for the font in use.
        crate::fonts::install(ctx);

        let mut style = (*ctx.style()).clone();
        style.spacing.item_spacing = egui::vec2(10.0, 8.0);
        style.spacing.button_padding = egui::vec2(14.0, 8.0);
        style.spacing.interact_size.y = 30.0;
        style.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::new(heading_size(), egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::new(body_size(), egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::new(body_size(), egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Monospace,
            egui::FontId::new(body_size() - 0.5, egui::FontFamily::Monospace),
        );
        ctx.set_style(style);
    }
}

/// Base text size. A phone is held closer than a monitor, and Roboto at the
/// desktop size reads cramped, so the phone gets a slightly larger body.
pub fn body_size() -> f32 {
    if cfg!(target_os = "android") {
        15.5
    } else {
        14.5
    }
}

/// Heading size, scaled with the body so the two stay in proportion.
pub fn heading_size() -> f32 {
    body_size() + 7.5
}

/// Access to the active theme. Every getter falls back to the built in dark
/// palette when no theme has been installed yet, so the widgets stay usable in
/// tests and during the first frame.
pub struct Palette;

impl Palette {
    /// The theme for the frame being built, falling back to the default look
    /// before one has been installed.
    fn theme() -> Theme {
        ACTIVE.with(|cell| cell.borrow().clone()).unwrap_or_else(Theme::dark)
    }

    pub fn bg() -> Color32 {
        with_theme(|t| t.bg)
    }
    pub fn panel() -> Color32 {
        with_theme(|t| t.panel)
    }
    pub fn input() -> Color32 {
        with_theme(|t| t.input)
    }
    pub fn card() -> Color32 {
        with_theme(|t| t.card)
    }
    pub fn accent() -> Color32 {
        with_theme(|t| t.accent)
    }
    pub fn accent_dim() -> Color32 {
        with_theme(|t| t.accent_dim())
    }
    pub fn text() -> Color32 {
        with_theme(|t| t.text)
    }
    pub fn muted() -> Color32 {
        with_theme(|t| t.muted)
    }
    pub fn danger() -> Color32 {
        with_theme(|t| t.danger())
    }
    pub fn warn() -> Color32 {
        with_theme(|t| t.warn())
    }
    pub fn on_accent() -> Color32 {
        with_theme(|t| t.on_accent())
    }
    /// The background image and its opacity, when one is set.
    pub fn background() -> Option<(egui::TextureHandle, f32)> {
        let theme = Self::theme();
        theme
            .background
            .map(|texture| (texture, theme.background_opacity))
    }
}

/// Read the active theme and pull one colour out of it.
fn with_theme(f: impl FnOnce(&Theme) -> Color32) -> Color32 {
    let theme = Palette::theme();
    f(&theme)
}

/// Parse `#rrggbb` or `rrggbb` into a colour.
pub fn parse_hex(text: &str) -> Option<Color32> {
    let text = text.trim().trim_start_matches('#');
    if text.len() != 6 {
        return None;
    }
    let value = u32::from_str_radix(text, 16).ok()?;
    Some(Color32::from_rgb(
        ((value >> 16) & 0xff) as u8,
        ((value >> 8) & 0xff) as u8,
        (value & 0xff) as u8,
    ))
}

/// Format a colour as `#rrggbb`, for the text field.
pub fn to_hex(color: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b())
}

/// Linear blend, `t` of the way from `a` to `b`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(
        f(a.r(), b.r()),
        f(a.g(), b.g()),
        f(a.b(), b.b()),
    )
}

/// Perceived brightness, 0.0 to 1.0.
pub fn luminance(color: Color32) -> f32 {
    (0.299 * color.r() as f32 + 0.587 * color.g() as f32 + 0.114 * color.b() as f32) / 255.0
}

/// Black or near white, whichever reads better on the given background.
pub fn readable_text(bg: Color32) -> Color32 {
    readable_on(bg)
}

/// Black or near white, whichever reads better on the given background.
fn readable_on(bg: Color32) -> Color32 {
    if luminance(bg) > 0.55 {
        Color32::from_rgb(0x12, 0x17, 0x1f)
    } else {
        Color32::from_rgb(0xe6, 0xec, 0xf5)
    }
}

/// A small set of ready made accents, offered in the settings screen so a
/// person does not have to type a hex code to get a different look.
pub const ACCENT_PRESETS: [(&str, &str); 6] = [
    ("Mint", "#4dd4a0"),
    ("Sky", "#4d9be0"),
    ("Violet", "#9b7bd4"),
    ("Amber", "#e0a84d"),
    ("Rose", "#e06c8a"),
    ("Slate", "#7d8ca3"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips() {
        for hex in ["#4dd4a0", "4dd4a0", "#0B121E"] {
            let color = parse_hex(hex).expect("should parse");
            assert_eq!(parse_hex(&to_hex(color)), Some(color));
        }
    }

    #[test]
    fn hex_rejects_bad_input() {
        for bad in ["", "#12", "#gggggg", "not a colour", "#1234567"] {
            assert!(parse_hex(bad).is_none(), "{bad} should not parse");
        }
    }

    #[test]
    fn mixing_moves_towards_the_second_colour() {
        let black = Color32::BLACK;
        let white = Color32::WHITE;
        let mid = mix(black, white, 0.5);
        assert!((mid.r() as i32 - 128).abs() <= 1);
        assert_eq!(mix(black, white, 0.0), black);
        assert_eq!(mix(black, white, 1.0), white);
    }

    #[test]
    fn text_stays_readable_on_both_extremes() {
        // Dark background gets light text, light background gets dark text.
        let on_dark = readable_text(Color32::from_rgb(0x0b, 0x12, 0x1e));
        let on_light = readable_text(Color32::from_rgb(0xf2, 0xf4, 0xf8));
        assert!(luminance(on_dark) > 0.7, "text on a dark background must be light");
        assert!(luminance(on_light) < 0.3, "text on a light background must be dark");
    }

    #[test]
    fn light_accents_get_dark_button_text() {
        let mut theme = Theme::dark();
        theme.accent = Color32::from_rgb(0xff, 0xe0, 0x80);
        assert!(theme.accent_is_light());
        assert!(luminance(theme.on_accent()) < 0.3);

        theme.accent = Color32::from_rgb(0x20, 0x60, 0x40);
        assert!(!theme.accent_is_light());
        assert!(luminance(theme.on_accent()) > 0.7);
    }

    #[test]
    fn settings_override_the_defaults() {
        let settings = wirelessfiles_core::config::Settings {
            accent_color: "#4d9be0".into(),
            background_color: "#101820".into(),
            background_image_opacity: 70,
            ..wirelessfiles_core::config::Settings::default()
        };
        let theme = Theme::from_settings(&settings);
        assert_eq!(theme.accent, Color32::from_rgb(0x4d, 0x9b, 0xe0));
        assert_eq!(theme.bg, Color32::from_rgb(0x10, 0x18, 0x20));
        assert!((theme.background_opacity - 0.7).abs() < 0.001);
    }

    #[test]
    fn empty_settings_keep_the_default_look() {
        let settings = wirelessfiles_core::config::Settings::default();
        let theme = Theme::from_settings(&settings);
        assert_eq!(theme.accent, Theme::dark().accent);
        assert_eq!(theme.bg, Theme::dark().bg);
    }
}
