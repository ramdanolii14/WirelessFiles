//! The egui interface, shared by the desktop and Android builds.
//!
//! The UI is deliberately thin: it owns no networking. It renders state, sends
//! [`Command`] values into the engine, and folds engine [`Event`] values into
//! that state. This keeps the Android and desktop experiences identical and
//! makes the interface easy to test by inspection.

use std::path::PathBuf;

use egui::{Color32, RichText};
use wirelessfiles_core::config::Config;
use wirelessfiles_core::engine::{OfferView, Progress, RoomView, SessionView};
use wirelessfiles_core::{human_bytes, Command, Engine, Event, PeerView};

use crate::theme::{Palette, Theme};

/// Which top level screen is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    Transfer,
    Settings,
}

/// The whole application state.
pub struct App {
    pub(crate) config: Config,
    pub(crate) engine: Engine,
    pub(crate) events: Option<std::sync::mpsc::Receiver<Event>>,
    pub(crate) tab: Tab,

    // Session and room.
    pub(crate) room: Option<RoomView>,
    pub(crate) session: Option<SessionView>,
    pub(crate) peers: Vec<PeerView>,
    pub(crate) offer: Option<OfferView>,
    pub(crate) progress: Vec<Progress>,
    pub(crate) last_done: Option<String>,
    pub(crate) status: Vec<StatusLine>,
    /// Set while a join handshake is in flight, holding the address being tried.
    pub(crate) connecting: Option<String>,
    /// Frame counter for the optional scale logging.

    // Form state.
    pub(crate) host_pin: String,
    pub(crate) host_encrypt: bool,
    pub(crate) join_addr: String,
    pub(crate) join_pin: String,
    pub(crate) picked: Vec<PathBuf>,
    pub(crate) manual_path: String,

    // Settings form state.
    pub(crate) edit_name: String,
    pub(crate) edit_port: String,
    pub(crate) edit_download: String,
    pub(crate) edit_auto_accept: bool,
    pub(crate) edit_encrypt: bool,
    pub(crate) show_secret: bool,

    // Appearance form state.
    pub(crate) edit_accent: String,
    pub(crate) edit_background: String,
    pub(crate) edit_background_image: String,
    pub(crate) edit_image_opacity: f32,
    /// The loaded background texture, and the path it came from so it is only
    /// reloaded when the path actually changes.
    background_texture: Option<egui::TextureHandle>,
    background_path: String,

    pub(crate) icon: Option<egui::TextureHandle>,

    /// Update check against the official GitHub releases page.
    pub(crate) update_state: UpdateState,
    update_rx: Option<std::sync::mpsc::Receiver<UpdateResult>>,

    /// Development aid. When WIRELESSFILES_SCREENSHOT points at a path, the app
    /// renders a few frames, saves a PNG of the window, then exits. Used by the
    /// automated smoke test to verify that the interface draws.
    screenshot: Option<PathBuf>,
    frames: u32,
    screenshot_sent: bool,
}

pub(crate) struct StatusLine {
    pub(crate) text: String,
    pub(crate) error: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum UpdateState {
    Idle,
    Checking,
    UpToDate { latest: String },
    Available { latest: String, url: String },
    Failed(String),
}

type UpdateResult = Result<wirelessfiles_core::update::LatestRelease, String>;

impl App {
    /// Build the app, loading the config from disk.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Result<Self, String> {
        let config = Config::load().map_err(|err| format!("cannot load settings: {err}"))?;
        // Build and install the user's theme before the first frame paints.
        let mut theme = Theme::from_settings(&config.settings);
        theme.background = crate::background::load_background(
            &cc.egui_ctx,
            &config.settings.background_image,
        );
        let startup_background = theme.background.clone();
        theme.install(&cc.egui_ctx);

        // Development aid: open a room immediately so the hosting screen can be
        // captured by the smoke test. Harmless when unset.
        let auto_host = std::env::var_os("WIRELESSFILES_AUTO_HOST").is_some();

        // The engine talks to the UI through a standard channel, drained at the
        // start of every frame. That avoids needing a Tokio handle in the UI.
        let (tx, rx) = std::sync::mpsc::channel::<Event>();
        let (bridge_tx, mut bridge_rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
        std::thread::spawn(move || {
            while let Some(event) = bridge_rx.blocking_recv() {
                if tx.send(event).is_err() {
                    break;
                }
            }
        });

        let engine = Engine::start(
            config.settings.clone(),
            config.identity.clone_identity(),
            config.download_dir(),
            bridge_tx,
        )
        .map_err(|err| format!("cannot start the engine: {err}"))?;

        let icon = load_icon(&cc.egui_ctx);
        if auto_host {
            engine.send(Command::Host {
                pin: "123456".into(),
                encrypted: true,
            });
        }
        let settings = &config.settings;
        let start_tab = match std::env::var("WIRELESSFILES_TAB").as_deref() {
            Ok("settings") => Tab::Settings,
            _ => Tab::Transfer,
        };
        let mut app = Self {
            edit_name: settings.device_name.clone(),
            edit_port: settings.port.to_string(),
            edit_download: config.download_dir().display().to_string(),
            edit_auto_accept: settings.auto_accept,
            edit_encrypt: settings.encrypt_by_default,
            host_encrypt: settings.encrypt_by_default,
            edit_accent: if settings.accent_color.is_empty() {
                crate::theme::to_hex(Theme::dark().accent)
            } else {
                settings.accent_color.clone()
            },
            edit_background: if settings.background_color.is_empty() {
                crate::theme::to_hex(Theme::dark().bg)
            } else {
                settings.background_color.clone()
            },
            edit_background_image: settings.background_image.clone(),
            edit_image_opacity: settings.background_image_opacity as f32,
            background_texture: startup_background,
            background_path: settings.background_image.clone(),
            screenshot: std::env::var_os("WIRELESSFILES_SCREENSHOT").map(PathBuf::from),
            frames: 0,
            screenshot_sent: false,
            config,
            engine,
            events: Some(rx),
            tab: start_tab,
            room: None,
            session: None,
            peers: Vec::new(),
            offer: None,
            progress: Vec::new(),
            last_done: None,
            status: Vec::new(),
            connecting: None,
            host_pin: String::new(),
            join_addr: String::new(),
            join_pin: String::new(),
            picked: Vec::new(),
            manual_path: String::new(),
            show_secret: false,
            icon,
            update_state: UpdateState::Idle,
            update_rx: None,
        };
        app.start_update_check();
        Ok(app)
    }

    /// Start an update check on a background thread so a slow network never
    /// freezes the interface.
    pub(crate) fn start_update_check(&mut self) {
        if matches!(self.update_state, UpdateState::Checking) {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("wirelessfiles-update".into())
            .spawn(move || {
                let result = wirelessfiles_core::update::fetch_latest()
                    .map_err(|err| format!("{err:#}"));
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.update_rx = Some(rx);
                self.update_state = UpdateState::Checking;
            }
            Err(err) => {
                self.update_state = UpdateState::Failed(format!(
                    "could not start the update check: {err}"
                ));
            }
        }
    }

    fn poll_update_check(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.update_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                self.update_state = match result {
                    Ok(release) => {
                        let current = env!("CARGO_PKG_VERSION");
                        if wirelessfiles_core::update::is_newer(&release.version, current) {
                            UpdateState::Available {
                                latest: release.tag,
                                url: release.url,
                            }
                        } else {
                            UpdateState::UpToDate {
                                latest: release.tag,
                            }
                        }
                    }
                    Err(err) => UpdateState::Failed(err),
                };
                ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.update_rx = Some(rx);
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.update_state = UpdateState::Failed(
                    "the update check stopped unexpectedly".into(),
                );
                ctx.request_repaint();
            }
        }
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        let mut pending = Vec::new();
        if let Some(rx) = &self.events {
            while let Ok(event) = rx.try_recv() {
                pending.push(event);
            }
        }
        if !pending.is_empty() {
            for event in pending {
                self.handle(event);
            }
            ctx.request_repaint();
        }

        self.poll_update_check(ctx);

        // Engine events arrive on their own schedule, in a background task, and
        // nothing else may be happening on screen to wake the interface. Without
        // this poll egui stays idle and the session state never appears, which is
        // what happened on Android where there is no blinking text cursor to
        // force a redraw. Poll faster while a session is live so progress moves.
        let interval = if self.session.is_some() { 100 } else { 500 };
        ctx.request_repaint_after(std::time::Duration::from_millis(interval));
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::RoomOpened(room) => {
                self.status("Room opened, waiting for a device", false);
                self.room = Some(room);
            }
            Event::RoomClosed => {
                self.room = None;
                self.status("Room closed", false);
            }
            Event::Peers(peers) => self.peers = peers,
            Event::Connecting(addr) => {
                if addr.is_empty() {
                    self.connecting = None;
                } else {
                    self.status(format!("Connecting to {addr}"), false);
                    self.connecting = Some(addr);
                }
            }
            Event::SessionEstablished(view) => {
                self.connecting = None;
                self.status(format!("Connected to {}", view.peer), false);
                self.session = Some(view);
                self.offer = None;
                self.progress.clear();
            }
            Event::SessionClosed(reason) => {
                if self.session.is_some() {
                    self.status(format!("Disconnected: {reason}"), false);
                }
                self.session = None;
                self.offer = None;
                self.progress.clear();
            }
            Event::Offer(offer) => {
                self.status(
                    format!(
                        "{} wants to send {} ({})",
                        self.session
                            .as_ref()
                            .map(|s| s.peer.clone())
                            .unwrap_or_else(|| "A device".into()),
                        offer.files.len(),
                        human_bytes(offer.total)
                    ),
                    false,
                );
                self.offer = Some(offer);
            }
            Event::Progress(progress) => {
                if let Some(existing) = self
                    .progress
                    .iter_mut()
                    .find(|p| p.transfer == progress.transfer && p.direction == progress.direction)
                {
                    *existing = progress;
                } else {
                    self.progress.push(progress);
                }
            }
            Event::TransferDone {
                transfer,
                direction,
                files,
                saved_to,
            } => {
                self.progress
                    .retain(|p| !(p.transfer == transfer && p.direction == direction));
                let text = match saved_to {
                    Some(dir) => format!("Saved {} file(s) to {}", files, dir.display()),
                    None => format!("Sent {} file(s)", files),
                };
                self.status(text.clone(), false);
                self.last_done = Some(text);
            }
            Event::Error(reason) => {
                self.connecting = None;
                self.status(reason, true);
            }
            Event::Notice(text) => self.status(text, false),
        }
    }

    pub(crate) fn status(&mut self, text: impl Into<String>, error: bool) {
        self.status.push(StatusLine {
            text: text.into(),
            error,
        });
        if self.status.len() > 6 {
            self.status.remove(0);
        }
    }

    pub(crate) fn open_room(&mut self) {
        let pin = self.host_pin.trim().to_string();
        self.engine.send(Command::Host {
            pin: pin.clone(),
            encrypted: self.host_encrypt,
        });
    }

    /// Generate a new long term identity, save it, and hand it to the running
    /// engine so the next connection uses the key shown in Settings.
    pub(crate) fn rotate_identity(&mut self) {
        match self.config.rotate_identity() {
            Ok(()) => {
                self.engine.send(Command::UpdateIdentity {
                    secret: self.config.identity.secret_base64(),
                });
                self.status("New identity generated", false);
            }
            Err(err) => self.status(format!("Could not rotate identity: {err}"), true),
        }
    }

    pub(crate) fn save_settings(&mut self) {
        let port = self.edit_port.trim().parse::<u16>().unwrap_or(0);
        self.config.settings.device_name = self.edit_name.trim().to_string();
        if port > 0 {
            self.config.settings.port = port;
        }
        self.config.settings.download_dir = self.edit_download.trim().to_string();
        self.config.settings.auto_accept = self.edit_auto_accept;
        self.config.settings.encrypt_by_default = self.edit_encrypt;
        self.host_encrypt = self.edit_encrypt;
        // Appearance. Empty means the built in colour, which the theme reads as
        // "not set", so an invalid entry does not break the look.
        self.config.settings.accent_color = self.edit_accent.trim().to_string();
        self.config.settings.background_color = self.edit_background.trim().to_string();
        self.config.settings.background_image = self.edit_background_image.trim().to_string();
        self.config.settings.background_image_opacity =
            self.edit_image_opacity.round().clamp(0.0, 100.0) as u8;
        match self.config.save() {
            Ok(()) => self.status("Settings saved", false),
            Err(err) => self.status(format!("Could not save settings: {err}"), true),
        }
        // The engine keeps its own copy of the settings, so tell it about the
        // change. Without this, enabling auto accept only took effect after
        // restarting the app, and a running session kept showing the Accept
        // prompt.
        let settings = &self.config.settings;
        self.engine.send(Command::UpdateSettings {
            device_name: settings.device_name.clone(),
            port: settings.port,
            auto_accept: settings.auto_accept,
            download_dir: self.config.download_dir(),
        });
        // If a prompt is already on screen when auto accept is turned on,
        // accept it right away instead of leaving stale buttons visible.
        if self.config.settings.auto_accept {
            if let Some(offer) = self.offer.take() {
                self.engine.send(Command::Decide {
                    transfer: offer.transfer,
                    accept: true,
                });
            }
        }
    }

    /// Rebuild and install the theme from the current form state, so picking a
    /// colour shows immediately instead of only after saving.
    pub(crate) fn apply_appearance(&mut self, ctx: &egui::Context) {
        let mut theme = Theme::dark();
        if let Some(color) = crate::theme::parse_hex(&self.edit_accent) {
            theme.accent = color;
        }
        if let Some(color) = crate::theme::parse_hex(&self.edit_background) {
            theme.bg = color;
            theme.panel = crate::theme::mix(theme.bg, theme.accent, 0.06);
            theme.card = crate::theme::mix(theme.bg, theme.accent, 0.10);
            theme.input = crate::theme::mix(theme.bg, Color32::BLACK, 0.18);
            theme.text = crate::theme::readable_text(theme.bg);
            theme.muted = crate::theme::mix(theme.text, theme.bg, 0.55);
        }
        theme.background_opacity = (self.edit_image_opacity / 100.0).clamp(0.0, 1.0);
        let path = self.edit_background_image.trim().to_string();
        // Only decode the file again when the path actually changed, so moving
        // the opacity slider does not re read a large image every frame.
        if path != self.background_path || self.background_texture.is_none() {
            self.background_texture = crate::background::load_background(ctx, &path);
            self.background_path = path;
        }
        theme.background = self.background_texture.clone();
        theme.install(ctx);
    }

    pub(crate) fn pick_files(&mut self) {
        let files = crate::picker::pick_files();
        if !files.is_empty() {
            for file in files {
                if !self.picked.contains(&file) {
                    self.picked.push(file);
                }
            }
        }
    }

    /// Add the path typed into the manual field, with a clear message when it
    /// is not a file. Android uses this when the system picker is unavailable.
    pub(crate) fn add_manual_path(&mut self) {
        let path = std::path::PathBuf::from(self.manual_path.trim());
        if path.is_file() {
            if !self.picked.contains(&path) {
                self.picked.push(path);
            }
            self.manual_path.clear();
        } else if path.is_dir() {
            // A folder is not a file to send. This is easy to hit because the
            // shortcut buttons fill in directories.
            self.status(
                format!("{} is a folder, add a file inside it", path.display()),
                true,
            );
        } else {
            self.status(format!("No file at {}", path.display()), true);
        }
    }

    /// Collect files the Android picker finished with since the last frame, and
    /// report any picker error. The desktop dialog returns its result inline, so
    /// this is normally empty there.
    pub(crate) fn drain_picker(&mut self) {
        for path in crate::picker::take_picked() {
            if !self.picked.contains(&path) {
                self.picked.push(path);
            }
        }
        if let Some(err) = crate::picker::take_error() {
            self.status(err, true);
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(texture) = &self.icon {
                ui.add(
                    egui::Image::new(texture)
                        .fit_to_exact_size(egui::vec2(28.0, 28.0)),
                );
            }
            ui.add_space(6.0);
            // On a phone width the full name pushes the tabs off screen, so keep
            // the icon and drop the text.
            if ui.available_width() > 520.0 {
                ui.label(
                    RichText::new("WirelessFiles")
                        .size(18.0)
                        .strong()
                        .color(Palette::text()),
                );
            }
            ui.add_space(16.0);
            if ui
                .selectable_label(self.tab == Tab::Transfer, "Transfer")
                .clicked()
            {
                self.tab = Tab::Transfer;
            }
            if ui
                .selectable_label(self.tab == Tab::Settings, "Settings")
                .clicked()
            {
                self.tab = Tab::Settings;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // The peer label must not draw over the tabs on a narrow window,
                // which is exactly the phone case. Only show it when there is
                // room, and truncate the text rather than wrap.
                if let Some(session) = &self.session {
                    if ui.available_width() > 140.0 {
                        let lock = if session.encrypted { "encrypted" } else { "plain" };
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{} | {}", session.peer, lock))
                                    .color(Palette::muted()),
                            )
                            .truncate(),
                        );
                    }
                }
            });
        });
    }
}

fn load_icon(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let size = 64;
    let pixels = wirelessfiles_icon::render_rgba(size);
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [size as usize, size as usize],
        &pixels,
    );
    Some(ctx.load_texture("app-icon", image, egui::TextureOptions::LINEAR))
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events(ctx);
        // Files from the Android picker arrive a frame or more after it opens.
        self.drain_picker();

        // Apply the appearance form live, so a chosen colour or background
        // shows at once. Installing is cheap: it only rebuilds the palette and
        // reuses the already decoded image unless the path changed.
        self.apply_appearance(ctx);
        // Paint the background image first, underneath the panels.
        crate::background::paint(ctx);

        egui::TopBottomPanel::top("top")
            .frame(egui::Frame::new().fill(bar_fill()).inner_margin(egui::Margin::symmetric(16, 10)))
            .show(ctx, |ui| self.top_bar(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(central_fill()).inner_margin(egui::Margin::same(16)))
            .show(ctx, |ui| match self.tab {
                Tab::Transfer => self.transfer_tab(ui),
                Tab::Settings => self.settings_tab(ui),
            });

        egui::TopBottomPanel::bottom("status")
            .frame(egui::Frame::new().fill(bar_fill()).inner_margin(egui::Margin::symmetric(16, 8)))
            .show(ctx, |ui| self.status_bar(ui));

        self.maybe_screenshot(ctx);
    }
}

impl App {
    /// Render a handful of frames, then ask the backend for a screenshot and
    /// quit. Only active when WIRELESSFILES_SCREENSHOT is set.
    fn maybe_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot.clone() else {
            return;
        };
        self.frames += 1;
        if self.frames == 12 && !self.screenshot_sent {
            self.screenshot_sent = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            ctx.request_repaint();
        }
        let mut captured = None;
        ctx.input(|input| {
            for event in &input.events {
                if let egui::Event::Screenshot { image, .. } = event {
                    captured = Some(image.clone());
                }
            }
        });
        if let Some(image) = captured {
            let mut rgba = Vec::with_capacity(image.pixels.len() * 4);
            for pixel in &image.pixels {
                rgba.extend_from_slice(&pixel.to_array());
            }
            let png = encode_png(image.size[0] as u32, image.size[1] as u32, &rgba);
            if let Ok(bytes) = png {
                let _ = std::fs::write(&path, bytes);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if self.frames > 60 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            ctx.request_repaint();
        }
    }
}

/// Encode RGBA8 pixels as a PNG without pulling in the image crate.
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    wirelessfiles_icon::encode_rgba_png(width, height, rgba)
}


/// Fill for the central panel. Fully opaque normally; when a background image
/// is set it is left mostly transparent so the image shows through, with just
/// enough of the background colour to keep text readable.
fn central_fill() -> egui::Color32 {
    if Palette::background().is_some() {
        let bg = Palette::bg();
        egui::Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), 60)
    } else {
        Palette::bg()
    }
}


/// Fill for the top and bottom bars. Translucent when a background image is set
/// so the image is visible behind them too.
fn bar_fill() -> egui::Color32 {
    if Palette::background().is_some() {
        let bg = Palette::bg();
        egui::Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), 170)
    } else {
        Palette::bg()
    }
}
