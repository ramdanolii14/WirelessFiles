#!/usr/bin/env bash
# Build the WirelessFiles Android APK.
#
# Usage:
#   ./scripts/build-android.sh            debug APK
#   ./scripts/build-android.sh release    release APK
#
# Requirements:
#   * Android SDK with platform 34 and build tools 34
#   * Android NDK r26
#   * JDK 17 on PATH (the Android Gradle plugin does not accept newer JDKs)
#   * Rust targets: rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
#   * cargo-ndk: cargo install cargo-ndk
#
# Tool locations are read from scripts/android-env.sh, which is sourced below.
set -euo pipefail

MODE="${1:-debug}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# shellcheck source=scripts/android-env.sh
source "$ROOT/scripts/android-env.sh"

ANDROID_DIR="$ROOT/apps/android"

if [[ -z "${ANDROID_HOME:-}" || ! -d "$ANDROID_HOME" ]]; then
    echo "error: ANDROID_HOME is not set or does not exist, see scripts/android-env.sh" >&2
    exit 1
fi
if [[ -z "${ANDROID_NDK_HOME:-}" || ! -d "$ANDROID_NDK_HOME" ]]; then
    echo "error: ANDROID_NDK_HOME is not set or does not exist, see scripts/android-env.sh" >&2
    exit 1
fi
if ! command -v cargo-ndk >/dev/null 2>&1; then
    echo "error: cargo-ndk is missing, install it with: cargo install cargo-ndk" >&2
    exit 1
fi
if [[ -z "${JAVA_HOME:-}" || ! -x "$JAVA_HOME/bin/javac" ]]; then
    echo "error: JAVA_HOME must point at a JDK 17 installation" >&2
    exit 1
fi
if ! "$JAVA_HOME/bin/javac" -version 2>&1 | grep -qE "^javac 17\."; then
    echo "error: the Android Gradle plugin needs JDK 17, found $("$JAVA_HOME/bin/javac" -version 2>&1)" >&2
    exit 1
fi

echo "==> building the Rust cdylib for Android ($MODE)"
cd "$ANDROID_DIR"

if [[ "$MODE" == "release" ]]; then
    cargo ndk \
        -t arm64-v8a -t armeabi-v7a -t x86_64 \
        -o app/src/main/jniLibs \
        build --release --lib
else
    cargo ndk \
        -t arm64-v8a -t armeabi-v7a -t x86_64 \
        -o app/src/main/jniLibs \
        build --lib
fi

echo "==> building the APK with Gradle"
if [[ "$MODE" == "release" ]]; then
    ./gradlew assembleRelease
    echo "APK: $ANDROID_DIR/app/build/outputs/apk/release/"
else
    ./gradlew assembleDebug
    echo "APK: $ANDROID_DIR/app/build/outputs/apk/debug/"
fi
