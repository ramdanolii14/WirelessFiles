//! Opening the Android file picker.
//!
//! Android has no native file dialog reachable from Rust directly. The system
//! dialog lives in Java, behind the Storage Access Framework, so the Android
//! crate supplies a launcher and registers it here at startup. Keeping the JNI
//! call out of this crate means the interface stays free of Android specific
//! dependencies, and the desktop build needs no changes at all.
//!
//! The system dialog is asynchronous: `startActivityForResult` returns at once
//! and the chosen file arrives later in `onActivityResult`. So a picked file is
//! pushed into a queue that the interface drains each frame. The render loop is
//! never blocked, and the dialog can stay open as long as the person needs.
//!
//! A picked file is copied into the app cache and a real filesystem path is
//! handed back, so the transfer code never sees a `content://` URI, which
//! `std::fs` cannot read.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// Pushes a picked path into the queue. Held as a plain function pointer so the
/// Android crate can install it without this crate depending on `jni`.
type Launcher = fn() -> Result<(), String>;

static LAUNCHER: OnceLock<Launcher> = OnceLock::new();

/// Paths chosen since the interface last collected them.
static PICKED: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();

/// A status message to show, set when a pick fails. Read and cleared by the
/// interface so the reason is visible instead of the tap doing nothing.
static LAST_ERROR: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn queue() -> &'static Mutex<Vec<PathBuf>> {
    PICKED.get_or_init(|| Mutex::new(Vec::new()))
}

fn error_slot() -> &'static Mutex<Option<String>> {
    LAST_ERROR.get_or_init(|| Mutex::new(None))
}

/// Install the platform picker. Called once by the Android entry point.
pub fn set_launcher(launcher: Launcher) {
    let _ = LAUNCHER.set(launcher);
}

/// Whether a system picker has been installed.
pub fn has_picker() -> bool {
    LAUNCHER.get().is_some()
}

/// Open the system picker. Returns at once when the dialog is asynchronous; the
/// chosen files arrive later through [`take_picked`].
pub fn open_picker() {
    match LAUNCHER.get() {
        Some(launch) => match launch() {
            Ok(()) => {}
            Err(err) => set_error(err),
        },
        None => set_error("no file picker is available on this system".to_string()),
    }
}

/// Record a path chosen elsewhere, for example by the Java activity once it has
/// copied the shared file into the cache.
pub fn push_picked(path: impl Into<String>) {
    let path = path.into();
    if path.is_empty() {
        return;
    }
    let mut locked = queue().lock().unwrap_or_else(|err| err.into_inner());
    if !locked.iter().any(|existing| existing == std::path::Path::new(&path)) {
        locked.push(PathBuf::from(path));
    }
}

/// Record a failure so the interface can report it.
pub fn set_error(message: impl Into<String>) {
    let mut slot = error_slot().lock().unwrap_or_else(|err| err.into_inner());
    *slot = Some(message.into());
}

/// Take every path chosen since the last call.
pub fn take_picked() -> Vec<PathBuf> {
    let mut locked = queue().lock().unwrap_or_else(|err| err.into_inner());
    std::mem::take(&mut *locked)
}

/// Take the pending error, if any.
pub fn take_error() -> Option<String> {
    let mut slot = error_slot().lock().unwrap_or_else(|err| err.into_inner());
    slot.take()
}
