//! Rendrix runtime: loads an application bundle, owns the engine and JavaScript runtime, and drives
//! them from a native window (or headlessly).
//!
//! `session` is platform-independent and also compiles to wasm32 (driven by `rendrix-web`); the
//! winit window shell and the headless GPU driver are native-only, gamepads desktop-only, and OS shell
//! services cover the desktop systems plus notifications on iOS. The same window shell runs on iOS (as
//! the `rendrix-runtime` executable inside an .app) and on Android (as a cdylib loaded by a
//! NativeActivity, see [`android`]).

#[cfg(not(target_arch = "wasm32"))]
pub mod bench;
#[cfg(not(target_arch = "wasm32"))]
pub mod bench_graphics;
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub mod gamepad;
pub mod bundle;
#[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
pub mod desktop_native;
#[cfg(not(target_arch = "wasm32"))]
pub mod headless;
#[cfg(not(target_arch = "wasm32"))]
pub mod hot_reload; // D2: apply_module_update
pub mod inspector; // D3: snapshot
#[cfg(not(target_arch = "wasm32"))]
pub mod logging; // Phase 9: structured rotating logger & crash reports
pub mod devtools; // R5.2: overlay inspector over the snapshot
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub mod devtools_protocol; // Attachable CDP-subset WebSocket protocol
#[cfg(not(target_arch = "wasm32"))]
pub mod present; // the render thread
pub mod rendering;
pub mod session;
#[cfg(not(target_arch = "wasm32"))]
pub mod window;
#[cfg(target_os = "android")]
pub mod android;

pub use bundle::AppBundle;
pub use session::Session;
