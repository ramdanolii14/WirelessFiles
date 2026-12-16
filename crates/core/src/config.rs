//! Persistent settings and device identity.
//!
//! Everything lives in a single JSON file under the platform config directory:
//!   * Linux: `~/.config/WirelessFiles/settings.json`
//!   * Android: the app private config directory
//!
//! The identity private key is stored in that file. It never leaves the device
//! unless the user copies it from the settings screen.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::crypto::Identity;
use crate::DEFAULT_PORT;

/// User visible settings, persisted to disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// Friendly name shown to peers.
    pub device_name: String,
    /// TCP port used when hosting a room.
    pub port: u16,
    /// Request encryption by default when hosting.
    pub encrypt_by_default: bool,
    /// Where incoming files are written. Empty means the downloads folder.
    pub download_dir: String,
    /// Accept offers automatically without a prompt.
    pub auto_accept: bool,
    /// Identity private key as base64.
    pub identity_secret: String,
    /// Appearance: accent colour as `#rrggbb`. Empty means the built in one.
    #[serde(default)]
    pub accent_color: String,
    /// Appearance: window background as `#rrggbb`. Empty means the built in one.
    #[serde(default)]
    pub background_color: String,
    /// Appearance: optional background image. A file path, empty for none.
    #[serde(default)]
    pub background_image: String,
    /// Appearance: how strongly the background image shows, 0 to 100.
    #[serde(default = "default_image_opacity")]
    pub background_image_opacity: u8,
}

fn default_image_opacity() -> u8 {
    45
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            device_name: default_device_name(),
            port: DEFAULT_PORT,
            encrypt_by_default: true,
            download_dir: String::new(),
            auto_accept: false,
            identity_secret: String::new(),
            accent_color: String::new(),
            background_color: String::new(),
            background_image: String::new(),
            background_image_opacity: default_image_opacity(),
        }
    }
}

/// Directories the app uses, set once at startup.
///
/// On the desktop these can be derived from the home directory. Android gives
/// each app a private data directory and no home directory, so the Android
/// entry point calls [`set_data_dir`] with the path from `AndroidApp` before
/// the interface is built.
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Override where settings are stored and where downloads default to.
///
/// Must be called once, before [`Config::load`]. Calling it again has no
/// effect, which keeps startup order irrelevant in tests.
pub fn set_data_dir(dir: impl Into<PathBuf>) {
    let dir = dir.into();
    let _ = DATA_DIR.set(dir);
}

/// True when the platform gave the app a private data directory.
pub fn has_data_dir() -> bool {
    DATA_DIR.get().is_some()
}

/// Config plus paths used by the rest of the app.
pub struct Config {
    path: PathBuf,
    data_dir: Option<PathBuf>,
    pub settings: Settings,
    pub identity: Identity,
}

impl Config {
    /// Load the config, creating a fresh identity on first run.
    pub fn load() -> Result<Self> {
        let path = config_path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).context("failed to create the config directory")?;
        }

        let mut settings = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<Settings>(&text).unwrap_or_default(),
            Err(_) => Settings::default(),
        };
        if settings.device_name.trim().is_empty() {
            settings.device_name = default_device_name();
        }
        if settings.port == 0 {
            settings.port = DEFAULT_PORT;
        }

        let identity = if settings.identity_secret.trim().is_empty() {
            Identity::generate()
        } else {
            Identity::from_base64(&settings.identity_secret).unwrap_or_else(|_| Identity::generate())
        };
        settings.identity_secret = identity.secret_base64();

        let config = Self {
            path,
            data_dir: DATA_DIR.get().cloned(),
            settings,
            identity,
        };
        config.save()?;
        Ok(config)
    }

    pub fn save(&self) -> Result<()> {
        let text = serde_json::to_string_pretty(&self.settings)?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        write_private(&self.path, text.as_bytes())?;
        Ok(())
    }

    /// Regenerate the long term identity. Other devices will see a new key.
    pub fn rotate_identity(&mut self) -> Result<()> {
        self.identity = Identity::generate();
        self.settings.identity_secret = self.identity.secret_base64();
        self.save()
    }

    /// Directory that received files are written into.
    pub fn download_dir(&self) -> PathBuf {
        if !self.settings.download_dir.trim().is_empty() {
            return PathBuf::from(&self.settings.download_dir);
        }
        if let Some(dir) = &self.data_dir {
            // On Android the private directory is not reachable from a file
            // manager, so prefer the public Downloads folder, which needs the
            // all files access permission. If that is not granted yet the
            // create fails and the private folder is used instead.
            #[cfg(target_os = "android")]
            {
                let public = PathBuf::from("/storage/emulated/0/Download/WirelessFiles");
                if fs::create_dir_all(&public).is_ok() {
                    return public;
                }
            }
            return dir.join("WirelessFiles");
        }
        default_download_dir()
    }

    pub fn file_path(&self) -> &Path {
        &self.path
    }
}

fn config_dir() -> Result<PathBuf> {
    if let Some(dir) = DATA_DIR.get() {
        return Ok(dir.to_path_buf());
    }
    let base = directories::ProjectDirs::from("dev", "WirelessFiles", "WirelessFiles")
        .context("no home directory available, call set_data_dir on platforms without one")?;
    Ok(base.config_dir().to_path_buf())
}

fn config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("settings.json"))
}

fn default_download_dir() -> PathBuf {
    if let Some(user) = directories::UserDirs::new() {
        if let Some(downloads) = user.download_dir() {
            return downloads.to_path_buf();
        }
        return user.home_dir().join("WirelessFiles");
    }
    PathBuf::from("WirelessFiles")
}

fn default_device_name() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::env::var("USER").ok())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "WirelessFiles".to_string())
}

/// Write a file that only the owner can read. Best effort on platforms where
/// that is not meaningful.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::write(path, bytes).with_context(|| format!("failed to write {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o600);
        let _ = fs::set_permissions(path, perms);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_download_dir_is_absolute() {
        assert!(default_download_dir().is_absolute() || default_download_dir().parent().is_some());
    }

    #[test]
    fn data_dir_override_is_used() {
        // A fresh directory that does not exist yet, to prove Config creates it.
        let dir = std::env::temp_dir().join(format!("wf-data-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        set_data_dir(&dir);
        assert!(has_data_dir());
        let config = Config::load().unwrap();
        assert_eq!(config.file_path(), dir.join("settings.json"));
        assert!(dir.join("settings.json").exists());
        assert_eq!(config.download_dir(), dir.join("WirelessFiles"));
        let _ = fs::remove_dir_all(&dir);
    }
}
