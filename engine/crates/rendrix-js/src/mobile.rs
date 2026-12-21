//! Experimental mobile platform abstraction (`mobile_*` ops).
//!
//! Mirrors [`crate::desktop::DesktopBackend`]: desktop and headless builds use the truthful
//! [`UnsupportedMobileBackend`], which reports every hardware capability as unavailable instead
//! of returning fabricated sensor readings or faking biometric success. Native Android/iOS shells
//! can install a real implementation via `DomHost::set_mobile_backend`.

use crate::engine_trait::Val;
use serde_json::{json, Value};

#[derive(Debug, Clone, Default)]
pub struct SafeAreaInsets {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

#[derive(Debug, Clone, Default)]
pub struct MobileCapabilities {
    pub platform: String,
    pub haptics: bool,
    pub accelerometer: bool,
    pub gyroscope: bool,
    pub orientation_lock: bool,
    pub share_sheet: bool,
    pub camera: bool,
    pub microphone: bool,
    pub photo_library: bool,
    pub biometrics: bool,
    pub notifications: bool,
    pub keyboard_height: bool,
    pub safe_area: bool,
}

impl MobileCapabilities {
    pub fn to_json(&self) -> Value {
        json!({
            "platform": self.platform,
            "experimental": true,
            "capabilities": {
                "haptics": self.haptics,
                "accelerometer": self.accelerometer,
                "gyroscope": self.gyroscope,
                "orientationLock": self.orientation_lock,
                "shareSheet": self.share_sheet,
                "camera": self.camera,
                "microphone": self.microphone,
                "photoLibrary": self.photo_library,
                "biometrics": self.biometrics,
                "notifications": self.notifications,
                "keyboardHeight": self.keyboard_height,
                "safeArea": self.safe_area,
            }
        })
    }
}

pub trait MobileBackend {
    fn capabilities(&self) -> MobileCapabilities;
    fn safe_area(&self) -> SafeAreaInsets {
        SafeAreaInsets::default()
    }
    fn keyboard_height(&self) -> f32 {
        0.0
    }
    fn orientation(&self) -> &str {
        "portrait"
    }
    fn lock_orientation(&mut self, _mode: &str) -> Result<(), String> {
        Err("NotSupportedError: screen orientation lock is not available on this platform".into())
    }
    fn haptic(&mut self, _style: &str) -> Result<(), String> {
        Err("NotSupportedError: haptic feedback is not available on this platform".into())
    }
    fn share(&mut self, _title: &str, _text: &str, _url: &str) -> Result<(), String> {
        Err("NotSupportedError: native share sheet is not available on this platform".into())
    }
    fn request_permission(&mut self, permission: &str) -> Result<String, String> {
        Err(format!("NotSupportedError: mobile permission '{permission}' is not available on this platform"))
    }
    fn authenticate_biometric(&mut self, _reason: &str) -> Result<bool, String> {
        Err("NotSupportedError: biometric authentication is not available on this platform".into())
    }
    fn read_accelerometer(&self) -> Result<Value, String> {
        Err("NotSupportedError: accelerometer is not available on this platform".into())
    }
    fn read_gyroscope(&self) -> Result<Value, String> {
        Err("NotSupportedError: gyroscope is not available on this platform".into())
    }
}

pub struct UnsupportedMobileBackend;

impl MobileBackend for UnsupportedMobileBackend {
    fn capabilities(&self) -> MobileCapabilities {
        MobileCapabilities {
            platform: std::env::consts::OS.to_string(),
            ..Default::default()
        }
    }
}

fn s(args: &[Val], i: usize) -> &str {
    args.get(i).and_then(|v| v.as_str()).unwrap_or("")
}

pub fn mobile_op(
    backend: &mut dyn MobileBackend,
    lifecycle_state: &str,
    op: &str,
    args: &[Val],
) -> Option<Result<Val, String>> {
    Some(match op {
        "mobile_capabilities" => Ok(Val::Str(backend.capabilities().to_json().to_string())),
        "mobile_safe_area" => {
            let a = backend.safe_area();
            Ok(Val::Str(json!({ "top": a.top, "right": a.right, "bottom": a.bottom, "left": a.left }).to_string()))
        }
        "mobile_keyboard_height" => Ok(Val::Num(backend.keyboard_height() as f64)),
        "mobile_orientation" => Ok(Val::Str(backend.orientation().to_string())),
        "mobile_lock_orientation" => backend.lock_orientation(s(args, 0)).map(|()| Val::Undefined),
        "mobile_haptic" => backend.haptic(s(args, 0)).map(|()| Val::Undefined),
        "mobile_share" => backend.share(s(args, 0), s(args, 1), s(args, 2)).map(|()| Val::Undefined),
        "mobile_request_permission" => backend.request_permission(s(args, 0)).map(Val::Str),
        "mobile_biometric" => backend.authenticate_biometric(s(args, 0)).map(Val::Bool),
        "mobile_accelerometer" => backend.read_accelerometer().map(|v| Val::Str(v.to_string())),
        "mobile_gyroscope" => backend.read_gyroscope().map(|v| Val::Str(v.to_string())),
        "mobile_lifecycle" => Ok(Val::Str(lifecycle_state.to_string())),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_backend_reports_honestly() {
        let mut b = UnsupportedMobileBackend;
        let caps: Value = serde_json::from_str(mobile_op(&mut b, "active", "mobile_capabilities", &[]).unwrap().unwrap().as_str().unwrap()).unwrap();
        assert_eq!(caps["experimental"], true);
        assert_eq!(caps["capabilities"]["haptics"], false);
        assert!(mobile_op(&mut b, "active", "mobile_haptic", &[Val::Str("light".into())]).unwrap().is_err());
        assert!(mobile_op(&mut b, "active", "mobile_biometric", &[Val::Str("unlock".into())]).unwrap().is_err());
    }
}
