//! Small reusable widgets.

use egui::{Color32, RichText, Ui, Vec2};

use crate::theme::Palette;

/// A rounded surface with padding.
pub fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(Palette::card())
        .stroke(egui::Stroke::new(1.0_f32, crate::theme::mix(Palette::card(), Palette::text(), 0.10)))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// A key and value row, muted key on the left.
pub fn kv_row(ui: &mut Ui, key: &str, value: impl Into<String>) {
    ui.horizontal(|ui| {
        ui.add_sized(
            Vec2::new(120.0, 20.0),
            egui::Label::new(RichText::new(key).color(Palette::muted())),
        );
        // The value can be long, such as a key, so it must truncate instead of
        // widening the row past the card on a narrow screen.
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add(
                egui::Label::new(RichText::new(value.into()).color(Palette::text())).truncate(),
            );
        });
    });
}

/// A filled accent button. The text colour follows the accent brightness so a
/// light accent still has readable text.
pub fn primary_button(ui: &mut Ui, text: &str, enabled: bool) -> bool {
    let button = egui::Button::new(
        RichText::new(text).strong().color(Palette::on_accent()),
    )
    .fill(Palette::accent())
    .min_size(Vec2::new(0.0, 34.0))
    .corner_radius(egui::CornerRadius::same(8));

    // Wrapped in a horizontal row so the button keeps its natural width. Added
    // straight into a vertical layout it expands to the whole card, which
    // looks wrong for a single action.
    let mut clicked = false;
    ui.horizontal(|ui| {
        clicked = ui.add_enabled(enabled, button).clicked();
    });
    clicked
}

/// A subtle outline button.
pub fn secondary_button(ui: &mut Ui, text: &str, enabled: bool) -> bool {
    let button = egui::Button::new(RichText::new(text).color(Palette::text()))
        .fill(Palette::panel())
        .stroke(egui::Stroke::new(1.0_f32, Palette::accent_dim()))
        .min_size(Vec2::new(0.0, 34.0))
        .corner_radius(egui::CornerRadius::same(8));

    let mut clicked = false;
    ui.horizontal(|ui| {
        clicked = ui.add_enabled(enabled, button).clicked();
    });
    clicked
}

/// A button that looks destructive, for closing a room or disconnecting.
pub fn danger_button(ui: &mut Ui, text: &str) -> bool {
    let button = egui::Button::new(RichText::new(text).color(Color32::from_rgb(0xff, 0xe4, 0xe4)))
        .fill(crate::theme::mix(Palette::card(), Palette::danger(), 0.35))
        .stroke(egui::Stroke::new(1.0_f32, Palette::danger()))
        .min_size(Vec2::new(0.0, 34.0))
        .corner_radius(egui::CornerRadius::same(8));

    let mut clicked = false;
    ui.horizontal(|ui| {
        clicked = ui.add(button).clicked();
    });
    clicked
}

/// A thinly wrapped note line.
pub fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(Palette::muted()).size(12.5));
}

/// A single line progress bar with a label.
pub fn progress_row(ui: &mut Ui, label: &str, fraction: f32, detail: &str) {
    ui.label(RichText::new(label).color(Palette::text()));
    // The animated bar eases towards its value, so a chunk arriving does not
    // jump the bar forward in a single frame.
    let shown = ui.ctx().animate_value_with_time(
        egui::Id::new(("progress", label)),
        fraction.clamp(0.0, 1.0),
        0.25,
    );
    ui.add(
        egui::ProgressBar::new(shown)
            .desired_height(12.0)
            .fill(Palette::accent())
            .animate(true),
    );
    note(ui, detail);
}

/// A soft pulsing dot, used to show a live room is waiting. The pulse is driven
/// by the frame clock, so it is smooth and costs nothing when the interface is
/// idle.
pub fn pulse(ui: &mut Ui, label: &str) {
    let time = ui.input(|input| input.time);
    let wave = ((time * 2.0).sin() as f32 * 0.5 + 0.5).clamp(0.0, 1.0);
    let radius = 5.0 + wave * 2.5;
    let accent = Palette::accent();
    ui.horizontal(|ui| {
        // The dot takes a fixed slot; the label then fills whatever width is
        // left and wraps. An earlier version reserved a fixed 360 points for the
        // text, which pushed the whole card wider than a phone screen and cut
        // off everything on the right.
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(radius * 2.0 + 8.0, 20.0), egui::Sense::hover());
        let center = egui::pos2(rect.left() + radius + 2.0, rect.center().y);
        let painter = ui.painter();
        painter.circle_filled(
            center,
            radius + 2.0,
            Color32::from_rgba_unmultiplied(
                accent.r(),
                accent.g(),
                accent.b(),
                (60.0 * (1.0 - wave)) as u8,
            ),
        );
        painter.circle_filled(center, radius * 0.7, accent);
        ui.add(
            egui::Label::new(RichText::new(label).color(Palette::muted()))
                .wrap_mode(egui::TextWrapMode::Wrap),
        );
    });
    // Keep the pulse moving while it is visible.
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
}
