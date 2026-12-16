# WirelessFiles

Share files between your Linux computer and your Android phone over your own
local network. One device opens a private room, the other joins it. Files never
leave your network and no account is needed.

Written entirely in Rust. The interface is egui, so the desktop and the phone
run the same code.

## Features

- Any file type, including files with no extension.
- Optional AES-256-GCM encryption, chosen per room.
- A private room per session, addressable by address and PIN.
- Automatic discovery of rooms on the same network, with manual entry as a
  fallback.
- The hosting device can send files too; both directions work at once.
- Six digit safety code to confirm there is no man in the middle.
- Per device X25519 identity key, visible and copyable in Settings.
- Appearance settings: accent colour, background colour, and an optional PNG
  background image with adjustable strength.
- Update check against the official GitHub releases page, shown in Settings.

## How it works

1. The host opens a room. A TCP listener starts, a PIN is chosen, and a small
   UDP beacon announces the room on the local network.
2. A device joins with the address and PIN. The two sides run a handshake that
   mixes ephemeral and long term X25519 keys with the PIN, then proves knowledge
   of the PIN in both directions.
3. If the room is encrypted, every message after the handshake is sealed with
   AES-256-GCM using per direction keys and counter nonces. A tampered or
   reordered frame fails authentication and the transfer aborts.
4. Files stream in 256 KiB chunks, each file hashed with BLAKE3, and the
   receiver verifies the hash before keeping the file.

If the room is not encrypted the files are sent as they are. That is faster and
simpler, but anyone on the same network could read the traffic. The choice is
made when the room is opened and is visible on both screens.

## Building the desktop app

```sh
cargo build --release -p wirelessfiles
./target/release/wirelessfiles
```

Requirements on Linux: a C toolchain, `pkg-config`, and the usual X11 or
Wayland development packages. On Arch:

```sh
sudo pacman -S base-devel pkg-config libxkbcommon mesa
```

## Building for Android

The Android app is a `cdylib` loaded by a generated Activity. Building it needs
three things this repository does not ship: the Rust Android targets, the
Android SDK and NDK, and JDK 17.

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk

source scripts/android-env.sh
./scripts/build-android.sh debug
./scripts/install-android.sh
```

`scripts/android-env.sh` points `ANDROID_HOME`, `ANDROID_NDK_HOME` and
`JAVA_HOME` at `~/Android` and puts `cargo-ndk` and `adb` on PATH. Override any
of those variables first if your tools live elsewhere.

The build places the Rust shared library in `jniLibs` with cargo-ndk, then
Gradle assembles the APK. The output is
`apps/android/app/build/outputs/apk/debug/app-debug.apk`, built for arm64-v8a,
armeabi-v7a and x86_64. The first Gradle run downloads its wrapper and
dependencies, so it needs network access once.

### Android file selection and storage

The Send panel's **Choose files** button opens Android's own document picker
(multiple files allowed). Picked documents are copied into the app cache and
handed to the engine as ordinary paths, because the transfer code cannot read a
`content://` URI directly. The app keeps a typed path field and shortcut buttons
for Downloads, Pictures, Documents, Movies and Music below the button as a
fallback. On the desktop the same button opens the native `rfd` dialog.

### Android text rendering

The interface uses Roboto, loaded from `/system/fonts` on Android, instead of
the light-weight font bundled with egui. The bundled font looked thin and patchy
at the fractional pixel density phones commonly report (for example 2.625 at
420 dpi); Roboto's regular weight gives solid stems and matches the rest of the
system. If the system font cannot be read the bundled fonts are used unchanged.
The Settings screen shows which interface font is active.

Reading and writing files outside the app folder needs broad storage access. On
Android 11 and newer the app asks once, on first launch, for "All files access"
(`MANAGE_EXTERNAL_STORAGE`); older releases use the storage runtime permission.
Received files go to `Download/WirelessFiles` so they are easy to find. If the
permission is not granted the app falls back to its own private folder.

## Layout

```
crates/core       protocol, crypto, discovery, session, engine
crates/icon       the application icon, drawn with tiny-skia
crates/ui         the egui interface shared by both platforms
apps/desktop      the desktop binary
apps/android      the Android cdylib, manifest and Gradle project
tools/icon-gen    writes the PNG, ICO and Android mipmap icons
tools/probe       command line driver for the engine, for testing and scripting
scripts           build and install helpers
```

## Where files and keys live

- Linux settings: `~/.config/wirelessfiles/settings.json`
- Received files: your Downloads folder unless changed in Settings. On Android
  this is `Download/WirelessFiles`.
- The identity private key is stored in the settings file with owner-only
  permissions. It never leaves the device unless you copy it from Settings.
- Appearance settings live in the same file. The accent and background colour
  are stored as `#rrggbb`, and the background image as a path to a PNG file.

## Troubleshooting

- **Connection refused (os error 111)**: the address answered nothing. The room
  may have been closed, or the port does not match. Use the exact address and
  port shown on the host screen, for example `192.168.1.10:47823`. Picking a
  device from the discovered list fills in both.
- **Different network**: discovery uses a UDP broadcast on every active IPv4
  interface, which many guest and corporate networks block. Two instances on the
  same computer also find each other through a loopback multicast group.
  Entering the address by hand still works as long as both devices can reach
  each other.
- **Firewall**: the host listens on TCP 47823 and broadcasts on UDP 47824. Allow
  both, or change the host port in Settings.

## Testing

```sh
cargo test --workspace
```

There is also a small command line driver worth knowing about. It speaks the
same protocol as the app, so it can open a room or join one from a terminal:

```sh
cargo run -p wirelessfiles-probe -- host 123456 --encrypt --send ./report.pdf
cargo run -p wirelessfiles-probe -- join 192.168.1.10 123456 --out ~/inbox
```

The suite covers the cipher, the handshake key agreement, framing, discovery,
and seven end to end transfers over real TCP: encrypted, unencrypted, a wrong
PIN, a file with no extension, several files in one offer, the host sending
to the guest, and the receiver declining an offer.
