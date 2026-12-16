//! The transfer screen and the settings screen.

use egui::{RichText, Ui};
use wirelessfiles_core::engine::SessionRole;
use wirelessfiles_core::{human_bytes, human_speed, Command};

use crate::app::App;
use crate::theme::Palette;
use crate::widgets::{card, kv_row, note, primary_button, progress_row, secondary_button};

impl App {
    pub(crate) fn transfer_tab(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(4.0);
            if self.connecting.is_some() && self.session.is_none() {
                self.connecting_view(ui);
            } else if self.session.is_some() {
                self.connected_view(ui);
            } else if self.room.is_some() {
                self.hosting_view(ui);
            } else {
                self.lobby_view(ui);
            }
        });
    }

    /// The loading screen shown while a join handshake runs. It replaces the
    /// lobby so a slow network does not look like a frozen app, and offers a
    /// way out instead of leaving the person stuck on a spinner.
    fn connecting_view(&mut self, ui: &mut Ui) {
        let addr = self.connecting.clone().unwrap_or_default();
        card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(16.0);
                ui.add(egui::Spinner::new().size(40.0).color(Palette::accent()));
                ui.add_space(12.0);
                ui.label(
                    RichText::new("Connecting")
                        .strong()
                        .size(18.0)
                        .color(Palette::text()),
                );
                ui.add_space(4.0);
                note(ui, &format!("Reaching {addr} and completing the handshake."));
                ui.add_space(16.0);
                // A cancel is not instant, since the engine owns the socket, but
                // sending Disconnect clears the engine side and the interface
                // returns to the lobby on the next event.
                if secondary_button(ui, "Cancel", true) {
                    self.connecting = None;
                    self.engine.send(Command::Disconnect);
                    self.status("Connection cancelled", false);
                }
                ui.add_space(16.0);
            });
        });
    }

    fn lobby_view(&mut self, ui: &mut Ui) {
        ui.heading("Share files over your local network");
        note(
            ui,
            "One device opens a room. The other joins with the address and PIN. \
             Nothing leaves your network.",
        );
        ui.add_space(8.0);

        if ui.available_width() >= 720.0 {
            ui.columns(2, |columns| {
                self.host_card(&mut columns[0]);
                self.join_card(&mut columns[1]);
            });
        } else {
            // Phone layout: stack the cards so the fields are wide enough to
            // read their hint text.
            self.host_card(ui);
            ui.add_space(10.0);
            self.join_card(ui);
        }

        if !self.peers.is_empty() {
            ui.add_space(10.0);
            card(ui, |ui| {
                ui.label(RichText::new("Devices found on this network").strong());
                note(
                    ui,
                    "Click a device to fill in its address. You still need its PIN.",
                );
                ui.add_space(4.0);
                let peers = self.peers.clone();
                for peer in peers {
                    ui.horizontal(|ui| {
                        let label = format!(
                            "{}  {}:{}{}",
                            peer.name,
                            peer.addr.ip(),
                            peer.port,
                            if peer.encrypted { "  [encrypted]" } else { "" }
                        );
                        if ui.link(label).clicked() {
                            // Keep the port the peer advertised. Using only the
                            // address meant a device hosting on a custom port was
                            // dialled on the default one, which connected to
                            // nothing and failed with connection refused.
                            let ip = peer.addr.ip();
                            self.join_addr = match ip {
                                std::net::IpAddr::V4(v4) => format!("{v4}:{}", peer.port),
                                // An IPv6 literal needs brackets before a port
                                // can follow it, which normalize_addr expects.
                                std::net::IpAddr::V6(v6) => format!("[{v6}]:{}", peer.port),
                            };
                        }
                    });
                }
            });
        }
    }

    fn host_card(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.label(RichText::new("Host a room").strong().size(16.0));
            note(ui, "Open a private room other devices can join.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("PIN");
                ui.add(
                    egui::TextEdit::singleline(&mut self.host_pin)
                        .hint_text("blank for a random PIN")
                        .desired_width(170.0),
                );
            });
            ui.checkbox(&mut self.host_encrypt, "Encrypt transfers with AES-256");
            ui.add_space(6.0);
            if primary_button(ui, "Open room", true) {
                self.open_room();
            }
        });
    }

    fn join_card(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.label(RichText::new("Join a room").strong().size(16.0));
            note(ui, "Enter the address and PIN shown on the host. Include the port after a colon when the host shows one.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Address");
                ui.add(
                    egui::TextEdit::singleline(&mut self.join_addr)
                        .hint_text("192.168.1.10:47823")
                        .desired_width(220.0),
                );
            });
            ui.horizontal(|ui| {
                ui.label("PIN");
                ui.add(
                    egui::TextEdit::singleline(&mut self.join_pin)
                        .hint_text("123456")
                        .desired_width(170.0),
                );
            });
            ui.add_space(6.0);
            let can_join = !self.join_addr.trim().is_empty()
                && !self.join_pin.trim().is_empty()
                && self.connecting.is_none();
            if primary_button(ui, "Connect", can_join) {
                let addr = self.join_addr.trim().to_string();
                let pin = self.join_pin.trim().to_string();
                self.engine.send(Command::Join { addr, pin });
            }
        });
    }

    fn hosting_view(&mut self, ui: &mut Ui) {
        let Some(room) = self.room.clone() else {
            return;
        };
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Room open").strong().size(16.0));
                if room.encrypted {
                    ui.label(
                        RichText::new("AES-256")
                            .color(Palette::accent())
                            .strong(),
                    );
                } else {
                    ui.label(RichText::new("unencrypted").color(Palette::warn()));
                }
            });
            note(ui, "Type these on the other device to join.");
            ui.add_space(6.0);
            kv_row(ui, "Address", format!("{}:{}", room.address, room.port));
            kv_row(ui, "PIN", room.pin.clone());
            if !room.encrypted {
                ui.add_space(4.0);
                note(
                    ui,
                    "Encryption is off. Files are sent as they are on your network. \
                     Open the room again with encryption if that matters.",
                );
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if let Some(texture) = &self.icon {
                    // A smaller icon on a phone, so the text beside it still has
                    // room to wrap instead of pushing the card off screen.
                    let side = if ui.available_width() < 420.0 { 64.0 } else { 96.0 };
                    ui.add(egui::Image::new(texture).fit_to_exact_size(egui::vec2(side, side)));
                }
                ui.vertical(|ui| {
                    // The pulsing dot makes it obvious that the room is live and
                    // listening, rather than a static screen that looks idle.
                    crate::widgets::pulse(ui, "Waiting for a device to connect");
                    note(ui, "The PIN is never sent over the network.");
                });
            });
            ui.add_space(6.0);
            if crate::widgets::danger_button(ui, "Close room") {
                // Goes through the engine command loop, which tears down the
                // listener and emits RoomClosed. The earlier code only flipped
                // an internal flag, so the screen kept showing an open room that
                // was no longer accepting connections.
                self.engine.stop_host();
                self.status("Closing room", false);
            }
        });

        self.transfer_queue(ui);
    }

    fn connected_view(&mut self, ui: &mut Ui) {
        let Some(session) = self.session.clone() else {
            return;
        };
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Connected to {}", session.peer)).strong().size(16.0));
                let role = match session.role {
                    SessionRole::Host => "host",
                    SessionRole::Guest => "guest",
                };
                ui.label(RichText::new(format!("({role})")).color(Palette::muted()));
            });
            ui.add_space(4.0);
            if session.encrypted {
                ui.label(
                    RichText::new("Encrypted with AES-256-GCM, keys derived with X25519")
                        .color(Palette::accent()),
                );
                kv_row(ui, "Safety code", session.sas.clone());
                note(
                    ui,
                    "Compare this code with the other device. If it matches, nobody is \
                     sitting in the middle of the connection.",
                );
            } else {
                ui.label(
                    RichText::new("Unencrypted session. Anyone on this network could read it.")
                        .color(Palette::warn()),
                );
            }
            kv_row(ui, "Peer key", shorten(&session.peer_id));
            ui.add_space(8.0);
            if crate::widgets::danger_button(ui, "Disconnect") {
                self.engine.send(Command::Disconnect);
            }
        });

        self.transfer_queue(ui);
    }

    fn transfer_queue(&mut self, ui: &mut Ui) {
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(RichText::new("Send files").strong().size(16.0));
            note(ui, "Any file type, with or without an extension.");
            ui.add_space(6.0);

            let has_picker = crate::picker::native_picker();
            if has_picker {
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Choose files", true) {
                        self.pick_files();
                    }
                    let can_send = !self.picked.is_empty() && self.session.is_some();
                    if primary_button(ui, "Send", can_send) {
                        let files = self.picked.clone();
                        self.engine.send(Command::Offer(files));
                        self.picked.clear();
                    }
                });
            }

            if !has_picker || cfg!(target_os = "android") {
                // On Android the system picker can be unavailable on unusual
                // builds, and a typed path is a useful extra way in. Keep it as
                // a fallback below the button rather than the only option, which
                // is what made sending feel broken on the phone.
                if has_picker {
                    ui.add_space(4.0);
                    note(ui, "Or add a file by path:");
                } else {
                    note(ui, "Type the full path of a file on this device, then add it.");
                }
                ui.horizontal(|ui| {
                    // Leave room for the Add button; INFINITY here would push the
                    // row past the card edge on a phone.
                    let width = (ui.available_width() - 80.0).max(120.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.manual_path)
                            .hint_text("/storage/emulated/0/Download/file.zip")
                            .desired_width(width),
                    );
                    if secondary_button(ui, "Add", !self.manual_path.trim().is_empty()) {
                        self.add_manual_path();
                    }
                });
                let folders = crate::picker::suggested_folders();
                if !folders.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for (label, path) in folders {
                            if ui.small_button(&label).clicked() {
                                // Fill the folder with a trailing slash so the
                                // next step is clearly typing the file name.
                                let mut text = path.display().to_string();
                                if !text.ends_with('/') {
                                    text.push('/');
                                }
                                self.manual_path = text;
                            }
                        }
                    });
                }
                if !has_picker {
                    let can_send = !self.picked.is_empty() && self.session.is_some();
                    if primary_button(ui, "Send", can_send) {
                        let files = self.picked.clone();
                        self.engine.send(Command::Offer(files));
                        self.picked.clear();
                    }
                }
            }

            for path in &self.picked {
                note(ui, &format!("  {}", path.display()));
            }
        });

        if let Some(offer) = self.offer.clone() {
            ui.add_space(10.0);
            card(ui, |ui| {
                ui.label(
                    RichText::new(format!("Incoming: {} file(s)", offer.files.len()))
                        .strong()
                        .size(16.0),
                );
                note(ui, &format!("Total {}", human_bytes(offer.total)));
                ui.add_space(4.0);
                for file in &offer.files {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&file.name).monospace());
                        ui.label(
                            RichText::new(human_bytes(file.size)).color(Palette::muted()),
                        );
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Accept", true) {
                        let transfer = offer.transfer;
                        self.engine.send(Command::Decide {
                            transfer,
                            accept: true,
                        });
                        self.offer = None;
                    }
                    if secondary_button(ui, "Decline", true) {
                        let transfer = offer.transfer;
                        self.engine.send(Command::Decide {
                            transfer,
                            accept: false,
                        });
                        self.offer = None;
                    }
                });
            });
        }

        if !self.progress.is_empty() {
            ui.add_space(10.0);
            card(ui, |ui| {
                ui.label(RichText::new("Transfers").strong().size(16.0));
                let rows: Vec<_> = self
                    .progress
                    .iter()
                    .map(|p| {
                        let verb = match p.direction {
                            wirelessfiles_core::proto::Direction::Sending => "Sending",
                            wirelessfiles_core::proto::Direction::Receiving => "Receiving",
                        };
                        (
                            format!("{verb} {}", p.name),
                            p.fraction(),
                            format!(
                                "{} of {}  at {}  ({} of {} files)",
                                human_bytes(p.done),
                                human_bytes(p.total),
                                human_speed(p.bytes_per_sec),
                                p.files_done,
                                p.files_total
                            ),
                        )
                    })
                    .collect();
                for (label, fraction, detail) in rows {
                    progress_row(ui, &label, fraction, &detail);
                    ui.add_space(6.0);
                }
            });
        }
    }

    pub(crate) fn settings_tab(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            card(ui, |ui| {
                ui.label(RichText::new("Device").strong().size(16.0));
                ui.add_space(6.0);
                egui::Grid::new("device-grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Device name");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.edit_name)
                                .desired_width(field_width(ui)),
                        );
                        ui.end_row();

                        ui.label("Host port");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.edit_port)
                                .desired_width(120.0),
                        );
                        ui.end_row();

                        ui.label("Save files to");
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.edit_download)
                                    .desired_width(field_width(ui) - 90.0),
                            );
                            if crate::picker::native_picker() && ui.button("Browse").clicked() {
                                if let Some(dir) = crate::picker::pick_folder() {
                                    self.edit_download = dir.display().to_string();
                                }
                            }
                        });
                        ui.end_row();
                    });
                ui.add_space(6.0);
                ui.checkbox(
                    &mut self.edit_encrypt,
                    "Encrypt by default when hosting",
                );
                ui.checkbox(
                    &mut self.edit_auto_accept,
                    "Accept incoming files without asking",
                );
                ui.add_space(8.0);
                if primary_button(ui, "Save settings", true) {
                    self.save_settings();
                }
            });

            ui.add_space(10.0);
            self.appearance_card(ui);

            ui.add_space(10.0);
            card(ui, |ui| {
                ui.label(RichText::new("Your keys").strong().size(16.0));
                note(
                    ui,
                    "This device keeps a long term X25519 key. It identifies you and mixes \
                     into every encrypted session. The private key never leaves this device \
                     unless you copy it.",
                );
                ui.add_space(6.0);
                let public = self.config.identity.public_base64();
                kv_row(ui, "Public key", shorten(&public));
                let secret = self.config.identity.secret_base64();
                let shown = if self.show_secret {
                    secret.clone()
                } else {
                    "*".repeat(secret.len().min(44))
                };
                kv_row(ui, "Private key", shorten(&shown));
                ui.add_space(6.0);
                // Wrap the buttons so they stay inside the card on a phone. A
                // plain horizontal row pushed the last button off the screen.
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Copy public key").clicked() {
                        ui.ctx().copy_text(public);
                    }
                    if ui.button("Copy private key").clicked() {
                        ui.ctx().copy_text(secret);
                    }
                    if ui
                        .button(if self.show_secret {
                            "Hide private key"
                        } else {
                            "Show private key"
                        })
                        .clicked()
                    {
                        self.show_secret = !self.show_secret;
                    }
                });
                ui.add_space(6.0);
                if secondary_button(ui, "Generate a new identity", true) {
                    match self.config.rotate_identity() {
                        Ok(()) => self.status("New identity generated", false),
                        Err(err) => self.status(format!("Could not rotate identity: {err}"), true),
                    }
                }
            });

            ui.add_space(10.0);
            card(ui, |ui| {
                ui.label(RichText::new("Files and folders").strong().size(16.0));
                ui.add_space(4.0);
                kv_row(ui, "Incoming folder", self.config.download_dir().display().to_string());
                kv_row(ui, "Settings file", self.config.file_path().display().to_string());
                kv_row(
                    ui,
                    "Discovery port",
                    wirelessfiles_core::engine::discovery_port().to_string(),
                );
                kv_row(ui, "Interface font", crate::fonts::active_font_name());
                ui.add_space(4.0);
                note(
                    ui,
                    "Discovery sends a small UDP broadcast so other devices can find this \
                     room. Turn it off by hosting manually if your network blocks broadcast.",
                );
            });

            ui.add_space(10.0);
            card(ui, |ui| {
                ui.label(RichText::new("About").strong().size(16.0));
                ui.add_space(4.0);
                kv_row(ui, "Version", env!("CARGO_PKG_VERSION"));
                kv_row(ui, "Protocol", wirelessfiles_core::PROTOCOL_VERSION.to_string());
                note(
                    ui,
                    "WirelessFiles transfers files over your local network. Encryption uses \
                     AES-256-GCM with keys from X25519 and HKDF. The six digit safety code \
                     lets you confirm the connection by eye.",
                );
                ui.add_space(8.0);
                ui.label(RichText::new("Updates").strong());
                ui.add_space(2.0);
                let current = env!("CARGO_PKG_VERSION");
                let update = self.update_state.clone();
                match update {
                    crate::app::UpdateState::Idle => {
                        note(ui, "Check GitHub for the latest official release.");
                    }
                    crate::app::UpdateState::Checking => {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::Spinner::new()
                                    .size(16.0)
                                    .color(Palette::accent()),
                            );
                            note(ui, "Checking GitHub for the latest release.");
                        });
                    }
                    crate::app::UpdateState::UpToDate { latest } => {
                        note(
                            ui,
                            &format!(
                                "You are up to date. This app is v{current}; latest release is {latest}."
                            ),
                        );
                    }
                    crate::app::UpdateState::Available { latest, url } => {
                        ui.label(
                            RichText::new(format!("Update available: {latest}"))
                                .strong()
                                .color(Palette::accent()),
                        );
                        note(
                            ui,
                            &format!(
                                "This app is v{current}. Download the newer release from GitHub."
                            ),
                        );
                        ui.horizontal_wrapped(|ui| {
                            if secondary_button(ui, "Copy release link", true) {
                                ui.ctx().copy_text(url.clone());
                                self.status("Release link copied", false);
                            }
                        });
                        note(ui, &url);
                    }
                    crate::app::UpdateState::Failed(err) => {
                        ui.label(
                            RichText::new(format!("Could not check for updates: {err}"))
                                .color(Palette::warn())
                                .size(12.5),
                        );
                    }
                }
                ui.add_space(4.0);
                let checking = matches!(self.update_state, crate::app::UpdateState::Checking);
                if secondary_button(ui, "Check for updates", !checking) {
                    self.start_update_check();
                }
            });
        });
    }

    /// The appearance section: accent colour, background colour, background
    /// image and how strongly it shows. Changes apply live as the widgets are
    /// edited, and are written to disk by the Save settings button.
    fn appearance_card(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.label(RichText::new("Appearance").strong().size(16.0));
            note(ui, "Colours apply as you pick them. Save to keep them.");
            ui.add_space(6.0);

            // Accent colour: presets first, then the exact value.
            ui.horizontal_wrapped(|ui| {
                ui.label("Accent");
                for (name, hex) in crate::theme::ACCENT_PRESETS {
                    let color = crate::theme::parse_hex(hex).unwrap_or(Palette::accent());
                    let selected = crate::theme::parse_hex(&self.edit_accent) == Some(color);
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(26.0, 26.0),
                        egui::Sense::click(),
                    );
                    ui.painter().rect_filled(rect, 6.0, color);
                    if selected {
                        ui.painter().rect_stroke(
                            rect,
                            6.0,
                            egui::Stroke::new(2.0_f32, Palette::text()),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if response.on_hover_text(name).clicked() {
                        self.edit_accent = hex.to_string();
                    }
                }
                ui.add_space(4.0);
                let mut color = crate::theme::parse_hex(&self.edit_accent)
                    .unwrap_or(Palette::accent());
                if ui.color_edit_button_srgba(&mut color).changed() {
                    self.edit_accent = crate::theme::to_hex(color);
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.edit_accent)
                        .desired_width(90.0)
                        .hint_text("#4dd4a0"),
                );
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Background");
                let mut bg = crate::theme::parse_hex(&self.edit_background)
                    .unwrap_or(Palette::bg());
                if ui.color_edit_button_srgba(&mut bg).changed() {
                    self.edit_background = crate::theme::to_hex(bg);
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.edit_background)
                        .desired_width(90.0)
                        .hint_text("#0b121e"),
                );
                if ui.small_button("Default dark").clicked() {
                    self.edit_accent = crate::theme::to_hex(crate::theme::Theme::dark().accent);
                    self.edit_background = crate::theme::to_hex(crate::theme::Theme::dark().bg);
                }
            });

            ui.add_space(6.0);
            ui.label("Background image");
            note(ui, "A PNG file. It is dimmed so text stays readable.");
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 150.0).max(160.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.edit_background_image)
                        .hint_text("none")
                        .desired_width(width),
                );
                if crate::picker::native_image_picker()
                    && ui.button("Browse").clicked()
                {
                    if let Some(path) = crate::picker::pick_image() {
                        self.edit_background_image = path.display().to_string();
                    }
                }
                if ui.button("Clear").clicked() {
                    self.edit_background_image.clear();
                }
            });

            if !self.edit_background_image.trim().is_empty() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Image strength");
                    ui.add(
                        egui::Slider::new(&mut self.edit_image_opacity, 0.0..=100.0)
                            .suffix("%")
                            .show_value(true),
                    );
                });
            }
        });
    }

    pub(crate) fn status_bar(&mut self, ui: &mut Ui) {
        if self.status.is_empty() {
            ui.label(RichText::new("Ready").color(Palette::muted()));
            return;
        }
        let latest = self.status.last().expect("checked non empty");
        let color = if latest.error {
            Palette::danger()
        } else {
            Palette::muted()
        };
        ui.label(RichText::new(&latest.text).color(color));
    }
}

/// Width for a text field that fits the current window without overflowing.
fn field_width(ui: &Ui) -> f32 {
    (ui.available_width() - 150.0).clamp(160.0, 320.0)
}

fn shorten(text: &str) -> String {
    if text.chars().count() <= 40 {
        return text.to_string();
    }
    let head: String = text.chars().take(20).collect();
    let tail: String = text
        .chars()
        .rev()
        .take(12)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{head}...{tail}")
}
