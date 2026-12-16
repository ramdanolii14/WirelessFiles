//! WirelessFiles user interface.
//!
//! The same egui interface is embedded in the desktop binary and in the
//! Android activity, so both platforms behave identically.

pub mod android_picker;
mod app;
mod background;
mod fonts;
mod picker;
mod tabs;
mod theme;
mod widgets;

pub use app::App;
pub use theme::Palette;

impl Palette {
    /// Install the default theme on a context without building the app. Used by
    /// the desktop binary to style the startup error window.
    pub fn apply(ctx: &egui::Context) {
        theme::Theme::dark().install(ctx);
    }
}
