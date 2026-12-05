# Android and iOS

Experimental. The same engine, `Session` and window shell as desktop, packaged for phones. CI launches
the counter example on an Android emulator and an iOS simulator; nothing has been run on a physical device.
Per-feature status is in [COMPATIBILITY.md](COMPATIBILITY.md#android-and-ios-experimental).

## Android

Needs the Android SDK (build-tools, a platform, the NDK), a JDK, libclang and the Rust target. Any desktop OS
can build. Android 8.0 (API 26) or newer runs the result.

```sh
rustup target add aarch64-linux-android          # x86_64-linux-android for most emulators
node scripts/build-mobile-runtime.mjs android-arm64
node packages/cli/bin/rendrix.mjs package examples/app-counter --target android-arm64
adb install -r examples/app-counter/dist/counter-0.0.0-android-arm64.apk
adb logcat -s RustStdoutStderr                    # console output and runtime errors
```

Set `ANDROID_HOME`, and `ANDROID_NDK_HOME` if the NDK is not under the SDK. If the build cannot find
libclang, set `LIBCLANG_PATH`.

The APK holds a manifest, `librendrix_runtime.so` and your bundle; the platform's `NativeActivity` loads it,
so there is no Java or Gradle project. Each APK carries one ABI. Without a keystore it is signed with a
generated debug key; for releases set `RENDRIX_ANDROID_KEYSTORE`, `RENDRIX_ANDROID_KEYSTORE_PASSWORD` and
optionally `RENDRIX_ANDROID_KEY_ALIAS`. Google Play requires an `.aab` and a recent target API level:
`.aab` output is not implemented, and the target level (default 34) can be set with
`RENDRIX_ANDROID_TARGET_SDK`.

## iOS

Building the runtime needs macOS with Xcode. iOS 15 or newer.

```sh
rustup target add aarch64-apple-ios-sim           # aarch64-apple-ios for devices
node scripts/build-mobile-runtime.mjs ios-sim-arm64
node packages/cli/bin/rendrix.mjs package examples/app-counter --target ios-sim-arm64
xcrun simctl install booted examples/app-counter/dist/ios-sim-arm64/counter.app
xcrun simctl launch --console booted dev.rendrix.counter
```

For a device, build `ios-arm64` and set `RENDRIX_IOS_IDENTITY` (a codesign identity) and
`RENDRIX_IOS_PROFILE` (a `.mobileprovision` whose app id matches yours) when packaging. This produces a
signed `.app` and `.ipa`. Device signing has not been exercised, and App Store submission needs metadata
Xcode normally adds, which Rendrix does not generate yet.

## Project settings

Optional, in `rendrix.json`:

```json
{
  "name": "counter",
  "version": "1.2.0",
  "mobile": { "id": "com.example.counter", "orientation": "portrait", "versionCode": 12 }
}
```

`id` defaults to `dev.rendrix.<name>`, `orientation` to `any` (`portrait`, `landscape`), and `versionCode`
(Android) is derived from `version`. The icon is the project's `icon.png` or `--icon`. Android requests the
`INTERNET` permission only when `permissions.network` is on.

## Writing for phones

* The window is the screen; `window.width`/`height` in `rendrix.json` are ignored. Use media queries.
* Documents are kept clear of system bars by a user-agent rule padding `html` with
  `env(safe-area-inset-*)`. Set `html { padding: 0 }` to draw edge to edge and apply the insets yourself.
* Taps produce pointer, touch and click events; drags scroll. See `tests/mobile.rs` for exact behaviour.
* Android Back sends a cancelable `keydown` with `key === "GoBack"`; call `preventDefault()` to handle it.
