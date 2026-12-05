#!/usr/bin/env bash
# CI only: install the packaged counter on a booted emulator and check that it starts, renders and
# survives a trip to the background. Usage: ci-android-smoke.sh <app.apk> <out-dir>
set -euo pipefail
apk=$1 out=$2 id=dev.rendrix.counter
mkdir -p "$out"
trap 'adb logcat -d > "$out/logcat.txt" || true' EXIT

alive() { adb shell pidof "$id" > /dev/null || { echo "the app is not running ($1)"; adb logcat -d | tail -80; exit 1; }; }
launch() { adb shell am start -W -n "$id/android.app.NativeActivity"; sleep 20; }

adb install -r "$apk"
adb logcat -c
launch
alive "after launch"
adb logcat -d -s RustStdoutStderr | tee "$out/app.log"
grep -q '\[rendrix\] adapter' "$out/app.log" || { echo "the runtime never created a GPU surface"; exit 1; }
adb exec-out screencap -p > "$out/launch.png"

adb shell input keyevent KEYCODE_HOME
sleep 5
launch
alive "after returning from the background"
adb exec-out screencap -p > "$out/resumed.png"
! adb logcat -d -s RustStdoutStderr | grep -E 'panicked|rendrix-runtime:'
