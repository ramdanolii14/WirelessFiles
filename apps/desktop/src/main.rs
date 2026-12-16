//! WirelessFiles desktop application.

use wirelessfiles_ui::App;

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "wirelessfiles=info,warn".into()),
        )
        .with_target(false)
        .init();

    let icon = load_window_icon();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("WirelessFiles")
        .with_inner_size([980.0, 700.0])
        .with_min_inner_size([720.0, 520.0]);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "WirelessFiles",
        options,
        Box::new(|cc| {
            match App::new(cc) {
                Ok(app) => Ok(Box::new(app) as Box<dyn eframe::App>),
                Err(err) => {
                    // Without the config the app cannot function, so show the
                    // reason instead of a blank window and let the user close it.
                    Ok(Box::new(StartupError::new(cc, err)) as Box<dyn eframe::App>)
                }
            }
        }),
    )
}

fn load_window_icon() -> Option<egui::IconData> {
    let size = 256;
    let rgba = wirelessfiles_icon::render_rgba(size);
    Some(egui::IconData {
        rgba,
        width: size,
        height: size,
    })
}

/// Shown when startup fails, so the user sees a reason rather than nothing.
struct StartupError {
    message: String,
}

impl StartupError {
    fn new(cc: &eframe::CreationContext<'_>, message: String) -> Self {
        wirelessfiles_ui::Palette::apply(&cc.egui_ctx);
        Self { message }
    }
}

impl eframe::App for StartupError {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("WirelessFiles could not start");
            ui.add_space(8.0);
            ui.label(&self.message);
            ui.add_space(12.0);
            ui.label("Close this window and check the permissions of your config folder.");
        });
    }
}
