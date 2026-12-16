#!/usr/bin/env bash
# Environment for building the WirelessFiles Android app.
#
# This machine has no rustup and no Android SDK in the usual places, so the
# toolchain was installed under ~/Android without root. Source this file before
# running the Android build scripts:
#
#   source scripts/android-env.sh
#   ./scripts/build-android.sh debug
#
# Everything here is overridable from your shell first.

export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
export ANDROID_SDK_ROOT="$ANDROID_HOME"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/26.3.11579264}"

# JDK 17 is required by the Android Gradle plugin; the system JDK is newer.
if [[ -d "$HOME/Android/jdk17" ]]; then
    export JAVA_HOME="${JAVA_HOME:-$HOME/Android/jdk17}"
fi

# rustup and cargo-ndk both live in ~/.cargo/bin.
case ":$PATH:" in
    *":$HOME/.cargo/bin:"*) ;;
    *) export PATH="$HOME/.cargo/bin:$PATH" ;;
esac
case ":$PATH:" in
    *":$ANDROID_HOME/platform-tools:"*) ;;
    *) export PATH="$ANDROID_HOME/platform-tools:$PATH" ;;
esac
if [[ -n "${JAVA_HOME:-}" ]]; then
    case ":$PATH:" in
        *":$JAVA_HOME/bin:"*) ;;
        *) export PATH="$JAVA_HOME/bin:$PATH" ;;
    esac
fi
