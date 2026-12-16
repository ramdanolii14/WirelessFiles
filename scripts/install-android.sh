#!/usr/bin/env bash
# Install the current debug build on a connected Android device.
#
# Usage:
#   ./scripts/install-android.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# shellcheck source=scripts/android-env.sh
source "$ROOT/scripts/android-env.sh"

APK="$ROOT/apps/android/app/build/outputs/apk/debug/app-debug.apk"

if [[ ! -f "$APK" ]]; then
    echo "error: no debug APK found, run scripts/build-android.sh first" >&2
    exit 1
fi
if ! adb devices | grep -qE "device$"; then
    echo "error: no Android device found, enable USB debugging and check adb devices" >&2
    exit 1
fi

adb install -r "$APK"
adb shell am start -n dev.wirelessfiles/.MainActivity
