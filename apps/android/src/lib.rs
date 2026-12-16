//! WirelessFiles for Android.
//!
//! Built as a `cdylib` and loaded by the generated `android-activity` wrapper.
//! `android_main` is the entry point; eframe drives the event loop on the
//! thread the wrapper creates, and the same [`wirelessfiles_ui::App`] used on
//! the desktop renders the interface.

mod picker;


#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    use eframe::egui;
    init_logging();

    // Android has no home directory, so the app must tell the core where its
    // private storage lives. Settings and downloads go under this path.
    match app.internal_data_path() {
        Some(dir) => {
            tracing::info!("private data directory: {}", dir.display());
            wirelessfiles_core::config::set_data_dir(dir);
        }
        None => tracing::error!("the platform did not provide a private data directory"),
    }

    // The system file picker lives in Java. Hand the interface a way to open it
    // before the first frame, so the Send panel offers a real picker instead of
    // only a typed path.
    picker::register(&app);

    let options = eframe::NativeOptions {
        android_app: Some(app.clone()),
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([420.0, 860.0])
            .with_title("WirelessFiles"),
        ..Default::default()
    };

    if let Err(err) = eframe::run_native(
        "WirelessFiles",
        options,
        Box::new(|cc| {
            match wirelessfiles_ui::App::new(cc) {
                Ok(app) => Ok(Box::new(app) as Box<dyn eframe::App>),
                Err(message) => Ok(Box::new(startup_error(cc, message)) as Box<dyn eframe::App>),
            }
        }),
    ) {
        tracing::error!("eframe exited with an error: {err}");
    }
}

/// A tiny fallback screen so a startup failure is visible on the phone.
#[cfg(target_os = "android")]
fn startup_error(cc: &eframe::CreationContext<'_>, message: String) -> impl eframe::App {
    wirelessfiles_ui::Palette::apply(&cc.egui_ctx);
    ErrorScreen { message }
}

#[cfg(target_os = "android")]
struct ErrorScreen {
    message: String,
}

#[cfg(target_os = "android")]
impl eframe::App for ErrorScreen {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("WirelessFiles could not start");
            ui.add_space(8.0);
            ui.label(&self.message);
            ui.add_space(8.0);
            ui.label("Check that the app can read and write its private storage.");
        });
    }
}

#[cfg(target_os = "android")]
fn init_logging() {
    #[allow(unused_imports)]
    use log::LevelFilter;
    use std::sync::Once;
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(LevelFilter::Info)
                .with_tag("WirelessFiles"),
        );
    });
}

/// A desktop build uses the same crate for a quick sanity check, so keep a
/// `main` that explains how the Android build is produced.
#[cfg(not(target_os = "android"))]
#[allow(dead_code)]
fn main() {
    eprintln!(
        "wirelessfiles-android is a cdylib for Android.\n\
         Build it with:\n  \
         cargo ndk -t arm64-v8a -o apps/android/app/src/main/jniLibs build --release -p wirelessfiles-android\n\
         The desktop application lives in apps/desktop."
    );
}
