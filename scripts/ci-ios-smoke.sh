#!/usr/bin/env bash
# CI only: install the packaged counter on a simulator and check that it starts and renders.
# Usage: ci-ios-smoke.sh <App.app> <out-dir>
set -euo pipefail
app=$1 out=$2 id=dev.rendrix.counter
mkdir -p "$out"
out=$(cd "$out" && pwd)

udid=$(xcrun simctl list devices available -j | python3 -c 'import json,sys; d=json.load(sys.stdin)["devices"]; print(next(x["udid"] for k in sorted(d, reverse=True) if "iOS" in k for x in d[k] if x["name"].startswith("iPhone")))')
xcrun simctl boot "$udid"
xcrun simctl bootstatus "$udid" -b
xcrun simctl install "$udid" "$app"
xcrun simctl launch --stdout="$out/stdout.log" --stderr="$out/app.log" "$udid" "$id" | tee "$out/launch.txt"
sleep 30
cat "$out/app.log" || true
pid=$(awk '{print $2}' "$out/launch.txt")
kill -0 "$pid" || { echo "the app is no longer running"; exit 1; }
xcrun simctl io "$udid" screenshot "$out/launch.png"
grep -q '\[rendrix\] adapter' "$out/app.log" || { echo "the runtime never created a GPU surface"; exit 1; }
! grep -E 'panicked|rendrix-runtime:' "$out/app.log"
