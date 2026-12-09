//! Android entry point. The APK is a manifest, this crate built as a cdylib
//! (`librendrix_runtime.so`, loaded by the platform's `NativeActivity`, no Java) and the app bundle
//! as the `app.rdxapp` asset. `rendrix package --target android-arm64` assembles it.
//!
//! `android-activity` forwards stdout/stderr to logcat (`adb logcat -s RustStdoutStderr`).

use crate::bundle::{AppBundle, BUNDLE_FILE};
use crate::window::{self, UserEvent};
use std::io::Read;
use winit::event_loop::EventLoop;
use winit::platform::android::activity::AndroidApp;
use winit::platform::android::EventLoopBuilderExtAndroid;

#[no_mangle]
fn android_main(app: AndroidApp) {
    let code = match run(app) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("rendrix-runtime: {e}");
            1
        }
    };
    // winit allows one event loop per process, and Android reuses processes across activity
    // launches: end the process so the next launch starts clean.
    std::process::exit(code);
}

fn run(app: AndroidApp) -> Result<(), String> {
    // `localStorage` and caches belong in the app's private directory.
    if let Some(dir) = app.internal_data_path() {
        std::env::set_var("XDG_DATA_HOME", &dir);
        std::env::set_var("HOME", &dir);
    }
    let bundle = load_bundle(&app)?;
    let event_loop = EventLoop::<UserEvent>::with_user_event().with_android_app(app).build().map_err(|e| format!("event loop: {e}"))?;
    window::run_event_loop(bundle, event_loop, false)
}

fn load_bundle(app: &AndroidApp) -> Result<AppBundle, String> {
    let name = std::ffi::CString::new(BUNDLE_FILE).map_err(|e| e.to_string())?;
    let mut asset = app.asset_manager().open(&name).ok_or_else(|| format!("the APK has no '{BUNDLE_FILE}' asset"))?;
    let mut text = String::new();
    asset.read_to_string(&mut text).map_err(|e| format!("{BUNDLE_FILE}: {e}"))?;
    AppBundle::from_json(&text)
}
