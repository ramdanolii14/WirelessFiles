//! Picking files and folders.
//!
//! On the desktop the native dialog from `rfd` is used, which is what a desktop
//! user expects. On Android the system picker is reached through a small Java
//! helper via JNI, provided by the Android crate and registered in
//! [`crate::android_picker`]. Both return ordinary filesystem paths, so the
//! rest of the program never needs to know which platform it is on.
//!
//! Android's picker is asynchronous, so a selection cannot be returned from the
//! call that opens it. The interface opens the dialog and collects the result
//! on a later frame.

use std::path::PathBuf;

/// Whether a native picker is available on this platform.
pub fn native_picker() -> bool {
    cfg!(not(target_os = "android")) || crate::android_picker::has_picker()
}

/// Open the multi file dialog. On the desktop this returns the chosen paths at
/// once; on Android it opens the system picker and returns an empty list, with
/// the selection arriving later through [`take_picked`].
pub fn pick_files() -> Vec<PathBuf> {
    #[cfg(not(target_os = "android"))]
    {
        rfd::FileDialog::new().pick_files().unwrap_or_default()
    }
    #[cfg(target_os = "android")]
    {
        crate::android_picker::open_picker();
        Vec::new()
    }
}

/// Every file chosen since the last call. Only Android needs this, since its
/// picker finishes after the call that opened it.
pub fn take_picked() -> Vec<PathBuf> {
    crate::android_picker::take_picked()
}

/// An error from the system picker, if one happened since the last call.
pub fn take_error() -> Option<String> {
    crate::android_picker::take_error()
}

/// Open the native folder dialog. Returns `None` on Android or when cancelled.
pub fn pick_folder() -> Option<PathBuf> {
    #[cfg(not(target_os = "android"))]
    {
        rfd::FileDialog::new().pick_folder()
    }
    #[cfg(target_os = "android")]
    {
        None
    }
}

/// Pick an image file for the background. Returns `None` on Android, where the
/// path field is used instead.
pub fn pick_image() -> Option<PathBuf> {
    #[cfg(not(target_os = "android"))]
    {
        rfd::FileDialog::new()
            .add_filter("PNG image", &["png"])
            .pick_file()
    }
    #[cfg(target_os = "android")]
    {
        None
    }
}

/// Whether a native file picker for images is available. It is not, on
/// Android: the image path field is used instead.
pub fn native_image_picker() -> bool {
    cfg!(not(target_os = "android"))
}

/// A few folders that are useful to start from on Android, so the path field
/// does not start empty. Returns an empty list on the desktop, where the native
/// dialog covers this.
pub fn suggested_folders() -> Vec<(String, PathBuf)> {
    #[cfg(target_os = "android")]
    {
        let mut out = Vec::new();
        // These are the conventional locations on a modern Android device.
        // The app can only read the ones it has been granted access to, but
        // showing them makes the path predictable for the user.
        for (label, path) in [
            ("Downloads", "/storage/emulated/0/Download"),
            ("Pictures", "/storage/emulated/0/Pictures"),
            ("Documents", "/storage/emulated/0/Documents"),
            ("Movies", "/storage/emulated/0/Movies"),
            ("Music", "/storage/emulated/0/Music"),
        ] {
            let path = PathBuf::from(path);
            if path.exists() {
                out.push((label.to_string(), path));
            }
        }
        out
    }
    #[cfg(not(target_os = "android"))]
    {
        Vec::new()
    }
}
