//! WirelessFiles core: LAN file sharing with optional authenticated encryption.
//!
//! Layers:
//!   * [`crypto`]    identity keys, ephemeral keys, AES-256-GCM sealing
//!   * [`proto`]     wire frames
//!   * [`codec`]     length prefixed framing over TCP, optional sealing
//!   * [`session`]   handshake plus transfer state machine
//!   * [`discovery`] LAN beacon so peers appear automatically
//!   * [`engine`]    the API the UI talks to (commands in, events out)
//!   * [`config`]    persistent settings and identity

pub mod codec;
pub mod config;
pub mod crypto;
pub mod discovery;
pub mod engine;
pub mod proto;
pub mod session;
pub mod update;

pub use engine::{Command, Engine, Event, PeerView, Progress};
pub use proto::{FileMeta, PROTOCOL_VERSION};

/// Default TCP port used to host a room.
pub const DEFAULT_PORT: u16 = 47823;
/// Default UDP port used for the local discovery beacon.
pub const DISCOVERY_PORT: u16 = 47824;
/// Human friendly application name.
pub const APP_NAME: &str = "WirelessFiles";

/// Format a byte count for display.
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", n, UNITS[unit])
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

/// Format seconds as a transfer speed string.
pub fn human_speed(bytes_per_sec: f64) -> String {
    format!("{}/s", human_bytes(bytes_per_sec.max(0.0) as u64))
}
